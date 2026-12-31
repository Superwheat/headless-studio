//! StudioFoundation's Dialog as Studio's Dialog plugin presents the engine's DialogManager
//! requests: the plugin's sheet sizes the view, DialogView, DialogButtonGroup and Button give
//! the Foundation tags, and the tags resolve through RbxDesignFoundations' tokens.
use super::*;

fn strings(package: &BTreeMap<String, Vec<u8>>) -> Result<Vec<serde_json::Value>> {
    let source = package
        .iter()
        .find(|(path, _)| path.ends_with("Dialog/Src/Resources/Localization/SourceStrings"))
        .context("Dialog SourceStrings")?
        .1;
    Ok(serde_json::from_slice(source)?)
}

#[derive(Serialize)]
pub(super) struct CommandPaste {
    dialog: bool,
    guard: u32,
    phrase: u32,
    width: f64,
    labels: BTreeMap<String, String>,
}

fn width(package: &BTreeMap<String, Vec<u8>>, name: &str) -> Result<f64> {
    module(package, &format!("/{name}/{name}"))?
        .scan_tables(true)
        .iter()
        .find_map(|t| match t.borrow().get("width") {
            Some(V::Num(n)) => Some(*n),
            _ => None,
        })
        .with_context(|| format!("{name} width"))
}

pub(super) fn command_paste(
    package: &BTreeMap<String, Vec<u8>>,
    dialog: bool,
    guard: u32,
    phrase: u32,
) -> Result<CommandPaste> {
    let width = width(package, "CommandBarPasteWarningDialog")?;
    let mut labels = BTreeMap::new();
    for row in strings(package)? {
        if let Some(key) = row["key"]
            .as_str()
            .and_then(|k| k.strip_prefix("Studio.DialogPlugin."))
            && let Some(name) = key
                .strip_prefix("CommandBarPasteWarningDialog.")
                .or_else(|| (key == "DialogButton.Cancel").then_some("Cancel"))
            && let Some(text) = row["values"]["en-us"].as_str().or(row["source"].as_str())
        {
            labels.insert(name.to_owned(), text.to_owned());
        }
    }
    for key in [
        "Title",
        "PasteButton",
        "Cancel",
        "Body.NeverAsk",
        "Body.FullAccess",
        "Body.LikelyScam",
        "TypePrompt",
        "UsernamePhrase",
        "Phrase.1",
        "Phrase.2",
        "Phrase.3",
        "Phrase.4",
        "Phrase.5",
    ] {
        ensure!(
            labels.contains_key(key),
            "CommandBarPasteWarningDialog {key}"
        );
    }
    ensure!(
        labels["TypePrompt"].contains("{phrase}"),
        "Command Bar phrase prompt"
    );
    Ok(CommandPaste {
        dialog,
        guard,
        phrase,
        width,
        labels,
    })
}

#[derive(serde::Deserialize)]
struct Translation {
    key: String,
    values: BTreeMap<String, String>,
}

fn localized(package: &BTreeMap<String, Vec<u8>>, plugin: &str) -> Result<Vec<Translation>> {
    let path = format!("{plugin}/Src/Resources/Localization/LocalizedStrings");
    Ok(match package.get(&path) {
        Some(data) => serde_json::from_slice(data)?,
        None => Vec::new(),
    })
}

#[derive(Serialize)]
pub(super) struct Prompts {
    widths: BTreeMap<&'static str, f64>,
    labels: BTreeMap<String, String>,
    asset_classes: BTreeMap<String, String>,
    asset_issues: BTreeMap<String, String>,
    delete: String,
    max_visible_items: f64,
    item_height: f64,
    scroll_threshold: f64,
    title_height: f64,
    title_content_gap: f64,
    expand_duration: f64,
}

