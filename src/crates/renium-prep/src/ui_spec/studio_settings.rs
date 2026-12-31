//! SettingsDialog::RobloxSettingsDialog, Studio's "Studio Settings". Its constructor lays a
//! search box over a splitter of the header list and the SettingsTreeWidget, with "Reset all
//! settings" and "Close" below. Populating lists the headers a registry function returns; the
//! tree lists a header's categories and the entries its gates show, each naming the reflection
//! descriptor of a settings property. A static initializer builds each descriptor with its
//! class and name and then installs its typed vtable.
use super::*;
use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use pelite::pe64::{Pe, PeFile, PeObject, imports::Import};
use std::collections::{BTreeSet, HashSet};

#[derive(Serialize)]
pub(super) struct Spec {
    /// WindowGeometryManager's size caps when restoreGeometry fails.
    window_limit: [u32; 2],
    /// What the backend calls and reads, forwarded with each request.
    natives: Natives,
    /// Each descriptor: RVA, class, property and C++ type.
    descriptors: Vec<Descriptor>,
    /// A typed descriptor's GetSet: its offset in the descriptor, then its getter's and its
    /// setter's offsets in the GetSet's vtable.
    value: [u32; 3],
    /// The QSettings keys onReset removes.
    reset: Vec<String>,
    /// The dialog's text keys.
    keys: Vec<String>,
    /// The search box's fixed height, the button row's margins (left, top, right, bottom), the
    /// header list's and the tree's minimum widths, the dialog's minimum size, the header
    /// list's column width and splitter share, and PropertyItemDelegate::sizeHint's addition.
    search: u32,
    margins: [u32; 4],
    list: u32,
    tree: u32,
    minimum: [u32; 2],
    column: u32,
    splitter: u32,
    pad: [u32; 2],
    theme: Theme,
    language: Language,
}

/// Studio's Theme item: the global holding the descriptor the item factory builds it for, the
/// theme manager's getter, find-by-name and apply as the item's change handler calls them, the
/// QSettings key the choice is stored under, the value that follows Windows and the tr()
/// context of its text, the format of a theme name's text, and the Windows setting it follows.
#[derive(Serialize)]
struct Theme {
    descriptor: u32,
    natives: [u32; 3],
    key: String,
    system: String,
    context: u32,
    name: String,
    windows: [String; 2],
    /// The themes the manager offers after the default, by their Qt theme files' names.
    names: Vec<String>,
}

/// Studio's Language item: the global holding its descriptor, the function returning the
/// locale codes and names its editor and display list, and its default's text and tr() context.
#[derive(Serialize)]
struct Language {
    descriptor: u32,
    table: u32,
    system: String,
    context: u32,
}

/// RVAs: the registry returns the header vector, the gate is its developer switch and
/// `visible` the tree's check of an entry's descriptor; the store's getter, then what onReset
/// and closeEvent call on it; the tr() contexts of the dialog, of the header and category
/// texts and of the entries; the FastFlag that formats an entry's default into its name.
#[derive(Serialize)]
struct Natives {
    /// AboutStudioDialog's channel and StudioUtilities link getters.
    about: Option<[u32; 3]>,
    registry: u32,
    gate: u32,
    visible: u32,
    /// PropertyDescriptor::isReadOnly in the descriptor's vtable.
    read_only: u32,
    store: [u32; 3],
    context: [u32; 3],
    filter_context: u32,
    app: [u32; 2],
    defaults: u32,
    /// A header's size and its categories' vector offset, then a category's.
    groups: [u32; 4],
    /// An entry's size and the offsets of its name, tooltip, default, has-default byte,
    /// descriptor, restart kind and visibility kind.
    entry: [u32; 8],
}

