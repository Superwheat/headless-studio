//! Caches tied to one label fit or to one frame of the typesetter.
use super::*;
use Register::{R8, R8D, R9, R9D, RBP, RBX, RCX, RDX, RSP};

fn field(i: &Instruction, base: Register, offset: u32) -> bool {
    i.memory_base() == base && i.memory_displacement32() == offset
}

pub(super) fn runs(image: &Image) -> Result<[u32; 2]> {
    let layout = image.user("Fallback font was not loaded.")?;
    let code = image.whole(layout)?;
    // Paragraph analysis takes the label's direction byte and mode, a span
    // of UTF-32 text and the vector into which to write the direction runs.
    let mut directions = code.windows(11).filter_map(|w| {
        let this = w[0].memory_base();
        if w[0].code() != Code::Cmp_rm8_imm8
            || w[0].memory_displacement32() != 815
            || w[1].mnemonic() != Mnemonic::Je
            || w[3].code() != Code::Lea_r64_m
            || w[3].op0_register() != R9
            || !field(&w[3], this, 816)
            || !field(&w[4], this, 720)
            || w[5].code() != Code::Mov_rm32_r32
            || !field(&w[5], RSP, 32)
            || w[5].op1_register() != w[4].op0_register()
            || w[6].op0_register() != R8
            || w[7].op0_register() != RDX
            || w[7].code() != Code::Lea_r64_m
        {
            return None;
        }
        w[9..]
            .iter()
            .find(|i| i.is_call_near())
            .map(Instruction::ip32)
    });
    let dir = directions.next().context("missing paragraph direction")?;
    ensure!(directions.next().is_none(), "ambiguous paragraph direction");

    // The font splitter immediately precedes lazy creation of the HarfBuzz
    // buffer. Require all eight stack arguments in order, and first == 0.
    let mut splitters = code.windows(22).filter_map(|w| {
        let call = w[20];
        let init = w[21];
        if !call.is_call_near()
            || init.code() != Code::Cmp_rm64_imm8
            || init.immediate8() != 0
            || init.memory_displacement32() != 144
            || w[19].op0_register() != RCX
            || w[19].op1_register() != init.memory_base()
        {
            return None;
        }
        let args = w[..20]
            .iter()
            .rev()
            .filter(|i| i.code() == Code::Mov_rm64_r64 && i.memory_base() == RSP);
        let zero = w[15..20].iter().any(|i| {
            i.mnemonic() == Mnemonic::Xor && i.op0_register() == R8D && i.op1_register() == R8D
        });
        (zero
            && args
                .take(8)
                .map(Instruction::memory_displacement32)
                .eq((32..=88).step_by(8)))
        .then_some(call.ip32())
    });
    let run = splitters.next().context("missing font splitter")?;
    ensure!(
        splitters.next().is_none() && dir < run,
        "ambiguous font splitter"
    );
    Ok([dir, run])
}

fn releases(image: &Image) -> Result<[u32; 2]> {
    let evict = image
        .user("[FLog::FontSubsystem] Evicting subset `{}`: LoadedFontId {} will be destroyed")?;
    let destroy = image.nth_call(evict, 4)?;
    let free = image.whole(destroy)?;
    ensure!(
        free.iter()
            .any(|i| i.mnemonic() == Mnemonic::Xadd && i.has_lock_prefix() && field(i, RCX, 0))
            && free.iter().any(|i| i.code() == Code::Mov_rm32_imm32
                && field(i, RCX, 0)
                && i.immediate32() == (-57005i32) as u32),
        "different font lifetime"
    );
    let mut owners = Vec::new();
    for f in image.callers(destroy)? {
        let [a, b] = image.calls_of(f, destroy)?[..] else {
            continue;
        };
        let code = image.whole(f)?;
        if [a, b].iter().all(|&at| {
            code.windows(2).any(|w| {
                w[0].ip32() == at
                    && w[1].code() == Code::Mov_r64_rm64
                    && w[1].op0_register() == RCX
                    && field(&w[1], RBX, 40)
            })
        }) && [16, 24].iter().all(|&at| {
            code.iter()
                .any(|i| field(i, RBX, at) && i.op0_register() == RCX)
        }) {
            owners.push([a, b]);
        }
    }
    let [sites] = owners[..] else {
        bail!("no unique font owner")
    };
    Ok(sites)
}

fn between(image: &Image, caller: u32, callee: u32) -> Result<u32> {
    let children = image.calls(caller)?;
    let owners: Vec<_> = image
        .callers(callee)?
        .into_iter()
        .filter(|f| children.contains(f))
        .collect();
    let [owner] = owners[..] else {
        bail!("no unique intermediate typesetter call")
    };
    Ok(owner)
}

fn update(image: &Image, raise: u32) -> Result<u32> {
    // Both Heartbeat and PreRender can update styles. Only the latter
    // supplies the lifetime of a frame of cached glyphs.
    let styles = image.user("StyleEngineUpdateTime")?;
    let owner = between(image, raise, styles)?;
    let site = image.only_call(owner, styles)?;
    let code = image.whole(owner)?;
    ensure!(
        code.windows(5).any(|w| {
            let time = w[3];
            let base = time.memory_base();
            let offset = time.memory_displacement32();
            w[4].ip32() == site
                && time.code() == Code::Lea_r64_m
                && time.op0_register() == RDX
                && [0, 8].iter().all(|&n| {
                    w[..3].iter().any(|i| {
                        i.code() == Code::Movsd_xmmm64_xmm && field(i, base, offset.wrapping_add(n))
                    })
                })
        }),
        "different UI time argument"
    );
    Ok(site)
}

pub(super) fn shaping(image: &Image, raise: u32) -> Result<[u32; 4]> {
    let layout = image.user("Fallback font was not loaded.")?;
    let plan = image.user("num_features=%d shaper_func=%p, shaper_name=%s")?;
    let [shape] = image.callers(plan)?[..] else {
        bail!("no unique shaping wrapper")
    };
    let wrapper = image.whole(shape)?;
    let font = image.whole(plan)?;
    ensure!(
        wrapper.len() == 5
            && wrapper[2].is_call_near()
            && field(&wrapper[1], RSP, 32)
            && wrapper[1].try_immediate(1)? == 0
            && [24, 68]
                .iter()
                .all(|&n| font.iter().any(|i| field(i, RCX, n))),
        "different HarfBuzz font or shape operation"
    );

    let routine = between(image, layout, shape)?;
    let (slot, _) = shaping_buffer(image)?;
    let reset = image.whole(image.nth_call(routine, 0)?)?;
    // The cache reads the input segment and writes the glyph arrays. Check
    // that clearing the buffer still resets the corresponding fields.
    ensure!(
        slot == 144
            && [
                40, 52, 56, 64, 72, 80, 88, 92, 100, 112, 120, 136, 140, 156, 172
            ]
            .iter()
            .all(|&n| reset.iter().any(|i| field(i, RCX, n))),
        "different shaping buffer"
    );
    let code = image.whole(routine)?;
    let mut sites = code.windows(5).filter(|w| {
        w[4].is_call_near()
            && w[4].near_branch_target() == u64::from(shape)
            && w[0].op0_register() == R9D
            && w[1].op0_register() == R8
            && field(&w[0], RBP, 40)
            && field(&w[1], RBP, 32)
            && w[2].op0_register() == RDX
            && w[3].op0_register() == RCX
    });
    let call = sites.next().context("missing glyph run")?[4].ip32();
    ensure!(sites.next().is_none(), "ambiguous text shaping");
    let [a, b] = releases(image)?;
    Ok([a, b, update(image, raise)?, call])
}
