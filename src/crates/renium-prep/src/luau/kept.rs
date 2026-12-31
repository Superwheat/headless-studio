//! Allocations that outlive a test. When a constructor or its caller changes too
//! much to match the table, identify it through the records it builds.
use super::*;
use Register::{ECX, EDX, R9, RCX, RDX, XMM3};

pub(super) fn site(image: &Image, name: &str, line: u16, new: u32) -> Result<u32> {
    let known = image
        .known(name)
        .and_then(|f| if line == 0 { Ok(f.at) } else { f.line(line) });
    if known.is_ok() {
        return known;
    }

    let alloc = |w: &[Instruction], size| {
        w[0].op0_register() == ECX
            && (w[0].code() == Code::Mov_r32_imm32 && w[0].immediate32() == size
                || w[0].mnemonic() == Mnemonic::Lea && w[0].memory_displacement32() == size)
            && w[1].is_call_near()
            && w[1].near_branch_target() == u64::from(new)
    };
    let mut hits = Vec::new();
    match name {
        "kept.milestone" | "calls.milestone" => {
            // Copy the event into a temporary before allocating its list node.
            let log = "[FLog::DebugDurationLogging] milestone:[%s], timestamp:[%ld]";
            for f in image.users(log)? {
                let body = image.whole(f)?;
                for (i, w) in body.windows(2).enumerate().filter(|(_, w)| alloc(w, 56)) {
                    let Some(j) = body[..i].iter().rposition(Instruction::is_call_near) else {
                        continue;
                    };
                    let copy = body[j].near_branch_target() as u32;
                    if j >= 2
                        && body[j - 2].op0_register() == RDX
                        && body[j - 1].mnemonic() == Mnemonic::Lea
                        && body[j - 1].op0_register() == RCX
                        && image.callers(copy)? == [f]
                    {
                        hits.push(if line == 0 { copy } else { w[1].ip32() });
                    }
                }
            }
        }
        "kept.record" => {
            let log = "[FLog::SessionSubscriberEventLog] SessionSubscriber::dispatch session changed event {}";
            let dispatch = image.user(log)?;
            let append = image.nth_call(dispatch, 1)?;
            let event = image.nth_call(dispatch, 3)?;
            let copy = image.nth_call(event, 1)?;
            ensure!(
                image.nth_call(append, 10)? == copy && image.callers(copy)?.len() == 4,
                "different session copy"
            );
            return Ok(copy);
        }
        "kept.numbers" | "kept.texts" => {
            // The same two reporters in opposite orders. Only the numeric one
            // passes its fourth argument as a double.
            let a = image.calls(image.user("avgTimeUntilGC")?)?;
            let b = image.calls(image.user("totalRegionsOpportunisticGC")?)?;
            let [_, _, number, text, again] = a[..] else {
                bail!("different counters")
            };
            ensure!(
                again == text && number != text && b.get(2..) == Some(&[text, number, number][..]),
                "different peer counters"
            );
            let (wrapper, arg) = if name == "kept.numbers" {
                (number, XMM3)
            } else {
                (text, R9)
            };
            let [report] = image.calls(wrapper)?[..] else {
                bail!("different peer report")
            };
            for f in image.calls(report)? {
                if image.callers(f)? == [report]
                    && image
                        .whole(f)?
                        .iter()
                        .take(20)
                        .any(|i| i.op1_register() == arg)
                {
                    hits.push(f);
                }
            }
        }
        "kept.request" => {
            // The header copy precedes the presence flags at +166 in both records.
            let flags = AhoCorasick::new([b"\x0f\xb6\x8f\xa6\0\0\0\x80\xbe\xa6\0\0\0\0"])?;
            for (lo, code) in crate::pe::code(image.pe) {
                for p in flags.find_iter(code).map(|m| m.start()) {
                    if p >= 11 && &code[p - 11..p - 4] == b"\x48\x8b\xf2\x48\x8b\xf9\xe8" {
                        let f = crate::pe::rel(code, p - 5, lo, 5);
                        if image.callers(f)?.len() == 1 {
                            hits.push(f);
                        }
                    }
                }
            }
        }
        "kept.drawing" => {
            let draw = image.user("DebugDrawGuard")?;
            let from = image.callers(draw)?;
            ensure!(
                from.len() == 2
                    && from
                        .iter()
                        .all(|&f| image.calls_of(f, draw).is_ok_and(|c| c.len() == 2)),
                "different debug drawing"
            );
            return Ok(draw);
        }
        "calls.context" => {
            for f in image.callers(image.user("EngineContextId overflow")?)? {
                let body = image.whole(f)?;
                let has = |size| body.windows(2).any(|w| alloc(w, size));
                if has(48) && has(56) {
                    hits.extend(
                        body.windows(2)
                            .filter(|w| alloc(w, 216))
                            .map(|w| w[1].ip32()),
                    );
                }
            }
        }
        "calls.modules" => modules(image, &mut hits)?,
        "calls.history" => {
            // Appending a log line advances the ring by one 184-byte record.
            for f in image.callers(image.known("calls.line")?.at)? {
                let body = image.whole(f)?;
                for w in body.windows(7) {
                    if w[0].mnemonic() == Mnemonic::Test
                        && w[0].op0_register() == RCX
                        && w[1].mnemonic() == Mnemonic::Je
                        && w[2].op0_register() == RDX
                        && w[3].is_call_near()
                        && w[4..].iter().any(|i| {
                            i.code() == Code::Add_rm64_imm32
                                && i.memory_displacement32() == 24
                                && i.immediate32() == 184
                        })
                    {
                        hits.push(w[3].ip32());
                    }
                }
            }
        }
        _ => return known,
    }
    let [hit] = hits[..] else {
        bail!("{} sites for {name}", hits.len())
    };
    Ok(hit)
}

// Only this registration makes LuaSettings. Its capacity setter must still
// take the table at +0x50 and accept zero, used by holes::release_modules.
fn modules(image: &Image, hits: &mut Vec<u32>) -> Result<()> {
    let settings = image.users("LuaSettings")?;
    let table =
        |i: &Instruction| i.mnemonic() == Mnemonic::Lea && i.memory_displacement32() == 0x50;
    for f in image.users("EngineModule cannot be registered twice")? {
        if !image.calls(f)?.iter().any(|t| settings.contains(t)) {
            continue;
        }
        let body = image.whole(f)?;
        for (n, w) in body.windows(3).enumerate() {
            if w[0].op0_register() != EDX || w[1].op0_register() != RCX || !w[2].is_call_near() {
                continue;
            }
            let source = w[1].op1_register();
            let saved = w[1].mnemonic() == Mnemonic::Mov
                && body[..n]
                    .iter()
                    .rev()
                    .find(|i| i.op0_register() == source)
                    .is_some_and(table);
            if !table(&w[1]) && !saved {
                continue;
            }
            let reserve = image.whole(w[2].near_branch_target() as u32)?;
            if reserve.iter().take(16).any(|i| {
                i.mnemonic() == Mnemonic::Test && i.op0_register() == EDX && i.op1_register() == EDX
            }) {
                hits.push(w[2].ip32());
            }
        }
    }
    Ok(())
}
