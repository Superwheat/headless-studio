//! InsertObjectView builds its own Qt popup. Recover its two sizes, item delegate
//! and layout from the calls in ObjectInsertionContainerWidget and its list.
use super::*;
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use pelite::pe64::{Pe, PeFile, imports::Import};

#[derive(Default, Serialize)]
pub(super) struct Layout {
    pub size: [u32; 2],
    pub expanded: [u32; 2],
    pub grid: [u32; 2],
    pub margins: [u32; 4],
    pub button: u32,
    pub text: u32,
    pub icon: u32,
    pub gap: u32,
}

pub(super) fn layout(host: &[u8], text: &Text<'_>) -> Result<Layout> {
    use Register::{R8, R9, RDX};
    let pe = PeFile::from_bytes(host)?;
    let table = pe.exception()?.image();
    let mut imports = HashMap::new();
    for dll in pe.imports()? {
        for (i, sym) in dll.int()?.enumerate() {
            if let Ok(Import::ByName { name, .. }) = sym {
                imports.insert(dll.image().FirstThunk + 8 * i as u32, name.to_str()?);
            }
        }
    }
    let function = |rva: u32| {
        let f = table.get(table.partition_point(|f| f.EndAddress <= rva))?;
        let bytes = pe
            .derva_slice::<u8>(f.BeginAddress, (f.EndAddress - f.BeginAddress) as usize)
            .ok()?;
        Some(Decoder::with_ip(64, bytes, f.BeginAddress.into(), DecoderOptions::NONE).into_iter())
    };
    let calls = |i: &Instruction, symbol: &str| {
        i.mnemonic() == Mnemonic::Call
            && i.is_ip_rel_memory_operand()
            && imports
                .get(&(i.ip_rel_memory_address() as u32))
                .is_some_and(|s| s.starts_with(symbol))
    };
    let anchored = |name: &str, callee: &str| {
        text.at
            .get(name)?
            .iter()
            .map(|&k| text.refs[k].0)
            .find(|&rva| function(rva).is_some_and(|mut f| f.any(|i| calls(&i, callee))))
    };
    let container = anchored("ObjectInsertionContainerWidget", "?setLayout@QWidget")
        .context("Insert Object container")?;
    let list = anchored("ObjectInsertionWidget", "?setGridSize@QListView")
        .context("Insert Object list")?;
    let paint = text
        .at
        .get("Midlight")
        .into_iter()
        .flatten()
        .map(|&k| text.refs[k].0)
        .find(|&at| {
            [
                "?drawPixmap@QPainter",
                "?setLeft@QRect",
                "?setPixelSize@QFont",
            ]
            .into_iter()
            .all(|method| function(at).is_some_and(|mut f| f.any(|i| calls(&i, method))))
        })
        .context("Insert Object delegate")?;
    let resize = function(container)
        .unwrap()
        .filter(|i| i.mnemonic() == Mnemonic::Call && i.op0_kind() == OpKind::NearBranch64)
        .map(|i| i.near_branch_target() as u32)
        .find(|&rva| {
            // The list constructor sets the initial mode too. Only the resize
            // helper switches modes *and* resizes the popup.
            function(rva).is_some_and(|mut f| {
                f.any(|i| calls(&i, "?setViewMode@QListView"))
                    && f.any(|i| calls(&i, "?resize@QWidget"))
            })
        })
        .context("Insert Object resize")?;
    let mut layout = Layout::default();
    for rva in [container, list, paint, resize] {
        let mut last = 0;
        callout::track(&function(rva).unwrap().collect::<Vec<_>>(), |i, regs| {
            let arg = |r| regs.get(&r).copied().unwrap_or_default() as u32;
            let size = || [arg(RDX), arg(R8)];
            if rva == container {
                if i.mnemonic() == Mnemonic::Mov
                    && i.memory_base() == Register::RSP
                    && i.memory_displacement64() == 0x20
                    && i.op1_kind() == OpKind::Immediate32
                {
                    last = i.immediate32();
                } else if calls(i, "?setContentsMargins@QLayout") {
                    layout.margins = [arg(RDX), arg(R8), arg(R9), last];
                } else if calls(i, "?setMaximumSize@QWidget") {
                    layout.button = arg(RDX);
                }
            } else if rva == paint {
                if calls(i, "?setPixelSize@QFont") {
                    layout.text = arg(RDX);
                } else if calls(i, "?setHeight@QRect") {
                    layout.icon = arg(RDX);
                } else if i.mnemonic() == Mnemonic::Lea
                    && i.op0_register() == Register::EDX
                    && i.memory_base() == Register::RAX
                {
                    // setLeft(icon.right() + n): QRect's right edge is inclusive.
                    layout.gap = (i.memory_displacement64() as u32).saturating_sub(1);
                }
            } else if rva == list && calls(i, "??0QSize@@QEAA@HH") {
                layout.grid = size();
            } else if rva == resize {
                // Both branches feed one QSize constructor. IconMode jumps to it.
                if i.is_jmp_short_or_near() {
                    layout.expanded = size();
                } else if calls(i, "??0QSize@@QEAA@HH") {
                    layout.size = size();
                }
            }
        });
    }
    ensure!(
        !layout.size.contains(&0)
            && !layout.expanded.contains(&0)
            && !layout.grid.contains(&0)
            && [layout.button, layout.text, layout.icon, layout.gap]
                .iter()
                .all(|n| *n > 0),
        "incomplete Insert Object geometry"
    );
    Ok(layout)
}