pub(super) fn extract(host: &[u8], text: &Text<'_>, icons: &mut Icons<'_>) -> Result<Spec> {
    let pe = PeFile::from_bytes(host)?;
    let base = pe.optional_header().ImageBase;
    let table = pe.exception()?.image();
    let mut imports = HashMap::new();
    for dll in pe.imports()? {
        for (i, sym) in dll.int()?.enumerate() {
            if let Ok(Import::ByName { name, .. }) = sym {
                imports.insert(
                    u64::from(dll.image().FirstThunk + 8 * i as u32),
                    name.to_str()?,
                );
            }
        }
    }
    let function = |at: u32| &table[table.partition_point(|f| f.EndAddress <= at)];
    let decode = |at: u32| -> Result<Vec<Instruction>> {
        let f = function(at);
        let bytes =
            pe.derva_slice::<u8>(f.BeginAddress, (f.EndAddress - f.BeginAddress) as usize)?;
        Ok(
            Decoder::with_ip(64, bytes, f.BeginAddress.into(), DecoderOptions::NONE)
                .into_iter()
                .collect(),
        )
    };
    let holding = |s: &str| -> Result<Vec<Instruction>> {
        let r = text.refs.iter().find(|r| r.1 == s);
        decode(r.with_context(|| format!("studio settings: {s}"))?.0)
    };
    let import = |i: &Instruction, name: &str| {
        i.mnemonic() == Mnemonic::Call
            && i.is_ip_rel_memory_operand()
            && imports
                .get(&i.ip_rel_memory_address())
                .is_some_and(|s| s.starts_with(name))
    };
    let near = |i: &Instruction| {
        (i.mnemonic() == Mnemonic::Call && i.op0_kind() == OpKind::NearBranch64)
            .then(|| i.near_branch_target() as u32)
    };
    let qword = |rva: u64| -> Option<u64> {
        let b = pe.derva_slice::<u8>(rva as u32, 8).ok()?;
        Some(u64::from_le_bytes(b.try_into().ok()?))
    };
    let lea = |i: &Instruction, reg: Register| {
        (i.mnemonic() == Mnemonic::Lea && i.op0_register() == reg && i.is_ip_rel_memory_operand())
            .then(|| i.ip_rel_memory_address() as u32)
    };
    const RESIZE: &str = "?resize@QWidget@@QEAAXHH";
    // The integer arguments (rdx, r8, r9, then the first stack slot) of the n-th call of
    // `name`: a walk of the function's registers, where calls clobber the volatile ones.
    let args = |code: &[Instruction], name: &str, n: usize| -> Result<[u32; 4]> {
        let mut regs: HashMap<Register, u32> = HashMap::new();
        let (mut stack, mut seen) = (0, 0);
        for i in code {
            if import(i, name) {
                if seen == n {
                    let reg = |r| regs.get(&r).copied().unwrap_or_default();
                    return Ok([
                        reg(Register::RDX),
                        reg(Register::R8),
                        reg(Register::R9),
                        stack,
                    ]);
                }
                seen += 1;
            }
            if i.mnemonic() == Mnemonic::Call {
                for r in [Register::RAX, Register::RCX, Register::RDX, Register::R8]
                    .into_iter()
                    .chain([Register::R9, Register::R10, Register::R11])
                {
                    regs.remove(&r);
                }
                continue;
            }
            let value = match (i.mnemonic(), i.op1_kind()) {
                // WindowGeometryManager clamps both axes with cmp/cmovg.
                // Take the cap, not the current screen's available dimension.
                (Mnemonic::Cmovg, OpKind::Register) if name == RESIZE => {
                    regs.get(&i.op1_register().full_register()).copied()
                }
                (Mnemonic::Mov, OpKind::Register) => {
                    regs.get(&i.op1_register().full_register()).copied()
                }
                (
                    Mnemonic::Mov,
                    OpKind::Immediate32 | OpKind::Immediate8to32 | OpKind::Immediate32to64,
                ) => Some(i.immediate(1) as u32),
                (Mnemonic::Xor, OpKind::Register) if i.op0_register() == i.op1_register() => {
                    Some(0)
                }
                (Mnemonic::Lea, _) if !i.is_ip_rel_memory_operand() => regs
                    .get(&i.memory_base().full_register())
                    .map(|v| v.wrapping_add(i.memory_displacement32())),
                _ => None,
            };
            if i.op0_kind() == OpKind::Memory {
                if i.memory_base() == Register::RSP && i.memory_displacement32() == 0x20 {
                    stack = value.unwrap_or_default();
                }
            } else if let Some(v) = value {
                regs.insert(i.op0_register().full_register(), v);
            } else {
                regs.remove(&i.op0_register().full_register());
            }
        }
        bail!("studio settings: {name} #{n}")
    };
    // The last rip-relative `lea rcx` before the instruction at `at`: a call's object.
    let object = |code: &[Instruction], at: usize| {
        code[at.saturating_sub(8)..at]
            .iter()
            .rev()
            .find_map(|i| lea(i, Register::RCX))
    };
    // The QMetaObject of the first translation from `from` on: tr()'s context.
    let context = |code: &[Instruction], from: usize| -> Result<u32> {
        let at = from
            + code[from..]
                .iter()
                .position(|i| import(i, "?tr@QMetaObject"))
                .context("studio settings: tr")?;
        object(code, at).context("studio settings: tr context")
    };

    // RobloxSettingsDialog's constructor.
    let ctor = holding("Studio.App.RobloxSettingsDialog.SettingsSearch")?;
    let width = |n| args(&ctor, "?setMinimumWidth@QWidget", n).map(|a| a[0]);
    // The search box is built by the call before its setFixedHeight: a QLineEdit with a
    // leading action whose icon is a Qt resource.
    let fixed = (ctor
        .iter()
        .position(|i| import(i, "?setFixedHeight@QWidget")))
    .context("studio settings: setFixedHeight")?;
    let search = function(
        ctor[..fixed]
            .iter()
            .rev()
            .find_map(near)
            .context("search box")?,
    );
    let icon = (text.refs.iter())
        .find(|r| (search.BeginAddress..search.EndAddress).contains(&r.0) && r.1.starts_with(":/"))
        .context("studio settings: search icon")?;
    let png = icons.exe.get(&icon.1[1..])?.into_owned();
    for theme in THEMES {
        (icons.files).insert(
            format!("ui_icons/{theme}/QtSettingsSearch.png"),
            png.clone(),
        );
    }
    let margins = args(&ctor, "?setContentsMargins@QLayout", 0)?;
    let sizes = ctor
        .iter()
        .position(|i| import(i, "?setSizes@QSplitter"))
        .context("studio settings: setSizes")?;
    let splitter = ctor[..sizes]
        .iter()
        .rev()
        .find(|i| i.op0_kind() == OpKind::Memory && i.op1_kind() == OpKind::Immediate32)
        .context("studio settings: splitter size")?
        .immediate(1) as u32;
    // Populate lists what the call after the header's stretchLastSection returns, each text
    // translated in the context its QTableWidgetItem's text is.
    let populate = text
        .refs
        .iter()
        .filter(|r| r.1 == "Studio.App.SettingsHeader.Studio")
        .map(|r| decode(r.0))
        .find(|c| {
            c.as_ref()
                .is_ok_and(|c| c.iter().any(|i| import(i, "?setCurrentItem@QTableWidget")))
        })
        .context("studio settings: populate")??;
    let registry = populate
        .iter()
        .skip_while(|i| !import(i, "?stretchLastSection@QHeaderView"))
        .find_map(near)
        .context("studio settings: registry")?;
    // The header cursor loads the vector's begin and steps by a header's size.
    let after = populate
        .iter()
        .position(|i| near(i) == Some(registry))
        .context("studio settings: registry call")?;
    let cursor = populate[after + 1].op0_register();
    let header_size = step(&populate[after..], cursor).context("studio settings: header size")?;
    let item = populate
        .iter()
        .position(|i| import(i, "??0QTableWidgetItem"))
        .context("studio settings: header item")?;
    let list_context = populate[..item]
        .iter()
        .rposition(|i| import(i, "?tr@QMetaObject"))
        .and_then(|at| object(&populate, at))
        .context("studio settings: header context")?;
    let gate = decode(registry)?
        .iter()
        .find_map(near)
        .context("studio settings: gate")?;
    // The tree's build is the caller of the gate that adds child items.
    let tree_build = calls_to(&pe, gate)?
        .into_iter()
        .map(&decode)
        .find(|c| {
            c.as_ref()
                .is_ok_and(|c| c.iter().any(|i| import(i, "?addChild@QTreeWidgetItem")))
        })
        .context("studio settings: tree build")??;
    // Its entry loop starts a few instructions before the descriptor is passed to `visible`
    // (the first call other than the gate taking a field in rcx) and ends where the entry
    // pointer steps on. In it: the kind tested against zero, the restart kind copied into the
    // item, the default formatted into the name behind a FastFlag byte and its has-default
    // byte, then the name and tooltip translated.
    let at = (1..tree_build.len())
        .find(|&k| {
            let prev = &tree_build[k - 1];
            near(&tree_build[k]).is_some_and(|t| t != gate)
                && prev.mnemonic() == Mnemonic::Mov
                && prev.op0_register() == Register::RCX
                && prev.op1_kind() == OpKind::Memory
                && !prev.is_ip_rel_memory_operand()
        })
        .context("studio settings: visible")?;
    let visible = near(&tree_build[at]).unwrap_or_default();
    let entry = tree_build[at - 1].memory_base();
    let end = at
        + tree_build[at..]
            .iter()
            .position(|i| {
                i.mnemonic() == Mnemonic::Add
                    && i.op0_register() == entry
                    && matches!(
                        i.op1_kind(),
                        OpKind::Immediate8to64 | OpKind::Immediate32to64
                    )
            })
            .context("studio settings: entry size")?;
    let lp = &tree_build[at.saturating_sub(16)..=end];
    let field = |f: &dyn Fn(&[Instruction]) -> bool| {
        lp.windows(2)
            .find(|w| w[0].memory_base() == entry && f(w))
            .map(|w| w[0].memory_displacement32())
    };
    let kind =
        field(&|w| w[1].mnemonic() == Mnemonic::Test && w[1].op0_register() == w[0].op0_register())
            .context("studio settings: kind")?;
    let restart = field(&|w| {
        w[0].op0_register() == Register::EAX
            && w[1].op0_kind() == OpKind::Memory
            && w[1].op1_register() == Register::EAX
    })
    .context("studio settings: restart")?;
    let default =
        field(&|w| w[0].mnemonic() == Mnemonic::Movsd).context("studio settings: default")?;
    let flag_at = lp
        .iter()
        .position(|i| {
            i.mnemonic() == Mnemonic::Cmp
                && i.memory_base() == entry
                && i.memory_size() == iced_x86::MemorySize::UInt8
        })
        .context("studio settings: has default")?;
    let has_default = lp[flag_at].memory_displacement32();
    let defaults = lp[..flag_at]
        .iter()
        .rev()
        .find(|i| i.mnemonic() == Mnemonic::Cmp && i.is_ip_rel_memory_operand())
        .context("studio settings: defaults flag")?
        .ip_rel_memory_address() as u32;
    let strings: Vec<u32> = lp
        .iter()
        .filter(|i| {
            i.mnemonic() == Mnemonic::Mov
                && i.op0_register() == Register::R8
                && i.memory_base() == entry
        })
        .map(Instruction::memory_displacement32)
        .collect();
    let (name, tooltip) = (
        strings
            .iter()
            .copied()
            .min()
            .context("studio settings: name")?,
        strings
            .iter()
            .copied()
            .max()
            .context("studio settings: tooltip")?,
    );
    let stride = tree_build[end].immediate(1) as u32;
    let tree_context = context(lp, flag_at)?;
    // The categories: the vector of the header a lookup returns (tested for null), walked by a
    // cursor whose own vector the entry cursor loads.
    let (lookup, lookup_fn) = tree_build
        .windows(2)
        .enumerate()
        .find_map(|(i, w)| {
            let target = near(&w[0])?;
            (w[1].mnemonic() == Mnemonic::Test && w[1].op0_register() == Register::RAX)
                .then_some((i, target))
        })
        .context("studio settings: header lookup")?;
    // The other caller of the registry lookup searches the translated
    // categories and entries in its own tr() context (0x75038e0).
    let filter = calls_to(&pe, lookup_fn)?
        .into_iter()
        .map(&decode)
        .find(|c| {
            c.as_ref()
                .is_ok_and(|c| c.iter().any(|i| import(i, "?indexOf@QString")))
        })
        .context("studio settings: header filter")??;
    let header_vector = tree_build[lookup..]
        .iter()
        .find(|i| i.mnemonic() == Mnemonic::Mov && i.memory_base() == Register::RAX)
        .context("studio settings: header categories")?;
    let category = header_vector.op0_register();
    let category_vector = tree_build[lookup..]
        .iter()
        .find(|i| {
            i.mnemonic() == Mnemonic::Mov
                && i.op0_register() == entry
                && i.memory_base() == category
        })
        .context("studio settings: category entries")?
        .memory_displacement32();
    let category_size =
        step(&tree_build[lookup..], category).context("studio settings: category size")?;
    // onReset gets the store and resets it, then removes QSettings keys; closeEvent gets the
    // store and saves it.
    let on_reset = holding("Studio.App.RobloxSettingsDialog.ResetSettingsText")?;
    let reset: Vec<u32> = on_reset.iter().filter_map(near).collect();
    let on_close = holding("Studio.App.RobloxSettingsDialog.RestartForSettingsChanges")?;
    let save = on_close
        .iter()
        .filter_map(near)
        .collect::<Vec<_>>()
        .windows(2)
        .find(|w| w[0] == reset[0])
        .context("studio settings: save")?[1];
    let removed = (0..on_reset.len())
        .filter(|&k| import(&on_reset[k], "?remove@QSettings"))
        .map(|k| {
            let s = object(&on_reset, k).context("studio settings: removed key")?;
            Ok(pe.derva_c_str(s)?.to_str()?.to_owned())
        })
        .collect::<Result<Vec<_>>>()?;
    // Descriptors: what the header builders (the registry's callees naming a header) load.
    let headers: HashSet<u32> = text
        .refs
        .iter()
        .filter(|r| r.1.starts_with("Studio.App.SettingsHeader."))
        .map(|r| function(r.0).BeginAddress)
        .collect();
    let mut objects = BTreeSet::new();
    for b in decode(registry)?.iter().filter_map(near) {
        if !headers.contains(&b) {
            continue;
        }
        for i in decode(b)? {
            // Some header builders pass a descriptor straight to the entry constructor
            // in r9 (ExternalEditorSelection), others load it into rax first.
            if i.mnemonic() == Mnemonic::Mov
                && matches!(i.op0_register(), Register::RAX | Register::R9)
                && i.is_ip_rel_memory_operand()
                && let Some(o) = qword(i.ip_rel_memory_address()).and_then(|v| v.checked_sub(base))
            {
                objects.insert(o as u32);
            }
        }
    }
    let (descriptors, vtables) = descriptors(&pe, base, &objects, &decode, &near)?;
    // The QFont descriptor's slot that serializes its value loads the GetSet from [this+D] and
    // calls the getter at [vtable+G] before QFont::toString; the slot that parses one calls the
    // setter at [vtable+S] after QFont::fromString. Every typed descriptor holds its GetSet alike.
    let font = vtables
        .get("QFont")
        .context("studio settings: no QFont descriptor")?;
    let end = table.last().map_or(0, |f| u64::from(f.EndAddress));
    let slot = |qt: &str, after: bool| {
        (0..)
            .map_while(|k| qword(font + 8 * k)?.checked_sub(base).filter(|&f| f < end))
            .find_map(|f| {
                // A slot may hold a `jmp` thunk to the function.
                let f = match pe.derva_slice::<u8>(f as u32, 5).ok()? {
                    [0xe9, rel @ ..] => {
                        (f as u32 + 5).wrapping_add(i32::from_le_bytes(rel.try_into().ok()?) as u32)
                    }
                    _ => f as u32,
                };
                let code = decode(f).ok()?;
                let at = code.iter().position(|i| import(i, qt))?;
                let code = if after { &code[at..] } else { &code[..at] };
                let getset = code.iter().find(|i| {
                    i.mnemonic() == Mnemonic::Mov
                        && i.op0_register() == Register::RCX
                        && !matches!(
                            i.memory_base(),
                            Register::None | Register::RSP | Register::RIP
                        )
                })?;
                let call = (code.iter())
                    .find(|i| i.mnemonic() == Mnemonic::Call && i.memory_base() == Register::RAX)?;
                Some([getset.memory_displacement32(), call.memory_displacement32()])
            })
            .with_context(|| format!("studio settings: no QFont descriptor slot near {qt}"))
    };
    let [getset, get] = slot("?toString@QFont", false)?;
    let [held, set] = slot("?fromString@QFont", true)?;
    ensure!(
        held == getset,
        "studio settings: GetSet at {held:#x} and {getset:#x}"
    );
    let value = [getset, get, set];
    // AppPropertyItem tests the descriptor's isReadOnly before checking the
    // mouse release. PropertyItem::updateFlags makes the same virtual call.
    let read_only = holding("Select Text Editor")?
        .windows(3)
        .find(|w| {
            w[0].mnemonic() == Mnemonic::Mov
                && w[0].memory_base() == Register::RCX
                && w[0].memory_displacement32() == 0
                && w[1].mnemonic() == Mnemonic::Call
                && w[1].op0_kind() == OpKind::Memory
                && w[1].memory_base() == w[0].op0_register()
                && w[2].mnemonic() == Mnemonic::Test
                && w[2].op0_register() == Register::AL
                && w[2].op1_register() == Register::AL
        })
        .context("studio settings: descriptor read-only test")?[1]
        .memory_displacement32();
    // PropertyItemDelegate's vtable follows its QStyledItemDelegate base in the tree's
    // constructor; slot 12 is QAbstractItemDelegate::sizeHint, adding a QSize to the base's.
    let tree = holding("SettingsPropGuard")?;
    let vtable = tree
        .iter()
        .skip_while(|i| !import(i, "??0QStyledItemDelegate"))
        .find_map(|i| lea(i, Register::RAX))
        .context("studio settings: delegate vtable")?;
    let size_hint = qword(u64::from(vtable) + 12 * 8)
        .and_then(|v| v.checked_sub(base))
        .context("studio settings: sizeHint")?;
    let pad = args(&decode(size_hint as u32)?, "??0QSize", 0)?;
    let keys = [&ctor, &on_reset, &on_close]
        .into_iter()
        .flat_map(|code| {
            let (from, to) = (code[0].ip(), code[code.len() - 1].ip());
            text.refs
                .iter()
                .filter(move |r| {
                    (from..=to).contains(&u64::from(r.0)) && r.1.starts_with("Studio.")
                })
                .map(|r| r.1.to_owned())
        })
        .chain(["Studio.App.MainWindow.RobloxStudio".to_owned()])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let begin = |at: u32| function(at).BeginAddress;
    // AppPropertyItem chooses between ChooseApp and SystemDefault on this flag.
    let app = holding("Studio.LiveSync.PropertyItems.ChooseApp")?;
    let app_flag = app
        .iter()
        .find(|i| {
            i.mnemonic() == Mnemonic::Cmp
                && i.is_ip_rel_memory_operand()
                && i.memory_size() == iced_x86::MemorySize::UInt8
        })
        .context("studio settings: application picker")?
        .ip_rel_memory_address();
    let (mut theme, language) = items(&pe, base, text, &begin, &decode, &import, &near, &lea)?;
    for t in THEMES {
        let path = format!("/Platform/Base/QtUI/themes/Foundation{t}Theme.json");
        let json: serde_json::Value = serde_json::from_slice(&icons.exe.get(&path)?)?;
        theme
            .names
            .push(json["Name"].as_str().context("theme name")?.to_owned());
    }
    let [w, h, ..] = args(&holding("window_geometry_ribbon")?, RESIZE, 0)?;
    ensure!(w > 0 && h > 0, "main window size limits");
    // After translating the three labels, AboutStudioDialog calls a const std::string&
    // getter for Channel and QString getters for Contact Us and Privacy Policy.
    let about = (|| {
        let code = holding("Studio.App.AboutStudioDialog.ContactUs").ok()?;
        let range = code.first()?.ip()..=code.last()?.ip();
        let getter = |key: &str| {
            let at = text
                .refs
                .iter()
                .find(|r| r.1 == key && range.contains(&u64::from(r.0)))?
                .0;
            let after = code.iter().position(|i| i.ip() == u64::from(at))?;
            code[after..].iter().find_map(near)
        };
        let link = |key, token: &str| {
            let target = getter(key)?;
            let body = decode(target).ok()?;
            let uses = body.iter().filter_map(|i| lea(i, Register::RCX)).any(|p| {
                pe.derva_c_str(p)
                    .is_ok_and(|s| s.to_str().ok() == Some(token))
            });
            (uses && body.iter().any(|i| import(i, "?fromStdString@QString"))).then_some(target)
        };
        let channel = getter("Studio.App.MainWindow.Channel1")?;
        if !decode(channel).ok()?.iter().any(|i| import(i, "isspace")) {
            return None;
        }
        Some([
            channel,
            link("Studio.App.AboutStudioDialog.ContactUs", "ContactUsUrl")?,
            link(
                "Studio.App.AboutStudioDialog.PrivacyPolicy",
                "PrivacyPolicyUrl",
            )?,
        ])
    })();
    Ok(Spec {
        window_limit: [w, h],
        natives: Natives {
            about,
            registry,
            gate,
            visible,
            read_only,
            store: [reset[0], reset[1], save],
            context: [context(&ctor, 0)?, list_context, tree_context],
            filter_context: context(&filter, 0)?,
            app: [context(&app, 0)?, app_flag as u32],
            defaults,
            groups: [
                header_size,
                header_vector.memory_displacement32(),
                category_size,
                category_vector,
            ],
            entry: [
                stride,
                name,
                tooltip,
                default,
                has_default,
                tree_build[at - 1].memory_displacement32(),
                restart,
                kind,
            ],
        },
        descriptors,
        value,
        reset: removed,
        keys,
        search: args(&ctor, "?setFixedHeight@QWidget", 0)?[0],
        margins: [margins[0], margins[1], margins[2], margins[3]],
        list: width(0)?,
        tree: width(1)?,
        minimum: [width(2)?, args(&ctor, "?setMinimumHeight@QWidget", 0)?[0]],
        column: args(&ctor, "?resizeSection@QHeaderView", 0)?[1],
        splitter,
        pad: [pad[0], pad[1]],
        theme,
        language,
    })
}