pub(super) fn prompts(
    package: &BTreeMap<String, Vec<u8>>,
    tokens: &BTreeMap<(String, String), String>,
    external: bool,
) -> Result<Prompts> {
    let mut widths = BTreeMap::new();
    for name in [
        "VirtualFileSystemAccessDialog",
        "ScriptSyncConflictDialog",
        "CommandBarPasteWarningDialog",
    ] {
        widths.insert(name, width(package, name)?);
    }
    // getExternalText reads the second namespace carried by Dialog's own translators.
    fn label(key: &str, external: bool) -> Option<&str> {
        key.strip_prefix("Studio.DialogPlugin.")
            .or_else(|| key.strip_prefix("Studio.AssetTypes.").filter(|_| external))
    }
    let mut labels = BTreeMap::new();
    for row in strings(package)? {
        if let Some(key) = row["key"].as_str().and_then(|k| label(k, external))
            && let Some(text) = row["values"]["en-us"].as_str().or(row["source"].as_str())
        {
            labels.insert(key.to_owned(), text.to_owned());
        }
    }
    for row in localized(package, "Dialog")? {
        if let Some(key) = label(&row.key, external) {
            for (locale, text) in row.values {
                labels.insert(format!("{locale}:{key}"), text);
            }
        }
    }
    for name in widths.keys().copied().chain(["BuildSealedDialog"]) {
        ensure!(
            labels.contains_key(&format!("{name}.Title")),
            "{name} labels"
        );
    }
    widths.insert(
        "Dependencies",
        width(package, "PlaceDependencyIssuesDialog")?,
    );
    let tables = module(
        package,
        "/PlaceDependencyIssuesDialog/PlaceDependencyIssuesDialog",
    )?
    .tables();
    let mapping = |key: &'static str| -> Result<BTreeMap<String, String>> {
        let t = tables
            .iter()
            .find(|t| t.borrow().get(key).is_some())
            .context(key)?;
        let t = t.borrow();
        Ok(t.fields
            .iter()
            .filter_map(|(k, _)| Some((k.to_string(), text(&t, k)?)))
            .collect())
    };
    let preview = "/ScriptSyncConflictDialog/ChangesPreview";
    let mut changes = module(package, &format!("{preview}/Constants"))?.scan_tables(true);
    changes.extend(module(package, &format!("{preview}/ChangeSection"))?.scan_tables(true));
    let constant = |key: &'static str| {
        changes
            .iter()
            .find_map(|t| match t.borrow().get(key) {
                Some(V::Num(n)) => Some(*n),
                _ => None,
            })
            .context(key)
    };
    Ok(Prompts {
        widths,
        labels,
        asset_classes: mapping("MeshPart")?,
        asset_issues: mapping("PermissionDenied")?,
        delete: tokens
            .get(&("Extended".into(), "Red.Red_600".into()))
            .cloned()
            .context("ChangeSection delete color")?,
        max_visible_items: constant("MAX_VISIBLE_ITEMS")?,
        item_height: constant("ITEM_HEIGHT")?,
        scroll_threshold: constant("SCROLL_THRESHOLD")?,
        title_height: constant("TITLE_HEIGHT")?,
        title_content_gap: constant("TITLE_CONTENT_GAP")?,
        expand_duration: constant("duration")?,
    })
}

/// ChatDeprecationDialog's heading, body, buttons and BrowserService destination.
pub(super) fn legacy_chat(package: &BTreeMap<String, Vec<u8>>) -> Result<BTreeMap<String, String>> {
    let mut labels = plugin_labels(package, "LegacyChatDeprecation")?;
    // Localization.updateLocaleAndTranslator uses LocalizedStrings and falls back
    // to the en-us SourceStrings translator per key. Keep the table lazy in UiSpec.
    for row in localized(package, "LegacyChatDeprecation")? {
        if let Some(key) = row.key.strip_prefix("Studio.LegacyChatDeprecation.") {
            for (locale, text) in row.values {
                labels.insert(format!("{locale}:{key}"), text);
            }
        }
    }
    let component = module(package, "/Src/Components/ChatDeprecationDialog")?;
    let url = component
        .strings()
        .find(|s| s.starts_with("https://devforum.roblox.com/"))
        .context("ChatDeprecationDialog documentation link")?;
    labels.insert("LearnUrl".into(), url.to_owned());
    Ok(labels)
}

