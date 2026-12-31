//! RbxQt::Callout, the teaching callout CalloutService shows: the geometry its constructor
//! sets, the style sheets on it and on its Got It button, the bubble its resize handler
//! paints, and the theme colours all of these name, read from the executable.
use super::*;
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use pelite::pe64::{Pe, PeFile, imports::Import};
use serde_json::{Map, Value, json};

#[derive(Serialize)]
pub(super) struct Spec {
    width: u64,
    /// QWidget and QVBoxLayout contents margins: left, top, right, bottom.
    margins: [i32; 4],
    padding: [i32; 4],
    spacing: u64,
    /// updatePosition centres the callout under its anchor and this far below it.
    gap: u64,
    /// The application font's xAvgCharWidth per em; QLabel's word-wrap hint starts at 80 of them.
    average: f64,
    /// The bubble path: the body is the widget's QRect moved in by `inset` (added to left and
    /// top, taken from QRect's inclusive right and bottom), the arrow tip sits `tip` below the
    /// top, `arrow` either side of the body's `center`, rounded by `tip_radius`; corners by
    /// `radius`. Then the half-pixel translate and the drop shadow.
    inset: [i64; 4],
    tip: i64,
    arrow: f64,
    tip_radius: f64,
    radius: f64,
    center: f64,
    translate: f64,
    blur: f64,
    offset: [f64; 2],
    /// Per theme: `labels` (the callout's sheet rules by selector), `button` (Got It's
    /// cascaded properties per state) and the bubble's fill, stroke, shadow and link colours.
    themes: BTreeMap<&'static str, Value>,
}

pub(super) type Regs = HashMap<Register, u64>;

fn immediate(i: &Instruction, operand: u32) -> Option<u64> {
    use OpKind::*;
    matches!(
        i.op_kind(operand),
        Immediate8
            | Immediate16
            | Immediate32
            | Immediate64
            | Immediate8to32
            | Immediate8to64
            | Immediate32to64
    )
    .then(|| i.immediate(operand))
}

/// Calls `each` before every instruction with the registers known there: immediates,
/// `xor r, r`, copies and `lea` from RIP or a known base. Calls forget the volatile ones.
pub(super) fn track(code: &[Instruction], mut each: impl FnMut(&Instruction, &Regs)) {
    use Register as R;
    let mut regs = Regs::new();
    for i in code {
        each(i, &regs);
        if i.mnemonic() == Mnemonic::Call {
            regs.retain(|r, _| ![R::RAX, R::RCX, R::RDX, R::R8, R::R9, R::R10, R::R11].contains(r));
            continue;
        }
        if i.op_count() == 0 || i.op0_kind() != OpKind::Register {
            continue;
        }
        let value = match (i.mnemonic(), i.op_count() > 1) {
            (_, false) => None,
            (Mnemonic::Xor, _) if i.op1_register() == i.op0_register() => Some(0),
            (Mnemonic::Mov, _) if i.op1_kind() == OpKind::Register => {
                regs.get(&i.op1_register().full_register()).copied()
            }
            (Mnemonic::Mov, _) => immediate(i, 1),
            (Mnemonic::Lea, _) if i.is_ip_rel_memory_operand() => Some(i.ip_rel_memory_address()),
            (Mnemonic::Lea, _) if i.memory_index() == Register::None => regs
                .get(&i.memory_base().full_register())
                .map(|b| b.wrapping_add(i.memory_displacement64())),
            _ => None,
        };
        let r = i.op0_register().full_register();
        match value {
            Some(v) => regs.insert(r, v),
            None => regs.remove(&r),
        };
    }
}

/// Style sheet rules as (selector, declarations).
pub(super) fn rules(sheet: &str) -> Vec<(&str, Map<String, Value>)> {
    sheet
        .split('}')
        .filter_map(|rule| {
            let (selector, body) = rule.split_once('{')?;
            let props = body.split(';').filter_map(|d| {
                let (k, v) = d.split_once(':')?;
                Some((k.trim().to_owned(), json!(v.trim())))
            });
            Some((selector.trim(), props.collect()))
        })
        .collect()
}

