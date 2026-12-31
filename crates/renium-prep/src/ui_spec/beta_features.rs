//! RobloxBetaFeaturesDialog, File > Beta Features. The controller's table builder lays out one
//! record per feature on its stack: a descriptor, the title and description keys, the legal text
//! and the key its acceptance is stored under. The descriptor (in .data) points at the feature's
//! FFlag and its Learn More URL string, which the backend reads at run time. The rows, their
//! check states and Save come from the controller itself, found as the dialog's opener finds it.
use super::*;
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use pelite::pe64::{Pe, PeFile, imports::Import};

#[derive(Serialize)]
pub(super) struct Spec {
    /// The constructor's default size (QWidget::resize) and mainVLayout's setMargin.
    size: [u32; 2],
    margin: u32,
    /// BetaFeaturesController in Studio's service map, as the opener finds it: the map, the key
    /// the controller is filed under, the map's find, the entry's object getter and the interface
    /// type the object is cast to. Then the controller's model getter and its Save handler.
    controller: [u32; 5],
    model: u32,
    /// CoreStudioSettings getter, interface adjustment and locale method offset.
    locale: [u32; 3],
    save: u32,
    /// The controller's RestartController member and the vtable offset of its restart
    /// question, which Save's continuation asks through them.
    restart: [u32; 2],
    features: Vec<Feature>,
    /// The QSettings key the constructor restores the geometry from.
    geometry: String,
    /// The Beta Channel notice's icon size, exported as ui_icons/BetaFeaturesNotice.png.
    notice: [u32; 2],
    /// QMetaObject and key addresses used by the dialog, row and disclaimer.
    translations: Vec<[u32; 2]>,
    /// English fallback for legal terms independent of the model's availability.
    text: BTreeMap<String, String>,
}

#[derive(Serialize)]
struct Feature {
    /// The FFlag's name without "BetaFeature", as BetaFeatureInformation names the feature.
    name: String,
    /// RVA of the Learn More URL's std::string.
    url: u32,
    title: String,
    description: String,
    /// The legal text and its accept key, for features that ask before they turn on.
    #[serde(skip_serializing_if = "Option::is_none")]
    legal: Option<[String; 2]>,
}

#[derive(Clone, Copy)]
enum V {
    Rip(u32),
    Rbp(i64),
}