/// The Theme and Language items, from the functions naming their default texts. Each editor
/// sits in its item's vtable, whose constructor the factory calls after testing the descriptor's
/// global. Theme's display reads the key and compares with the value that follows Windows; its
/// change handler loads the key, reads the combo's data and calls the theme manager before
/// storing. Language's display first calls the table its editor lists.
#[allow(clippy::too_many_arguments)]
fn items(
    pe: &PeFile<'_>,
    base: u64,
    text: &Text<'_>,
    begin: &dyn Fn(u32) -> u32,
    decode: &dyn Fn(u32) -> Result<Vec<Instruction>>,
    import: &dyn Fn(&Instruction, &str) -> bool,
    near: &dyn Fn(&Instruction) -> Option<u32>,
    lea: &dyn Fn(&Instruction, Register) -> Option<u32>,
) -> Result<(Theme, Language)> {
    let literal = |s: &str| {
        (text.refs.iter().find(|r| r.1 == s))
            .map(|r| r.1.to_owned())
            .with_context(|| format!("studio settings: {s}"))
    };
    // A literal the release builds a std::string global from, in place, instead of loading it.
    let inline = |s: &str| {
        let text = [s.as_bytes(), &[0]].concat();
        aho_corasick::AhoCorasick::new([&text])?
            .find(pe.image())
            .map(|_| s.to_owned())
            .with_context(|| format!("studio settings: {s}"))
    };
    // The `reg` a rip-relative lea loads before the first call of `name`.
    let before = |code: &[Instruction], name: &str, reg| {
        let k = code.iter().position(|i| import(i, name))?;
        code[k.saturating_sub(8)..k]
            .iter()
            .rev()
            .find_map(|i| lea(i, reg))
    };
    // A QString global's literal: the text its initializer converts before storing rax to it.
    let global = |g: u32| -> Result<String> {
        let at = rip_refs(pe, &[0x48, 0x89, 0x05], g..g + 1)?;
        let code = decode(*at.first().context("studio settings: QString global")?)?;
        let k = code
            .iter()
            .position(|i| i.ip() == u64::from(at[0]))
            .unwrap_or(0);
        let s = (code[..k].iter())
            .rposition(|i| import(i, "?fromAscii_helper@QString"))
            .and_then(|c| code[..c].iter().rev().find_map(|i| lea(i, Register::RCX)));
        Ok(pe
            .derva_c_str(s.context("studio settings: literal")?)?
            .to_str()?
            .to_owned())
    };
    // The global the factory compares before constructing the item whose vtable, the nearest
    // its constructor stores below the slot, holds `editor`.
    let descriptor = |editor: &[Instruction]| -> Result<u32> {
        let slot = vtable_slot(pe, base + editor[0].ip())?;
        let vtable = (rip_refs(pe, &[0x48, 0x8d, 0x05], slot - 0x400..slot + 1)?.into_iter())
            .map(|at| (at, decode(at)))
            .filter_map(|(at, c)| {
                let c = c.ok()?;
                let i = c.iter().find(|i| i.ip() == u64::from(at))?;
                Some((i.ip_rel_memory_address() as u32, at))
            })
            .max()
            .context("studio settings: item vtable")?;
        let site = *calls_to(pe, begin(vtable.1))?
            .first()
            .context("studio settings: item factory")?;
        let factory = decode(site)?;
        Ok((factory.iter().take_while(|i| i.ip() < u64::from(site)))
            .filter(|i| i.mnemonic() == Mnemonic::Cmp && i.is_ip_rel_memory_operand())
            .last()
            .context("studio settings: item descriptor")?
            .ip_rel_memory_address() as u32)
    };
    let named = |s: &str| -> Result<Vec<Vec<Instruction>>> {
        (text.refs.iter().filter(|r| r.1 == s))
            .map(|r| decode(r.0))
            .collect()
    };
    let system = "Studio.App.PropertyEnum.SystemDefault";
    let (editors, displays): (Vec<_>, Vec<_>) = (named(system)?.into_iter())
        .partition(|c| c.iter().any(|i| import(i, "?insertItem@QComboBox")));
    let (Some(editor), Some(display)) = (editors.first(), displays.first()) else {
        anyhow::bail!("studio settings: language items");
    };
    let language = Language {
        descriptor: descriptor(editor)?,
        table: (display.iter().find_map(near)).context("studio settings: language table")?,
        system: system.to_owned(),
        context: before(display, "?tr@QMetaObject", Register::RCX).context("language")?,
    };
    let named = named("Studio.App.PropertyItems.DefaultTheme")?;
    let calls = |name: &str| named.iter().find(|c| c.iter().any(|i| import(i, name)));
    let display = calls("?value@QSettings").context("studio settings: theme display")?;
    let editor = calls("?insertItem@QComboBox").context("studio settings: theme editor")?;
    let key = before(display, "?value@QSettings", Register::R8).context("theme key")?;
    let system = before(display, "??8@YA_NAEBVQString@@0@Z", Register::RDX).context("Default")?;
    let context = before(display, "?tr@QMetaObject", Register::RCX).context("theme context")?;
    let change = (rip_refs(pe, &[0x48, 0x8d, 0x15], key..key + 1)?.into_iter())
        .map(decode)
        .find(|c| {
            c.as_ref()
                .is_ok_and(|c| c.iter().any(|i| import(i, "?itemData@QComboBox")))
        })
        .context("studio settings: theme change")??;
    let stored = change
        .iter()
        .position(|i| import(i, "??0QSettings"))
        .context("QSettings")?;
    let near_calls: Vec<u32> = change[..stored].iter().filter_map(near).collect();
    let &[manager, _, find, apply] = &near_calls[near_calls.len().saturating_sub(4)..] else {
        anyhow::bail!("studio settings: theme manager calls");
    };
    let theme = Theme {
        descriptor: descriptor(editor)?,
        natives: [manager, find, apply],
        key: global(key)?,
        system: global(system)?,
        context,
        name: literal("Studio.App.PropertyEnum.{}")?,
        windows: [
            inline(
                "HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
            )?,
            inline("AppsUseLightTheme")?,
        ],
        names: Vec::new(),
    };
    Ok((theme, language))
}