#[derive(Serialize)]
pub(super) struct Spec {
    width: f64,
    min_height: f64,
    /// StudioFoundation Dialog's first size state, which DialogPanel opens the window at
    /// (getSize(false)): `minSize` when resizable, else `width or 350` by this height.
    height: f64,
    /// The view's padding (x, y) and its column gap.
    padding: [f64; 2],
    gap: f64,
    /// Icon and text row: gap and bottom padding; text column gap.
    row_gap: f64,
    row_bottom: f64,
    text_gap: f64,
    title: Font,
    description: Font,
    /// ProgressCircle's diameter, relative stroke, arc fraction and turns per second.
    progress: [f64; 4],
    button_gap: f64,
    /// XSmall button: height, horizontal padding and radius.
    button: [f64; 3],
    label: Font,
    /// IconAndTextRow's Icon: a Filled Builder icon of IconSize.Large, and per dialog Type the
    /// glyph's name and its System color.
    icon: f64,
    types: BTreeMap<String, [String; 2]>,
    /// Foundation's DISABLED_TRANSPARENCY.
    disabled: f64,
    /// DialogSession's suppression checkbox: its label, then the XSmall box size, stroke, radius
    /// and label gap, and the label's text style.
    suppress: String,
    suppress_labels: BTreeMap<String, String>,
    checkbox: [f64; 4],
    checkbox_label: Font,
    /// The checked box's Filled glyph.
    check: String,
}

#[derive(Serialize)]
struct Font {
    size: f64,
    weight: u16,
    line_height: f64,
}

/// `Name = N * scale` inside the `section = {` block of Foundation's tokens.
fn token(shared: &str, section: &str, key: &str) -> Result<f64> {
    let mut lines = shared.lines().map(str::trim);
    lines
        .by_ref()
        .find(|l| *l == format!("{section} = {{"))
        .with_context(|| format!("Foundation {section}"))?;
    lines
        .take_while(|l| !l.starts_with('}'))
        .find_map(|l| {
            let (name, value) = l.split_once(" = ")?;
            (name == key).then(|| {
                value
                    .split_whitespace()
                    .next()?
                    .trim_end_matches(',')
                    .parse()
                    .ok()
            })?
        })
        .with_context(|| format!("Foundation {section}.{key}"))
}

fn pascal(word: &str) -> String {
    word.split('-')
        .map(|w| {
            let mut c = w.chars();
            c.next().map_or(String::new(), |f| {
                f.to_ascii_uppercase().to_string() + c.as_str()
            })
        })
        .collect()
}

fn font(shared: &str, style: &str) -> Result<Font> {
    let block = shared
        .split_once(&format!("{style} = {{"))
        .with_context(|| format!("Foundation {style}"))?
        .1;
    let number = |key| -> Result<f64> {
        Ok(assignment(block, key)?
            .split_whitespace()
            .next()
            .context(key)?
            .parse()?)
    };
    Ok(Font {
        size: number("FontSize")?,
        weight: match block.split_once("Enum.FontWeight.").context("weight")?.1 {
            w if w.starts_with("Bold") => 700,
            w if w.starts_with("Medium") => 500,
            _ => 400,
        },
        line_height: number("LineHeight")?,
    })
}

/// The token one tag word with `prefix` (`padding-x-`, `gap-`) resolves to.
fn tag(shared: &str, tags: &str, prefix: &str) -> Result<f64> {
    let word = tags
        .split_whitespace()
        .find_map(|w| w.strip_prefix(prefix))
        .with_context(|| format!("no {prefix} in {tags:?}"))?;
    token(
        shared,
        &pascal(prefix.split('-').next().unwrap_or_default()),
        &pascal(word),
    )
}

fn text_style(shared: &str, tags: &str) -> Result<Font> {
    let style = tags
        .split_whitespace()
        .find_map(|w| w.strip_prefix("text-").filter(|s| s.contains('-')))
        .with_context(|| format!("no text style in {tags:?}"))?;
    font(shared, &pascal(style))
}