pub(super) fn extract(
    host: &[u8],
    text: &Text<'_>,
    storage_of: &HashMap<u32, &str>,
    icons: &mut Icons<'_>,
) -> Result<Spec> {
    // RbxQt::ToggleSwitch's art per state, and the Learn More button's (named by its art, since the
    // name table is built at run time).
    for theme in THEMES {
        let t = theme.to_ascii_lowercase();
        let dark = if theme == "Dark" { "_dark" } else { "" };
        for (name, path) in [
            (
                "ToggleOn",
                format!("/images/ResponsiveUI/Toggle/toggle_on_{t}.png"),
            ),
            (
                "ToggleOff",
                format!("/images/ResponsiveUI/Toggle/toggle_off_{t}.png"),
            ),
            (
                "MoreInfo",
                format!("/16x16/images/Studio 2.0 icons/16x16/more_details{dark}.png"),
            ),
            (
                "MoreInfoHover",
                format!("/16x16/images/Studio 2.0 icons/16x16/more_details_hover{dark}.png"),
            ),
        ] {
            let png = icons
                .exe
                .get(&path)
                .with_context(|| format!("Beta Features art {path}"))?;
            icons.files.insert(
                format!("ui_icons/{theme}/BetaFeatures{name}.png"),
                png.into_owned(),
            );
        }
    }
    let pe = PeFile::from_bytes(host)?;
    let base = pe.optional_header().ImageBase;
    let table = pe.exception()?.image();
    let function = |rva: u32| {
        let f = table.get(table.partition_point(|f| f.EndAddress <= rva))?;
        (f.BeginAddress <= rva).then_some(f)
    };
    let code = |f: &pelite::image::RUNTIME_FUNCTION| -> Result<Vec<_>> {
        let bytes =
            pe.derva_slice::<u8>(f.BeginAddress, (f.EndAddress - f.BeginAddress) as usize)?;
        Ok(
            Decoder::with_ip(64, bytes, f.BeginAddress.into(), DecoderOptions::NONE)
                .into_iter()
                .collect(),
        )
    };
    let literal = |rva: u32| Some(pe.derva_c_str(rva).ok()?.to_str().ok()?.to_owned());
    // The builder is the function that references the most feature titles.
    let mut titles = HashMap::new();
    for (rva, s) in &text.refs {
        if s.starts_with("Studio.BetaFeatures.")
            && s.ends_with("Title")
            && let Some(f) = function(*rva)
        {
            *titles.entry(f.BeginAddress).or_insert(0) += 1;
        }
    }
    let builder = (titles.into_iter())
        .max_by_key(|&(_, n)| n)
        .and_then(|(rva, _)| function(rva))
        .context("Beta Features table")?;
    // Follow which register holds which address, and which stack slot receives it.
    let (mut regs, mut slots, mut accept) = (HashMap::new(), BTreeMap::new(), HashMap::new());
    for i in code(builder)? {
        let rbp = |n: u32| {
            (i.op_kind(n) == OpKind::Memory
                && i.memory_base() == Register::RBP
                && i.memory_index() == Register::None)
                .then(|| i.memory_displacement64() as i64)
        };
        let reg =
            |n: u32| (i.op_kind(n) == OpKind::Register).then(|| i.op_register(n).full_register());
        match i.mnemonic() {
            Mnemonic::Lea if i.is_ip_rel_memory_operand() => {
                regs.insert(
                    i.op0_register().full_register(),
                    V::Rip(i.ip_rel_memory_address() as u32),
                );
            }
            Mnemonic::Lea if rbp(1).is_some() => {
                regs.insert(i.op0_register().full_register(), V::Rbp(rbp(1).unwrap()));
            }
            Mnemonic::Mov if rbp(0).is_some() => {
                match reg(1).and_then(|r| regs.get(&r)) {
                    Some(&v) => slots.insert(rbp(0).unwrap(), v),
                    None => slots.remove(&rbp(0).unwrap()),
                };
            }
            // std::string(this, literal): a record's legal accept key.
            Mnemonic::Call => {
                if let (Some(&V::Rbp(at)), Some(&V::Rip(s))) =
                    (regs.get(&Register::RCX), regs.get(&Register::RDX))
                {
                    accept.insert(at, s);
                }
                for r in [
                    Register::RAX,
                    Register::RCX,
                    Register::RDX,
                    Register::R8,
                    Register::R9,
                ] {
                    regs.remove(&r);
                }
            }
            _ => {
                if let Some(r) = reg(0) {
                    regs.remove(&r);
                }
            }
        }
    }
    // A record starts at the slot holding a descriptor whose first word is a known FFlag.
    let mut features = Vec::new();
    for (&at, &v) in &slots {
        let V::Rip(descriptor) = v else { continue };
        let Ok(&[flag, _, _, url]) = pe.derva::<[u64; 4]>(descriptor) else {
            continue;
        };
        let Some(name) = flag
            .checked_sub(base)
            .and_then(|f| storage_of.get(&(f as u32)))
        else {
            continue;
        };
        let key = |off: i64| match slots.get(&(at + off)) {
            Some(&V::Rip(s)) => literal(s),
            _ => None,
        };
        features.push(Feature {
            name: name.strip_suffix("BetaFeature").unwrap_or(name).to_owned(),
            url: (url - base) as u32,
            title: key(0x10).context("Beta Features title")?,
            description: key(0x18).context("Beta Features description")?,
            legal: key(0x38)
                .zip(accept.get(&(at + 0x48)).and_then(|&s| literal(s)))
                .map(Into::into),
        });
    }
    ensure!(!features.is_empty(), "Beta Features: no records");
    // The constructor names the window betaFeaturesWindow, resizes it when no geometry is
    // stored and sets mainVLayout's margin; Windows x64 passes the arguments in EDX and R8D.
    let mut imports = HashMap::new();
    for dll in pe.imports()? {
        for (i, sym) in dll.int()?.enumerate() {
            if let Ok(Import::ByName { name, .. }) = sym {
                imports.insert(dll.image().FirstThunk + 8 * i as u32, name.to_str()?);
            }
        }
    }
    let calls = |i: &Instruction, symbol: &str| {
        i.mnemonic() == Mnemonic::Call
            && i.is_ip_rel_memory_operand()
            && imports
                .get(&(i.ip_rel_memory_address() as u32))
                .is_some_and(|s| s.starts_with(symbol))
    };
    let windows: Vec<_> = (text.refs.iter())
        .filter(|(_, s)| *s == "betaFeaturesWindow")
        .filter_map(|(rva, _)| code(function(*rva)?).ok())
        .collect();
    let named = |symbol: &str| {
        (windows.iter())
            .find(|c| c.iter().any(|i| calls(i, symbol)))
            .with_context(|| format!("Beta Features: the function calling {symbol}"))
    };
    let ctor = named("?setMargin@QLayout")?;
    // QDialog's primary vtable is installed immediately after its constructor.
    // In showEvent (QWidget slot 38), getAll precedes the settings singleton
    // and its virtual locale getter, whose return constructs the QCollator.
    let table = ctor
        .iter()
        .skip_while(|i| !calls(i, "??0QDialog@@"))
        .find(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
        .context("Beta Features vtable")?
        .ip_rel_memory_address() as u32;
    let show = pe
        .derva::<u64>(table + 38 * 8)?
        .checked_sub(base)
        .and_then(|rva| function(rva as u32))
        .context("Beta Features showEvent")?;
    let show = code(show)?;
    let end = show
        .iter()
        .position(|i| calls(i, "??0QCollator@@QEAA@AEBVQLocale"))
        .context("Beta Features collator")?;
    let locale = show[..end]
        .windows(5)
        .rfind(|w| {
            w[0].mnemonic() == Mnemonic::Call
                && w[0].op0_kind() == OpKind::NearBranch64
                && w[1].mnemonic() == Mnemonic::Lea
                && w[1].op0_register() == Register::RCX
                && w[1].memory_base() == Register::RAX
                && w[2].mnemonic() == Mnemonic::Mov
                && w[2].memory_base() == Register::RCX
                && w[4].mnemonic() == Mnemonic::Call
                && w[4].memory_base() == w[2].op0_register()
        })
        .context("Beta Features locale")?;
    let locale = [
        locale[0].near_branch_target() as u32,
        locale[1].memory_displacement64() as u32,
        locale[4].memory_displacement64() as u32,
    ];
    // The opener looks the controller up before it looks for an open window: lea rax, key;
    // mov rcx, [map]; call find; call the entry's getter; lea rdx, type; call the cast. It then
    // passes the model getter's result to the constructor.
    let (mut key, mut map, mut kind, mut direct) = (0, 0, 0, Vec::new());
    let (mut controller, mut model) = (None, None);
    for i in named("?qt_qFindChild_helper")? {
        let rip = i
            .is_ip_rel_memory_operand()
            .then(|| i.ip_rel_memory_address() as u32);
        match (i.mnemonic(), i.op0_kind(), i.op0_register(), rip) {
            (Mnemonic::Lea, _, Register::RAX, Some(a)) => key = a,
            (Mnemonic::Lea, _, Register::RDX, Some(a)) => kind = a,
            (Mnemonic::Mov, _, Register::RCX, Some(a)) => (map, direct) = (a, Vec::new()),
            (Mnemonic::Call, OpKind::NearBranch64, ..) => {
                let target = i.near_branch_target() as u32;
                if u64::from(target) == ctor[0].ip() {
                    model = direct.last().copied();
                }
                direct.push(target);
            }
            (Mnemonic::Call, OpKind::Register, ..) => {
                if let [find, entry, ..] = direct[..] {
                    controller = Some([map, key, find, entry, kind]);
                }
            }
            _ => {}
        }
    }
    // The action text can be copied inline. The event name still goes by address.
    let save = (text.refs.iter())
        .find(|(_, s)| *s == "betaSave")
        .and_then(|(rva, _)| function(*rva))
        .context("Beta Features save")?;
    ensure!(
        code(save)?.iter().any(|i| {
            i.is_ip_rel_memory_operand()
                && literal(i.ip_rel_memory_address() as u32).as_deref()
                    == Some("Update All Beta Features")
        }),
        "Beta Features save action"
    );
    // Save's continuation reads the controller it captured, then right before the question's
    // texts: mov a, [controller + member]; mov b, [a]; mov c, [b + slot]; it calls c later.
    let (at, _) = *(text.refs.iter())
        .find(|(_, s)| *s == "Studio.App.BetaFeatures.RestartWarning")
        .context("Beta Features restart warning")?;
    let continuation = code(function(at).context("Beta Features continuation")?)?;
    // Both branches can share the key. We need the overload taking three
    // QStrings, whose arguments are built with QMetaObject::tr.
    let tr = continuation
        .iter()
        .position(|i| i.ip() >= u64::from(at) && calls(i, "?tr@QMetaObject"))
        .context("Beta Features restart translation")?;
    let loads: Vec<_> = (continuation[..tr].iter().rev())
        .filter(|i| {
            i.mnemonic() == Mnemonic::Mov
                && i.op1_kind() == OpKind::Memory
                && !i.is_ip_rel_memory_operand()
                && ![Register::RSP, Register::RBP].contains(&i.memory_base())
        })
        .take(3)
        .collect();
    let restart = match loads[..] {
        [slot, table, member]
            if table.memory_base() == member.op0_register()
                && slot.memory_base() == table.op0_register()
                && table.memory_displacement64() == 0 =>
        {
            [member, slot].map(|i| i.memory_displacement64() as u32)
        }
        _ => bail!("Beta Features: the restart question's controller"),
    };
    let argument = |callee: &str, reg: Register| -> Result<u32> {
        let end = (ctor.iter())
            .position(|i| calls(i, callee))
            .with_context(|| format!("Beta Features: {callee}"))?;
        ctor[..end]
            .iter()
            .rev()
            .take_while(|i| i.mnemonic() != Mnemonic::Call)
            .find(|i| {
                i.mnemonic() == Mnemonic::Mov
                    && i.op0_register() == reg
                    && i.op1_kind() == OpKind::Immediate32
            })
            .map(Instruction::immediate32)
            .with_context(|| format!("Beta Features: {callee} argument"))
    };
    // The geometry key is the literal the constructor asks QSettings::contains about.
    let contains = (ctor.iter())
        .position(|i| calls(i, "?contains@QSettings"))
        .context("Beta Features: QSettings::contains")?;
    let geometry = (ctor[..contains].iter().rev())
        .filter(|i| i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
        .find_map(|i| literal(i.ip_rel_memory_address() as u32))
        .context("Beta Features geometry key")?;
    // The notice row's QPixmap reads a QString that a static initializer builds from a resource
    // path: the literal whose QString is stored to that global.
    let pixmap = (ctor.iter())
        .position(|i| calls(i, "??0QPixmap@@QEAA@AEBVQString@@"))
        .context("Beta Features: QPixmap")?;
    let global = (ctor[..pixmap].iter().rev())
        .take_while(|i| i.mnemonic() != Mnemonic::Call)
        .find(|i| i.mnemonic() == Mnemonic::Lea && i.op0_register() == Register::RDX)
        .filter(|i| i.is_ip_rel_memory_operand())
        .map(|i| i.ip_rel_memory_address() as u32)
        .context("Beta Features notice icon")?;
    let path = (text.refs.iter())
        .filter(|(_, s)| s.starts_with(":/"))
        .find(|&&(rva, _)| {
            pe.derva_slice::<u8>(rva, 0x20).is_ok_and(|code| {
                Decoder::with_ip(64, code, rva.into(), DecoderOptions::NONE)
                    .into_iter()
                    .take(5)
                    .any(|i| {
                        i.mnemonic() == Mnemonic::Mov
                            && i.op0_kind() == OpKind::Memory
                            && i.is_ip_rel_memory_operand()
                            && i.ip_rel_memory_address() as u32 == global
                    })
            })
        })
        .context("Beta Features notice icon path")?
        .1;
    let png = icons
        .exe
        .get(&path[1..])
        .context("Beta Features notice icon")?;
    let notice = [qrc::be32(&png, 16)?, qrc::be32(&png, 20)?];
    icons
        .files
        .insert("ui_icons/BetaFeaturesNotice.png".into(), png.into_owned());
    // Each tr call takes the context in rcx and its key in r8. Include the
    // legal dialog separately: its translations use a different QMetaObject.
    let address = |i: &Instruction, reg| {
        (i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand() && i.op0_register() == reg)
            .then(|| i.ip_rel_memory_address() as u32)
            .context("Beta Features: tr argument")
    };
    let mut translations = Vec::new();
    for anchor in [
        "Studio.BetaFeatures.TryCoolFeaturesWithWarning",
        "Studio.BetaFeatures.LearnMoreTooltip",
        "Studio.BetaFeatures.LegalDisclaimerTitle",
    ] {
        let f = text
            .refs
            .iter()
            .find(|(_, key)| *key == anchor)
            .and_then(|(at, _)| function(*at))
            .with_context(|| format!("Beta Features: {anchor}"))?;
        let body = code(f)?;
        let start = translations.len();
        for w in body.windows(4).filter(|w| calls(&w[3], "?tr@QMetaObject")) {
            let key = address(&w[0], Register::R8)?;
            pe.derva_c_str(key)?.to_str()?;
            translations.push([address(&w[2], Register::RCX)?, key]);
        }
        ensure!(
            translations.len() > start,
            "Beta Features: no tr call in {anchor}"
        );
    }
    let text = features
        .iter()
        .filter_map(|f| f.legal.as_ref())
        .filter_map(|[k, _]| Some((k.clone(), text.english.get(k.as_str())?.clone())))
        .collect();
    Ok(Spec {
        size: [
            argument("?resize@QWidget", Register::EDX)?,
            argument("?resize@QWidget", Register::R8D)?,
        ],
        margin: argument("?setMargin@QLayout", Register::EDX)?,
        controller: controller.context("Beta Features controller")?,
        model: model.context("Beta Features model")?,
        locale,
        save: save.BeginAddress,
        restart,
        features,
        geometry,
        notice,
        translations,
        text,
    })
}
