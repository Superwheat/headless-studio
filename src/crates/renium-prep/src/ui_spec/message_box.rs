//! RbxQt::DEPRECATED_PopupMessageBox, the Qt dialog Studio's C++ flows confirm with. Its
//! constructor names the icon label "MessageBoxIcon" and passes its geometry to Qt's layout
//! setters; its updater sizes the labels it addresses by object name in a style sheet.
use super::*;
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use pelite::pe64::{Pe, PeFile, imports::Import};
use serde_json::{Map, Value};

#[derive(Serialize)]
pub(super) struct Spec {
    /// setFixedWidth, the outer layout's margins, every layout's spacing and the icon's side.
    width: u32,
    margin: u32,
    spacing: u32,
    icon: u32,
    /// The text and details labels' font-size in pixels.
    text: u32,
    details: u32,
    /// The "do not ask again" check box's label.
    do_not_ask: String,
}

pub(super) fn extract(host: &[u8], text: &Text<'_>) -> Result<Spec> {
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
    let body = |name: &str| -> Result<(u32, Vec<Instruction>)> {
        let at = text
            .refs
            .iter()
            .find(|(_, s)| *s == name)
            .with_context(|| format!("message box: {name}"))?
            .0;
        let f = &table[table.partition_point(|f| f.EndAddress <= at)];
        let bytes =
            pe.derva_slice::<u8>(f.BeginAddress, (f.EndAddress - f.BeginAddress) as usize)?;
        let code = Decoder::with_ip(64, bytes, f.BeginAddress.into(), DecoderOptions::NONE)
            .into_iter()
            .collect();
        Ok((at, code))
    };
    let (_, ctor) = body("MessageBoxIcon")?;
    // Windows x64 passes the first explicit method argument in EDX.
    let argument = |callee: &str| -> Result<u32> {
        let end = ctor
            .iter()
            .position(|i| {
                i.mnemonic() == Mnemonic::Call
                    && i.is_ip_rel_memory_operand()
                    && imports
                        .get(&(i.ip_rel_memory_address() as u32))
                        .is_some_and(|s| s.starts_with(callee))
            })
            .with_context(|| format!("message box: {callee}"))?;
        ctor[..end]
            .iter()
            .rev()
            .take_while(|i| i.mnemonic() != Mnemonic::Call)
            .find(|i| {
                i.mnemonic() == Mnemonic::Mov
                    && i.op0_register() == Register::EDX
                    && i.op1_kind() == OpKind::Immediate32
            })
            .map(Instruction::immediate32)
            .with_context(|| format!("message box: {callee} argument"))
    };
    // The first "NNpx" immediate stored after the label's selector is its font-size.
    let px = |label: &str| -> Result<u32> {
        let (at, code) = body(label)?;
        code.iter()
            .skip_while(|i| i.ip() < at.into())
            .find_map(|i| {
                let b = (i.mnemonic() == Mnemonic::Mov
                    && i.op0_kind() == OpKind::Memory
                    && i.op1_kind() == OpKind::Immediate32)
                    .then(|| i.immediate32().to_le_bytes())?;
                std::str::from_utf8(&b)
                    .ok()?
                    .strip_suffix("px")?
                    .parse()
                    .ok()
            })
            .with_context(|| format!("message box: {label} font-size"))
    };
    Ok(Spec {
        width: argument("?setFixedWidth@QWidget")?,
        margin: argument("?setContentsMargins@QLayout")?,
        spacing: argument("?setSpacing@QBoxLayout")?,
        icon: argument("?setFixedSize@QWidget")?,
        text: px("QLabel#MessageBoxTextLabel")?,
        details: px("QLabel#MessageBoxDetailsLabel")?,
        do_not_ask: text
            .key("Studio.QtUI.Action.DoNotAskMeAgain")
            .context("message box: DoNotAskMeAgain")?,
    })
}

/// RESTRICTED_RuiDialog, where RestartController asks its restart question: the constructor's
/// fixed width and push button sheet, the sheets its text and warning setters give their
/// labels, the warning's icon, and the push buttons' sheets, which the dialog's button styler
/// fills with the theme's StudioStyleGuide colours.
#[derive(Serialize)]
pub(super) struct Rui {
    width: u32,
    /// Declarations of the dialog's sheet (its push buttons'), the text label's, the warning
    /// icon label's and the warning label's.
    sheets: [Value; 4],
    /// The warning icon's name under ui_icons.
    icon: String,
    /// Per theme, a plain and a default push button's declarations by state: "", hover,
    /// pressed, disabled.
    buttons: BTreeMap<&'static str, [Value; 2]>,
}