/// Code locations whose instruction is `prefix` and a rip-relative displacement into `to`.
fn rip_refs(pe: &PeFile<'_>, prefix: &[u8], to: std::ops::Range<u32>) -> Result<Vec<u32>> {
    let mut found = Vec::new();
    let n = prefix.len() + 4;
    for s in (pe.section_headers().iter()).filter(|s| s.Characteristics & 0x2000_0000 != 0) {
        let code = pe.derva_slice::<u8>(
            s.VirtualAddress,
            s.VirtualSize.min(s.SizeOfRawData) as usize,
        )?;
        found.extend(crate::qrc::scan_slice(
            s.VirtualAddress,
            code,
            prefix,
            n,
            |at, w| {
                let d = &w[prefix.len()..];
                let target = (at + n as u32)
                    .wrapping_add(i32::from_le_bytes([d[0], d[1], d[2], d[3]]) as u32);
                to.contains(&target).then_some(at)
            },
        ));
    }
    Ok(found)
}

/// The RVA of the vtable entry holding `value`.
fn vtable_slot(pe: &PeFile<'_>, value: u64) -> Result<u32> {
    for s in (pe.section_headers().iter()).filter(|s| s.Characteristics & 0x2000_0000 == 0) {
        let Ok(data) = pe.derva_slice::<u8>(
            s.VirtualAddress,
            s.VirtualSize.min(s.SizeOfRawData) as usize,
        ) else {
            continue;
        };
        let (slots, _) = data.as_chunks::<8>();
        if let Some(k) = slots.iter().position(|c| *c == value.to_le_bytes()) {
            return Ok(s.VirtualAddress + 8 * k as u32);
        }
    }
    anyhow::bail!("studio settings: no vtable holds {value:#x}")
}