/// The declarations that reach a QPushButton in the given pseudo-states, by Qt's
/// specificity (attribute and pseudo-class selectors count alike) and then sheet order.
pub(super) fn cascade(
    rules: &[(&str, Map<String, Value>)],
    state: &[&str],
    default: bool,
) -> Value {
    let mut hits: Vec<_> = rules
        .iter()
        .filter_map(|(selector, props)| {
            let (attribute, rest) = match selector.split_once('[') {
                Some((head, tail)) => {
                    let (attribute, tail) = tail.split_once(']')?;
                    (Some(attribute), format!("{head}{tail}"))
                }
                None => (None, selector.to_string()),
            };
            let pseudo: Vec<_> = rest.split(':').skip(1).collect();
            let matches = attribute.is_none_or(|a| {
                a.split_once('=').is_some_and(|(k, v)| {
                    k.trim() == "default" && v.trim().trim_matches('"') == default.to_string()
                })
            }) && pseudo.iter().all(|p| state.contains(p));
            matches.then(|| (pseudo.len() + attribute.is_some() as usize, props))
        })
        .collect();
    hits.sort_by_key(|(specificity, _)| *specificity);
    Value::Object(hits.into_iter().fold(Map::new(), |mut m, (_, p)| {
        m.extend(p.clone());
        m
    }))
}