/// `package` is Dialog.rbxm's scripts, `shared` RbxDesignFoundations' Shared.lua.
pub(super) fn extract(package: &BTreeMap<String, Vec<u8>>, shared: &str) -> Result<Spec> {
    let sheet = module(package, "Dialog/Src/Resources/PluginStyles")?;
    let offset = |callee| -> Result<f64> {
        sheet
            .calls(callee)
            .iter()
            .find_map(|c| match args(c, callee)?.as_ref() {
                [V::Num(x), V::Num(y)] => Some(x.max(*y)),
                _ => None,
            })
            .with_context(|| format!("Dialog sheet {callee}"))
    };
    // Every tag a component builds: a string, or a table keyed by conditional tags.
    let tags = |path: &str| -> Result<Vec<String>> {
        Ok(module(package, path)?
            .scan_tables(true)
            .iter()
            .filter_map(|t| match t.borrow().get("tag")? {
                V::Str(s) => Some(s.to_string()),
                v => Some(
                    table(v)?
                        .borrow()
                        .fields
                        .iter()
                        .map(|(k, _)| &**k)
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
            })
            .collect())
    };
    fn has(t: &str, prefix: &str) -> bool {
        t.split_whitespace().any(|w| w.starts_with(prefix))
    }
    // The tags matching `f`, in build order.
    fn pick(all: &[String], skip: usize, f: impl Fn(&str) -> bool) -> Result<String> {
        all.iter()
            .filter(|t| f(t))
            .nth(skip)
            .cloned()
            .context("Dialog tag")
    }
    let view = tags("StudioFoundation/Components/Dialog/DialogView")?;
    let content = pick(&view, 0, |t| has(t, "gap-") && has(t, "padding-y-"))?;
    let row = pick(&view, 0, |t| has(t, "padding-bottom-"))?;
    let column = pick(&view, 0, |t| {
        has(t, "col") && has(t, "fill") && has(t, "gap-")
    })?;
    let text_tag = |skip| pick(&view, skip, |t| has(t, "text-wrap"));
    let buttons = "StudioFoundation/Components/Dialog/DialogButtonGroup";
    let group = pick(&tags(buttons)?, 0, |t| has(t, "row") && has(t, "gap-"))?;
    let size_variant = |path: &str, size: &str| -> Result<rbx::Table> {
        module(package, path)?
            .tables()
            .iter()
            .find_map(|t| {
                table(
                    &t.borrow()
                        .fields
                        .iter()
                        .find(|(k, _)| k.rsplit('.').next() == Some(size))?
                        .1,
                )
            })
            .with_context(|| format!("{path} {size}"))
    };
    let xsmall = |path: &str| size_variant(path, "XSmall");
    let variant = xsmall("/Foundation/Foundation/Components/Button/useButtonVariants")?;
    let part = |key| {
        let v = variant.borrow();
        text(&table(v.get(key)?)?.borrow(), "tag")
    };
    let (container, label) = part("container")
        .zip(part("text"))
        .context("XSmall button tags")?;
    // A token path's last segment, also inside a call such as `UDim2.fromOffset` or `math.ceil`.
    fn last(v: &V) -> Option<String> {
        match v {
            V::Path(p) => p.rsplit('.').next().map(str::to_owned),
            V::Call(_, a) => a.iter().find_map(last),
            _ => None,
        }
    }
    fn leaf(t: &rbx::Tab, key: &str) -> Option<String> {
        last(t.get(key)?)
    }
    fn field(t: &rbx::Table, key: &str) -> Option<rbx::Table> {
        table(t.borrow().get(key)?)
    }
    fn sized(t: &rbx::Table) -> Option<(String, String)> {
        let t = t.borrow();
        leaf(&t, "radius")
            .zip(leaf(&t, "height"))
            .or_else(|| t.fields.iter().find_map(|(_, v)| sized(&table(v)?)))
    }
    let button_size = sized(&xsmall(
        "/Foundation/Foundation/Components/Button/getSharedVariants",
    )?)
    .context("XSmall button size")?;
    // DialogView's Progress is Circle/Small. ArcCap's relative diameter is the ring's
    // thickness, and SpinningRing carries the fixed arc fraction and useRotation binding.
    let small = size_variant(
        "/Foundation/Foundation/Components/Progress/useProgressVariants",
        "Small",
    )?;
    let size = field(&small, "circle")
        .and_then(|c| leaf(&c.borrow(), "size"))
        .context("ProgressSize.Small circle")?;
    let (mut stroke, mut arc, mut speed) = (None, None, None);
    for t in module(
        package,
        "/Foundation/Foundation/Components/Progress/ProgressCircle",
    )?
    .tables()
    {
        let t = t.borrow();
        if text(&t, "tag").is_some_and(|tag| has(&tag, "radius-circle"))
            && let Some(V::Call(f, a)) = t.get("Size")
            && &**f == "UDim2.fromScale"
            && let [V::Num(w), V::Num(h)] = a.as_ref()
            && w == h
        {
            stroke = Some(*w);
        }
        if let Some(V::Num(n)) = t.get("progress") {
            arc = Some(*n);
        }
        if let Some(V::Call(_, a)) = t.get("rotation")
            && let [V::Num(n)] = a.as_ref()
        {
            speed = Some(*n);
        }
    }
    let progress = [
        token(shared, "Size", &size)?,
        stroke.context("ProgressCircle ArcCap")?,
        arc.context("SpinningRing progress")?,
        speed.context("ProgressCircle useRotation")?,
    ];
    // useDialogIconProps maps each Type to {icon = Icon.X, color = Color.System.Y}; BuilderIcons'
    // Icon table names the glyph.
    let names = module(package, "_Index/BuilderIcons/BuilderIcons/Icon")?.tables();
    let glyph = |icon: &str| names.iter().find_map(|t| text(&t.borrow(), icon));
    let mut types = BTreeMap::new();
    for kinds in module(package, "Components/Dialog/useDialogIconProps")?.tables() {
        for (kind, v) in &kinds.borrow().fields {
            if let Some(t) = table(v)
                && let (Some(icon), Some(color)) =
                    (leaf(&t.borrow(), "icon"), leaf(&t.borrow(), "color"))
            {
                let name = glyph(&icon).with_context(|| format!("Builder icon {icon}"))?;
                types.insert(kind.to_string(), [name, color]);
            }
        }
    }
    ensure!(!types.is_empty(), "Dialog icon types");
    // useIconSize builds the Builder icon sizes first; DialogView's icon is no IconButton, so
    // the evaluated `else` arm holds.
    let icon = module(package, "/Foundation/Foundation/Utility/useIconSize")?
        .tables()
        .iter()
        .find_map(|t| {
            let t = t.borrow();
            let (_, v) = t
                .fields
                .iter()
                .find(|(k, _)| k.rsplit('.').next() == Some("Large"))?;
            last(v)
        })
        .context("IconSize.Large")?;
    let disabled = match module(package, "/Foundation/Foundation/Constants")?.eval() {
        V::Tab(t) => match t.borrow().get("DISABLED_TRANSPARENCY") {
            Some(V::Num(n)) => *n,
            _ => bail!("DISABLED_TRANSPARENCY"),
        },
        _ => bail!("Foundation Constants"),
    };
    // DialogSession labels the checkbox with localization:getText(section, key).
    let mut suppress = None;
    module(package, "Dialog/Src/Components/DialogSession")?.visit_calls(false, |name, a| {
        if name.ends_with(":getText")
            && let [.., V::Str(section), V::Str(key)] = a
        {
            suppress = Some(format!(".{section}.{key}"));
        }
    });
    let suppress = suppress.context("DialogSession suppression text")?;
    let suppress_labels = localized(package, "Dialog")?
        .into_iter()
        .find(|row| row.key.ends_with(&suppress))
        .map(|row| row.values)
        .unwrap_or_default();
    let suppress = strings(package)?
        .iter()
        .find(|s| s["key"].as_str().is_some_and(|k| k.ends_with(&suppress)))
        .and_then(|s| s["values"]["en-us"].as_str().or(s["source"].as_str()))
        .map(str::to_owned)
        .with_context(|| format!("Dialog string {suppress}"))?;
    // Checkbox at InputSize.XSmall over InternalInput: the box is its variant size less the
    // stroke, which also pads the row; InputLabel lists the small body style first.
    let checkbox = xsmall("/Foundation/Foundation/Components/Checkbox/useCheckboxVariants")?;
    let box_size = field(&checkbox, "input")
        .and_then(|t| leaf(&t.borrow(), "size"))
        .context("Checkbox size")?;
    let checkbox_tags = tags("/Foundation/Foundation/Components/Checkbox/useCheckboxVariants")?;
    let input = "/Foundation/Foundation/Components/InternalInput/useInputVariants";
    let stroke = module(package, input)?
        .tables()
        .iter()
        .find_map(|t| leaf(&t.borrow(), "thickness"))
        .context("InternalInput stroke")?;
    let input_row = field(&xsmall(input)?, "container")
        .and_then(|t| text(&t.borrow(), "tag"))
        .context("InternalInput XSmall gap")?;
    // Checkbox draws its checkmark as a Text whose fontStyle is the Filled face; the evaluated
    // `else` arm is the checked, not indeterminate, glyph.
    let check = module(
        package,
        "/Foundation/Foundation/Components/Checkbox/Checkbox",
    )?
    .tables()
    .iter()
    .find_map(|t| {
        let t = t.borrow();
        t.get("fontStyle")?;
        leaf(&t, "Text")
    })
    .and_then(|icon| glyph(&icon))
    .context("Checkbox checkmark")?;
    let label_style = tags("/Foundation/Foundation/Components/InputLabel/InputLabel")?
        .iter()
        .flat_map(|t| t.split_whitespace())
        .find_map(|w| w.strip_prefix("text-body-"))
        .map(|s| format!("Body{}", pascal(s)))
        .context("InputLabel text style")?;
    let mut height = None;
    module(package, "StudioFoundation/Components/Dialog/Dialog")?.visit_calls(false, |f, a| {
        if let (true, Some(V::Call(v, size))) = (f.ends_with("useState"), a.first())
            && &**v == "Vector2.new"
            && let [_, V::Num(y)] = size.as_ref()
        {
            height.get_or_insert(*y);
        }
    });
    Ok(Spec {
        width: offset("UDim2.fromOffset")?,
        min_height: offset("Vector2.new")?,
        height: height.context("StudioFoundation Dialog's size state")?,
        padding: [
            tag(shared, &content, "padding-x-")?,
            tag(shared, &content, "padding-y-")?,
        ],
        gap: tag(shared, &content, "gap-")?,
        row_gap: tag(shared, &row, "gap-")?,
        row_bottom: tag(shared, &row, "padding-bottom-")?,
        text_gap: tag(shared, &column, "gap-")?,
        title: text_style(shared, &text_tag(0)?)?,
        description: text_style(shared, &text_tag(1)?)?,
        progress,
        button_gap: tag(shared, &group, "gap-")?,
        button: [
            token(shared, "Size", &button_size.1)?,
            tag(shared, &container, "padding-")?,
            token(shared, "Radius", &button_size.0)?,
        ],
        label: text_style(shared, &label)?,
        icon: token(shared, "Size", &icon)?,
        types,
        disabled,
        suppress,
        suppress_labels,
        checkbox: [
            token(shared, "Size", &box_size)?,
            token(shared, "Stroke", &stroke)?.ceil(),
            tag(
                shared,
                &pick(&checkbox_tags, 0, |t| has(t, "radius-"))?,
                "radius-",
            )?,
            tag(shared, &input_row, "gap-")?,
        ],
        checkbox_label: font(shared, &label_style)?,
        check,
    })
}