/// What the first `add reg, imm` in `code` adds: a cursor's step.
fn step(code: &[Instruction], reg: Register) -> Option<u32> {
    code.iter()
        .find(|i| {
            i.mnemonic() == Mnemonic::Add
                && i.op0_register() == reg
                && matches!(
                    i.op1_kind(),
                    OpKind::Immediate8to64 | OpKind::Immediate32to64
                )
        })
        .map(|i| i.immediate(1) as u32)
}

/// Code locations of near calls to `target`.
fn calls_to(pe: &PeFile<'_>, target: u32) -> Result<Vec<u32>> {
    let mut found = Vec::new();
    for s in pe
        .section_headers()
        .iter()
        .filter(|s| s.Characteristics & 0x2000_0000 != 0)
    {
        let code = pe.derva_slice::<u8>(
            s.VirtualAddress,
            s.VirtualSize.min(s.SizeOfRawData) as usize,
        )?;
        found.extend(crate::qrc::scan_slice(
            s.VirtualAddress,
            code,
            &[0xE8],
            5,
            |at, w| {
                (at.wrapping_add(5)
                    .wrapping_add(i32::from_le_bytes([w[1], w[2], w[3], w[4]]) as u32)
                    == target)
                    .then_some(at)
            },
        ));
    }
    Ok(found)
}