pub(super) fn extract(
    host: &[u8],
    text: &Text<'_>,
    exe: &qrc::Resources<'_>,
    font: &[u8],
) -> Result<Spec> {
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
    // A function's code spans its entry and the contiguous entries chained to it
    // (UNW_FLAG_CHAININFO), which shrink-wrapped prologues split it into.
    let chained = |i: usize| {
        table.get(i).is_some_and(|f| {
            table[i - 1].EndAddress == f.BeginAddress
                && pe.derva::<u8>(f.UnwindData).is_ok_and(|b| b >> 3 & 4 != 0)
        })
    };
    let body = |rva: u32| -> Option<Vec<Instruction>> {
        let mut first = table.partition_point(|f| f.EndAddress <= rva);
        (table.get(first)?.BeginAddress <= rva).then_some(())?;
        while first > 0 && chained(first) {
            first -= 1;
        }
        let last = (first + 1..).find(|&i| !chained(i))? - 1;
        let start = table[first].BeginAddress;
        let bytes = pe
            .derva_slice::<u8>(start, (table[last].EndAddress - start) as usize)
            .ok()?;
        Some(
            Decoder::with_ip(64, bytes, start.into(), DecoderOptions::NONE)
                .into_iter()
                .collect(),
        )
    };
    let import =
        |i: &Instruction| match i.mnemonic() == Mnemonic::Call && i.is_ip_rel_memory_operand() {
            true => imports
                .get(&(i.ip_rel_memory_address() as u32))
                .copied()
                .unwrap_or(""),
            false => "",
        };
    let direct = |i: &Instruction| {
        (i.mnemonic() == Mnemonic::Call && i.op0_kind() == OpKind::NearBranch64)
            .then(|| i.near_branch_target() as u32)
    };
    let calls = |code: &[Instruction], name: &str| code.iter().any(|i| import(i).starts_with(name));
    let string = |rva: u64| -> Option<&str> {
        let s = pe.derva_c_str(rva as u32).ok()?.to_str().ok()?;
        (s.len() > 2
            && s.bytes()
                .all(|b| b.is_ascii_graphic() || b.is_ascii_whitespace()))
        .then_some(s)
    };
    let f64s =
        |rva: u64, n| -> Result<Vec<f64>> { Ok(pe.derva_slice::<f64>(rva as u32, n)?.to_vec()) };
    // The last RIP-relative load into an XMM register before each import call.
    let loads = |code: &[Instruction]| {
        let mut out = Vec::new();
        let mut last = None;
        track(code, |i, regs| {
            if i.is_ip_rel_memory_operand() && i.op0_register().is_xmm() {
                last = Some(i.ip_rel_memory_address());
            }
            let name = import(i);
            if !name.is_empty() {
                out.push((name, regs.get(&Register::RDX).copied(), last));
            }
        });
        out
    };
    let at = |loads: &[(&str, Option<u64>, Option<u64>)], name: &str| {
        loads
            .iter()
            .find(|(n, ..)| n.starts_with(name))
            .map(|&(_, rdx, xmm)| (rdx, xmm))
            .with_context(|| format!("Callout: {name}"))
    };
    let callers = |name: &str| -> Result<Vec<Vec<Instruction>>> {
        let slot = *imports
            .iter()
            .find(|(_, s)| s.starts_with(name))
            .with_context(|| format!("no import {name}"))?
            .0;
        let section = pe
            .section_headers()
            .by_rva(table[0].BeginAddress)
            .context("code section")?;
        let base = section.VirtualAddress;
        Ok(pe
            .get_section_bytes(section)?
            .windows(6)
            .enumerate()
            .filter(|(i, b)| {
                b[..2] == [0xff, 0x15]
                    && (base + *i as u32 + 6)
                        .wrapping_add(u32::from_le_bytes(b[2..].try_into().unwrap()))
                        == slot
            })
            .filter_map(|(i, _)| body(base + i as u32))
            .collect())
    };
    // An enum registration passes each value in R9 and its name literal in RDX.
    let names = |name: &str| -> Result<HashMap<u64, &str>> {
        text.refs
            .iter()
            .filter(|(_, s)| *s == name)
            .filter_map(|(rva, _)| body(*rva))
            .map(|code| {
                let mut out = HashMap::new();
                track(&code, |i, regs| {
                    if direct(i).is_some()
                        && let (Some(&v), Some(&s)) =
                            (regs.get(&Register::R9), regs.get(&Register::RDX))
                        && let Some(s) = string(s)
                    {
                        out.insert(v, s);
                    }
                });
                out
            })
            .max_by_key(HashMap::len)
            .filter(|m| m.len() > 4)
            .with_context(|| format!("{name} values"))
    };
    let colors = names("StudioStyleGuideColor")?;
    let modifiers = names("StudioStyleGuideModifier")?;

    let ctor = text
        .refs
        .iter()
        .filter(|(_, s)| *s == "Studio.App.Callout.GotIt")
        .filter_map(|(rva, _)| body(*rva))
        .find(|f| calls(f, "?setFixedWidth@QWidget"))
        .context("Callout constructor")?;
    let ctor_loads = loads(&ctor);
    let value = |name| {
        at(&ctor_loads, name)?
            .0
            .with_context(|| format!("{name} argument"))
    };
    let margins = |name| -> Result<[i32; 4]> {
        let rva = at(&ctor_loads, name)?
            .1
            .with_context(|| format!("{name} QMargins"))?;
        Ok(pe.derva_slice::<i32>(rva as u32, 4)?.try_into()?)
    };
    let margins_widget = margins("?setContentsMargins@QWidget")?;
    let default = value("?setDefault@QPushButton")? & 0xff == 1;
    let update = ctor
        .iter()
        .filter_map(direct)
        .filter_map(body)
        .find(|f| calls(f, "?move@QWidget") && calls(f, "?mapToGlobal@QWidget"))
        .context("Callout updatePosition")?;
    let moved = update
        .iter()
        .position(|i| import(i).starts_with("?move@QWidget"))
        .unwrap();
    let gap = update[..moved]
        .iter()
        .rev()
        .find(|i| {
            i.mnemonic() == Mnemonic::Lea
                && ![Register::RIP, Register::RSP].contains(&i.memory_base())
                && i.memory_index() == Register::None
        })
        .context("Callout gap")?
        .memory_displacement64();

    // Style sheet templates (literals with %1) and the (colour, modifier) pairs that fill them;
    // QString::arg's arguments are evaluated last first.
    let mut getters = std::collections::HashSet::new();
    let mut sheets = |code: &[Instruction]| {
        let mut out: Vec<(&str, Vec<(u64, u64)>)> = Vec::new();
        track(code, |i, regs| {
            if i.mnemonic() == Mnemonic::Lea
                && i.is_ip_rel_memory_operand()
                && let Ok(s) = pe.derva_c_str(i.ip_rel_memory_address() as u32)
                && let Ok(s) = s.to_str()
                && s.contains('{')
                && s.contains("%1")
            {
                out.push((s, Vec::new()));
            } else if direct(i).is_some()
                && let (Some(&c), Some(&m), Some(last)) = (
                    regs.get(&Register::R8),
                    regs.get(&Register::R9),
                    out.last_mut(),
                )
            {
                last.1.insert(0, (c, m));
                getters.extend(direct(i));
            }
        });
        out
    };
    let mut frontier = vec![ctor];
    let mut styled = Vec::new();
    for _ in 0..3 {
        let next = frontier
            .iter()
            .flat_map(|f| f.iter().filter_map(direct))
            .filter_map(body)
            .collect();
        styled.extend(
            frontier
                .iter()
                .filter(|f| calls(f, "?setStyleSheet@QWidget"))
                .map(|f| sheets(f))
                .collect::<Vec<_>>(),
        );
        frontier = next;
    }
    let sheet = |needle: &str| {
        styled
            .iter()
            .find(|s| s.iter().any(|(t, _)| t.contains(needle)))
            .with_context(|| format!("Callout sheet with {needle}"))
    };
    let labels = sheet("#title")?;
    let button = sheet("QPushButton[default")?;

    // The bubble renderer paints with the StudioStyleGuide getter the sheets use.
    let renderer = callers("?setBlurRadius@QGraphicsDropShadowEffect")?
        .into_iter()
        .find(|f| {
            calls(f, "?translate@QPainterPath")
                && f.iter()
                    .any(|i| direct(i).is_some_and(|t| getters.contains(&t)))
        })
        .context("Callout bubble renderer")?;
    let render = loads(&renderer);
    let double = |name| -> Result<Vec<f64>> {
        f64s(
            at(&render, name)?
                .1
                .with_context(|| format!("{name} constant"))?,
            2,
        )
    };
    let translate = double("?translate@QPainterPath")?[0];
    let blur = double("?setBlurRadius@QGraphicsDropShadowEffect")?[0];
    let offset = double("?setOffset@QGraphicsDropShadowEffect")?;
    // The brush and pen take the getter's (colour, modifier); the shadow is a static QColor
    // that a dynamic initializer fills with QColor::fromRgbF.
    let mut pens = HashMap::new();
    let mut pending = None;
    track(&renderer, |i, regs| {
        if direct(i).is_some_and(|t| getters.contains(&t)) {
            pending = regs
                .get(&Register::R8)
                .copied()
                .zip(regs.get(&Register::R9).copied());
        }
        let name = import(i);
        if let Some(name) = ["??0QBrush", "??0QPen"]
            .into_iter()
            .find(|n| name.starts_with(n))
        {
            pens.extend(pending.take().map(|p| (name, p)));
        }
    });
    let pen = |name: &str| {
        pens.get(name)
            .copied()
            .with_context(|| format!("Callout {name}"))
    };
    let (fill, stroke) = (pen("??0QBrush")?, pen("??0QPen")?);
    let shadow_color = at(&render, "?setColor@QGraphicsDropShadowEffect")?
        .0
        .context("shadow colour")?;
    let shadow = callers("?fromRgbF@QColor")?
        .iter()
        .find_map(|f| {
            let (mut xmm, mut alpha, mut out) = (HashMap::new(), None, None);
            track(f, |i, regs| {
                if import(i).starts_with("?fromRgbF@QColor")
                    && regs.get(&Register::RCX) == Some(&shadow_color)
                {
                    out = [Register::XMM1, Register::XMM2, Register::XMM3]
                        .map(|r| xmm.get(&r).copied())
                        .into_iter()
                        .chain([alpha])
                        .collect::<Option<Vec<f64>>>();
                }
                // The fifth argument, alpha, goes through the stack.
                if i.op0_kind() == OpKind::Memory
                    && i.memory_base() == Register::RSP
                    && i.op1_register().is_xmm()
                {
                    alpha = xmm.get(&i.op1_register()).copied();
                } else if i.op0_register().is_xmm() {
                    let r = i.op0_register();
                    let v = match i.mnemonic() {
                        Mnemonic::Xorps if i.op1_register() == r => Some(0.),
                        _ if i.is_ip_rel_memory_operand() => {
                            f64s(i.ip_rel_memory_address(), 1).ok().map(|v| v[0])
                        }
                        _ => None,
                    };
                    match v {
                        Some(v) => xmm.insert(r, v),
                        None => xmm.remove(&r),
                    };
                }
            });
            out
        })
        .context("shadow QColor")?;
    // QColor keeps 16 bits per channel (qRound(v * 65535)); raster fills take qt_div_257.
    let shadow = shadow
        .iter()
        .map(|v| {
            let x = (v * 65535.).round() as u32 + 128;
            format!("{:02X}", (x - (x >> 8)) >> 8)
        })
        .collect::<String>();
    // The path builder is the call that produces the path the renderer then translates.
    let translate_at = renderer
        .iter()
        .position(|i| import(i).starts_with("?translate@QPainterPath"))
        .unwrap();
    let builder = renderer[..translate_at]
        .iter()
        .rev()
        .find_map(direct)
        .and_then(body)
        .context("Callout path builder")?;
    // Each QRect edge the builder reads is adjusted by an immediate before use.
    let edge = |name: &str, last: bool| -> Result<i64> {
        let mut found = builder
            .iter()
            .enumerate()
            .filter(|(_, i)| import(i).starts_with(name));
        let k = if last {
            found.next_back()
        } else {
            found.next()
        }
        .context(name.to_owned())?
        .0;
        builder[k + 1..]
            .iter()
            .find_map(|i| match i.mnemonic() {
                Mnemonic::Add | Mnemonic::Sub if i.op0_register() == Register::EAX => {
                    let v = immediate(i, 1)? as i32 as i64;
                    Some(if i.mnemonic() == Mnemonic::Sub { -v } else { v })
                }
                Mnemonic::Lea if i.memory_base() == Register::RAX => {
                    Some(i.memory_displacement64() as i64)
                }
                _ => None,
            })
            .with_context(|| format!("{name} adjustment"))
    };
    let inset = [
        edge("?left@QRect", false)?,
        edge("?top@QRect", false)?,
        -edge("?right@QRect", false)?,
        -edge("?bottom@QRect", false)?,
    ];
    let tip = edge("?top@QRect", true)?;
    let move_to = builder
        .iter()
        .position(|i| import(i).starts_with("?moveTo@QPainterPath"))
        .context("moveTo")?;
    let radius = builder[..move_to]
        .iter()
        .rev()
        .find(|i| {
            i.mnemonic() == Mnemonic::Lea
                && ![Register::RIP, Register::RSP].contains(&i.memory_base())
        })
        .context("radius")?
        .memory_displacement64() as i64;
    let float = |m: Mnemonic, last: bool| -> Result<f64> {
        let mut found = builder
            .iter()
            .filter(|i| i.mnemonic() == m && i.is_ip_rel_memory_operand());
        let i = if last {
            found.next_back()
        } else {
            found.next()
        }
        .context("arrow constant")?;
        Ok(pe.derva_slice::<f32>(i.ip_rel_memory_address() as u32, 1)?[0].into())
    };
    let (arrow, tip_radius) = (
        float(Mnemonic::Subss, false)?,
        float(Mnemonic::Subss, true)?,
    );
    let center = f64s(
        builder
            .iter()
            .find(|i| i.mnemonic() == Mnemonic::Mulsd && i.is_ip_rel_memory_operand())
            .context("arrow position")?
            .ip_rel_memory_address(),
        1,
    )?[0];
    ensure!(
        inset == margins_widget.map(i64::from),
        "bubble insets {inset:?} disagree with margins {margins_widget:?}"
    );

    // QApplication's palette comes from a static (role, group, modifier, colour) table.
    let mut memory = BTreeMap::new();
    let palette = callers("?setPalette@QApplication")?
        .into_iter()
        .find(|f| calls(f, "?setColor@QPalette@@QEAAXW4ColorGroup"))
        .context("application palette")?;
    track(&palette, |i, regs| {
        if i.mnemonic() == Mnemonic::Mov
            && i.is_ip_rel_memory_operand()
            && i.op0_kind() == OpKind::Memory
        {
            let v = match i.op1_kind() {
                OpKind::Register => regs.get(&i.op1_register().full_register()).copied(),
                _ => immediate(i, 1),
            };
            if let Some(v) = v {
                for (k, byte) in v.to_le_bytes()[..i.memory_size().size()].iter().enumerate() {
                    memory.insert(i.ip_rel_memory_address() + k as u64, *byte);
                }
            }
        }
    });
    let dword = |a: u64| {
        u32::from_le_bytes([0, 1, 2, 3].map(|k| memory.get(&(a + k)).copied().unwrap_or(0)))
    };
    // Records run from the start of each written block; QPalette::Link (14) for All (5) groups.
    let link = memory
        .keys()
        .filter(|&&a| !memory.contains_key(&(a - 1)))
        .flat_map(|&start| (start..).step_by(16).take_while(|a| memory.contains_key(a)))
        .find(|&a| dword(a) == 14 && dword(a + 4) == 5)
        .map(|a| (dword(a + 12) as u64, dword(a + 8) as u64))
        .context("palette Link")?;

    let face = ttf_parser::RawFace::parse(font, 0)?;
    let be = |tag: &[u8; 4], at: usize| -> Option<f64> {
        let table = face.table(ttf_parser::Tag::from_bytes(tag))?;
        Some(u16::from_be_bytes(table.get(at..at + 2)?.try_into().ok()?) as f64)
    };
    let average = be(b"OS/2", 2)
        .zip(be(b"head", 18))
        .context("font metrics")?;

    let mut themes = BTreeMap::new();
    for theme in THEMES {
        let qt: Value = serde_json::from_slice(&exe.get(&format!(
            "/Platform/Base/QtUI/themes/Foundation{theme}Theme.json"
        ))?)?;
        // A modifier the theme leaves empty answers with the first one it sets.
        let color = |index: u64, modifier: u64| -> Result<String> {
            let name = colors
                .get(&index)
                .with_context(|| format!("colour {index}"))?;
            std::iter::once(modifier)
                .chain(0..modifiers.len() as u64)
                .find_map(|m| qt_color(&qt, name, modifiers.get(&m)?))
                .with_context(|| format!("{theme} {name}"))
        };
        let fill_sheet = |parts: &[(&str, Vec<(u64, u64)>)]| -> Result<String> {
            let mut out = String::new();
            for (template, args) in parts {
                let mut s = template.to_string();
                for (n, &(c, m)) in args.iter().enumerate().rev() {
                    s = s.replace(&format!("%{}", n + 1), &color(c, m)?);
                }
                out += &s;
            }
            Ok(out)
        };
        let label_sheet = fill_sheet(labels)?;
        let button_sheet = fill_sheet(button)?;
        let button_rules = rules(&button_sheet);
        let states: [(&str, &[&str]); 4] = [
            ("", &[][..]),
            ("hover", &["hover"]),
            ("pressed", &["hover", "pressed"]),
            ("disabled", &["disabled"]),
        ];
        themes.insert(
            theme,
            json!({
                "labels": rules(&label_sheet).into_iter().map(|(s, p)| (s.to_owned(), Value::Object(p))).collect::<Map<_, _>>(),
                "button": states.map(|(k, s)| (k.to_owned(), cascade(&button_rules, s, default))).into_iter().collect::<Map<_, _>>(),
                "fill": color(fill.0, fill.1)?,
                "stroke": color(stroke.0, stroke.1)?,
                "shadow": format!("#{shadow}"),
                "link": color(link.0, link.1)?,
            }),
        );
    }
    Ok(Spec {
        width: value("?setFixedWidth@QWidget")?,
        margins: margins_widget,
        padding: margins("?setContentsMargins@QLayout")?,
        spacing: value("?setSpacing@QBoxLayout")?,
        gap,
        average: average.0 / average.1,
        inset,
        tip,
        arrow,
        tip_radius,
        radius: radius.unsigned_abs() as f64,
        center,
        translate,
        blur,
        offset: offset.try_into().unwrap(),
        themes,
    })
}