pub(super) fn rui(host: &[u8], text: &Text<'_>, icons: &mut Icons<'_>) -> Result<Rui> {
    use super::callout::{cascade, rules, track};
    use serde_json::json;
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
    // A function's code spans its entry and the entries chained to it (UNW_FLAG_CHAININFO).
    let chained = |i: usize| {
        table.get(i).is_some_and(|f| {
            table[i - 1].EndAddress == f.BeginAddress
                && pe.derva::<u8>(f.UnwindData).is_ok_and(|b| b >> 3 & 4 != 0)
        })
    };
    let code = |rva: u32| -> Option<Vec<Instruction>> {
        let mut first = table.partition_point(|f| f.EndAddress <= rva);
        (table.get(first)?.BeginAddress <= rva).then_some(())?;
        while first > 0 && chained(first) {
            first -= 1;
        }
        let last = (first + 1..).find(|&i| !chained(i))? - 1;
        let start = table[first].BeginAddress;
        let bytes =
            (pe.derva_slice::<u8>(start, (table[last].EndAddress - start) as usize)).ok()?;
        let decoder = Decoder::with_ip(64, bytes, start.into(), DecoderOptions::NONE);
        Some(decoder.into_iter().collect())
    };
    let of = |name: &str| {
        (text.refs.iter().find(|(_, s)| *s == name))
            .and_then(|&(at, _)| code(at))
            .with_context(|| format!("RuiDialog: {name}"))
    };
    let import =
        |i: &Instruction| match i.mnemonic() == Mnemonic::Call && i.is_ip_rel_memory_operand() {
            true => (imports.get(&(i.ip_rel_memory_address() as u32)).copied()).unwrap_or(""),
            false => "",
        };
    let direct = |i: &Instruction| {
        (i.mnemonic() == Mnemonic::Call && i.op0_kind() == OpKind::NearBranch64)
            .then(|| i.near_branch_target() as u32)
    };
    // The functions `f` calls directly after it calls `callee`.
    let after = |f: &[Instruction], callee: &str| -> Vec<Vec<Instruction>> {
        (f.iter().skip_while(|i| !import(i).starts_with(callee)))
            .filter_map(direct)
            .filter_map(&code)
            .collect()
    };
    // A style sheet literal: text with a rule, which may span lines.
    let sheet = |rva: u64| -> Option<&str> {
        let s = pe.derva_c_str(rva as u32).ok()?.to_str().ok()?;
        (s.contains('{')
            && s.bytes()
                .all(|b| b.is_ascii_graphic() || b.is_ascii_whitespace()))
        .then_some(s)
    };
    let sheets = |f: &[Instruction]| -> Vec<&str> {
        (f.iter()
            .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand()))
        .filter_map(|i| sheet(i.ip_rel_memory_address()))
        .collect()
    };
    let declarations = |s: &str| {
        json!(
            rules(s)
                .into_iter()
                .flat_map(|(_, p)| p)
                .collect::<Map<_, _>>()
        )
    };
    let ctor = of("RESTRICTED_RuiDialogVLayout")?;
    // Windows x64 passes the first explicit method argument in EDX.
    let fixed = ctor
        .iter()
        .position(|i| import(i).starts_with("?setFixedWidth@QWidget"))
        .context("RuiDialog: setFixedWidth")?;
    let width = (ctor[..fixed].iter().rev())
        .find(|i| i.op0_register() == Register::EDX && i.op1_kind() == OpKind::Immediate32)
        .context("RuiDialog: width")?
        .immediate32();
    // The question sets the title, then calls the text and warning setters and the finish.
    let question = of("Studio.App.Restart.RestartLater")?;
    let [text_setter, warning_setter, finish] = <[_; 3]>::try_from(
        after(&question, "?setWindowTitle@QWidget")
            .into_iter()
            .take(3)
            .collect::<Vec<_>>(),
    )
    .map_err(|_| anyhow::anyhow!("RuiDialog: setters"))?;
    let first = |f: &[Instruction], what: &str| {
        sheets(f)
            .first()
            .copied()
            .with_context(|| format!("RuiDialog: {what} sheet"))
    };
    // The warning setter loads its icon from a static QString: QArrayData {ref -1, size, alloc,
    // offset 24}, then UTF-16.
    let qstring = |rva: u64| -> Option<String> {
        let h = pe.derva_slice::<u8>(rva as u32, 24).ok()?;
        let word = |at: usize| i32::from_le_bytes(h[at..at + 4].try_into().unwrap());
        (word(0) == -1 && word(4) > 0 && h[16..24] == 24u64.to_le_bytes()).then_some(())?;
        String::from_utf16(
            pe.derva_slice::<u16>(rva as u32 + 24, word(4) as usize)
                .ok()?,
        )
        .ok()
    };
    let path = (warning_setter.iter())
        .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
        .find_map(|i| qstring(i.ip_rel_memory_address()).filter(|s| s.starts_with(":/")))
        .context("RuiDialog: warning icon")?;
    let icon = icons.host(&path)?.context("RuiDialog: warning icon art")?;
    // Each button's styler fills two templates (plain, then default="true") from the theme's
    // (colour, modifier) pairs; QString::arg's arguments are evaluated last first.
    let add = of("RESTRICTED_RuiDialogButtonBox")?;
    let styler = (after(&add, "?setSizePolicy@QWidget").into_iter().next())
        .and_then(|f| f.iter().filter_map(direct).next_back())
        .and_then(code)
        .context("RuiDialog: button styler")?;
    let mut parts: Vec<(&str, Vec<(u64, u64)>)> = Vec::new();
    track(&styler, |i, regs| {
        if i.mnemonic() == Mnemonic::Lea
            && i.is_ip_rel_memory_operand()
            && let Some(s) = sheet(i.ip_rel_memory_address()).filter(|s| s.contains("%1"))
        {
            parts.push((s, Vec::new()));
        } else if direct(i).is_some()
            && let (Some(&c), Some(&m), Some(last)) = (
                regs.get(&Register::R8),
                regs.get(&Register::R9),
                parts.last_mut(),
            )
        {
            last.1.insert(0, (c, m));
        }
    });
    ensure!(
        parts.len() == 2,
        "RuiDialog: {} button templates",
        parts.len()
    );
    // An enum registration passes each value in R9 and its name literal in RDX.
    let names = |name: &str| -> Result<HashMap<u64, &str>> {
        (text.refs.iter().filter(|(_, s)| *s == name))
            .filter_map(|&(at, _)| code(at))
            .map(|f| {
                let mut out = HashMap::new();
                track(&f, |i, regs| {
                    if direct(i).is_some()
                        && let (Some(&v), Some(&s)) =
                            (regs.get(&Register::R9), regs.get(&Register::RDX))
                        && let Ok(s) = pe.derva_c_str(s as u32)
                        && let Ok(s) = s.to_str()
                    {
                        out.insert(v, s);
                    }
                });
                out
            })
            .max_by_key(HashMap::len)
            .filter(|m| m.len() > 4)
            .with_context(|| format!("RuiDialog: {name} values"))
    };
    let (colors, modifiers) = (
        names("StudioStyleGuideColor")?,
        names("StudioStyleGuideModifier")?,
    );
    let mut buttons = BTreeMap::new();
    for theme in THEMES {
        let qt: Value = serde_json::from_slice(&icons.exe.get(&format!(
            "/Platform/Base/QtUI/themes/Foundation{theme}Theme.json"
        ))?)?;
        // A modifier the theme leaves empty answers with the first one it sets.
        let color = |c: u64, m: u64| -> Result<String> {
            let name = colors.get(&c).with_context(|| format!("colour {c}"))?;
            (std::iter::once(m).chain(0..modifiers.len() as u64))
                .find_map(|m| qt_color(&qt, name, modifiers.get(&m)?))
                .with_context(|| format!("{theme} {name}"))
        };
        let mut filled = String::new();
        for (template, args) in &parts {
            let mut s = template.to_string();
            for (n, &(c, m)) in args.iter().enumerate().rev() {
                s = s.replace(&format!("%{}", n + 1), &color(c, m)?);
            }
            filled += &s;
        }
        let r = rules(&filled);
        let states = |default| {
            json!(
                [
                    ("", &[][..]),
                    ("hover", &["hover"][..]),
                    ("pressed", &["hover", "pressed"][..]),
                    ("disabled", &["disabled"][..])
                ]
                .map(|(k, s)| (k, cascade(&r, s, default)))
                .into_iter()
                .collect::<BTreeMap<_, _>>()
            )
        };
        buttons.insert(theme, [states(false), states(true)]);
    }
    Ok(Rui {
        width,
        sheets: [
            declarations(first(&ctor, "button")?),
            declarations(first(&text_setter, "text")?),
            declarations(first(&warning_setter, "icon")?),
            declarations(first(&finish, "warning")?),
        ],
        icon,
        buttons,
    })
}