/// Each descriptor object's class, property and type: a static initializer passes the object
/// in rcx to the base constructor with the name in r9 and the class from a getter in rdx, then
/// stores the typed vtable whose RTTI names the C++ type.
/// A setting descriptor: its global, settings class, property name and value type.
type Descriptor = (u32, String, String, String);

fn descriptors(
    pe: &PeFile<'_>,
    base: u64,
    objects: &BTreeSet<u32>,
    decode: &dyn Fn(u32) -> Result<Vec<Instruction>>,
    near: &dyn Fn(&Instruction) -> Option<u32>,
) -> Result<(Vec<Descriptor>, BTreeMap<String, u64>)> {
    let read = |rva: u64, len: usize| pe.derva_slice::<u8>(rva as u32, len).ok();
    let qword = |rva: u64| Some(u64::from_le_bytes(read(rva, 8)?.try_into().ok()?));
    let mut found = BTreeMap::new();
    let mut vtables = BTreeMap::new();
    for s in pe
        .section_headers()
        .iter()
        .filter(|s| s.Characteristics & 0x2000_0000 != 0)
    {
        let code = pe.derva_slice::<u8>(
            s.VirtualAddress,
            s.VirtualSize.min(s.SizeOfRawData) as usize,
        )?;
        let lea = [0x48, 0x8d, 0x0d];
        for (at, target) in crate::qrc::scan_slice(s.VirtualAddress, code, &lea, 7, |at, w| {
            let target = at
                .wrapping_add(7)
                .wrapping_add(i32::from_le_bytes([w[3], w[4], w[5], w[6]]) as u32);
            objects.contains(&target).then_some((at, target))
        }) {
            if found.contains_key(&target) {
                continue;
            }
            let code = decode(at)?;
            let Some(k) = code.iter().position(|i| i.ip() == u64::from(at)) else {
                continue;
            };
            let Some(init) = code[k + 1..]
                .iter()
                .take_while(|i| i.op0_register().full_register() != Register::RCX)
                .find_map(near)
            else {
                continue;
            };
            // `reg`'s value at the call: a rip-relative lea, or the result of a call.
            let source = |before: &[Instruction], mut reg: Register| {
                for i in before.iter().rev() {
                    if reg == Register::RAX && i.mnemonic() == Mnemonic::Call {
                        return near(i).map(|t| (true, u64::from(t)));
                    }
                    if i.op0_kind() == OpKind::Register && i.op0_register().full_register() == reg {
                        match i.mnemonic() {
                            Mnemonic::Lea if i.is_ip_rel_memory_operand() => {
                                return Some((false, i.ip_rel_memory_address()));
                            }
                            Mnemonic::Mov if i.op1_kind() == OpKind::Register => {
                                reg = i.op1_register().full_register();
                            }
                            _ => return None,
                        }
                    }
                }
                None
            };
            // The initializer can pass the name directly in rdx to a typed constructor.
            // That constructor supplies the class and stores the vtable through `this`.
            let wrapper;
            let (name, getter, code, k) = match source(&code[..k], Register::RDX) {
                Some((true, getter)) => {
                    let Some((false, name)) = source(&code[..k], Register::R9) else {
                        continue;
                    };
                    (name, getter, &code, k)
                }
                Some((false, name)) => {
                    wrapper = decode(init)?;
                    let Some((at, getter)) = wrapper.windows(3).enumerate().find_map(|(i, w)| {
                        if w[0].op0_register() != Register::RDX
                            || w[1].op0_register() != Register::RCX
                            || near(&w[2]).is_none()
                        {
                            return None;
                        }
                        let (true, getter) = source(&wrapper[..i + 1], Register::RDX)? else {
                            return None;
                        };
                        Some((i + 1, getter))
                    }) else {
                        continue;
                    };
                    (name, getter, &wrapper, at)
                }
                None => continue,
            };
            // The descriptor gained two fields ahead of the class name.
            let class = decode(getter as u32)?.iter().find_map(|i| {
                let c = (i.mnemonic() == Mnemonic::Lea
                    && i.op0_register() == Register::RDX
                    && i.is_ip_rel_memory_operand())
                .then(|| i.ip_rel_memory_address())?;
                [0x18, 0x28].into_iter().find_map(|offset| {
                    let at = qword(c + offset)?.checked_sub(base)?;
                    let len = qword(c + offset + 8)?;
                    let name = read(at, usize::try_from(len).ok()?.min(64))?;
                    (len > 0 && len < 64 && name[0].is_ascii_alphabetic())
                        .then(|| String::from_utf8(name.to_vec()).ok())?
                })
            });
            // The typed vtable stored into the object after construction; its complete object
            // locator's type descriptor holds the mangled type name.
            let kind = code[k + 1..].windows(2).take(12).find_map(|w| {
                let v = (w[0].mnemonic() == Mnemonic::Lea
                    && w[0].op0_register() == Register::RAX
                    && w[0].is_ip_rel_memory_operand()
                    && w[1].op1_register() == Register::RAX
                    && ((w[1].is_ip_rel_memory_operand()
                        && w[1].ip_rel_memory_address() == u64::from(target))
                        || (code[k].mnemonic() == Mnemonic::Mov
                            && w[1].memory_base() == code[k].op1_register()
                            && w[1].memory_displacement32() == 0)))
                    .then(|| w[0].ip_rel_memory_address())?;
                let locator = qword(v - 8)?.checked_sub(base)?;
                let td = u32::from_le_bytes(read(locator + 12, 4)?.try_into().ok()?);
                Some((type_name(pe.derva_c_str(td + 0x10).ok()?.to_str().ok()?), v))
            });
            if let (Some(class), Some((kind, v))) = (class, kind) {
                let name = pe.derva_c_str(name as u32)?.to_str()?.to_owned();
                vtables.entry(kind.clone()).or_insert(v);
                found.insert(target, (class, name, kind));
            }
        }
    }
    ensure!(!found.is_empty(), "studio settings: no descriptors");
    Ok((
        (found.into_iter())
            .map(|(rva, (class, name, kind))| (rva, class, name, kind))
            .collect(),
        vtables,
    ))
}

/// `.?AV?$TypedPropertyDescriptor@M@Reflection@RBX@@` and the like as the value's type.
fn type_name(mangled: &str) -> String {
    if mangled.contains("EnumProp") {
        return "enum".into();
    }
    let t = mangled
        .strip_prefix(".?AV?$TypedPropertyDescriptor@")
        .unwrap_or(mangled);
    match t.split('@').next().unwrap_or(t) {
        "_N" => "bool",
        "H" => "int",
        "M" => "float",
        "N" => "double",
        "VColor3" => "Color3",
        "VQFont" => "QFont",
        "VQDir" => "QDir",
        "V?$basic_string" => "string",
        other => other.trim_start_matches('V'),
    }
    .into()
}
