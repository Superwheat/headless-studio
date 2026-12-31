//! `ui_spec.json` and `ui_icons/`: Studio's own shell chrome, extracted once at preparation so
//! `renium-shell` renders it without parsing Studio files.
//!
//! Schema 1. Every field is chrome the shell renders:
//! - `fonts.ui`, `fonts.mono`: bundle paths of the Builder Sans regular, medium and bold faces
//!   and the Builder Mono regular and bold faces.
//! - `themes.Dark`, `themes.Light`: `#RRGGBB` or `#RRGGBBAA`. `surface_*` through `warning`
//!   are Foundation tokens (RbxDesignFoundations `Default/Colors.lua`); `titlebar` onwards are
//!   the Qt chrome roles of Studio's `:/Platform/Base/QtUI/themes/Foundation*Theme.json`.
//! - `ui_icons/<Theme>/<name>.png`: @2x art. `dock_icons` lists the Qtitan dock chrome glyphs;
//!   ribbon controls name theirs in `icon`. The rest is the window logo and the host icons of
//!   dynamic ribbon states, the Output and Command Bar tools and the Explorer search bar.
//! - `metrics`: pixels, `[w, h]` for sizes. Ribbon values come from the `Ribbon.rbxm` style
//!   sheets, dock chrome from Qtitan `styleconfig.xml`, Explorer and Properties from their
//!   plugins.
//! - `menu_bar`: `SystemMenu.xml` with English labels; `null` is a separator and `expansion`
//!   a list filled at runtime (`recentFiles`, `tools`).
//! - `ribbon.tabs`, `ribbon.mezzanines`: Next-Gen control definitions in Studio order.
//!   `action` and `setting` are `PluginId/ItemId`; `label` is the control's `id` where Studio
//!   names it only at runtime. A tab without `controls` (Plugins) holds plugin toolbars; one
//!   whose controls are all hidden by flags (Generate) is not shown.
//! - `if`: every listed fast flag must be on (`!Name`: off). `unless`: hidden when every
//!   listed flag is on.
//! - `properties_categories`: Properties category order.
//! - `explorer_order`: compareDatum sibling ranks, including services hidden until the
//!   document reports their visibility. `explorer_hidden` lists those initial exclusions.
mod quick_open;
use crate::{Decision, Entry, map, qrc, rbx, rbx::V};
use anyhow::{Context, Result, bail, ensure};
use rayon::prelude::*;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::Path,
};

mod adaptive_animation;
mod animation;
mod animation_graph;
mod asset_config;
mod audio;
mod avatar;
mod beta_features;
mod callout;
mod cancellable_dialog;
mod collections;
mod dialog;
mod foundation_tags;
mod framework;
mod insertion;
mod localization;
mod message_box;
mod modeling;
mod palette;
mod plugin_management;
mod rig;
mod scene;
mod start_page;
mod storybook;
mod studio_settings;
mod tour;
mod visualization;

fn plugin_labels(
    scripts: &BTreeMap<String, Vec<u8>>,
    name: &str,
) -> Result<BTreeMap<String, String>> {
    let source = scripts
        .get(&format!("{name}/Src/Resources/Localization/SourceStrings"))
        .or_else(|| scripts.get(&format!("{name}/Src/Resources/SourceStrings")))
        .context("plugin SourceStrings")?;
    let prefix = format!("Studio.{name}.");
    let mut labels = BTreeMap::new();
    for row in serde_json::from_slice::<Vec<serde_json::Value>>(source)? {
        if let (Some(key), Some(value)) = (
            row["key"].as_str().and_then(|k| k.strip_prefix(&prefix)),
            row["source"].as_str(),
        ) {
            labels.insert(key.to_owned(), value.to_owned());
        }
    }
    Ok(labels)
}

// ViewSelector/Main looks up the decal's name and name_hover together.
// If either lookup fails it uses the en-us translator for both.
fn selector_faces(plugin: &BTreeMap<String, Vec<u8>>) -> Result<BTreeMap<String, [String; 12]>> {
    let strings = plugin
        .get("ViewSelector/LocalizedStrings")
        .context("ViewSelector decals")?;
    let mut faces = BTreeMap::<String, [String; 12]>::new();
    for row in serde_json::from_slice::<Vec<serde_json::Value>>(strings)? {
        let key = row["key"].as_str().context("ViewSelector decal name")?;
        let face = key.strip_suffix("_hover").unwrap_or(key);
        let Some(i) = ["p00", "n00", "0p0", "0n0", "00p", "00n"]
            .iter()
            .position(|&s| s == face)
        else {
            continue;
        };
        for (locale, uri) in row["values"].as_object().context("ViewSelector locales")? {
            let file = uri
                .as_str()
                .and_then(|s| s.strip_prefix("rbxasset://textures/ViewSelector/"))
                .context("ViewSelector decal texture")?;
            faces.entry(locale.to_ascii_lowercase()).or_default()
                [2 * i + usize::from(face != key)] = file.into();
        }
    }
    let fallback = faces.get("en-us").context("ViewSelector fallback")?.clone();
    ensure!(
        fallback.iter().all(|s| !s.is_empty()),
        "missing ViewSelector face"
    );
    for files in faces.values_mut() {
        for (pair, default) in files
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(fallback.as_chunks::<2>().0)
        {
            if pair.iter().any(String::is_empty) {
                pair.clone_from_slice(default);
            }
        }
    }
    Ok(faces)
}

pub const FILE: &str = "ui_spec.json";
mod asset_import;
const THEMES: [&str; 2] = ["Dark", "Light"];
/// The Qt theme icons RbxQt::DEPRECATED_PopupMessageBox shows for its icon kinds 1 and 2.
const MESSAGE_ICONS: [&str; 2] = ["WarningIcon", "AlertIcon"];
const UI_FONTS: [&str; 3] = [
    "BuilderSans-Regular",
    "BuilderSans-Medium",
    "BuilderSans-Bold",
];
const MONO_FONTS: [&str; 2] = ["BuilderMono-Regular", "BuilderMono-Bold"];
/// Qtitan dock chrome: close, auto-hide pin states and expanders.
const DOCK_ICONS: [&str; 6] = [
    "close",
    "pin",
    "pinned",
    "dropdown",
    "ArrowDown",
    "ArrowRight",
];
/// Dynamic ribbon split-button, physical-dragger and mezzanine icons, then the Output, Command
/// Bar, Explorer search and viewport tools.
const EXTRA_ICONS: &[&str] = &[
    "ACCodeSnippet",
    "ACEnum",
    "ACEvent",
    "ACFunction",
    "ACKeyword",
    "ACProperty",
    "RibbonNotificationNewSmall",
    "RibbonAddNoBorderSmall",
    "RibbonLogoutSmall",
    "MatchCase",
    "RegularExpression",
    "ArrowDown",
    "RibbonAddTools",
    "RibbonCheckmarkSmall",
    "RibbonGeometric",
    "RibbonPhysical",
    "FilledCircle",
    "RibbonSelect_Physical",
    "RibbonMove_Physical",
    "RibbonScale_Physical",
    "RibbonRotate_Physical",
    "RibbonTransform_Physical",
    "RibbonPart",
    "RibbonGUI",
    "RibbonScript",
    "RibbonGroup",
    "RibbonLock",
    "RibbonAnchor",
    "RibbonFrame",
    "RibbonTextLabel",
    "RibbonTextButton",
    "RibbonUIListLayout",
    "RibbonUICorner",
    "RibbonUIAspectRatioConstraint",
    "RibbonAttachment",
    "RibbonEffect_Fire",
    "RibbonWeldConstraint",
    "RibbonFind",
    "RibbonGoToLine",
    "RibbonFormatDocument",
    "RibbonPlaySmall",
    "RibbonPlayHereSmall",
    "RibbonRunSmall",
    "RibbonStartServerAndClientSmall",
    "RibbonPauseSmall",
    "RibbonStopActiveSmall",
    "RibbonClientServerSmall",
    "RibbonAddCollaboratorSmall",
    "RibbonAssistantSmall",
    "RibbonShareSmall",
    "RibbonMoveSpinboxSmall",
    "RibbonRotateSpinboxSmall",
    "ActivityHistory",
    "Bookmark",
    "BookmarkFilled",
    "FindPrevious",
    "FindAll",
    "FindNext",
    "MatchCase",
    "MatchWholeWord",
    "RegularExpression",
    "Replace",
    "CloseWidget",
    "Expand",
    "Collapse",
    "PlayLarge",
    "Recent",
    "Cleanup",
    "More",
    "RibbonMoreSmall",
    "DropdownArrow",
    "RibbonDropDownArrowDownSmall",
    "RibbonDropDownArrowUpSmall",
    "Settings",
];
/// Left mezzanines of the shell's test modes, and the place and Start Page mezzanines on the
/// right.
const MEZZANINES: [&str; 7] = [
    "LeftMezzanineTestAndTestHere",
    "LeftMezzanineRun",
    "LeftMezzanineTeamTest",
    "LeftMezzanineServerAndClients",
    "LeftMezzanineDebugPlugin",
    "RightMezzanine",
    "RightMezzanineStartPage",
];

#[derive(Serialize)]
struct UiSpec {
    schema: u32,
    plugin_metrics: BTreeMap<String, f64>,
    toolbox_categories: BTreeMap<String, String>,
    cloud_text: BTreeMap<String, String>,
    foundation: foundation_tags::Spec,
    quick_open: quick_open::Spec,
    desktop: BTreeMap<&'static str, String>,
    dialog: dialog::Spec,
    dialog_prompts: dialog::Prompts,
    command_paste: Option<dialog::CommandPaste>,
    legacy_chat: BTreeMap<String, String>,
    cancellable_dialog: cancellable_dialog::Spec,
    message_box: message_box::Spec,
    rui_dialog: message_box::Rui,
    beta_features: beta_features::Spec,
    studio_settings: studio_settings::Spec,
    /// Tutorials' StudioTour3 for the native tour.
    tour: tour::Spec,
    knowledge: tour::KnowledgeSpec,
    assistant_text: BTreeMap<String, String>,
    assistant_limits: [u32; 2],
    ui_editor: UiEditor,
    importer: asset_import::Spec,
    exporter: BTreeMap<String, String>,
    asset_config: asset_config::Spec,
    localization: localization::Spec,
    command_hint: String,
    command_limits: [Option<u32>; 2],
    history_close_ms: Option<u32>,
    history_size_warning: Option<(u32, String)>,
    output_labels: BTreeMap<String, String>,
    modeling: BTreeMap<String, String>,
    /// Serialized: style tables keep Studio's zero offsets, which `check` rejects.
    modeling_style: String,
    explorer_hint: String,
    explorer: Explorer,
    properties_hint: String,
    avatar_strings: BTreeMap<String, String>,
    avatar_metrics: BTreeMap<String, f64>,
    properties: Properties,
    fonts: Fonts,
    themes: BTreeMap<&'static str, Colors>,
    /// StudioStyleGuideColor defaults from the Qt theme, for Developer Framework's StyleKeys.
    studio_colors: BTreeMap<&'static str, BTreeMap<&'static str, String>>,
    dock_icons: [&'static str; DOCK_ICONS.len()],
    metrics: Metrics,
    selector_faces: BTreeMap<String, [String; 12]>,
    menu_bar: Vec<Item>,
    start_menu: Vec<Item>,
    start_pages: Vec<[String; 4]>,
    start_icon_names: BTreeSet<String>,
    start_text: BTreeMap<String, String>,
    start_carousel: u32,
    start_feed_assets: String,
    /// McpServerTab's LearnMore link: getFStringMCPDocsUrl's default.
    start_mcp_docs: String,
    #[serde(flatten)]
    start: start_page::Spec,
    explorer_menu: Vec<Vec<ExplorerEntry>>,
    audio_columns: Vec<(String, bool, u32)>,
    audio_strings: BTreeMap<String, String>,
    audio_styles: audio::Styles,
    visualization: visualization::Spec,
    explorer_flags: BTreeMap<String, Vec<String>>,
    ribbon: Ribbon,
    properties_categories: Vec<String>,
    explorer_order: BTreeMap<String, i32>,
    explorer_hidden: Vec<String>,
    insert: Insert,
    material_colors: BTreeMap<String, String>,
    material_categories: BTreeMap<String, String>,
    material_defaults: BTreeMap<String, String>,
    unsupported_materials: Vec<String>,
    generator_materials: Vec<String>,
    docks: BTreeMap<String, Dock>,
    storybooks: Vec<storybook::Item>,
    storybook_platforms: Option<String>,
    /// English text of the material packages, keyed without `Studio.`.
    material_text: BTreeMap<String, String>,
    /// Material Manager's Framework StyleKey colors per theme.
    manager_colors: BTreeMap<&'static str, BTreeMap<String, String>>,
    /// Texture Generator's, through its own `MakeTheme`.
    texture_colors: BTreeMap<&'static str, BTreeMap<String, String>>,
    /// Material Manager's `MakeTheme` plugin style, flattened.
    material_style: BTreeMap<String, serde_json::Value>,
}

/// A package's dock widget: InitialDockState, floating size and minimum size; a Framework
/// DockWidget's also its English Title and ShouldRestore.
#[derive(Default, Serialize)]
struct Dock {
    side: String,
    size: Size,
    min: Size,
    #[serde(skip_serializing_if = "String::is_empty")]
    title: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    restore: bool,
}

type PluginScripts = std::sync::Arc<BTreeMap<String, Vec<u8>>>;
const EXPLORER_COMMAND: &str = "ExplorerPlugin/ExplorerRemoteCommand";

const ASSISTANT_VERSION: &str = "/AssistantUI/Version";

const RETAINED_PLUGINS: &[&str] = &[
    "/9SliceEditor.rbxm",
    "/ActivityFeed.rbxm",
    "/AlignmentTool.rbxm",
    "/AssetAccess.rbxm",
    "/AssetManager.rbxm",
    "/AssetQualityValidation.rbxm",
    "/AttenuationCurveEditor.rbxm",
    "/AudioActions.rbxm",
    "/AudioActivityMonitor.rbxm",
    "/AudioCompressorEditor.rbxm",
    "/AudioDiscovery.rbxm",
    "/AudioEqualizerEditor.rbxm",
    "/AudioPlayerEditor.rbxm",
    "/AvatarSettings.rbxm",
    "/CancellableDialog.rbxm",
    "/CollectionDebugger.rbxm",
    "/CollisionGroupsEditor.rbxm",
    "/ConnectionIndicator.rbxm",
    "/ControlsEmulator.rbxm",
    "/Dialog.rbxm",
    "/DirectionalCurveEditor.rbxm",
    "/DraftsWidget.rbxm",
    "/ExplorerPlugin.rbxm",
    "/FindReplaceAll.rbxm",
    "/FlagEditor.rbxm",
    "/GameSettings.rbxm",
    "/LoginPage.rbxm",
    "/ManageCollaborators.rbxm",
    "/MaterialGenerator.rbxm",
    "/MaterialManager.rbxm",
    "/MaterialPicker.rbxm",
    "/ModerationDialog.rbxm",
    "/Notifications.rbxm",
    "/PathEditor.rbxm",
    "/PlaceAnnotations.rbxm",
    "/PlaceVersionHistory.rbxm",
    "/PublishPlaceAs.rbxm",
    "/PluginManagement.rbxm",
    "/PropertiesPlugin.rbxm",
    "/Ribbon.rbxm",
    "/SceneAnalysis.rbxm",
    "/SocialPresence.rbxm",
    "/StartPage.rbxm",
    "/StyleEditor.rbxm",
    "/SystemMenu.rbxm",
    "/TagEditor.rbxm",
    "/TextureGenerator.rbxm",
    "/Toolbox.rbxm",
    "/Tutorials.rbxm",
    "/UIEditor.rbxm",
    "/VisualizationModes.rbxm",
];

fn dock_of(scripts: &BTreeMap<String, Vec<u8>>) -> Option<Dock> {
    let mut found: Option<(bool, Dock)> = None;
    for (path, source) in scripts {
        let loader = path.contains("/Bin/");
        let component = path.ends_with("/Components/ImportQueue")
            || path.ends_with("/Components/LayeredClothingEditorPlugin")
            || path.ends_with("/Components/PlayerEmulatorPlugin");
        if !(loader || component || path.ends_with("/MainPlugin"))
            || found.as_ref().is_some_and(|f| f.0)
        {
            continue;
        }
        let Ok(chunk) = rbx::load(source) else {
            continue;
        };
        let side = |v: Option<&V>| match v {
            Some(V::Path(p)) => p.strip_prefix("Enum.InitialDockState.").map(str::to_owned),
            _ => None,
        };
        let mut dock = None;
        chunk.visit_calls(false, |callee, a| {
            let n = |i: usize| match a.get(i) {
                Some(V::Num(n)) => Some(*n as u32),
                _ => None,
            };
            if dock.is_none()
                && callee == "DockWidgetPluginGuiInfo.new"
                && let (Some(side), Some(w), Some(h), Some(mw), Some(mh)) =
                    (side(a.first()), n(3), n(4), n(5), n(6))
            {
                dock = Some(Dock {
                    side,
                    size: [w, h],
                    min: [mw, mh],
                    ..Dock::default()
                });
            }
        });
        if dock.is_none() && !loader {
            let tables = if component {
                chunk.component_tables()
            } else {
                chunk.scan_tables(true)
            };
            dock = tables.iter().find_map(|t| {
                let t = t.borrow();
                let size = |key| t.get(key).and_then(|v| Sheets::default().size(v));
                Some(Dock {
                    side: side(t.get("InitialDockState"))?,
                    size: size("Size")?,
                    min: size("MinSize").unwrap_or_default(),
                    ..Dock::default()
                })
            });
        }
        if let Some(dock) = dock {
            found = Some((loader, dock));
        }
    }
    found.map(|(_, d)| d)
}

/// The Framework DockWidgets a plugin's `*Window` components render, by `Id`; a Title from
/// `Localization:getText(scope, key)` is the plugin Localization's `Studio.<pluginName>.` string.
fn window_docks(
    scripts: &BTreeMap<String, Vec<u8>>,
    english: &BTreeMap<String, String>,
) -> Vec<(String, Dock)> {
    let (mut plugin, mut docks) = (None, Vec::new());
    for (path, source) in scripts {
        if !(path.ends_with("Window") || path.ends_with("/MainPlugin")) {
            continue;
        }
        let Ok(chunk) = rbx::load(source) else {
            continue;
        };
        for t in chunk.scan_tables(true) {
            let t = t.borrow();
            if let Some(V::Str(name)) = t.get("pluginName") {
                plugin = Some(name.clone());
            }
            let size = |key| t.get(key).and_then(|v| Sheets::default().size(v));
            if let (Some(V::Str(id)), Some(V::Path(side)), Some(dims)) =
                (t.get("Id"), t.get("InitialDockState"), size("Size"))
                && let Some(side) = side.strip_prefix("Enum.InitialDockState.")
            {
                let title = match t.get("Title") {
                    Some(V::Call(f, a)) if f.ends_with(":getText") => match a.get(1..3) {
                        Some([V::Str(scope), V::Str(key)]) => format!("{scope}.{key}"),
                        _ => String::new(),
                    },
                    _ => String::new(),
                };
                let dock = Dock {
                    side: side.to_owned(),
                    size: dims,
                    min: size("MinSize").unwrap_or_default(),
                    title,
                    restore: matches!(t.get("ShouldRestore"), Some(V::Bool(true))),
                };
                docks.push((id.to_string(), dock));
            }
        }
    }
    for (_, dock) in &mut docks {
        dock.title = (plugin.as_ref())
            .and_then(|p| english.get(&format!("Studio.{p}.{}", dock.title)))
            .cloned()
            .unwrap_or_default();
    }
    docks
}

#[derive(Serialize)]
struct Explorer {
    stream: String,
    icon: u32,
    field: u32,
    guide: u32,
    border: u32,
    bar: u32,
    bar_pad: u32,
    radius: u32,
    search_side: u32,
    search_gap: u32,
    name_gap: f64,
    rename_box: [f64; 4],
    override_width: f64,
    result_radius: u32,
    /// Outer width reduction, X-Pad, header and empty-history heights.
    dropdown_box: [u32; 4],
    /// Item minimum height, icon top inset, scrolling height limit and scrollbar width.
    dropdown_list: [u32; 4],
    focus: f64,
    descendant_alpha: f64,
    descendant_hover_alpha: f64,
    /// SelectedWithin: the Border frame's UIStroke thickness and opacity, and its UICorner.
    within: [f64; 2],
    within_radius: u32,
    /// HoveredWithin: the Border frame's UIStroke thickness; its colour is StatesHover's.
    hover_within: f64,
    /// `.Explorer-Content-Disabled` ImageTransparency, as an opacity: the disabled row's icon.
    disabled_alpha: f64,
    drag_threshold: u32,
    drop_edge: u32,
    hover_ms: u32,
    /// EdgeScrollingNumbers' DefineFastInt defaults, in the engine's integers: gradual start,
    /// time to peak, boundary height, minimum and maximum speed.
    edge_scroll: [u32; 5],
    /// GradualEdgeScroll's clamped bar height range.
    edge_bar: [u32; 2],
    /// usePageScrolling's DefineFastInt defaults (ms): ExplorerPageScrollDelayMs, then
    /// ExplorerPageScrollRateMs.
    page_scroll: [u32; 2],
    search_ms: [u32; 2],
    /// The wheel: Util/Constants' DefineFastInt ExplorerScrollRate default, and the divisor of
    /// SessionView's ScrollingFrame ScrollRate (explorerRowHeight * explorerScrollRate / it).
    wheel: [f64; 2],
    /// BoxSelectIndicator: `.Explorer-BG-Action-Soft-Emphasis` BackgroundTransparency as an
    /// opacity, and `.Explorer-Stroke-Thick ::UIStroke` Thickness.
    box_select: [f64; 2],
    syntax: Vec<(String, String)>,
    syntax_header: String,
    tips: BTreeMap<&'static str, String>,
    avatar_icons: BTreeMap<String, String>,
    folder_tint: [[f64; 2]; 2],
    tip_delay: [u32; 2],
    tip_padding: Size,
    tip_border: u32,
    tip_builder: bool,
    tip_line: f64,
    tip_max: u32,
    guide_url: String,
    one: String,
    many: String,
    history_title: String,
    history_empty: String,
    increment: String,
    expand: String,
}

#[derive(Serialize)]
struct Insert {
    layout: insertion::Layout,
    multiple_selection: String,
    select: String,
    recommended: String,
    unpreferred: String,
    preferred_parent: BTreeMap<String, String>,
    descriptions: BTreeMap<String, String>,
    hint: String,
    frequent: String,
    no_results: String,
    favorites: BTreeMap<String, Vec<String>>,
    categories: BTreeMap<String, Vec<String>>,
}

#[derive(Serialize)]
struct Fonts {
    ui: Vec<String>,
    mono: Vec<String>,
}

/// A member's ReflectionMetadata UIMinimum, UIMaximum, UINumTicks (20 when absent) and whether
/// its SliderScaling is "Square", as DoublePropertyItem's ctor (0x7be9f50) copies them.
#[derive(Serialize)]
struct UiRange {
    min: f64,
    max: f64,
    ticks: f64,
    square: bool,
}

#[derive(Serialize)]
struct Properties {
    /// "Class.Member" of every property whose ReflectionMetadata has a UI range.
    ranged: BTreeMap<String, UiRange>,
    /// The PropertyOrder of every "Class.Member" that has one.
    order: BTreeMap<String, u32>,
    editing_disabled: Vec<(String, String)>,
    category_labels: BTreeMap<String, String>,
    collapsed_categories: Vec<String>,
    capabilities: Vec<String>,
    families: BTreeMap<String, String>,
    font_weights: BTreeMap<String, Vec<(u16, String)>>,
    attribute_types: Vec<String>,
    labels: BTreeMap<String, String>,
    qcolor: Vec<String>,
    brick_row: Vec<u16>,
    row_height: u32,
    count: String,
    named_count: String,
    class_count: String,
}

#[derive(Serialize)]
struct Colors {
    surface_0: String,
    surface_100: String,
    surface_200: String,
    surface_300: String,
    content: String,
    emphasis: String,
    muted: String,
    link: String,
    accent: String,
    soft: String,
    stroke: String,
    hover: String,
    press: String,
    shift_200: String,
    over_media: String,
    over_media_300: String,
    system_neutral: String,
    /// Foundation Skeleton's endpoint and midpoint ColorStyles.
    shimmer: String,
    shimmer_peak: String,
    on_accent: String,
    success: String,
    alert: String,
    warning: String,
    /// Background and Foreground of ActionSubEmphasis and ActionAlert.
    sub_emphasis: [String; 2],
    alert_action: [String; 2],
    standard: [String; 2],
    output: [String; 3],
    editor: serde_json::Value,
    find_results: serde_json::Value,
    script_gutter: [String; 3],
    titlebar: String,
    titlebar_text: String,
    dock_marker: [String; 5],
    dock_phantom: [String; 2],
    tab_bar: String,
    tab: String,
    tab_selected: String,
    tab_hover: String,
    dropdown: String,
    separator: String,
    divider: String,
    item: String,
    item_hover: String,
    item_selected: String,
    /// Ribbon's StateLayerHover, StateLayerPress, StatesSelected and Divider.
    ribbon_colors: [String; 4],
    ribbon_menu: [String; 2],
    ribbon_input: [String; 5],
    ribbon_disabled: String,
    ribbon_social: [String; 3],
    tools_input: [String; 2],
    main_text: String,
    explorer_selected: String,
    explorer_content: String,
    explorer_muted: String,
    explorer_standard: String,
    explorer_emphasis: String,
    /// `.Explorer-Content-Disabled` TextColor3: a script, StarterGui or legacy Chat row
    /// getIsIconEnabled turns off.
    explorer_disabled: String,
    explorer_scrollbar: String,
    explorer_input: String,
    explorer_hover: String,
    /// IndentGuide's Explorer-Content-Surface-Outline image tint.
    explorer_outline: String,
    explorer_brand: String,
    explorer_background: String,
    explorer_tip: [String; 3],
    shift_400: String,
    stroke_emphasis: String,
    system_emphasis: String,
    system_contrast: String,
    qt_text: String,
    qt_tooltip: String,
    qt_text_disabled: String,
    qt_border: String,
    qt_input_border: [String; 3],
    qt_mid: String,
    qt_midlight: String,
    qt_category: String,
    qt_table_item: String,
    qt_selected_text: String,
    qt_base: String,
    qt_picker_frame: String,
    qt_window: String,
    qt_shadow: String,
    qt_button: String,
    qt_button_pressed: String,
    qt_window_text: String,
    qt_dimmed: String,
    qt_push_button: String,
    qt_push_button_text: String,
    qt_push_button_border: String,
    qt_button_disabled: [String; 3],
    qt_check_background: String,
    qt_check_disabled: String,
    qt_radio: [String; 6],
    qt_menu: String,
    qt_menu_hover: String,
    qt_menu_border: String,
    qt_menu_text: String,
    qt_main_button: String,
    qt_main_button_hover: String,
    qt_button_hover: String,
    qt_button_selected: String,
    qt_ribbon_hover: String,
    qt_link_text: String,
    qt_text_primary: String,
    qt_foreground_inverse: String,
    qt_toggle_hover: String,
    qt_toggle: [String; 3],
    qt_toggle_mixed: [String; 2],
    qt_font_picker: [String; 5],
    tab_base: String,
    qt_spin: [String; 3],
    qt_slider: [String; 5],
    qt_header: [String; 3],
    qt_light: String,
    qt_scroll: [String; 5],
}

type Size = [u32; 2];

#[derive(Serialize)]
struct Metrics {
    mezzanine_h: u32,
    mezzanine_pad: u32,
    tab_size: Size,
    tab_gap: u32,
    tab_overflow: [u32; 2],
    tab_text_size: u32,
    tool_size: Size,
    ribbon_gap: u32,
    small_divider_size: Size,
    title_size: u32,
    text_size: u32,
    /// RibbonSpinbox: SpinboxDefaultSize, SpinboxShortSize when IsShort, SpinboxWithIconSize.
    spinbox_size: [Size; 3],
    spinbox_button: Size,
    spinbox_pad: [u32; 2],
    spinbox_ranges: [[f64; 4]; 3],
    test_mode_size: Size,
    /// RibbonSelectInput's UIPadding left and right.
    select_pad: [u32; 2],
    icon_size: u32,
    small_icon_size: u32,
    avatar_size: u32,
    social: [u32; 8],
    corner_radius: u32,
    menu_pad: u32,
    menu_item_pad: Size,
    menu_spacing: Size,
    splitter_w: u32,
    dock_button_icon: u32,
    dock_title_button_size: Option<u32>,
    dock_title_margin: u32,
    dock_font_points: Option<u32>,
    /// Office2016Style's HSpace and VSpace; none where Qt's default applies.
    dock_tab_space: [Option<u32>; 2],
    document_tab_space: [Option<u32>; 2],
    document_font_points: Option<u32>,
    selector_axes: [u32; 3],
    /// FIntStudioMaxDockCount: rows a fixed dock area takes before tabbing.
    max_dock_count: Option<u32>,
    tab_drag_tolerance: Option<u32>,
    menu_bar_spacing: u32,
    scrollbar_w: u32,
    explorer_row_h: u32,
    explorer_indent_w: u32,
    explorer_search_h: u32,
    explorer_search_pad: u32,
    explorer_dock_size: Size,
    explorer_dock_min: Size,
    properties_dock_size: Size,
    properties_dock_min: Size,
}

#[derive(Serialize)]
#[serde(untagged)]
enum ExplorerEntry {
    Action(String, Option<String>, String),
    Submenu(String, Vec<Vec<ExplorerEntry>>),
}

#[derive(Clone, Default, Serialize)]
struct Item {
    #[serde(skip_serializing_if = "Option::is_none")]
    uri: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expansion: Option<String>,
    #[serde(rename = "if", skip_serializing_if = "Vec::is_empty")]
    when: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    items: Vec<Option<Item>>,
}

#[derive(Serialize)]
struct Ribbon {
    glyphs: BTreeMap<String, char>,
    menu_art: BTreeMap<String, String>,
    action_art: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    flags: BTreeMap<String, bool>,
    local_flags: BTreeMap<String, bool>,
    /// `[flag, icon when set, icon when clear]` for registrations that pick their icon at run time.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    flag_icons: Vec<[String; 3]>,
    /// Layout and menu actions a built-in plugin script names (see `plugin_actions`).
    plugin_actions: BTreeSet<String>,
    /// The place document tab's icon.
    #[serde(skip_serializing_if = "Option::is_none")]
    place_icon: Option<String>,
    name_limit: usize,
    filename_limit: usize,
    lowercase_guid: bool,
    menu_width: u32,
    menu_max_width: u32,
    menu_max_height: Option<u32>,
    menu_row: u32,
    menu_gap: u32,
    menu_check: u32,
    menu_icon: u32,
    menu_pad: u32,
    title_pad: u32,
    title_font: u32,
    text_weight: u16,
    menu_font: u32,
    caption_small: u32,
    menu_button_pad: u32,
    submenu_ms: [u32; 2],
    floating_ms: [u32; 2],
    save_ms: u32,
    spacer_min: u32,
    manage_size: Size,
    manage_tree: Size,
    manage_row: u32,
    manage_select: Size,
    tools_size: Size,
    tools_row: u32,
    tools_spacing: [u32; 4],
    tools_search: Size,
    tools_item: [u32; 3],
    custom: BTreeMap<String, String>,
    compact: [Toolbar; 2],
    regular: [Toolbar; 2],
    collapse_label: String,
    compact_label: String,
    labels_label: String,
    test_modes: Vec<[String; 3]>,
    tabs: Vec<Tab>,
    mezzanines: BTreeMap<String, Vec<Control>>,
}

#[derive(Serialize)]
struct Toolbar {
    button: Size,
    caption: Size,
    caption_max: u32,
    label_size: u32,
    height: u32,
    pad: Size,
    gap: u32,
    divider: Size,
    divider_pad: u32,
    /// SplitButton's arrow box width and its x padding.
    arrow: Size,
    /// The ConvertibleToColumn row's left padding.
    row_pad: u32,
}

#[derive(Serialize)]
struct Tab {
    label: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    controls: Vec<Control>,
}

#[derive(Serialize)]
struct Control {
    kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    setting: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    icon_only: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    short: bool,
    #[serde(rename = "if", skip_serializing_if = "Vec::is_empty")]
    when: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unless: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    choices: Vec<[String; 3]>,
    /// Studio's own table as JSON, without its children and its flag: a copied tab is saved with it.
    raw: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<Control>,
}

/// Studio registers host flags with a read-only (string_view, storage, kind)
/// descriptor. The writable storage repeats the same name after its value.
/// Require both references to agree to exclude other kinds of static data.
/// Setting values by name, and each flag's name by the storage RVA code passes to its getter.
type HostSettings<'a> = (HashMap<&'a str, u32>, HashMap<u32, &'a str>);

fn host_settings(host: &[u8]) -> Result<HostSettings<'_>> {
    use pelite::pe64::{Pe, PeFile};
    let pe = PeFile::from_bytes(host)?;
    let base = pe.optional_header().ImageBase;
    let section = |name: &[u8]| {
        let s = pe
            .section_headers()
            .iter()
            .find(|s| s.name_bytes() == name)
            .context("Studio flag section")?;
        Ok::<_, anyhow::Error>((
            base + u64::from(s.VirtualAddress),
            pe.derva_slice::<u64>(s.VirtualAddress, s.SizeOfRawData as usize / 8)?,
        ))
    };
    let (readonly, descriptors) = section(b".rdata")?;
    let (writable, storage) = section(b".data")?;
    let (mut settings, mut storage_of) = (HashMap::new(), HashMap::new());
    for record in descriptors.windows(4) {
        // The two words after storage are scope (static/dynamic) and
        // value type (0 for flags, 2 for integer settings).
        let &[name, len, address, kind] = record else {
            continue;
        };
        if !matches!(kind as u32, 1 | 2)
            || !matches!(kind >> 32, 0 | 2)
            || name < readonly
            || name - readonly >= descriptors.len() as u64 * 8
            || address < writable
            || !address.is_multiple_of(8)
        {
            continue;
        }
        let i = ((address - writable) / 8) as usize;
        if let Some(&[value, ptr, n]) = storage.get(i..i + 3)
            && ptr == name
            && n == len
            && let Ok(bytes) = pe.derva_slice::<u8>((name - base) as u32, len as usize)
            && let Ok(key) = std::str::from_utf8(bytes)
        {
            match kind >> 32 {
                0 if value <= 1 => {
                    settings.insert(key, value as u32);
                    storage_of.insert((address - base) as u32, key);
                }
                2 if matches!(
                    key,
                    "DocumentPanelTitleFontSize"
                        | "DockPanelsFontSize"
                        | "FavoritesCommandSizeLimit"
                        | "FindReplaceAllSoftMaxStringLength"
                        | "FixCommandHistoryMenuClose"
                        | "HistoryCommandSizeLimit"
                        | "NumberOfFavoritesLimit"
                        | "QuickOpenHistoryCount"
                        | "StudioMaxDockCount"
                        | "StudioCommandBarPasteWarningGuardLevel"
                        | "StudioCommandBarPasteWarningPhraseLevel"
                        | "TabDragTolerance"
                        | "rbxRed"
                        | "rbxGreen"
                        | "rbxBlue"
                ) =>
                {
                    settings.insert(key, value as u32);
                }
                _ => {}
            }
        }
    }
    Ok((settings, storage_of))
}

/// Icon pairs a registration picks between at run time: `lea rcx, [flag]; call get; lea a;
/// lea b; test eax, eax; cmov`, so the shell can follow the flag the user's Studio has.
fn flag_icons(
    host: &[u8],
    refs: &[(u32, &str)],
    storage_of: &HashMap<u32, &str>,
) -> Result<Vec<[String; 3]>> {
    use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic};
    use pelite::pe64::{Pe, PeFile};
    let pe = PeFile::from_bytes(host)?;
    let decode = |rva: u32, len: usize| -> Vec<Instruction> {
        pe.derva_slice::<u8>(rva, len).map_or_else(
            |_| Vec::new(),
            |code| {
                Decoder::with_ip(64, code, rva.into(), DecoderOptions::NONE)
                    .into_iter()
                    .collect()
            },
        )
    };
    let mut out: Vec<_> = refs
        .windows(2)
        .filter_map(|w| {
            let [(a, x), (b, y)] = [w[0], w[1]];
            if !x.starts_with("Ribbon") || !y.starts_with("Ribbon") {
                return None;
            }
            let ins = decode(a, 24);
            let [la, lb, test, cmov, ..] = ins.as_slice() else {
                return None;
            };
            let ne = cmov.mnemonic() == Mnemonic::Cmovne;
            if la.mnemonic() != Mnemonic::Lea
                || lb.ip() != u64::from(b)
                || test.mnemonic() != Mnemonic::Test
                || !ne && cmov.mnemonic() != Mnemonic::Cmove
            {
                return None;
            }
            let flag = (a.saturating_sub(32)..a).rev().find_map(|at| {
                let i = *decode(at, 15).first()?;
                (i.mnemonic() == Mnemonic::Lea && i.is_ip_rel_memory_operand())
                    .then(|| storage_of.get(&(i.ip_rel_memory_address() as u32)))?
            })?;
            // cmovne moves its source in when the flag is set; cmove when it is clear.
            let (src, dst) = if cmov.op1_register() == la.op0_register() {
                (x, y)
            } else {
                (y, x)
            };
            let (on, off) = if ne { (src, dst) } else { (dst, src) };
            Some([flag.to_string(), on.to_string(), off.to_string()])
        })
        .collect();
    out.sort();
    out.dedup();
    Ok(out)
}

/// RobloxIDEDoc's icon: its getter loads the place icon by name just before it tests
/// StudioStreamingSettings for the streaming indicator.
fn place_icon<'a>(
    host: &[u8],
    refs: &[(u32, &'a str)],
    storage_of: &HashMap<u32, &str>,
    exe: &qrc::Resources<'_>,
) -> Result<Option<&'a str>> {
    use iced_x86::{Decoder, DecoderOptions};
    use pelite::pe64::{Pe, PeFile};
    let pe = PeFile::from_bytes(host)?;
    Ok(refs.iter().find_map(|&(rva, name)| {
        let code = pe.derva_slice::<u8>(rva, 0x60).ok()?;
        (exe.contains(&format!("/icons/Dark/Roblox/16/2x/{name}.png"))
            && Decoder::with_ip(64, code, rva.into(), DecoderOptions::NONE)
                .into_iter()
                .any(|i| {
                    i.is_ip_rel_memory_operand()
                        && storage_of.get(&(i.ip_rel_memory_address() as u32))
                            == Some(&"StudioStreamingSettings")
                }))
        .then_some(name)
    }))
}

/// GridActions and PlayTestModesController build a Range just before the format
/// or Start Server label. The four setter calls take Increment, Minimum,
/// Maximum and Precision in xmm1. Require the same setters for all three.
fn spinbox_ranges(host: &[u8], text: &Text<'_>) -> Result<[[f64; 4]; 3]> {
    use iced_x86::{Decoder, DecoderOptions, Mnemonic, Register};
    use pelite::pe64::{Pe, PeFile};
    let pe = PeFile::from_bytes(host)?;
    let functions = pe.exception()?.image();
    let mut setters = None;
    let mut range = |key: &str| -> Result<[f64; 4]> {
        let mut found = None;
        for &idx in text.at.get(key).into_iter().flatten() {
            let rva = text.refs[idx].0;
            let Some(f) = functions
                .get(functions.partition_point(|f| f.EndAddress <= rva))
                .filter(|f| f.BeginAddress <= rva)
            else {
                continue;
            };
            let code = pe.derva_slice::<u8>(f.BeginAddress, (rva - f.BeginAddress) as usize)?;
            let mut value = None;
            let mut calls = Vec::new();
            for i in Decoder::with_ip(64, code, f.BeginAddress.into(), DecoderOptions::NONE) {
                if i.op0_register() == Register::XMM1 {
                    value = match i.mnemonic() {
                        Mnemonic::Movsd if i.is_ip_rel_memory_operand() => {
                            Some(*pe.derva::<f64>(i.ip_rel_memory_address() as u32)?)
                        }
                        Mnemonic::Xorps if i.op1_register() == Register::XMM1 => Some(0.),
                        _ => None,
                    };
                } else if i.mnemonic() == Mnemonic::Call
                    && let Some(n) = value.take()
                {
                    calls.push((i.near_branch_target(), n));
                }
            }
            if let Some(last) = calls.last_chunk::<4>() {
                let ids = last.map(|c| c.0);
                if ids == *setters.get_or_insert(ids) {
                    ensure!(found.is_none(), "multiple spinbox ranges for {key}");
                    found = Some(last.map(|c| c.1));
                }
            }
        }
        found.with_context(|| format!("missing spinbox range for {key}"))
    };
    Ok([
        range("Studio.Ribbon.Plugin.StudsFormat")?,
        range("Studio.Ribbon.Plugin.DegreesFormat")?,
        range("Studio.App.RobloxStudioVerbs.StartServer")?,
    ])
}

/// English strings and the host's string literals in code order.
struct Text<'a> {
    english: BTreeMap<String, String>,
    refs: Vec<(u32, &'a str)>,
    at: HashMap<&'a str, Vec<usize>>,
    /// Whether literal `k + 1` directly follows literal `k`, as `direct` finds.
    direct: Vec<bool>,
}

/// Whether each literal is followed within 0x100 bytes by the next one with no call through an
/// import between them. An action's constructor hands `[name, text, tooltip, icon]` straight to
/// Studio's action builder. Code that looks an action up by name first passes the name through
/// Qt (QString::fromAscii_helper for `findChild`, addAction, tr), and the literals after that
/// belong to the caller's next entry, such as DocTabManager's Close Tabs to the Right after
/// tabCloseAction.
fn direct(host: &[u8], refs: &[(u32, &str)]) -> Result<Vec<bool>> {
    use iced_x86::{Decoder, DecoderOptions, Mnemonic};
    use pelite::pe64::{Pe, PeFile};
    let pe = PeFile::from_bytes(host)?;
    Ok(refs
        .windows(2)
        .map(|w| {
            let gap = w[1].0.wrapping_sub(w[0].0);
            gap < 0x100
                && pe
                    .derva_slice::<u8>(w[0].0, gap as usize)
                    .is_ok_and(|code| {
                        !Decoder::with_ip(64, code, w[0].0.into(), DecoderOptions::NONE)
                            .into_iter()
                            .any(|i| i.mnemonic() == Mnemonic::Call && i.is_ip_rel_memory_operand())
                    })
        })
        .collect())
}

// The output and editor share short label keys. Resolve aliases by namespace
// order, retaining the qualified key for collisions (e.g. Plugin.Description).
fn script_labels(
    english: &BTreeMap<String, String>,
    monitor: BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut labels = BTreeMap::new();
    for prefix in [
        "Studio.App.RobloxTextOutputWidget.",
        "Studio.App.RobloxOutputRibbonDropdown.",
        "Studio.CommandBar.Label.",
        "Studio.Output.Context.",
        "Studio.App.EmbeddedFindReplaceWidget.",
        "Studio.App.GoToLineDialog.",
        "Studio.FindReplaceAll.",
        "Studio.Debugger.",
        "Studio.App.RobloxTaskScheduler.",
        "Studio.App.ScriptAnalysisWidget.",
        "Studio.App.DeclarationView.",
    ] {
        for (key, text) in english {
            if let Some(name) = key.strip_prefix(prefix) {
                let name = if labels.contains_key(name) {
                    key.as_str()
                } else {
                    name
                };
                labels.insert(name.to_owned(), text.clone());
            }
        }
    }
    // The script editor's context menu: its commands' QAction texts and the debugger's Breakpoint menu, kept
    // under their own namespaces ("ScriptingCmd.GOTOERR").
    for (key, text) in english {
        if let Some(name) = key.strip_prefix("Studio.App.")
            && (name.starts_with("ScriptingCmd.")
                || name.starts_with("DebuggerUIUtilities.")
                || name.starts_with("BreakpointTooltip.")
                || name.starts_with("BreakpointEditDialog."))
        {
            labels.insert(name.to_owned(), text.clone());
        }
    }
    for key in [
        "ScriptEditor.NoDeclarationFoundParameterTooltip",
        "App.RBXMainWindow.FindElps",
        "App.RBXMainWindow.FindNext",
        "App.RBXMainWindow.FindPrevious",
        "App.RBXMainWindow.Format",
        "App.RBXMainWindow.ResetScriptZoom",
        "App.RBXMainWindow.ShowScriptInExplorer",
        "App.RBXMainWindow.AddWatch",
        "App.RBXMainWindow.ObjectBrowser",
        "App.RBXMainWindow.ScriptAnalysis",
        "App.RBXMainWindow.FilterScriptFunctions",
        "App.RBXMainWindow.FilterScriptFunctionsNoFunctions",
        "App.RBXMainWindow.TaskScheduler",
        "App.Ribbon.Beta.Analysis",
        "App.RobloxRibbonMainWindow.RunScript",
        "App.ExceptionPopup.Title",
        "App.DocumentationView.ShowCodeSample",
        "App.DocumentationView.HideCodeSample",
        "App.DocumentationView.Copied",
        "App.DocumentationView.Overload",
        "App.DocumentationView.Overload.Plural1",
        "App.ScriptEditor.OpenDocumentation",
        "App.RBXMainWindow.Output",
        "App.ColorPreviewWidget.InvalidArgumentsTooltip",
        "Common.Action.Close",
        "Framework.SearchBar.Search",
    ] {
        if let Some(text) = english.get(&format!("Studio.{key}")) {
            labels.insert(
                key.strip_prefix("App.").unwrap_or(key).to_owned(),
                text.clone(),
            );
        }
    }
    // PerformanceTools also has an unqualified Information tooltip.
    for (key, text) in monitor {
        labels.entry(key).or_insert(text);
    }
    labels
}

#[test]
fn output_and_watch_use_their_own_labels() {
    let english = BTreeMap::from([
        (
            "Studio.App.RobloxOutputRibbonDropdown.Information".into(),
            "Information".into(),
        ),
        ("Studio.Framework.SearchBar.Search".into(), "Search".into()),
    ]);
    let monitor = BTreeMap::from([("Information".into(), "Scene complexity".into())]);
    let labels = script_labels(&english, monitor);
    assert_eq!(labels["Information"], "Information");
    assert_eq!(labels["Framework.SearchBar.Search"], "Search");
}

/// Key, source and en-us columns of Studio's string table.
fn csv(text: &str, out: &mut BTreeMap<String, String>) {
    let (mut row, mut field, mut quoted) = (Vec::new(), String::new(), false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => field.push(chars.next().unwrap()),
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut field)),
            '\n' if !quoted => {
                row.push(std::mem::take(&mut field));
                if let [key, _, source, english, ..] = &mut row[..] {
                    let text = if english.is_empty() { source } else { english };
                    out.insert(std::mem::take(key), std::mem::take(text));
                }
                row.clear();
            }
            '\r' if !quoted => {}
            _ => field.push(c),
        }
    }
}

impl<'a> Text<'a> {
    fn new(host: &'a [u8], english: BTreeMap<String, String>) -> Result<Self> {
        let refs = qrc::literals(host)?;
        let mut at: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, r) in refs.iter().enumerate() {
            at.entry(r.1).or_default().push(i);
        }
        Ok(Self {
            english,
            direct: direct(host, &refs)?,
            refs,
            at,
        })
    }

    fn key(&self, key: &str) -> Option<String> {
        self.english.get(key).filter(|s| !s.is_empty()).cloned()
    }

    fn english(&self, s: &str) -> bool {
        self.english.contains_key(s)
    }

    /// The literal `j` references in code order when it lies close to reference `k`.
    fn near(&self, k: usize, j: usize) -> Option<&'a str> {
        let r = self.refs.get(j)?;
        (r.0.abs_diff(self.refs[k].0) < 0x1000).then_some(r.1)
    }

    fn icon(&self, s: &str) -> bool {
        !self.english(s) && !s.ends_with("Action")
    }

    /// Text and icon of a host action, constructed as `[name, text, tooltip, icon]` with each
    /// literal addressed shortly after the previous one. The constructor hands name and text
    /// straight to Studio's action builder; code that looks an action up passes the name
    /// through Qt (QString, addAction, tr) first. An action has one text, so a name whose
    /// direct sites disagree is not an action. Complete entries win.
    fn action_data(&self, name: &str) -> Option<(String, Option<&'a str>, Option<&'a str>)> {
        let next = |j: usize| {
            let r = self.refs.get(j)?;
            (r.0 - self.refs[j - 1].0 < 0x100).then_some(r.1)
        };
        let found: Vec<_> = self
            .at
            .get(name)?
            .iter()
            .filter(|&&k| self.direct.get(k) == Some(&true))
            .filter_map(|&k| {
                let text = next(k + 1).filter(|s| self.english(s))?;
                let tip = next(k + 2).filter(|s| self.english(s));
                Some((
                    text,
                    tip,
                    next(k + 3).filter(|s| tip.is_some() && self.icon(s)),
                ))
            })
            .collect();
        let first = found.first()?;
        if found.iter().any(|c| c.0 != first.0) {
            return None;
        }
        let &(text, tip, icon) = found.iter().find(|c| c.1.is_some()).unwrap_or(first);
        Some((self.key(text)?, tip, icon))
    }

    fn entry(&self, name: &str) -> Option<(String, Option<&'a str>)> {
        self.action_data(name).map(|(label, _, icon)| (label, icon))
    }

    /// Text of a host action. Scripting commands derive theirs from the command name.
    fn action(&self, name: &str) -> Option<String> {
        // These menu entries are registered by the Lua plugins themselves.
        match name {
            "togglePlaceVersionHistoryAction" => {
                return self.key("Studio.PlaceVersionHistory.VersionHistory");
            }
            "toggleStudioAnnotationsAction" => {
                return self.key("Studio.PlaceAnnotations.Plugin.Name");
            }
            "deviceEmulatorToggleAction" => {
                return self
                    .key("Studio.SystemMenu.Title.DeviceSimulator")
                    .or_else(|| self.key("Studio.SystemMenu.Title.DeviceEmulator"));
            }
            _ => {}
        }
        match name.strip_suffix("_ScriptingCmd") {
            Some(command) => self.key(&format!("Studio.App.ScriptingCmd.{command}")),
            None => Some(self.entry(name)?.0),
        }
    }

    /// BuilderTools registers each setting immediately after its ordered
    /// (value, Insert/action, plugin) choices. The action registration carries
    /// the localization key and artwork for the same URI.
    fn insert_choices(&self, item: &str) -> Vec<[String; 3]> {
        let Some(mut end) = self.at.get(item).into_iter().flatten().copied().find(|&i| {
            self.near(i, i + 1) == Some("BuilderTools")
                && self
                    .near(i, i + 2)
                    .is_some_and(|s| s.starts_with("Studio.Ribbon.Plugin.Setting_"))
        }) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        while end >= 2 && self.refs[end - 1].1 == "BuilderTools" {
            let uri = self.refs[end - 2].1;
            let Some(name) = uri.strip_prefix("Insert/") else {
                break;
            };
            end -= 2;
            // Some value strings are constructed inline.
            if end > 0 && self.refs[end - 1].1 != "BuilderTools" {
                end -= 1;
            }
            if let Some(pair) = self.at[uri].iter().find_map(|&i| {
                if self.near(i, i + 1) != Some("BuilderTools") {
                    return None;
                }
                let mut k = i.checked_sub(1)?;
                if self.refs[k].1 == "Placeholder" {
                    k = k.checked_sub(1)?;
                }
                let icon = self.refs[k].1;
                let key = self.refs.get(k.checked_sub(1)?)?.1;
                if !icon.starts_with("Ribbon") || !self.english(key) {
                    return None;
                }
                let label = k
                    .checked_sub(2)
                    .and_then(|j| self.key(self.refs[j].1))
                    .or_else(|| self.key(key))?;
                Some([name.into(), label, icon.into()])
            }) {
                out.push(pair);
            }
        }
        out.reverse();
        out
    }

    /// Label and icon the host registers for a ribbon `PluginId`, `ItemId` pair: settings as
    /// `[item, plugin, text, tooltip]`, actions as `[name, text, tooltip, icons.., item, plugin]`
    /// or, for items the registry builds from inline strings, as the `<item>Action` entry.
    fn ribbon(&self, plugin: &str, item: &str, setting: bool) -> (Option<String>, Option<&'a str>) {
        for &k in self.at.get(item).into_iter().flatten() {
            if self.near(k, k + 1) != Some(plugin) {
                continue;
            }
            if setting {
                match self.near(k, k + 2).filter(|s| self.english(s)) {
                    Some(key) => return (self.key(key), None),
                    None => continue,
                }
            }
            let back = |n: usize| k.checked_sub(n).and_then(|j| self.near(k, j));
            // Alternate icons (geometric and physical modes) precede the active one.
            let n = (1..4)
                .find(|&n| !back(n).is_some_and(|s| self.icon(s)))
                .unwrap_or(4);
            // Text and tooltip keys precede the icons; a lone key belongs to another entry.
            let run = (n..)
                .take_while(|&j| back(j).is_some_and(|s| self.english(s)))
                .count();
            if run > 1 {
                let text = back(n + run - 1).and_then(|key| self.key(key));
                return (text, back(1).filter(|s| self.icon(s)));
            }
        }
        if setting {
            return (None, None);
        }
        let mut name = format!("{item}Action");
        name[..item.ceil_char_boundary(1)].make_ascii_lowercase();
        self.entry(&name)
            .map_or((None, None), |(text, icon)| (Some(text), icon))
    }
}

mod terrain;

/// Ribbon style sheets: rules and token tables in lookup order.
#[derive(Clone, Default)]
struct Sheets {
    rules: Vec<V>,
    tokens: Vec<rbx::Table>,
}

fn args(v: &V, callee: &str) -> Option<std::rc::Rc<[V]>> {
    match v {
        V::Call(f, a) if f.ends_with(callee) => Some(a.clone()),
        _ => None,
    }
}

/// The table inside pass-through wrappers such as `deepFreeze` and `table.freeze`.
fn json(v: &V) -> serde_json::Value {
    match v {
        V::Bool(b) => (*b).into(),
        V::Num(n) => (*n).into(),
        V::Str(s) => (**s).into(),
        V::Guard(_, v) => json(v),
        V::Tab(t) if t.borrow().fields.is_empty() => t.borrow().items.iter().map(json).collect(),
        V::Tab(t) => (t.borrow().fields.iter())
            .map(|(key, v)| (key.to_string(), json(v)))
            .collect(),
        _ => serde_json::Value::Null,
    }
}

fn table(v: &V) -> Option<rbx::Table> {
    match v {
        V::Tab(t) => Some(t.clone()),
        V::Call(_, a) => a.iter().find_map(table),
        _ => None,
    }
}

fn text(t: &rbx::Tab, key: &str) -> Option<String> {
    match t.get(key)? {
        V::Str(s) => Some(s.to_string()),
        _ => None,
    }
}

fn items(v: Option<&V>) -> Vec<V> {
    v.and_then(table)
        .map(|t| t.borrow().items.clone())
        .unwrap_or_default()
}

fn submenu_groups(item: &rbx::Table) -> Vec<rbx::Table> {
    let Some(source) = item.borrow().get("source").and_then(table) else {
        return Vec::new();
    };
    items(source.borrow().get("submenuCategories"))
        .iter()
        .filter_map(table)
        .collect()
}

impl Sheets {
    fn add(&mut self, sheet: V) -> Result<()> {
        let a = args(&sheet, "createStyleSheet").context("not a style sheet")?;
        self.rules.extend(items(a.get(1)));
        self.tokens.extend(a.get(2).and_then(table));
        Ok(())
    }

    fn token(&self, name: &str) -> Option<V> {
        self.tokens
            .iter()
            .find_map(|t| t.borrow().get(name).cloned())
    }

    fn px(&self, v: &V) -> Option<u32> {
        match v {
            V::Num(n) if n.is_finite() && *n >= 0. => Some(n.round() as u32),
            V::Str(s) => self.px(&self.token(s.strip_prefix('$')?)?),
            V::Call(f, a) if f.ends_with("UDim.new") => self.px(a.get(1)?),
            V::Call(f, a) if f.ends_with(":DefineFastInt") => self.px(a.last()?),
            _ => None,
        }
    }

    /// Follows `$Token` references to a value.
    fn resolve(&self, v: V) -> Option<V> {
        match v {
            V::Str(s) if s.starts_with('$') => self.resolve(self.token(&s[1..])?),
            v => Some(v),
        }
    }

    /// A colour token with its optional `…Transparency` token, as #RRGGBBAA.
    fn color(&self, name: &str, palette: &palette::Palette) -> Option<String> {
        let color = palette.token(&self.resolve(self.token(name)?)?)?;
        let Some(alpha) = self.token(&format!("{name}Transparency")) else {
            return Some(color);
        };
        let V::Num(t) = self.resolve(alpha)? else {
            return None;
        };
        Some(format!("{color}{:02x}", ((1. - t) * 255.).round() as u8))
    }

    fn size(&self, v: &V) -> Option<Size> {
        match v {
            V::Str(s) => self.size(&self.token(s.strip_prefix('$')?)?),
            V::Call(f, a) if f.ends_with("fromOffset") || f.ends_with("Vector2.new") => {
                Some([self.px(a.first()?)?, self.px(a.get(1)?)?])
            }
            V::Call(f, a) if f.ends_with("UDim2.new") => {
                Some([self.px(a.get(1)?)?, self.px(a.get(3)?)?])
            }
            _ => None,
        }
    }

    /// Property of the rule reached through nested selectors.
    fn rule(&self, path: &[&str], key: &str) -> Option<V> {
        let mut rules = self.rules.clone();
        let mut props = None;
        for selector in path {
            let a = rules.iter().find_map(|r| {
                args(r, "createStyleRule")
                    .filter(|a| matches!(a.first(), Some(V::Str(s)) if &**s == *selector))
            })?;
            props = a.get(1).and_then(table);
            rules = items(a.get(2));
        }
        props?.borrow().get(key).cloned()
    }
}

fn studio_mixins(scripts: &BTreeMap<String, Vec<u8>>) -> Result<Sheets> {
    Ok(Sheets {
        rules: items(Some(
            &module(scripts, "/DeveloperFramework/Styling/StudioMixins")?.eval(),
        )),
        ..Sheets::default()
    })
}

fn row_spacing(mixins: &Sheets) -> Result<u32> {
    mixins
        .rule(&[".X-RowS", "::UIListLayout"], "Padding")
        .and_then(|v| mixins.px(&v))
        .context("X-RowS padding")
}

fn module(scripts: &BTreeMap<String, Vec<u8>>, suffix: &str) -> Result<rbx::Chunk> {
    let mut found = scripts.iter().filter(|(path, _)| path.ends_with(suffix));
    let (path, source) = found
        .next()
        .with_context(|| format!("no module {suffix}"))?;
    ensure!(found.next().is_none(), "several modules end in {suffix}");
    rbx::load(source).with_context(|| path.clone())
}

#[derive(Serialize)]
struct UiEditor {
    snap: f64,
    handles: [f64; 2],
    colors: [[f64; 3]; 3],
    distance: String,
    /// SnappingPointManager edge and center guide colors.
    guides: [String; 2],
    /// AdornmentModule.createSnappingLine TileSize, DistanceLine end cap.
    tile: f64,
    cap: [f64; 2],
}

fn first_offset(chunk: &rbx::Chunk) -> Option<[f64; 2]> {
    let mut found = None;
    chunk.visit_calls(false, |name, args| {
        if let ("UDim2.fromOffset", [V::Num(x), V::Num(y)]) = (name, args) {
            found.get_or_insert([*x, *y]);
        }
    });
    found
}

fn ui_editor(scripts: &BTreeMap<String, Vec<u8>>) -> Result<UiEditor> {
    let mut snap = None;
    module(scripts, "/Plugin/main")?.visit_calls(false, |name, args| {
        if name.ends_with(":setThreshold")
            && let [_, V::Num(n)] = args
        {
            snap = Some(*n);
        }
    });
    let mut handles = None;
    module(scripts, "/Plugin/Resize")?.visit_calls(false, |name, args| {
        if let ("math.clamp", [_, V::Num(lo), V::Num(hi)]) = (name, args) {
            handles.get_or_insert([*lo, *hi]);
        }
    });
    let mut colors = Vec::new();
    let adornments = module(scripts, "/Plugin/AdornmentModule")?;
    adornments.visit_calls(true, |name, args| {
        if let ("Color3.fromRGB", [V::Num(r), V::Num(g), V::Num(b)]) = (name, args) {
            colors.push([*r, *g, *b].map(|v| v / 255.));
        }
    });
    let mut guides = Vec::new();
    module(scripts, "/Plugin/SnappingPointManager")?.visit_calls(true, |name, args| {
        if let ("Color3.new", [V::Num(r), V::Num(g), V::Num(b)]) = (name, args) {
            let [r, g, b] = [*r, *g, *b].map(|v| (v * 255.).round() as u8);
            guides.push(hex(r, g, b, 255));
        }
    });
    let lines = module(scripts, "/Plugin/DistanceLine")?;
    let mut distance = None;
    lines.visit_calls(true, |name, args| {
        if let ("Color3.fromRGB", [V::Num(r), V::Num(g), V::Num(b)]) = (name, args) {
            distance = Some(hex(*r as u8, *g as u8, *b as u8, 255));
        }
    });
    Ok(UiEditor {
        snap: snap.context("UIEditor snapping threshold")?,
        handles: handles.context("UIEditor resize limits")?,
        colors: colors
            .try_into()
            .map_err(|c| anyhow::anyhow!("UIEditor selection colors {c:?}"))?,
        distance: distance.context("UIEditor distance lines")?,
        guides: guides
            .try_into()
            .map_err(|c| anyhow::anyhow!("UIEditor snapping colors {c:?}"))?,
        tile: first_offset(&adornments).context("UIEditor snapping tile")?[0],
        cap: first_offset(&lines).context("UIEditor distance cap")?,
    })
}

/// Pixel metric of a Qtitan style widget class, or of the global section.
fn metric(style: &roxmltree::Document, widget: Option<&str>, name: &str) -> Result<u32> {
    let section = style
        .descendants()
        .find(|n| match widget {
            Some(class) => n.has_tag_name("widget") && n.attribute("className") == Some(class),
            None => n.has_tag_name("global"),
        })
        .with_context(|| format!("styleconfig {widget:?}"))?;
    let value = section
        .children()
        .filter(|n| n.has_tag_name("pixelMetric"))
        .flat_map(|n| n.children())
        .find(|n| n.attribute("number") == Some(name))
        .and_then(|n| n.text())
        .with_context(|| format!("styleconfig {widget:?} {name}"))?;
    Ok(value.trim().parse()?)
}

fn xml(text: &str) -> Result<roxmltree::Document<'_>> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    Ok(roxmltree::Document::parse_with_options(text, options)?)
}

/// DeveloperFramework's colours too weak to read: text, what it is on, the WCAG contrast it
/// gets here. Studio's go down to 1.4:1. Dimmed text and links also stand on search boxes and
/// title bars, where they lose a fifth and still have 4.5:1; disabled text gets 3:1.
const WEAK_TEXT: [(&str, &str, f64); 6] = [
    ("ButtonTextDisabled", "ButtonDisabled", 3.),
    (
        "DialogMainButtonTextDisabled",
        "DialogMainButtonDisabled",
        3.,
    ),
    ("TextDisabled", "MainBackground", 3.),
    ("MainTextDisabled", "MainBackground", 3.),
    ("DimmedText", "MainBackground", 5.6),
    ("LinkText", "MainBackground", 5.6),
];

/// Studio draws empty check boxes and radio buttons with a line 16 % opaque, 1.4:1 on its
/// panels. This one can be seen (3:1); `None` for pictures that are strong already.
fn strong_box(png: &[u8]) -> Result<Option<Vec<u8>>> {
    let mut image = image::load_from_memory(png)?.into_rgba8();
    let most = image.pixels().map(|p| p.0[3]).max().unwrap_or_default();
    if !(1..=60).contains(&most) {
        return Ok(None);
    }
    for p in image.pixels_mut() {
        p.0[3] = (u32::from(p.0[3]) * 131 / u32::from(most)) as u8;
    }
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(Some(out.into_inner()))
}

/// Moves the weak texts of every colour table in `v` towards black or white until they read.
fn keep_text_readable(v: &mut serde_json::Value) {
    let light = |c: [f64; 3]| {
        let [r, g, b] = c.map(|v| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let contrast = |a, b| {
        let (a, b): (f64, f64) = (light(a), light(b));
        a.max(b) / a.min(b)
    };
    let rgb = |v: Option<&serde_json::Value>| {
        let hex = v?.as_str()?.strip_prefix('#').filter(|h| h.len() == 6)?;
        let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
        Some([r, g, b].map(|c| f64::from(c) / 255.))
    };
    if let Some(table) = v.as_object_mut() {
        for (text, back, least) in WEAK_TEXT {
            let (Some(mut color), Some(back)) = (rgb(table.get(text)), rgb(table.get(back))) else {
                continue;
            };
            let to = f64::from(contrast(back, [1.; 3]) > contrast(back, [0.; 3]));
            while contrast(color, back) < least {
                color = color.map(|c| c + (to - c) * 0.03);
            }
            let [r, g, b] = color.map(|c| (c * 255.).round() as u8);
            table.insert(text.into(), hex(r, g, b, 255).into());
        }
        table.values_mut().for_each(keep_text_readable);
    } else if let Some(items) = v.as_array_mut() {
        items.iter_mut().for_each(keep_text_readable);
    }
}

fn hex(r: u8, g: u8, b: u8, a: u8) -> String {
    if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    }
}

fn assignment<'a>(source: &'a str, key: &str) -> Result<&'a str> {
    source
        .lines()
        .find_map(|line| {
            let (lhs, rhs) = line.split_once('=')?;
            (lhs.split_whitespace().next_back()? == key).then(|| rhs.trim().trim_end_matches(','))
        })
        .with_context(|| format!("Foundation assignment {key}"))
}

/// `Color3.fromRGB` and transparency leaves of `createDark` and `createLight`, by theme and
/// dotted path.
fn foundation(source: &str) -> BTreeMap<(String, String), String> {
    foundation_raw(source)
        .into_iter()
        .map(|(key, ([r, g, b], t))| (key, hex(r, g, b, ((1. - t) * 255.).round() as u8)))
        .collect()
}

/// Foundation color tokens as RGB and transparency, keyed by theme and path.
fn foundation_raw(source: &str) -> BTreeMap<(String, String), ([u8; 3], f64)> {
    let (mut out, mut theme, mut stack) = (BTreeMap::new(), String::new(), Vec::new());
    for line in source.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix("local function create") {
            theme = name.trim_end_matches("()").into();
        } else if let Some(name) = line.strip_suffix(" = {") {
            stack.push(name);
        } else if line == "}," || line == "}" {
            stack.pop();
        } else if let Some((name, rest)) = line.split_once(" = { Color3 = Color3.fromRGB(") {
            let Some((rgb, rest)) = rest.split_once("), Transparency = ") else {
                continue;
            };
            let rgb: Vec<u8> = rgb.split(", ").filter_map(|c| c.parse().ok()).collect();
            let Ok(t) = rest.trim_end_matches([' ', '}', ',']).parse::<f64>() else {
                continue;
            };
            if let [r, g, b] = rgb[..] {
                let path = stack
                    .iter()
                    .chain([&name])
                    .copied()
                    .collect::<Vec<_>>()
                    .join(".");
                out.insert((theme.clone(), path), ([r, g, b], t));
            }
        }
    }
    out
}

// StyleEditor.Util.createStudioDefaultStyleSheet builds nested property maps
// with Cryo.Dictionary.join. Keep the constructors typed across the wire.
fn style_default(v: &V) -> Result<serde_json::Value> {
    use serde_json::json;
    Ok(match v {
        V::Tab(t) => {
            let mut out = json!({});
            for (k, v) in &t.borrow().fields {
                out[k.as_ref()] = style_default(v)?;
            }
            out
        }
        V::Bool(b) => json!({"value":b}),
        V::Num(n) => json!({"value":n}),
        V::Str(s) => json!({"value":s.as_ref()}),
        V::Path(p) if p.starts_with("Enum.") => {
            json!({"kind":"EnumItem","value":p.split('.').skip(1).collect::<Vec<_>>()})
        }
        V::Call(name, args) => match (name.as_ref(), args.as_ref()) {
            ("Dictionary.join", [a, b]) => {
                let mut out = style_default(a)?;
                for (key, value) in style_default(b)?.as_object().context("Dictionary.join")? {
                    out[key] = value.clone();
                }
                out
            }
            ("Font.fromEnum", [V::Path(font)]) => {
                json!({"kind":"Font","value":font.strip_prefix("Enum.Font.").context("font")?})
            }
            ("UDim2.fromOffset", [V::Num(w), V::Num(h)]) => {
                json!({"kind":"UDim2","value":[0,w,0,h]})
            }
            ("UDim.new", [V::Num(s), V::Num(o)]) => json!({"kind":"UDim","value":[s,o]}),
            ("Color3.new" | "Color3.fromRGB", [V::Num(r), V::Num(g), V::Num(b)]) => {
                let scale = if name.ends_with("fromRGB") { 255. } else { 1. };
                json!({"kind":"Color3","value":[r/scale,g/scale,b/scale]})
            }
            _ => anyhow::bail!("unsupported StyleEditor constructor {name}"),
        },
        _ => anyhow::bail!("unsupported StyleEditor default {v:?}"),
    })
}

/// Qt theme color, `#AARRGGBB` normalized to `#RRGGBBAA`.
fn qt_color(theme: &serde_json::Value, name: &str, state: &str) -> Option<String> {
    let v = theme["Colors"]
        .as_array()?
        .iter()
        .find_map(|e| e.get(name))?
        .get(state)?
        .as_str()?;
    Some(match v.len() {
        7 => v.to_ascii_uppercase(),
        9 => format!("#{}{}", &v[3..], &v[1..3]).to_ascii_uppercase(),
        // An entry QColor cannot parse, such as Dark MainText:Selected's "#00000", is an
        // invalid QColor, whose name() Studio's style sheets receive as black.
        _ => "#000000".into(),
    })
}

// PropertyItem (0x7b9a610) removes links with a greedy QRegExp. Studio's
// wrapper (0x87fb4d0) keeps the separator at or before UTF-16 index 80,
// searching forward if the first word is longer.
fn property_description(text: &str) -> String {
    let mut text = text.to_owned();
    if let Some(start) = text.find("<a href")
        && let Some(end) = ["/a>", "/>"]
            .into_iter()
            .filter_map(|s| text[start..].rfind(s).map(|i| start + i + s.len()))
            .max()
    {
        text.replace_range(start..end, "");
    }
    if text.len() <= 80 {
        return text;
    }
    let separator = |&unit: &u16| {
        char::from_u32(u32::from(unit))
            .is_some_and(|ch| ch.is_whitespace() || matches!(ch, ',' | '.'))
    };
    let mut units: Vec<_> = text.encode_utf16().collect();
    let mut start = 0;
    while units.len() - start > 80 {
        let line = &units[start..];
        let at = line[..=80]
            .iter()
            .rposition(separator)
            .or_else(|| line[80..].iter().position(separator).map(|n| 80 + n))
            .unwrap_or(80);
        start += at + 1;
        units.insert(start, u16::from(b'\n'));
        start += 1;
    }
    String::from_utf16_lossy(&units)
}

/// QColor::lighter (Qt 5): the value of the colour's 16-bit HSV scaled by `factor` percent.
fn qt_lighter(hex: &str, factor: u32) -> Result<String> {
    let c = |i: usize| -> Result<f64> {
        Ok(f64::from(u8::from_str_radix(
            hex.get(i..i + 2).context("colour")?,
            16,
        )?) / 255.)
    };
    let (r, g, b) = (c(1)?, c(3)?, c(5)?);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let delta = max - min;
    let mut v = (max * 65535.).round() as u32 * factor / 100;
    let (hue, mut s) = if delta == 0. {
        (0., 0)
    } else {
        let h = if r == max {
            (g - b) / delta
        } else if g == max {
            2. + (b - r) / delta
        } else {
            4. + (r - g) / delta
        } * 60.;
        let h = ((if h < 0. { h + 360. } else { h }) * 100.).round();
        (h, (delta / max * 65535.).round() as i64)
    };
    if v > 65535 {
        s = (s - i64::from(v - 65535)).max(0);
        v = 65535;
    }
    let (s, v) = (s as f64 / 65535., f64::from(v) / 65535.);
    let h = if hue == 36000. { 0. } else { hue / 6000. };
    let (i, f) = (h as u32, h.fract());
    let (p, q, t) = (v * (1. - s), v * (1. - s * f), v * (1. - s * (1. - f)));
    let rgb = match i {
        _ if s == 0. => [v, v, v],
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
    .map(|x| {
        let x = (x * 65535.).round() as u32;
        (x - (x >> 8) + 0x80) >> 8
    });
    Ok(format!(
        "#{:02X}{:02X}{:02X}{}",
        rgb[0],
        rgb[1],
        rgb[2],
        &hex[7..]
    ))
}

struct Icons<'a> {
    exe: &'a qrc::Resources<'a>,
    files: BTreeMap<String, Vec<u8>>,
}

impl Icons<'_> {
    /// Host icon theme art at 2x, the 24 px ribbon size first.
    fn host(&mut self, name: &str) -> Result<Option<String>> {
        self.host_sized(name, ["24", "16", "32"])
    }

    /// Host icon theme art at 2x, the first of `sizes` the theme has.
    fn host_sized(&mut self, name: &str, sizes: [&str; 3]) -> Result<Option<String>> {
        // Older registrations name an unthemed Qt resource file; QIcon prefers its @2x sibling.
        if let Some(path) = name.strip_prefix(':') {
            let Some(file) = [path.replace(".png", "@2x.png"), path.to_owned()]
                .into_iter()
                .find(|p| self.exe.contains(p))
            else {
                return Ok(None);
            };
            let png = self.exe.get(&file)?.into_owned();
            let stem: String = Path::new(path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            for theme in THEMES {
                self.files
                    .insert(format!("ui_icons/{theme}/{stem}.png"), png.clone());
            }
            return Ok(Some(stem));
        }
        for theme in THEMES {
            let Some(path) = sizes
                .into_iter()
                .map(|size| format!("/icons/{theme}/Roblox/{size}/2x/{name}.png"))
                .find(|p| self.exe.contains(p))
            else {
                return Ok(None);
            };
            let png = self.exe.get(&path)?.into_owned();
            self.files
                .insert(format!("ui_icons/{theme}/{name}.png"), png);
        }
        Ok(Some(name.into()))
    }
}

struct Builder<'a> {
    text: Text<'a>,
    icons: Icons<'a>,
}

struct ExplorerMenu<'a> {
    text: &'a Text<'a>,
    actions: rbx::Chunk,
    plugins: HashMap<String, rbx::Table>,
    flags: BTreeMap<String, Vec<String>>,
}

impl ExplorerMenu<'_> {
    // A category contains actions or named submenus, each containing more
    // categories. Keep category boundaries for separators after filtering.
    fn entry(&mut self, v: &V) -> Option<ExplorerEntry> {
        if let V::Guard(name, value) = v {
            let entry = self.entry(value)?;
            if let ExplorerEntry::Action(id, ..) = &entry {
                self.flags.insert(id.clone(), vec![name.clone()]);
            }
            return Some(entry);
        }
        if let V::Tab(t) = v {
            let key = text(&t.borrow(), "key")?;
            let label = self
                .text
                .key(&format!("Studio.ExplorerPlugin.ContextMenu.{key}"))?;
            let groups: Vec<_> = submenu_groups(t)
                .into_iter()
                .map(|group| {
                    group
                        .borrow()
                        .items
                        .iter()
                        .filter_map(|v| self.entry(v))
                        .collect::<Vec<_>>()
                })
                .filter(|items| !items.is_empty())
                .collect();
            return (!groups.is_empty()).then_some(ExplorerEntry::Submenu(label, groups));
        }
        let V::Call(_, params) = v else { return None };
        let [uri, V::Str(scope), ..] = &**params else {
            return None;
        };
        // The conversion URI is returned by xpcall's two closures. Resolve
        // the canonical action here and its compatibility alias on the host.
        let action = if let Some(alternatives) = args(uri, "xpcall") {
            let V::Call(_, action) = self.actions.closure(alternatives.last()?)? else {
                return None;
            };
            action
        } else {
            args(uri, "StudioUri.fromAction")?
        };
        let (plugin, item) = match &*action {
            [V::Str(plugin), V::Str(item)] => (plugin.to_string(), item.to_string()),
            [V::Path(plugin), V::Path(item)] => {
                let name = plugin.strip_suffix(".ACTION_ID")?;
                let event = item.strip_prefix(name)?.strip_prefix(".ACTION_EVENTS.")?;
                let plugin = self.plugins.get(&name.replace('_', ""))?.borrow();
                let events = table(plugin.get("ACTION_EVENTS")?)?;
                (text(&plugin, "ACTION_ID")?, text(&events.borrow(), event)?)
            }
            _ => return None,
        };
        let key = match item.as_str() {
            "InsertObject" => "InsertObjectAction",
            "ZoomExtents" => "ZoomTo",
            other => other,
        };
        let label = self
            .text
            .key(&format!("Studio.SystemMenu.Title.{key}"))
            .or_else(|| self.text.key(&format!("Studio.App.RBXMainWindow.{key}")))
            .or_else(|| match item.as_str() {
                "Delete" => self.text.action("deleteSelectedAction"),
                "UploadToAsset" => self.text.key("Studio.Actions.Title.UploadToAsset"),
                _ => None,
            })
            .or_else(|| self.text.ribbon(&plugin, &item, false).0);
        Some(ExplorerEntry::Action(
            format!("{plugin}/{item}"),
            label,
            scope.to_string(),
        ))
    }
}

impl Builder<'_> {
    fn control(&mut self, v: &V) -> Result<Control> {
        let t = table(v).context("ribbon control")?;
        let t = t.borrow();
        let pair = |key: &str| {
            let a = table(t.get(key)?)?;
            let a = a.borrow();
            Some(format!("{}/{}", text(&a, "PluginId")?, text(&a, "ItemId")?))
        };
        let (action, setting) = (pair("Action"), pair("Setting"));
        let (mut when, mut unless) = (Vec::new(), Vec::new());
        match t.get("FastFlag") {
            Some(V::Str(flag)) => when.push(flag.to_string()),
            Some(flags) => {
                let flags = table(flags).context("FastFlag")?;
                let flags = flags.borrow();
                let names = |key| {
                    items(flags.get(key)).into_iter().filter_map(|v| match v {
                        V::Str(s) => Some(s.to_string()),
                        _ => None,
                    })
                };
                when.extend(names("EnableIfAll"));
                unless.extend(names("DisableIfAll"));
                let known =
                    |f: &(std::rc::Rc<str>, V)| matches!(&*f.0, "EnableIfAll" | "DisableIfAll");
                ensure!(
                    flags.fields.iter().all(known) && !flags.fields.is_empty(),
                    "unknown FastFlag form"
                );
            }
            None => {}
        }
        let (mut label, mut icon) = (text(&t, "Text"), None);
        for key in ["TitleKey", "TextKey"] {
            if label.is_none()
                && let Some(key) = text(&t, key)
            {
                label = self.text.key(&format!("Studio.Ribbon.Plugin.{key}"));
            }
        }
        if let Some(target) = action.as_ref().or(setting.as_ref()) {
            let (plugin, item) = target.split_once('/').unwrap();
            let (key, host_icon) = self.text.ribbon(plugin, item, action.is_none());
            label = label.or(key);
            if let Some(name) = host_icon {
                icon = self.icons.host(name)?;
            }
        }
        if icon.is_none()
            && let Some(name) = text(&t, "Icon")
        {
            icon = self.icons.host(&name)?;
        }
        let id = text(&t, "Id").unwrap_or_default();
        let choices = setting
            .as_deref()
            .and_then(|s| s.strip_prefix("BuilderTools/"))
            .map(|s| self.text.insert_choices(s))
            .unwrap_or_default();
        for [_, _, icon] in &choices {
            self.icons.host(icon)?;
        }
        if label.is_none() && (action.is_some() || setting.is_some()) {
            label = Some(id.clone());
        }
        let own: serde_json::Map<_, _> = (t.fields.iter())
            .filter(|(key, v)| !matches!(&**key, "Children" | "FastFlag") && !matches!(v, V::Nil))
            .map(|(key, v)| (key.to_string(), json(v)))
            .collect();
        Ok(Control {
            kind: text(&t, "Type").context("control without Type")?,
            label: label.unwrap_or_default(),
            id,
            icon,
            action,
            setting,
            size: text(&t, "Size"),
            icon_only: matches!(t.get("IconOnly"), Some(V::Bool(true))),
            short: matches!(t.get("IsShort"), Some(V::Bool(true))),
            when,
            unless,
            choices,
            raw: serde_json::to_string(&own)?,
            children: items(t.get("Children"))
                .iter()
                .map(|c| self.control(c))
                .collect::<Result<_>>()?,
        })
    }

    fn controls(
        &mut self,
        scripts: &BTreeMap<String, Vec<u8>>,
        path: &str,
    ) -> Result<(String, Vec<Control>)> {
        let def = table(&module(scripts, path)?.eval()).with_context(|| format!("{path} value"))?;
        let def = def.borrow();
        let controls = items(def.get("Controls"))
            .iter()
            .map(|c| self.control(c))
            .collect::<Result<_>>()?;
        Ok((text(&def, "Name").context("unnamed controls")?, controls))
    }

    // The standalone plugin supplies ordering, nesting and visibility. Resolve
    // action IDs to the host's registered names (also used for shortcuts).
    fn menu(&self, list: &V, names: &HashMap<String, &str>) -> Result<Vec<Option<Item>>> {
        let mut out = Vec::new();
        for entry in items(Some(list)) {
            let t = table(&entry).context("system menu entry")?;
            let t = t.borrow();
            let kind = text(&t, "Type").context("system menu entry type")?;
            if kind == "Separator" {
                out.push(None);
                continue;
            }
            let mut item = Item::default();
            if let Some(visibility) = t.get("Visibility").and_then(table) {
                let v = visibility.borrow();
                let os = items(v.get("OS"));
                if matches!(v.get("Internal"), Some(V::Bool(true)))
                    || (!os.is_empty()
                        && !os.iter().any(|x| matches!(x,V::Str(s) if &**s=="Win32")))
                {
                    continue;
                }
                if let Some(flags) = v.get("FastFlag").and_then(table) {
                    for (key, names) in &flags.borrow().fields {
                        let prefix = match &**key {
                            "EnableIfAll" => "",
                            "DisableIfAny" => "!",
                            _ => bail!("unknown menu flag {key}"),
                        };
                        for flag in items(Some(names)) {
                            if let V::Str(flag) = flag {
                                item.when.push(format!("{prefix}{flag}"));
                            }
                        }
                    }
                }
            }
            let id = text(&t, "Id").context("system menu id")?;
            match kind.as_str() {
                "SubMenu" => {
                    item.label = text(&t, "Text").context("submenu title")?;
                    item.items = self.menu(t.get("Items").context("submenu items")?, names)?;
                    if item.items.iter().all(Option::is_none) {
                        continue;
                    }
                }
                "Extension" => item.expansion = Some(id),
                "Action" => {
                    let action = t.get("Action").and_then(table).context("system action")?;
                    let action = action.borrow();
                    let plugin = text(&action, "PluginId").context("system plugin")?;
                    let command = text(&action, "ItemId").context("system command")?;
                    let name = names
                        .get(&action_id(&id))
                        .or_else(|| names.get(&action_id(&format!("Toggle{id}"))));
                    let label = name
                        .and_then(|n| self.text.action(n))
                        .or_else(|| self.text.key(&format!("Studio.SystemMenu.Title.{id}")))
                        .or_else(|| self.text.key(&format!("Studio.App.RBXMainWindow.{id}")))
                        .or_else(|| self.text.key(&format!("Studio.SystemMenu.Title.{plugin}")))
                        .or_else(|| {
                            self.text.key(match id.as_str() {
                                "SimulationToggleAccuratePlaySolo" => {
                                    "Studio.TestingControls.Title.ClientServerToggleDM"
                                }
                                "DeviceEmulatorToggle" => "Studio.SystemMenu.Title.DeviceEmulator",
                                "TogglePlaceVersionHistory" => {
                                    "Studio.PlaceVersionHistory.Label.VersionHistory"
                                }
                                "SaveAsDefaultInstance" => {
                                    "Studio.App.RBXMainWindow.SetAsDefaultInstance"
                                }
                                "ResetDefaultInstance" => {
                                    "Studio.App.RBXMainWindow.ResetDefaultInstanceProperties"
                                }
                                _ => return None,
                            })
                        })
                        .or_else(|| self.text.ribbon(&plugin, &command, false).0);
                    // The controller omits nonexistent actions. A localized
                    // action may live only in its own plugin's registration.
                    let Some(label) = label else { continue };
                    item.label = label;
                    item.uri = Some(format!("{plugin}/{command}"));
                    item.action =
                        Some(name.map_or_else(|| format!("{plugin}/{command}"), |s| s.to_string()));
                }
                other => bail!("SystemMenu control {other}"),
            }
            out.push(Some(item));
        }
        Ok(out)
    }
}

// Foundation addresses icons by ligature text. Resolve through GSUB and
// cmap so DirectWrite doesn't have to shape the ligature and the glyph
// numbers can change across releases.
fn menu_glyphs(face: &ttf_parser::Face<'_>) -> Option<BTreeMap<String, char>> {
    use ttf_parser::gsub::SubstitutionSubtable;
    let mut chars = HashMap::new();
    for map in face
        .tables()
        .cmap?
        .subtables
        .into_iter()
        .filter(|s| s.is_unicode())
    {
        map.codepoints(|cp| {
            if let (Some(id), Some(ch)) = (map.glyph_index(cp), char::from_u32(cp)) {
                chars.insert(id, ch);
            }
        });
    }
    let mut result = BTreeMap::new();
    for lookup in face.tables().gsub?.lookups {
        for sub in lookup.subtables.into_iter::<SubstitutionSubtable>() {
            let SubstitutionSubtable::Ligature(table) = sub else {
                continue;
            };
            for name in ["studio", "check", "chevron-small-right"] {
                let ids = name
                    .chars()
                    .map(|ch| face.glyph_index(ch))
                    .collect::<Option<Vec<_>>>()?;
                let Some(i) = table.coverage.get(ids[0]) else {
                    continue;
                };
                for lig in table.ligature_sets.get(i)? {
                    if lig.components.into_iter().eq(ids[1..].iter().copied()) {
                        result.insert(name.to_owned(), *chars.get(&lig.glyph)?);
                    }
                }
            }
        }
    }
    (result.len() == 3).then_some(result)
}

fn action_id(name: &str) -> String {
    name.to_ascii_lowercase()
        .replace("_scriptingcmd", "cmd")
        .trim_end_matches("action")
        .to_owned()
}

// The UI font renderer can substitute a blank for BuilderIcons private-use
// characters. Preserve the actual ligature outlines in the prepared theme.
fn menu_art(face: &ttf_parser::Face<'_>, glyph: char, size: u32, color: &str) -> Result<Vec<u8>> {
    use tiny_skia::{FillRule, Mask, PathBuilder, Transform};
    struct Outline(PathBuilder);
    impl ttf_parser::OutlineBuilder for Outline {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.move_to(x, y)
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.0.line_to(x, y)
        }
        fn quad_to(&mut self, x: f32, y: f32, u: f32, v: f32) {
            self.0.quad_to(x, y, u, v)
        }
        fn curve_to(&mut self, x: f32, y: f32, u: f32, v: f32, a: f32, b: f32) {
            self.0.cubic_to(x, y, u, v, a, b)
        }
        fn close(&mut self) {
            self.0.close()
        }
    }
    let mut outline = Outline(PathBuilder::new());
    face.outline_glyph(
        face.glyph_index(glyph).context("BuilderIcons glyph")?,
        &mut outline,
    )
    .context("BuilderIcons outline")?;
    let path = outline.0.finish().context("BuilderIcons path")?;
    let mut mask = Mask::new(size, size).context("BuilderIcons bitmap")?;
    let scale = size as f32 / f32::from(face.units_per_em());
    let transform = Transform::from_row(
        scale,
        0.,
        0.,
        -scale,
        0.,
        f32::from(face.ascender()) * scale,
    );
    mask.fill_path(&path, FillRule::Winding, true, transform);
    // GPUI filters straight RGBA. Keep the ink RGB even at zero coverage so
    // fractional DPI sampling interpolates only the glyph's alpha.
    let [_, r, g, b] = u32::from_str_radix(&color[1..7], 16)?.to_be_bytes();
    let image = image::RgbaImage::from_fn(size, size, |x, y| {
        image::Rgba([r, g, b, mask.data()[(y * size + x) as usize]])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png)?;
    Ok(png.into_inner())
}

/// Toolbar spacing may resolve to Foundation's GlobalSpace0, Foundation's style rules hold
/// zero scales, offsets and transparencies, and a plugin's DockWidgetPluginGuiInfo may declare
/// a zero size or minimum, and a ReflectionMetadata UI range or PropertyOrder may be zero. The
/// tour's steps are a Lua module's own data, where zero and empty are values, as are the
/// defaults the Visualization Modes section controls pass their settings.
fn check(v: &serde_json::Value, at: &str) -> Result<()> {
    let mut errs = Vec::new();
    check_all(v, at, &mut errs);
    if !errs.is_empty() {
        bail!(
            "{} ui_spec validation error(s):\n  - {}",
            errs.len(),
            errs.join("\n  - ")
        );
    }
    Ok(())
}

fn check_all(v: &serde_json::Value, at: &str, errs: &mut Vec<String>) {
    let zero = at.ends_with(".gap")
        || at.ends_with(".divider_pad")
        || at.starts_with("ui_spec.foundation.")
        || at.starts_with("ui_spec.properties.ranged.")
        || at.starts_with("ui_spec.properties.order.")
        || at.contains(".docks.");
    match v {
        _ if at.starts_with("ui_spec.storybooks[") && storybook::optional_cell(at, v) => {}
        _ if at == "ui_spec.tour"
            || at.starts_with("ui_spec.visualization.controls.") && at.ends_with(".default") => {}
        serde_json::Value::Number(n) if !zero => {
            if n.as_f64() == Some(0.) {
                errs.push(format!("{at} is zero"));
            }
        }
        serde_json::Value::String(s) => {
            if s.is_empty() {
                errs.push(format!("{at} is empty"));
            }
        }
        serde_json::Value::Array(a) => {
            if a.is_empty() {
                errs.push(format!("{at} is empty"));
                return;
            }
            // Constructor arguments such as UDim2 scale and offset may be zero, not all of them.
            if a.iter().all(|v| v.is_number()) {
                if !zero && !a.iter().any(|v| v.as_f64() != Some(0.)) {
                    errs.push(format!("{at} is zero"));
                }
                return;
            }
            for (i, v) in a.iter().enumerate() {
                check_all(v, &format!("{at}[{i}]"), errs);
            }
        }
        serde_json::Value::Object(o) => {
            // Plugin style tables hold UDim scales and paddings that are zero.
            for (k, v) in o.iter().filter(|(k, _)| *k != "material_style") {
                check_all(v, &format!("{at}.{k}"), errs);
            }
        }
        _ => {}
    }
}

fn version_key(path: &str) -> Vec<u32> {
    let package = path
        .split('/')
        .find(|p| p.starts_with("RbxDesignFoundations-"))
        .unwrap_or("");
    let version = package.rsplit('-').next().unwrap_or("");
    version.split('.').filter_map(|n| n.parse().ok()).collect()
}

/// The spec and icon files, as bundle-relative paths and contents.
/// Layout and menu actions whose PluginId and ItemId are both string constants of one built-in
/// plugin script outside the layout definitions. The bundle strips every built-in plugin, and one
/// may adopt an engine action and set its Visible (TerrainPaletteEditor's isPreexistingAction), so
/// the engine's report of such an action is not Studio's.
fn plugin_actions<'a>(
    plugins: &HashMap<&str, PluginScripts>,
    keys: impl Iterator<Item = &'a str>,
) -> BTreeSet<String> {
    let keys: Vec<(&str, (&str, &str))> =
        keys.filter_map(|k| Some((k, k.split_once('/')?))).collect();
    plugins
        .par_iter()
        .fold(BTreeSet::new, |mut found, (_, scripts)| {
            for (path, code) in scripts.iter() {
                if path.contains("/_Index/") || path.contains("/ControlDefinitions/") {
                    continue;
                }
                let Ok(chunk) = rbx::load(code) else { continue };
                let strings: std::collections::HashSet<_> = chunk.strings().collect();
                for &(key, (plugin, item)) in &keys {
                    if strings.contains(plugin) && strings.contains(item) {
                        found.insert(key.to_string());
                    }
                }
            }
            found
        })
        .reduce(BTreeSet::new, |mut a, b| {
            a.extend(b);
            a
        })
}

/// What `extract` made of another Studio, for a `host` whose own windows it cannot read. Only two of
/// them hold addresses in the engine: those are the host's own, or are left out.
pub fn taken_from(bundle: &Path, host: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    let read = |file: &str| fs::read(bundle.join(file)).with_context(|| file.to_owned());
    let manifest: serde_json::Value = serde_json::from_slice(&read(crate::MANIFEST)?)?;
    let paths = |of: &str| -> BTreeSet<&str> {
        let list = manifest[of].as_array().into_iter().flatten();
        list.filter_map(|f| f["path"].as_str()).collect()
    };
    let studio = paths("files");
    let mut files = BTreeMap::new();
    for path in paths("bundle") {
        if !studio.contains(path) && path != crate::FLAGS && !path.ends_with(".pack") {
            files.insert(path.to_owned(), read(path)?);
        }
    }
    let exe = qrc::Resources::new(host).context("host resources")?;
    let mut english = BTreeMap::new();
    csv(
        std::str::from_utf8(&exe.get("/AllStringsUntranslated/AllStringsUntranslated.csv")?)?,
        &mut english,
    );
    let text = Text::new(host, english)?;
    let mut icons = Icons {
        exe: &exe,
        files: BTreeMap::new(),
    };
    let beta = host_settings(host)
        .and_then(|(_, storage)| beta_features::extract(host, &text, &storage, &mut icons));
    let settings = studio_settings::extract(host, &text, &mut icons);
    let mut spec: serde_json::Value = serde_json::from_slice(&files[FILE])?;
    spec["desktop"]["version"] = crate::pe::version(host)?.into();
    for (window, found) in [
        ("beta_features", beta.map(serde_json::to_value)),
        ("studio_settings", settings.map(serde_json::to_value)),
    ] {
        match found {
            Ok(found) => spec[window] = found?,
            Err(e) => {
                eprintln!("renium-prep: no {window}: {e:#}");
                spec.as_object_mut().unwrap().remove(window);
            }
        }
    }
    files.insert(FILE.into(), serde_json::to_vec(&spec)?);
    files.extend(icons.files);
    Ok(files.into_iter().collect())
}

pub fn extract(
    root: &Path,
    host: &[u8],
    entries: &[Entry],
    [local, studio]: &[serde_json::Value; 2],
) -> Result<Vec<(String, Vec<u8>)>> {
    let find = |suffix: &str| -> Result<Vec<u8>> {
        let mut found = entries.iter().filter(|e| e.plugin(suffix));
        let entry = found.next().with_context(|| format!("no {suffix}"))?;
        ensure!(found.next().is_none(), "several {suffix}");
        Ok(fs::read(root.join(&entry.path))?)
    };
    let mut rbxm_entries: Vec<(usize, &Entry)> = entries
        .iter()
        .filter(|e| e.plugin(".rbxm"))
        .enumerate()
        .collect();
    rbxm_entries.sort_unstable_by_key(|(_, e)| std::cmp::Reverse(e.bytes));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut loaded: Vec<(usize, &str, Option<Dock>, PluginScripts)> = (0..8)
        .into_par_iter()
        .map(|_| -> Result<Vec<_>> {
            let mut out = Vec::new();
            let mut unpacker = rbx::Unpacker::default();
            while let Some(&(idx, e)) =
                rbxm_entries.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
            {
                let mut scripts = rbx::strings_with_value(
                    &fs::read(root.join(&e.path))?,
                    e.path
                        .ends_with("/ExplorerPlugin.rbxm")
                        .then_some(EXPLORER_COMMAND),
                    &mut unpacker,
                )?;
                let dock = dock_of(&scripts);
                if !RETAINED_PLUGINS.iter().any(|s| e.path.ends_with(s)) {
                    let extra = match e.path.rsplit('/').next() {
                        Some("Assistant.rbxm") => Some(ASSISTANT_VERSION),
                        Some("DeveloperStorybook.rbxm") => Some(".story"),
                        Some("KnowledgeTutorials.rbxm") => Some(tour::HIGHLIGHTER_LANGUAGE),
                        _ => None,
                    };
                    scripts.retain(|p, _| {
                        (!p.contains("/_Index/") && !p.contains("/ControlDefinitions/"))
                            || extra.is_some_and(|suffix| p.ends_with(suffix))
                            || p.contains("/AssistantSkills/AssistantSkills/")
                    });
                }
                out.push((idx, e.path.as_str(), dock, std::sync::Arc::new(scripts)));
            }
            Ok(out)
        })
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();
    loaded.sort_unstable_by_key(|(idx, _, _, _)| *idx);
    let mut docks_map = BTreeMap::new();
    let mut plugin_flags = rbx::PluginFlags::default();
    let mut plugins: HashMap<&str, PluginScripts> = HashMap::with_capacity(loaded.len());
    for (_, path, dock, scripts) in loaded {
        rbx::plugin_flags(path, &scripts, &mut plugin_flags)?;
        if let Some(dock) = dock {
            let name = path.rsplit('/').next().unwrap_or_default();
            docks_map.insert(name.trim_end_matches(".rbxm").to_owned(), dock);
        }
        plugins.insert(path, scripts);
    }
    ensure!(
        docks_map.contains_key("ExplorerPlugin"),
        "no Explorer dock widget"
    );
    for package in [
        "InputActionManager",
        "AvatarSettings",
        "AssetImporter",
        "PlayerEmulator",
    ] {
        ensure!(
            docks_map.get(package).is_some_and(|d| d.min != [0, 0]),
            "no {package} dock dimensions"
        );
    }
    let plugin = |suffix: &str| -> Result<PluginScripts> {
        let mut found = plugins.iter().filter(|(p, _)| p.ends_with(suffix));
        let (_, scripts) = found.next().with_context(|| format!("no {suffix}"))?;
        ensure!(found.next().is_none(), "several {suffix}");
        Ok(std::sync::Arc::clone(scripts))
    };
    let ribbon = plugin("/Ribbon.rbxm").context("Ribbon.rbxm")?;
    let start_page = plugin("/StartPage.rbxm").context("StartPage.rbxm")?;
    let toolbox = plugin("/Toolbox.rbxm")?;
    let assets = plugin("/AssetManager.rbxm")?;
    let versions = plugin("/PlaceVersionHistory.rbxm")?;
    let publish = plugin("/PublishPlaceAs.rbxm")?;
    let comments = plugin("/PlaceAnnotations.rbxm")?;
    let configs = plugin("/CreatorConfig.rbxm")?;
    let activity = plugin("/ActivityFeed.rbxm")?;
    let drafts = plugin("/DraftsWidget.rbxm")?;
    let presence = plugin("/SocialPresence.rbxm")?;
    let game_settings = plugin("/GameSettings.rbxm")?;
    let login = plugin("/LoginPage.rbxm")?;
    let collaborators = plugin("/ManageCollaborators.rbxm")?;
    let connection = plugin("/ConnectionIndicator.rbxm")?;
    let access = plugin("/AssetAccess.rbxm")?;
    let notifications = plugin("/Notifications.rbxm")?;
    let search = plugin("/FindReplaceAll.rbxm")?;
    let mut plugin_metrics = BTreeMap::new();
    for (plugin, module_path, keys) in [
        (
            &search,
            "FindReplaceAll/Src/Resources/StyleConstants",
            &[
                "widgetHeaderLineHeight",
                "replaceAllConfirmationLabelWidth",
                "confirmationDialogTextSize",
                "defaultFontScale",
                "radiusMedium",
                "paddingSmall",
                "padding",
                "iconSizeSmall",
                "iconSize",
                "arrowImageTransparency",
                "circleOffset",
                "minNameLabelWidth",
                "resultRowHeight",
                "paddingXSmall",
                "paddingXXSmall",
                "radiusSmall",
                "searchBarHeight",
                "hoveredTransparency",
                "pressedTransparency",
                "disabledTransparency",
                "findResultsMinTextWidth",
                "findResultsMaxTextWidth",
                "minReplaceButtonWidth",
                "minReplaceAllButtonWidth",
            ][..],
        ),
        (
            &search,
            "FindReplaceAll/Src/Util/Constants",
            &[
                "MAX_SEARCH_HISTORY_QUERIES",
                "MAX_SEARCH_HISTORY_LENGTH",
                "SEARCH_QUERY_DELAY_SECONDS",
            ][..],
        ),
        (
            &toolbox,
            "Toolbox/Src/Util/Constants",
            &[
                "TAB_WIDGET_HEIGHT",
                "TAB_ICON_SIZE",
                "TAB_INNER_PADDING",
                "TAB_OUTER_PADDING",
                "FONT_SIZE_MEDIUM",
                "HEADER_HEIGHT",
                "HEADER_INNER_PADDING",
                "HEADER_DROPDOWN_MAX_WIDTH",
                "HEADER_DROPDOWN_MIN_WIDTH",
                "HEADER_OPTIONSBUTTON_WIDTH",
                "HEADER_OPTIONSBUTTON_HEIGHT",
                "DROPDOWN_HEIGHT",
                "DROPDOWN_ICON_SIZE",
                "DROPDOWN_ICON_FROM_RIGHT",
                "DROPDOWN_SELECTED_BAR",
                "DROPDOWN_TEXT_INSET",
                "SCROLLBAR_THICKNESS",
                "BETWEEN_ASSETS_HORIZONTAL_PADDING",
                "BETWEEN_ASSETS_VERTICAL_PADDING",
                "SCROLLBAR_PADDING",
                "ASSET_WIDTH_NO_PADDING",
                "ASSET_HEIGHT",
                "ASSET_OUTLINE_EXTRA_HEIGHT",
                "ASSET_OUTLINE_PADDING",
                "ASSET_VOTING_HEIGHT",
                "PRICE_HEIGHT",
                "ROW_HEIGHT",
                "LEFT_RIGHT_PADDING",
                "LEFT_MOST_PADDING",
                "FONT_SIZE_SMALL",
                "SEARCH_ENTRY_HEIGHT",
                "MAIN_VIEW_PADDING",
                "FOOTER_HEIGHT",
                "SEARCH_TERMS_HEIGHT",
                "SEARCH_TAG_HEIGHT",
                "ASSET_INNER_PADDING",
                "ASSET_THUMBNAIL_SIZE",
                "ASSET_PLAY_AUDIO_ICON_SIZE",
                "ASSET_NAME_FONT_SIZE",
                "ASSET_NAME_ONE_LINE_HEIGHT",
                "ASSET_CORNER_RADIUS",
                "ASSET_CREATOR_NAME_FONT_SIZE",
                "PRICE_FONT_SIZE",
                "TOOLBOX_ITEM_SEARCH_LIMIT",
                "TOOLBOX_MIN_WIDTH",
            ][..],
        ),
        (
            &assets,
            "AssetManager/Src/Resources/StyleConstants",
            &[
                "SidebarRowHeight",
                "SectionHeaderHeight",
                "GridCellSizeDefault",
                "GridThumbnailScale",
                "ListRowHeightDefault",
                "TopBarHeight",
                "HeaderRowHeight",
                "Padding",
                "PaddingSmall",
                "ContextMenuWidth",
            ][..],
        ),
        (
            &notifications,
            "Notifications/Src/Util/TraySize",
            &["TRAY_WIDTH", "TRAY_HEIGHT"][..],
        ),
    ] {
        let tables = module(plugin, module_path)?.tables();
        for &key in keys {
            let n = tables
                .iter()
                .find_map(|t| match t.borrow().get(key) {
                    Some(V::Num(n)) => Some(*n),
                    _ => None,
                })
                .with_context(|| format!("{module_path}.{key}"))?;
            plugin_metrics.insert(key.into(), n);
        }
        if module_path == "Toolbox/Src/Util/Constants" {
            // ASSET_ROW and ITEM_ROW both define ICON_SIZE.
            for table in &tables {
                let table = table.borrow();
                if table.get("LEFT_MOST_PADDING").is_some()
                    && let Some(V::Num(n)) = table.get("ICON_SIZE")
                {
                    plugin_metrics.insert("ASSET_ROW.ICON_SIZE".into(), *n);
                }
            }
        }
    }
    let audio = plugin("/AudioActivityMonitor.rbxm")?;
    let discovery = plugin("/AudioDiscovery.rbxm")?;
    let attenuation = plugin("/AttenuationCurveEditor.rbxm")?;
    let directional = plugin("/DirectionalCurveEditor.rbxm")?;
    let dynamics = plugin("/AudioCompressorEditor.rbxm")?;
    let audio_actions = plugin("/AudioActions.rbxm")?;
    let player = plugin("/AudioPlayerEditor.rbxm")?;
    let equalizer = plugin("/AudioEqualizerEditor.rbxm")?;
    let modes = plugin("/VisualizationModes.rbxm")?;
    let audio_columns = module(&audio, "/Src/Util/ColumnDefinitions")?
        .tables()
        .iter()
        .filter_map(|t| {
            let t = t.borrow();
            let V::Num(width) = t.get("defaultWidth")? else {
                return None;
            };
            let V::Bool(show) = t.get("defaultVisibility")? else {
                return None;
            };
            Some((text(&t, "name")?, *show, *width as u32))
        })
        .collect();
    let (audio_styles, audio_icons) = audio::styles(
        root,
        &[
            ("AttenuationCurveEditor", attenuation.as_ref()),
            ("DirectionalCurveEditor", directional.as_ref()),
            ("AudioCompressorEditor", dynamics.as_ref()),
            ("AudioEqualizerEditor", equalizer.as_ref()),
            ("VisualizationModes", modes.as_ref()),
        ],
        &audio,
    )?;
    let slice = plugin("/9SliceEditor.rbxm")?;
    let tags = plugin("/TagEditor.rbxm")?;
    let styles = plugin("/StyleEditor.rbxm")?;
    let explorer = plugin("/ExplorerPlugin.rbxm").context("ExplorerPlugin.rbxm")?;
    let properties = plugin("/PropertiesPlugin.rbxm").context("PropertiesPlugin.rbxm")?;
    let avatar = plugin("/AvatarSettings.rbxm").context("AvatarSettings.rbxm")?;

    let exe = qrc::Resources::new(host).context("host resources")?;
    let mut english = BTreeMap::new();
    csv(
        std::str::from_utf8(&exe.get("/AllStringsUntranslated/AllStringsUntranslated.csv")?)?,
        &mut english,
    );
    for (plugin, name) in [
        (&ribbon, "Ribbon/Src"),
        (&start_page, "StartPage/Src"),
        (&toolbox, "Toolbox/Src"),
        (&audio, "AudioActivityMonitor/Src"),
        (&discovery, "AudioDiscovery/Src"),
        (&attenuation, "AttenuationCurveEditor/Src"),
        (&directional, "DirectionalCurveEditor/Src"),
        (&dynamics, "AudioCompressorEditor/Src"),
        (&audio_actions, "AudioActions/Src"),
        (&player, "AudioPlayerEditor/Src"),
        (&equalizer, "AudioEqualizerEditor/Src"),
        (&versions, "PlaceVersionHistory/Src"),
        (&publish, "PublishPlaceAs/Src"),
        (&comments, "PlaceAnnotations/Src"),
        (&configs, "CreatorConfig/Src"),
        (&activity, "ActivityFeed/Src"),
        (&drafts, "DraftsWidget/Src"),
        (&game_settings, "GameSettingsPlugin/Src"),
        (&presence, "SocialPresence/Src"),
        (&login, "LoginPage/Src"),
        (&collaborators, "ManageCollaborators/Src"),
        (&notifications, "Notifications/Src"),
        (&connection, "ConnectionIndicator/Src"),
        (&access, "AssetAccess/Src"),
        (&access, "DeveloperFramework/DeveloperFramework"),
        (&assets, "AssetManager/Src"),
        (&slice, "9SliceEditor/Src"),
        (&tags, "TagEditor/Src"),
        (&styles, "StyleEditor/Src"),
        (&explorer, "Explorer"),
        (&explorer, "ExplorerPlugin/Src"),
        (&properties, "Properties"),
        (&avatar, "AvatarSettings/Src"),
        (&modes, "VisualizationModes/Src"),
    ] {
        let suffix = if matches!(
            name,
            "DraftsWidget/Src"
                | "GameSettingsPlugin/Src"
                | "PublishPlaceAs/Src"
                | "DeveloperFramework/DeveloperFramework"
        ) {
            format!("{name}/Resources/SourceStrings")
        } else {
            format!("{name}/Resources/Localization/SourceStrings")
        };
        let (_, source) = plugin
            .iter()
            .find(|(path, _)| path.ends_with(&suffix))
            .with_context(|| format!("no {suffix}"))?;
        for s in serde_json::from_slice::<Vec<serde_json::Value>>(source)? {
            let english_text = s["values"]["en-us"].as_str().or(s["source"].as_str());
            if let (Some(key), Some(value)) = (s["key"].as_str(), english_text) {
                english.entry(key.into()).or_insert_with(|| value.into());
            }
        }
    }
    let visualization = visualization::extract(&modes, &english)?;
    let mut modeling = BTreeMap::new();
    for row in std::str::from_utf8(&exe.get("/AllStringsTranslated/studio_translations.csv")?)?
        .split_inclusive('\n')
    {
        if let Some(row) = row.strip_prefix("Studio.DraggerFramework.HotkeyHelp.") {
            csv(row, &mut modeling);
        }
    }
    for key in ["Studio.App.Callout.GotIt", "Studio.App.Callout.LearnMore"] {
        modeling.insert(key.into(), english.get(key).with_context(|| key)?.clone());
    }
    for package in ["AlignmentTool", "CollisionGroupsEditor", "PathEditor"] {
        let scripts = plugin(&format!("/{package}.rbxm"))?;
        let link = match package {
            "AlignmentTool" => Some((
                "AlignmentTool/Bin/main",
                "?:defineCallout",
                "AlignToolCallout",
            )),
            "CollisionGroupsEditor" => Some((
                "Plugin/Components/GroupListView",
                "game:DefineFastString",
                "CursorGroupHelp",
            )),
            _ => None,
        };
        if let Some((path, method, name)) = link {
            for call in module(&scripts, path)?.all_calls(method) {
                if let Some(a) = args(&call, method)
                    && a.iter().any(|v| matches!(v,V::Str(s) if &**s == name))
                    && let Some(V::Str(url)) = a.last()
                {
                    modeling.insert(name.into(), url.to_string());
                }
            }
            ensure!(modeling.contains_key(name), "no {name} link");
        }
        let (_, source) = scripts
            .iter()
            .find(|(path, _)| {
                path.starts_with(package)
                    && !path.contains("/Packages/")
                    && path.ends_with("/SourceStrings")
            })
            .with_context(|| format!("no SourceStrings for {package}"))?;
        for s in serde_json::from_slice::<Vec<serde_json::Value>>(source)? {
            if let (Some(key), Some(value)) = (s["key"].as_str(), s["source"].as_str()) {
                modeling.insert(key.into(), value.into());
            }
        }
    }
    // The directional editor stores its tab labels directly on the tab descriptors.
    for tab in module(&directional, "/Src/Components/AttenuationCurveRenderer")?.tables() {
        if let Some(label) = text(&tab.borrow(), "Label") {
            let style = if label.contains("Polar") {
                "Polar"
            } else {
                "Curve"
            };
            english.insert(format!("Studio.DirectionalCurveEditor.Tab.{style}"), label);
        }
    }
    let mut cloud_text: BTreeMap<_, _> = english
        .iter()
        .filter(|(k, _)| {
            k.starts_with("Studio.AssetAccess.")
                || matches!(
                    k.as_str(),
                    "Studio.Framework.DialogAction.Close" | "Studio.Framework.DialogAction.OK"
                )
                || k.starts_with("Studio.Framework.PageNavigation.")
                || k.starts_with("Studio.PlaceAnnotations.")
                || k.starts_with("Studio.CreatorConfig.")
                || k.starts_with("Studio.PlaceVersionHistory.")
                || k.starts_with("Studio.PublishPlaceAs.")
                || k.starts_with("Studio.ActivityFeed.")
                || k.starts_with("Studio.Drafts.")
                || k.starts_with("Studio.SocialPresence.")
                || k.starts_with("Studio.LoginPage.")
                || k.starts_with("Studio.GameSettings.General.")
                || k.starts_with("Studio.GameSettings.Guidelines.")
                || k.as_str() == "CreatorDashboard.OwnershipTransfer.Action.LearnMore"
                || k.as_str() == "CreatorDashboard.Creations.Label.Loading"
                || k.starts_with("Studio.GameSettings.CreatorHub.")
                || k.starts_with("Studio.GameSettings.AvatarChat.")
                || k.starts_with("Studio.GameSettings.ChatGroup.")
                || k.starts_with("Studio.GameSettings.Security.")
                || k.starts_with("Studio.ManageCollaborators.")
                || k.starts_with("Studio.Notifications.")
                || k.starts_with("Studio.ConnectionIndicator.Popup.")
                || k.starts_with("Studio.AssetManager.")
                || k.starts_with("Studio.Toolbox.AssetTable.")
                || k.as_str() == "Studio.Toolbox.Dropdown.ChooseOne"
                || k.starts_with("Studio.Toolbox.General.Tab")
                || k.as_str() == "Studio.Toolbox.General.GridView"
                || k.as_str() == "Studio.Toolbox.General.ListView"
                || k.as_str() == "Studio.Toolbox.General.Description"
                || k.as_str() == "Studio.Toolbox.General.Genre"
                || k.as_str() == "Studio.Toolbox.General.SearchBarDefaultText"
                || k.as_str() == "Studio.Toolbox.General.SearchPlaceholderWithQuotes"
                || k.starts_with("Studio.Toolbox.General.SearchTag")
                || k.starts_with("Studio.Toolbox.General.SearchOption")
                || k.starts_with("Studio.Toolbox.SearchOptionsSort.")
                || k.starts_with("Studio.Toolbox.UiSortIntent.")
                || k.as_str() == "Studio.Toolbox.General.SearchBarCreatorAndGroupText"
                || k.as_str() == "Studio.Toolbox.General.MyCreations"
                || k.as_str() == "Studio.Toolbox.General.MyAssets"
                || k.as_str() == "Studio.Toolbox.General.RecentSearches"
                || k.as_str() == "Studio.Toolbox.General.BackToHome"
                || k.starts_with("Studio.Toolbox.General.SearchResults")
                || k.as_str() == "Studio.Toolbox.General.UnverifiedCreatorBadgeTooltipText"
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    // Toolbox/Src/Util/makeTheme overrides Studio's palette per theme; its icon paths name the theme.
    let toolbox_palette = palette::Palette::load(&toolbox)?;
    let named_colors = table(&module(&toolbox, "/DeveloperFramework/Style/Colors")?.eval());
    let toolbox_color = |v: &V| match v {
        // The creator pills capture their flag and supply a Color3 only in the enabled arm.
        V::Guard(_, color) => toolbox_palette.token(color),
        V::Path(p) if p.starts_with("Style.Colors.") => {
            let colors = named_colors.as_ref()?.borrow();
            toolbox_palette.token(colors.get(p.rsplit('.').next()?)?)
        }
        _ => toolbox_palette.token(v),
    };
    for table in module(&toolbox, "Toolbox/Src/Util/makeTheme")?.component_tables() {
        let t = table.borrow();
        let Some(theme) = ["Dark", "Light"].into_iter().find(|theme| {
            let dir = format!("/{theme}/");
            t.fields
                .iter()
                .any(|(_, v)| matches!(v, V::Str(s) if s.contains(&dir)))
        }) else {
            continue;
        };
        for (key, value) in &t.fields {
            let name = key.rsplit('.').next().unwrap_or(key);
            if (name.starts_with("Toolbox_ItemRow")
                || name.starts_with("Toolbox_AssetOutline")
                || matches!(
                    name,
                    "Toolbox_AssetWarningIcon"
                        | "Toolbox_AssetIconColor"
                        | "Toolbox_DropdownIconColor"
                        | "Toolbox_SearchIconColor"
                        | "Toolbox_SearchTagBackgroundColor"
                        | "Toolbox_SearchPillBackgroundColor"
                        | "Toolbox_CreatorLabelTextColor"
                        | "Toolbox_CreatorLabelThumbnailBackgroundColor"
                        | "ScrollingFrameBackgroundColor"
                        | "ScrollingFrameImageColor"
                ))
                && let Some(color) = toolbox_color(value)
            {
                cloud_text.insert(format!("{theme}.{name}"), color);
            }
        }
    }
    let mut toolbox_categories = BTreeMap::new();
    for table in module(&toolbox, "Toolbox/Src/Localization/getLocalizedCategoryMap")?.tables() {
        for (name, value) in &table.borrow().fields {
            if let Some(call) = args(value, ":getText")
                && let [_, V::Str(section), V::Str(key)] = &call[..]
                && let Some(label) = english.get(&format!("Studio.Toolbox.{section}.{key}"))
            {
                toolbox_categories.insert(name.to_string(), label.clone());
            }
        }
    }
    docks_map.extend(window_docks(plugin("/Debugger.rbxm")?.as_ref(), &english));
    // Src/MainPlugin dock declarations for the developer tools.
    docks_map.insert(
        "RoduxDevtools".into(),
        Dock {
            side: "Bottom".into(),
            size: [640, 480],
            min: [400, 250],
            title: "Rodux Devtools".into(),
            restore: true,
        },
    );
    for (id, title) in [
        ("DeveloperStorybook", "Storybook"),
        ("DeveloperInspector", "Developer Inspector"),
    ] {
        docks_map.insert(
            id.into(),
            Dock {
                side: "Bottom".into(),
                size: [640, 480],
                min: [250, 200],
                title: title.into(),
                restore: true,
            },
        );
    }
    // RBXMainWindow 0x88dbb70..0x88dbcfa: three left docks, then Script Analysis below.
    for (id, key, side) in [
        (
            "scriptReviewPanel",
            "Studio.App.Ribbon.Beta.Performance",
            "Left",
        ),
        (
            "taskSchedulerPanel",
            "Studio.App.RBXMainWindow.TaskScheduler",
            "Left",
        ),
        (
            "diagnosticsWidgetPanel",
            "Studio.Actions.Title.Diagnostics",
            "Left",
        ),
        (
            "scriptAnalysisPanel",
            "Studio.App.RBXMainWindow.ScriptAnalysis",
            "Bottom",
        ),
    ] {
        docks_map.insert(
            id.into(),
            Dock {
                side: side.into(),
                size: [0, 0],
                min: [0, 0],
                title: english.get(key).with_context(|| key)?.clone(),
                restore: true,
            },
        );
    }
    if let Some(dock) = docks_map.get_mut("FindReplaceAll") {
        // MainPlugin uses the search box placeholder as the dock title.
        dock.title = english
            .get("Studio.FindReplaceAll.SearchSection.PlaceholderText")
            .context("Find in Place title")?
            .clone();
    }
    let monitor = plugin_labels(
        plugin("/PerformanceTools.rbxm")?.as_ref(),
        "PerformanceTools",
    )?;
    if let Some(dock) = docks_map.get_mut("PerformanceTools") {
        // PerformanceTools/Src/MainPlugin adds these to Bin/Common/Setup's widget.
        dock.title = monitor
            .get("SceneMonitor.Name")
            .context("Scene Monitor title")?
            .clone();
        dock.restore = true;
    }
    ensure!(docks_map.contains_key("Watch"), "no Watch dock widget");
    let mut b = Builder {
        text: Text::new(host, english)?,
        icons: Icons {
            exe: &exe,
            files: BTreeMap::new(),
        },
    };

    // Actions report process-local rbxtemp image handles. Recover each
    // registration's theme artwork by its stable PluginId/ItemId instead.
    let mut action_art = BTreeMap::new();
    for literals in b.text.refs.windows(5) {
        let [(_, text), (_, tip), (_, icon), (_, item), (_, owner)] = literals else {
            continue;
        };
        if (b.text.english(tip) && (b.text.english(text) || text.ends_with("Action"))
            || b.text.english(text) && tip.starts_with("Ribbon") && icon.starts_with("Ribbon"))
            && item
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'_'))
            && owner.bytes().all(|c| c.is_ascii_alphanumeric())
            && let Some(asset) = b.icons.host(icon)?
        {
            action_art.insert(format!("{owner}/{item}"), asset);
        }
    }

    // Themes.
    let foundation_path = entries
        .iter()
        .map(|e| e.path.as_str())
        .filter(|p| {
            p.starts_with("ExtraContent/LuaPackages/Packages/_Index/RbxDesignFoundations-")
                && p.ends_with("/RbxDesignFoundations/Default/Colors.lua")
        })
        .max_by_key(|p| version_key(p))
        .context("no RbxDesignFoundations Default/Colors.lua")?;
    let colors = root.join(foundation_path);
    let colors_lua = fs::read_to_string(&colors)?;
    let lua = foundation(&colors_lua);
    let tokens = fs::read_to_string(colors.with_file_name("../Shared.lua"))?;
    let syntax_module = module(&explorer, "/SearchBox/SyntaxDropdown")?;
    let syntax: Vec<_> = syntax_module
        .tables()
        .iter()
        .filter_map(|t| {
            let t = t.borrow();
            let icon = args(t.get("icon")?, "standard")?;
            let V::Str(name) = icon.first()? else {
                return None;
            };
            Some((text(&t, "text")?, name.to_string()))
        })
        .collect();
    let explorer_default = |root: &str, key: &str| {
        module(&explorer, &format!("/{root}/Flags/getFFlag{key}"))?
            .all_calls("game:DefineFastFlag")
            .iter()
            .find_map(|call| match call {
                V::Call(_, args) => match &args[..] {
                    [_, _, V::Bool(on)] => Some(*on),
                    _ => None,
                },
                _ => None,
            })
            .with_context(|| format!("{key} default"))
    };
    // The Base sheet's `.Explorer-BG-Surface100` fill follows LuaExplorerUseRDLColors.
    let rdl = explorer_default("Explorer", "LuaExplorerUseRDLColors")?;
    let style = module(&explorer, "/Explorer/Resources/Style")?;
    let style =
        table(&style.eval_with(&[("LuaExplorerUseRDLColors", rdl)])).context("Explorer styles")?;
    let shared = foundation(&tokens);
    let mut modeling_style = modeling::extract(find, &shared)?;
    modeling_style["callout"] = fs::read(root.join("StudioFonts/SourceSansPro-Regular.ttf"))
        .map_err(Into::into)
        .and_then(|font| callout::extract(host, &b.text, &exe, &font))
        .and_then(|spec| Ok(serde_json::to_value(spec)?))
        .inspect_err(|e| eprintln!("Align callout unavailable: {e:#}"))
        .unwrap_or_default();
    let modeling_style = modeling_style.to_string();
    let office = map(&root.join("QtitanOffice2016Style.dll"))?;
    let office = qrc::Resources::new(&office).context("QtitanOffice2016Style.dll")?;
    let office_style =
        String::from_utf8(office.get("/res/Office2016/styleconfig.xml")?.into_owned())?;
    let office_style = xml(&office_style)?;
    let palette = palette::Palette::load(&explorer)?;
    let deployed_int = |key: &str| {
        [&local[key], &studio[key]]
            .into_iter()
            .find_map(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
            .map(|n| n as u32)
    };
    let deployed_bool = |key: &str| {
        [&local[key], &studio[key]].into_iter().find_map(|v| {
            v.as_bool()
                .or_else(|| v.as_str()?.to_ascii_lowercase().parse().ok())
        })
    };
    let deployed_flag = |name: &str| deployed_bool(&format!("FFlag{name}"));
    let search_constants =
        table(&module(&search, "FindReplaceAll/Src/Resources/StyleConstants")?.eval())
            .context("FindReplaceAll StyleConstants")?;
    let rich_tags = search_constants
        .borrow()
        .get("RichTagColors")
        .and_then(table)
        .context("FindReplaceAll RichTagColors")?;
    let mut result_styles = Sheets::default();
    result_styles.add(module(&search, "FindReplaceAll/Src/Resources/PluginStyles")?.eval())?;
    let Some(V::Num(t)) =
        result_styles.rule(&[".FindReplaceAll-Selected"], "BackgroundTransparency")
    else {
        bail!("FindReplaceAll selection transparency");
    };
    let selection_alpha = ((1. - t) * 255.).round() as u8;
    let ribbon_palette = palette::Palette::load(&ribbon)?;
    let mut themes = BTreeMap::new();
    let mut studio_colors = BTreeMap::new();
    let mut disabled_alpha = 0.;
    let mut box_select = [0.; 2];
    let mut explorer_base = Sheets::default();
    explorer_base.add(style.borrow().get("Base").context("Explorer base")?.clone())?;
    for theme in THEMES {
        let mut sheet = explorer_base.clone();
        sheet.add(style.borrow().get(theme).context("Explorer sheet")?.clone())?;
        // The host's tooltip tokens live in PluginStyles, separate from the tree's Style.
        sheet.add(
            module(
                &explorer,
                &format!("/Src/Resources/PluginStyles{theme}Theme"),
            )?
            .eval(),
        )?;
        // createStyleSheet stores each Color3 token as its closest ColorSystem colour.
        let explorer_color = |key: &str| -> Result<String> {
            let color = sheet.token(key).context("Explorer color")?;
            let params = args(&color, "Color3.fromHex").context("Explorer hex color")?;
            let Some(V::Str(value)) = params.first() else {
                bail!("missing Explorer {key}")
            };
            palette.snap(value)
        };
        let explorer_fill = |key: &str| -> Result<String> {
            let Some(V::Num(t)) = sheet.token(&format!("{key}Transparency")) else {
                bail!("missing Explorer {key}Transparency")
            };
            let alpha = ((1. - t) * 255.).round() as u8;
            Ok(format!("{}{alpha:02x}", explorer_color(key)?))
        };
        let qt: serde_json::Value = serde_json::from_slice(&exe.get(&format!(
            "/Platform/Base/QtUI/themes/Foundation{theme}Theme.json"
        ))?)?;
        let f = |path: &str| {
            lua.get(&(theme.to_string(), path.to_string()))
                .cloned()
                .with_context(|| format!("{theme} Foundation {path}"))
        };
        let q = |name: &str, state: &str| {
            qt_color(&qt, name, state).with_context(|| format!("{theme} Qt {name} {state}"))
        };
        // "@clr-Name:State" in Office2016's styleconfig.xml names a Studio theme colour.
        let clr = |v: Option<&str>, what: &str| -> Result<String> {
            let v = v
                .and_then(|v| v.trim().strip_prefix("@clr-"))
                .with_context(|| format!("styleconfig {what}"))?;
            let (name, state) = v.split_once(':').unwrap_or((v, "Default"));
            // Studio's Qtitan resolver tries the default modifier when e.g. Button has
            // no Disabled entry (RobloxStudioBeta 0x2d0e408 -> 0x76666d4).
            q(name, state).or_else(|_| q(name, "Default"))
        };
        // Studio's Qtitan theme (setTheme) is Black for Dark and White for Light.
        let qtitan = if theme == "Dark" { "Black" } else { "White" };
        // StyleConfig::getWidgetPalette lays a class's palette over the global one.
        let palette_role = |class: &str, group: &str, role: &str| -> Result<String> {
            let v = office_style
                .descendants()
                .filter(|n| {
                    n.has_tag_name("global")
                        || n.has_tag_name("widget") && n.attribute("className") == Some(class)
                })
                .filter_map(|w| {
                    w.descendants().find(|n| {
                        n.has_tag_name("colors")
                            && n.attribute("colorGroup")
                                .is_some_and(|g| g == group || g == "All")
                            && n.parent_element()
                                .and_then(|p| p.attribute("theme"))
                                .is_none_or(|themes| themes.split(',').any(|t| t == qtitan))
                    })
                })
                .filter_map(|c| {
                    c.children()
                        .find(|n| n.attribute("colorRole") == Some(role))
                })
                .next_back()
                .and_then(|n| n.text());
            match v.map(str::trim) {
                Some(color) if color.starts_with('#') => Ok(color.to_owned()),
                _ => clr(v, &format!("{class} {role}")),
            }
        };
        let role = |class, name| palette_role(class, "Active", name);
        let marker = |name| role("DockWidgetMarkerWidget", name);
        // Office2016 recolors a pixmap's black pixels using colorState Black (enabled)
        // or Gray (disabled) in Studio's Qtitan theme (loadIcon, setTheme).
        let pixmap = |state| {
            let v = office_style
                .descendants()
                .find(|n| {
                    n.has_tag_name("colorState")
                        && n.attribute("theme") == Some(qtitan)
                        && n.attribute("state") == Some(state)
                })
                .and_then(|n| n.text());
            clr(v, "colorState")
        };
        for path in qt["Paths"].as_array().context("Qt theme paths")? {
            for (name, role) in path.as_object().context("Qt path")? {
                let insert = matches!(
                    name.as_str(),
                    "ObjectInsertion/ExpandIcon" | "ObjectInsertion/CollapseIcon"
                );
                if name.starts_with("OutputContextDropdownCheckbox")
                    || name == "CommandBar/ToolBarHandleIcon"
                    || insert
                    || MESSAGE_ICONS.contains(&name.rsplit('/').next().unwrap())
                {
                    let file = role["Default"]
                        .as_str()
                        .context("Qt icon")?
                        .trim_start_matches(':');
                    let name = name.rsplit('/').next().unwrap();
                    // The message box's icons keep a prefix clear of Ribbon images.
                    let qt = if insert {
                        "Insert"
                    } else if MESSAGE_ICONS.contains(&name) {
                        "Qt"
                    } else {
                        ""
                    };
                    b.icons.files.insert(
                        format!("ui_icons/{theme}/{qt}{name}.png"),
                        exe.get(file)?.into_owned(),
                    );
                }
            }
        }
        // `.Explorer-Content-<tag>`: the colour token of the sheet rule a component tags.
        let content = |tag: &str| match sheet
            .rule(&[format!(".Explorer-Content-{tag}").as_str()], "TextColor3")
        {
            Some(V::Str(token)) => explorer_color(token.trim_start_matches('$')),
            _ => bail!("missing Explorer-Content-{tag}"),
        };
        if let Some(V::Num(t)) = sheet.rule(&[".Explorer-Content-Disabled"], "ImageTransparency") {
            disabled_alpha = 1. - t;
        }
        if let (Some(V::Num(t)), Some(V::Num(w))) = (
            sheet.rule(
                &[".Explorer-BG-Action-Soft-Emphasis"],
                "BackgroundTransparency",
            ),
            sheet.rule(&[".Explorer-Stroke-Thick", "::UIStroke"], "Thickness"),
        ) {
            box_select = [1. - t, w];
        }
        // Explorer's ImageUrl.standard uses the Light mask. Tint its high-resolution
        // variant once, like the Qt icons, keeping the original sprite sheet. Apply each
        // tag once, while preparing the theme: the row arrow (Emphasis on a Selected row),
        // InsertObject and SearchBrowserButton (Muted), SearchBar, SearchBox's settings,
        // SyntaxDropdown's help and DropdownItem (Standard).
        for (name, tag) in [
            ("collapsed", "Default"),
            ("expanded", "Default"),
            ("collapsed", "Emphasis"),
            ("expanded", "Emphasis"),
            ("insertObject", "Muted"),
            ("findNext", "Muted"),
            ("findPrevious", "Muted"),
            ("selectAll", "Muted"),
            ("refresh", "Muted"),
            ("loadingSpinner", "Standard"),
            ("spinner_spritesheet", "Standard"),
            ("uncheckedBox", "Standard"),
            ("clearSearch", "Standard"),
            ("searchHistory", "Standard"),
            ("threeDots", "Standard"),
            ("help", "Standard"),
        ]
        .into_iter()
        .chain(syntax.iter().map(|(_, icon)| (icon.as_str(), "Standard")))
        {
            let path = if name == "spinner_spritesheet" {
                root.join("StudioContent/textures/Explorer/spinner_spritesheet.png")
            } else {
                root.join(format!(
                    "content/studio_svg_textures/Lua/Explorer/Light/Standard/{name}@2x.png"
                ))
            };
            let mut image = image::open(path)?.into_rgba8();
            let rgb = u32::from_str_radix(&content(tag)?[1..7], 16)?.to_be_bytes();
            let suffix = if tag == "Emphasis" { tag } else { "" };
            for pixel in image.pixels_mut() {
                for (value, tint) in pixel.0.iter_mut().zip(&rgb[1..]) {
                    *value = ((u16::from(*value) * u16::from(*tint) + 127) / 255) as u8;
                }
            }
            let mut png = std::io::Cursor::new(Vec::new());
            image.write_to(&mut png, image::ImageFormat::Png)?;
            b.icons.files.insert(
                format!("ui_icons/{theme}/Explorer{name}{suffix}.png"),
                png.into_inner(),
            );
        }
        // AttributeCogMenu (0x7baad90) multiplies the Settings pixmap's
        // normalized RGB by AttributeCog, truncating and preserving alpha.
        let settings = exe.get(&format!("/icons/{theme}/Roblox/16/2x/Settings.png"))?;
        for state in ["Default", "Selected"] {
            let rgb = u32::from_str_radix(&q("AttributeCog", state)?[1..7], 16)?.to_be_bytes();
            let mut image = image::load_from_memory(&settings)?.into_rgba8();
            for pixel in image.pixels_mut() {
                for (value, tint) in pixel.0.iter_mut().zip(&rgb[1..]) {
                    *value = (f64::from(*value) / 255. * (f64::from(*tint) / 255.) * 255.) as u8;
                }
            }
            let mut png = std::io::Cursor::new(Vec::new());
            image.write_to(&mut png, image::ImageFormat::Png)?;
            b.icons.files.insert(
                format!("ui_icons/{theme}/AttributeCog{state}.png"),
                png.into_inner(),
            );
        }
        studio_colors.insert(
            theme,
            [
                "MainText",
                "SubText",
                "DimmedText",
                "MainBackground",
                "OnboardingCover",
                "OnboardingHighlight",
                "OnboardingShadow",
                "Border",
                "TitlebarText",
                "DialogMainButton",
                "DialogMainButtonText",
                "LinkText",
                "ViewPortBackground",
            ]
            .into_iter()
            .map(|name| Ok((name, q(name, "Default")?)))
            .collect::<Result<_>>()?,
        );
        // Ribbon/Src/Resources/PluginStyles{theme}Theme over GeneralTokens.
        let mut ribbon_sheets = Sheets::default();
        for name in [&*format!("PluginStyles{theme}Theme"), "GeneralTokens"] {
            ribbon_sheets.add(module(&ribbon, &format!("/Src/Resources/{name}"))?.eval())?;
        }
        // Ribbon's createStyleSheet stores each Color3 token as its closest ColorSystem colour.
        let ribbon_color = |name: &str| -> Result<String> {
            ribbon_sheets
                .color(&format!("SemanticColor{name}"), &ribbon_palette)
                .with_context(|| format!("{theme} Ribbon {name}"))
        };
        // AddToolsView overrides the TextInput fill, leaving its TextBox on StudioMixins.
        let mut input_sheet = Sheets::default();
        for name in [&*format!("{theme}ThemeTokens"), "StudioPalette"] {
            let tokens = module(&ribbon, &format!("/DeveloperFramework/Styling/{name}"))?.eval();
            input_sheet
                .tokens
                .push(table(&tokens).context("TextInput tokens")?);
        }
        let mut find_sheet = Sheets::default();
        find_sheet.add(
            module(
                &search,
                &format!("FindReplaceAll/Src/Resources/PluginStyles{theme}Theme"),
            )?
            .eval(),
        )?;
        let find_color = |name: &str| {
            find_sheet
                .color(&format!("SemanticColor{name}"), &palette)
                .with_context(|| format!("{theme} FindReplaceAll {name}"))
        };
        // Commands/FindReplace.setColors passes the literal RichTagColors to the
        // engine. Only style sheet colors use the framework palette conversion.
        let tags = rich_tags
            .borrow()
            .get(theme)
            .and_then(table)
            .context("FindReplaceAll theme")?;
        let rich_color = |name: &str| -> Result<String> {
            let args = tags
                .borrow()
                .get(name)
                .and_then(|v| args(v, "Color3.fromHex"))
                .with_context(|| format!("FindReplaceAll {name}"))?;
            let Some(V::Str(s)) = args.first() else {
                bail!("FindReplaceAll {name} hex")
            };
            Ok(s.to_string())
        };
        themes.insert(
            theme,
            Colors {
                surface_0: f("Surface.Surface_0")?,
                surface_100: f("Surface.Surface_100")?,
                surface_200: f("Surface.Surface_200")?,
                surface_300: f("Surface.Surface_300")?,
                content: f("Content.Default")?,
                emphasis: f("Content.Emphasis")?,
                muted: f("Content.Muted")?,
                link: f("Content.Link")?,
                accent: f("ActionEmphasis.Background")?,
                soft: f("ActionSoftEmphasis.Background")?,
                stroke: f("Stroke.Default")?,
                hover: f("State.Hover")?,
                press: f("State.Press")?,
                shift_200: f("Shift.Shift_200")?,
                over_media: f("OverMedia.OverMedia_0")?,
                over_media_300: f("OverMedia.OverMedia_300")?,
                system_neutral: f("System.Neutral")?,
                shimmer: f("Common.Shimmer")?,
                shimmer_peak: shared
                    .get(&("Extended".into(), "White.White_30".into()))
                    .context("Skeleton Extended.White.White_30")?
                    .clone(),
                on_accent: f("ActionEmphasis.Foreground")?,
                success: f("System.Success")?,
                alert: f("System.Alert")?,
                warning: f("System.Warning")?,
                sub_emphasis: [
                    f("ActionSubEmphasis.Background")?,
                    f("ActionSubEmphasis.Foreground")?,
                ],
                alert_action: [f("ActionAlert.Background")?, f("ActionAlert.Foreground")?],
                standard: [
                    f("ActionStandard.Background")?,
                    f("ActionStandard.Foreground")?,
                ],
                output: [
                    q("InfoText", "Default")?,
                    q("WarningText", "Default")?,
                    q("ErrorText", "Default")?,
                ],
                editor: qt["Presets"]["RobloxDefault"].clone(),
                find_results: serde_json::json!({
                    "selected": format!("{}{selection_alpha:02x}", find_color("ActionPrimaryBrandFill")?),
                    "hover": find_color("StatesHover")?,
                    "pill": find_color("Shift300")?,
                    "emphasis": find_color("ContentEmphasis")?,
                    "content": find_color("ContentDefault")?,
                    "muted": find_color("ContentMuted")?,
                    "highlight": rich_color("find")?,
                    "preview": [rich_color("replaced")?, rich_color("replacement")?],
                    "surface": find_color("Surface100")?,
                    "input": find_color("ComponentInputFill")?,
                    "standard": find_color("ContentStandard")?,
                    "button": find_color("ActionUtilityForeground")?,
                    "outline": find_color("SurfaceOutline")?,
                    "error": find_sheet.color("ColorActionAlert", &palette).context("FindReplaceAll error")?,
                }),
                // LineNumberComponent, ScriptBreakpointsComponent and
                // FoldingIndicatorsComponent lighten the ScriptSideWidget fill.
                script_gutter: {
                    let base = q("ScriptSideWidget", "Default")?;
                    [
                        qt_lighter(&base, 115)?,
                        qt_lighter(&base, 120)?,
                        qt_lighter(&base, 130)?,
                    ]
                },
                titlebar: q("Titlebar", "Default")?,
                titlebar_text: q("TitlebarText", "Default")?,
                dock_marker: [
                    marker("Window")?,
                    marker("Dark")?,
                    marker("Highlight")?,
                    marker("Midlight")?,
                    marker("Mid")?,
                ],
                dock_phantom: [
                    role("DockWidgetPhantomWidget", "Highlight")?,
                    role("DockWidgetPhantomWidget", "Shadow")?,
                ],
                tab_bar: q("TabBar", "Default")?,
                tab: q("Tab", "Default")?,
                tab_selected: q("Tab", "Selected")?,
                tab_hover: q("Tab", "Hover")?,
                dropdown: q("Dropdown", "Default")?,
                separator: q("Separator", "Default")?,
                divider: q("RdlSemanticColorDivider", "Default")?,
                item: q("Item", "Default")?,
                item_hover: q("Item", "Hover")?,
                ribbon_colors: [
                    ribbon_color("StateLayerHover")?,
                    ribbon_color("StateLayerPress")?,
                    ribbon_color("StatesSelected")?,
                    ribbon_color("Divider")?,
                ],
                ribbon_menu: [
                    ribbon_color("StatesHover")?,
                    ribbon_color("DividerTransparency88")?,
                ],
                ribbon_input: [
                    ribbon_color("ComponentInputFill")?,
                    ribbon_color("ComponentInputHover")?,
                    ribbon_color("ContentMuted")?,
                    ribbon_color("ContentStandard")?,
                    ribbon_color("FocusBorderPrimaryBrand")?,
                ],
                ribbon_disabled: ribbon_color("ContentDisabled")?,
                tools_input: [
                    input_sheet
                        .color("TextPrimary", &ribbon_palette)
                        .context("TextPrimary")?,
                    input_sheet
                        .color("TextDisabled", &ribbon_palette)
                        .context("TextDisabled")?,
                ],
                ribbon_social: [
                    ribbon_color("Surface300")?,
                    ribbon_color("ComponentMediaFill")?,
                    ribbon_color("ContentStaticLight")?,
                ],
                main_text: q("MainText", "Default")?,
                item_selected: q("Item", "Selected")?,
                explorer_selected: explorer_color("ExplorerSelected")?,
                explorer_content: content("Default")?,
                explorer_muted: content("Muted")?,
                explorer_standard: content("Standard")?,
                explorer_emphasis: content("Emphasis")?,
                explorer_disabled: content("Disabled")?,
                explorer_scrollbar: explorer_color("ExplorerScrollBar")?,
                explorer_input: explorer_fill("RDLSemanticColorComponentInputFill")?,
                explorer_tip: [
                    explorer_color("SemanticColorSurface300Inverse")?,
                    explorer_color("SemanticColorContentStandardInverse")?,
                    explorer_color("SemanticColorDivider")?,
                ],
                explorer_hover: explorer_fill("RDLSemanticColorStatesHover")?,
                explorer_outline: match sheet
                    .rule(&[".Explorer-Content-Surface-Outline"], "ImageColor3")
                {
                    Some(V::Str(token)) => explorer_fill(token.trim_start_matches('$'))?,
                    _ => bail!("missing Explorer-Content-Surface-Outline"),
                },
                explorer_brand: explorer_color("RDLSemanticColorActionPrimaryBrandFill")?,
                explorer_background: match sheet
                    .rule(&[".Explorer-BG-Surface100"], "BackgroundColor3")
                {
                    Some(V::Str(token)) => explorer_color(token.trim_start_matches('$'))?,
                    _ => bail!("missing Explorer-BG-Surface100"),
                },
                shift_400: f("Shift.Shift_400")?,
                stroke_emphasis: f("Stroke.Emphasis")?,
                system_emphasis: f("System.Emphasis")?,
                system_contrast: f("System.Contrast")?,
                // RobloxStudioBeta's application palette: Text, Text (Disabled) and Mid; the
                // border its application style sheet gives QAbstractItemView.
                qt_text: q("MainText", "Default")?,
                qt_tooltip: q("Tooltip", "Default")?,
                qt_text_disabled: q("MainText", "Disabled")?,
                qt_border: q("Border", "Default")?,
                qt_input_border: [
                    q("InputFieldBorder", "Default")?,
                    q("InputFieldBorder", "Hover")?,
                    q("InputFieldBorder", "Selected")?,
                ],
                qt_mid: q("Mid", "Default")?,
                qt_midlight: q("Midlight", "Default")?,
                qt_category: q("CategoryItem", "Default")?,
                // RobloxSettingsDialog's header list style sheet: TableItem behind MainText, and
                // MainText:Selected on the selected item.
                qt_table_item: q("TableItem", "Default")?,
                qt_selected_text: q("MainText", "Selected")?,
                // QLineEdit's Base, behind RobloxSettingsDialog's search box and its tree.
                qt_base: role("QLineEdit", "Base")?,
                qt_picker_frame: q("ColorPickerFrame", "Default")?,
                qt_window: q("MainBackground", "Default")?,
                qt_shadow: q("Shadow", "Default")?,
                qt_button: q("RibbonButton", "Default")?,
                qt_button_pressed: q("RibbonButton", "Pressed")?,
                // WindowText, which plain labels draw in, and the QLabel stylesheet colour of
                // the empty Attributes section.
                qt_window_text: q("TitlebarText", "Default")?,
                qt_dimmed: q("DimmedText", "Default")?,
                // Office2016 fills a QPushButton with the palette's Button and frames it in Dark,
                // which styleconfig.xml sets for QAbstractButton; it fills a focused one with the
                // theme helper's MainButton and a hovered one with Button:Hover (a pressed one has
                // focus), and backs a check box indicator with the QCheckBox Window, or
                // RibbonButton:Hover while hovered.
                qt_push_button: role("QAbstractButton", "Button")?,
                qt_push_button_text: role("QAbstractButton", "ButtonText")?,
                qt_push_button_border: role("QAbstractButton", "Dark")?,
                qt_button_disabled: [
                    palette_role("QAbstractButton", "Disabled", "Button")?,
                    palette_role("QAbstractButton", "Disabled", "Dark")?,
                    pixmap("Gray")?,
                ],
                qt_check_background: role("QCheckBox", "Window")?,
                qt_check_disabled: q("CheckedFieldBackground", "Disabled")?,
                qt_radio: [
                    role("QRadioButton", "Text")?,
                    role("QRadioButton", "Window")?,
                    role("QRadioButton", "Highlight")?,
                    role("QRadioButton", "Dark")?,
                    role("QRadioButton", "Light")?,
                    role("QRadioButton", "Midlight")?,
                ],
                // A QMenu panel fills with its Window and frames in Midlight; an active item fills
                // and frames with the theme helper's Item:Hover; text is WindowText.
                qt_menu: role("QMenu", "Window")?,
                qt_menu_hover: q("Item", "Hover")?,
                qt_menu_border: role("QMenu", "Midlight")?,
                qt_menu_text: role("QMenu", "WindowText")?,
                qt_main_button: q("MainButton", "Default")?,
                qt_main_button_hover: q("MainButton", "Hover")?,
                qt_button_hover: q("Button", "Hover")?,
                // A plain QToolButton pressed: Office2016 fills and frames it with Button:Selected.
                qt_button_selected: q("Button", "Selected")?,
                qt_ribbon_hover: q("RibbonButton", "Hover")?,
                qt_link_text: q("LinkText", "Default")?,
                // The command history drawer's sheet: tab text, the checked tab's underline and
                // the hovered tab's fill.
                qt_text_primary: q("Text Primary", "Default")?,
                qt_foreground_inverse: q("Foreground Inverse", "Default")?,
                qt_toggle_hover: q("ToggleButtonBackground", "Hover")?,
                qt_toggle: [
                    q("ToggleButtonBackground", "Default")?,
                    q("ToggleButtonBackground", "Selected")?,
                    q("ToggleButtonBackground", "Pressed")?,
                ],
                qt_toggle_mixed: [
                    q("ToggleButtonMultiValuedBackground", "Default")?,
                    q("ToggleButtonMultiValuedBorder", "Default")?,
                ],
                qt_font_picker: [
                    q("FontFamilyPickerWindowBorder", "Default")?,
                    q("FontFamilyPickerFooterBackground", "Default")?,
                    q("FontFamilyPickerBorder", "Default")?,
                    q("FontFamilyPickerMoreFontsText", "Default")?,
                    q("FontFamilyPickerMoreFontsText", "Hover")?,
                ],
                // Office2016's PE_FrameTabBarBase line: the tab bar's Light, lighter(110).
                tab_base: qt_lighter(&role("QTabBar", "Light")?, 110)?,
                // QAbstractSpinBox's Midlight and Mid fill a hovered and a pressed spin button
                // (Office2016 CC_SpinBox 0x99f0), whose arrow is a standard pixmap.
                qt_spin: [
                    role("QAbstractSpinBox", "Midlight")?,
                    role("QAbstractSpinBox", "Mid")?,
                    pixmap("Black")?,
                ],
                // QSlider's Light, Midlight, Mid, Dark and Shadow: Office2016 CC_Slider (0x11040)
                // fills the handle Light, Midlight hovered, Mid pressed, outlines it Dark and
                // draws the groove line Shadow.
                qt_slider: [
                    role("QSlider", "Light")?,
                    role("QSlider", "Midlight")?,
                    role("QSlider", "Mid")?,
                    role("QSlider", "Dark")?,
                    role("QSlider", "Shadow")?,
                ],
                // Office2016's CE_HeaderSection (0x2e10): Button behind a section and Midlight
                // around it, the theme helper's RibbonButton:Selected while it is sunken.
                qt_header: [
                    role("QHeaderView", "Button")?,
                    role("QHeaderView", "Midlight")?,
                    q("RibbonButton", "Selected")?,
                ],
                // PE_FrameGroupBox (0x2490): Light.
                qt_light: role("QGroupBox", "Light")?,
                // CC_ScrollBar (0x89b0) with QScrollBar's palette: Base behind, Mid around the
                // parts, then Window, Highlight and Shadow on an arrow or the slider, plain,
                // active and active while sunken.
                qt_scroll: [
                    role("QScrollBar", "Base")?,
                    role("QScrollBar", "Mid")?,
                    role("QScrollBar", "Window")?,
                    role("QScrollBar", "Highlight")?,
                    role("QScrollBar", "Shadow")?,
                ],
            },
        );
    }

    // Qtitan dock chrome.
    let base = map(&root.join("QtitanBase.dll"))?;
    let base = qrc::Resources::new(&base).context("QtitanBase.dll")?;
    // ScriptTextEditor sets the submenu icon just before naming its menuAction.
    // It uses a separate unthemed resource with the same stem as the ribbon art.
    let format_icon = b.text.at.get("formatContextMenuAction").and_then(|sites| {
        sites.iter().find_map(|&i| {
            b.text
                .near(i, i.checked_sub(1)?)?
                .strip_prefix(':')
                .filter(|s| s.ends_with(".png"))
        })
    });
    for theme in THEMES {
        if let Some(path) = format_icon {
            b.icons.files.insert(
                format!("ui_icons/{theme}/QtFormatSelection.png"),
                exe.get(path)?.into_owned(),
            );
        }
        for (dir, name) in [
            ("ToggleButtons", "Bold_Default"),
            ("ToggleButtons", "Bold_Selected"),
            ("ToggleButtons", "Italic_Default"),
            ("ToggleButtons", "Italic_Selected"),
            ("FontSelection", "MarketplaceIcon_Default"),
            ("FontSelection", "MarketplaceIcon_Selected"),
        ] {
            let png = exe.get(&format!("/images/{dir}/{theme}/{name}@2x.png"))?;
            b.icons
                .files
                .insert(format!("ui_icons/{theme}/{name}.png"), png.into_owned());
        }
        // Office2016 draws a check box indicator from Roblox's images for its state.
        for name in ["Checked", "Unchecked", "Partiallychecked"] {
            let png = base.get(&format!("/res/RobloxIcons/{theme}/{name}@2x.png"))?;
            b.icons
                .files
                .insert(format!("ui_icons/{theme}/Qt{name}.png"), png.into_owned());
        }
        // Properties section button and the trailing action on its search field.
        for name in ["AddNoBorder", "ClearInput"] {
            let png = exe.get(&format!("/icons/{theme}/Roblox/16/2x/{name}.png"))?;
            b.icons
                .files
                .insert(format!("ui_icons/{theme}/{name}.png"), png.into_owned());
        }
        for name in DOCK_ICONS {
            let png = base.get(&format!("/res/RobloxIcons/{theme}/{name}@2x.png"))?;
            b.icons
                .files
                .insert(format!("ui_icons/{theme}/{name}.png"), png.into_owned());
        }
        // Office2016StylePrivate::drawIndicatorMenuCheckMark uses the enabled
        // Image_MenuCheckMark standard pixmap, tinted like the spin arrow.
        let png = base.get("/res/Base/indicator_menucheckmark-9x9.png")?;
        let mut mark = image::load_from_memory(&png)?.into_rgba8();
        let ink = &themes[theme].qt_spin[2];
        let [_, red, green, blue] = u32::from_str_radix(&ink[1..7], 16)?.to_be_bytes();
        for pixel in mark.pixels_mut() {
            if pixel.0 == [0, 0, 0, 255] {
                pixel.0 = [red, green, blue, 255];
            }
        }
        let mut png = std::io::Cursor::new(Vec::new());
        mark.write_to(&mut png, image::ImageFormat::Png)?;
        b.icons.files.insert(
            format!("ui_icons/{theme}/MenuCheckMark.png"),
            png.into_inner(),
        );
    }
    let docking = map(&root.join("QtitanDocking.dll"))?;
    let docking = qrc::Resources::new(&docking).context("QtitanDocking.dll")?;
    let style = String::from_utf8(
        docking
            .get("/res/VisualStudio2019/styleconfig.xml")?
            .into_owned(),
    )?;
    let style = xml(&style)?;

    // Ribbon.
    let style_sheets = |density| -> Result<Sheets> {
        let mut sheets = Sheets::default();
        for name in [density, "PluginStyles", "GeneralTokens"] {
            sheets
                .add(module(&ribbon, &format!("/Src/Resources/{name}"))?.eval())
                .with_context(|| name)?;
        }
        Ok(sheets)
    };
    let sheets = style_sheets("DensityCompact")?;
    let px = |name: &str| {
        sheets
            .token(name)
            .and_then(|v| sheets.px(&v))
            .with_context(|| format!("ribbon token {name}"))
    };
    let size = |name: &str| {
        sheets
            .token(name)
            .and_then(|v| sheets.size(&v))
            .with_context(|| format!("ribbon token {name}"))
    };
    let rule = |path: &[&str], key: &str| {
        sheets
            .rule(path, key)
            .with_context(|| format!("ribbon rule {path:?} {key}"))
    };
    // SocialPresence exports individual style rules in addition to the ribbon stylesheets.
    let mut social = Sheets::default();
    for component in ["CollaboratorRibbon", "CollaboratorThumbnail"] {
        let path = format!("/SocialPresence/{component}/styles");
        social.rules.push(module(&ribbon, &path)?.eval());
    }
    let social_width = |component: &str, selector: &str| {
        social
            .rule(&[component, selector], "Size")
            .and_then(|v| sheets.size(&v))
            .map(|size| size[0])
            .with_context(|| format!("{component} {selector} width"))
    };
    let definitions = module(&ribbon, "/ControlDefinitions/BuiltInRibbonDefinition")?.tables();
    let mut tabs = Vec::new();
    let mut mezzanines = BTreeMap::new();
    for def in definitions {
        let def = def.borrow();
        let Some(file) =
            text(&def, "Filename").filter(|_| text(&def, "Type").as_deref() == Some("BuiltIn"))
        else {
            continue;
        };
        if MEZZANINES.contains(&file.as_str()) {
            let (name, controls) = b.controls(&ribbon, &format!("/MezzanineControls/{file}"))?;
            mezzanines.insert(name, controls);
        } else if !file.contains("Mezzanine") {
            let path = format!("/TabControls/{file}");
            let (name, controls) = b.controls(&ribbon, &path)?;
            let label = b
                .text
                .key(&format!("Studio.Ribbon.Plugin.Tab_{name}"))
                .unwrap_or(name);
            tabs.push(Tab { label, controls });
        }
    }
    ensure!(
        mezzanines.len() == MEZZANINES.len(),
        "missing ribbon mezzanines"
    );

    // Explorer and Properties.
    let constants = table(&module(&explorer, "/Explorer/Util/Constants")?.eval())
        .context("Explorer constants")?;
    let constant = |key: &str| {
        constants
            .borrow()
            .get(key)
            .and_then(|v| Sheets::default().px(v))
            .with_context(|| format!("Explorer {key}"))
    };
    let search_box = module(&explorer, "/SearchBox/SearchBox.style")?;
    let search = search_box.tables();
    let dropdown = Sheets {
        rules: vec![search_box.eval()],
        ..Sheets::default()
    };
    let dropdown_size = |selector| dropdown.rule(&[".Explorer-SearchBox", selector], "Size");
    let shrink = dropdown_size(">> .Explorer-SearchBox-Dropdown")
        .and_then(|v| args(&v, "UDim2.new"))
        .and_then(|a| match a.get(1)? {
            V::Num(n) => Some((-n) as u32),
            _ => None,
        })
        .context("Explorer dropdown width")?;
    let title = dropdown_size(">> .Explorer-SearchBox-DropdownHeader")
        .and_then(|v| dropdown.size(&v))
        .context("Explorer dropdown title")?[1];
    let mixins = studio_mixins(&explorer)?;
    let pad = mixins
        .rule(&[".X-Pad ::UIPadding"], "PaddingLeft")
        .and_then(|v| mixins.px(&v))
        .context("Explorer dropdown padding")?;
    let top = module(&explorer, "/SearchBox/DropdownItem")?
        .scan_tables(true)
        .iter()
        .find_map(|t| dropdown.px(t.borrow().get("PaddingTop")?))
        .context("Explorer dropdown icon inset")?;
    let list = module(&explorer, "/SearchBox/Dropdown")?;
    // math.min(total, cap), then the item UDim2.new(1, scrolling and -width or 0, 0, row).
    let dropdown_list = list
        .numbers()
        .windows(6)
        .find_map(|n| match n {
            [cap, 1., width, 0., 0., row] if *width < 0. && cap > row => {
                Some([*row as u32, top, *cap as u32, (-width) as u32])
            }
            _ => None,
        })
        .context("Explorer dropdown dimensions")?;
    let empty = list
        .all_calls("UDim2.new")
        .iter()
        .find_map(|v| {
            let [w, h] = dropdown.size(v)?;
            (w == 0 && h > 0 && h != dropdown_list[0]).then_some(h)
        })
        .context("Explorer dropdown placeholder")?;
    let underlays = module(&explorer, "/Underlays/UnderlaysRow.style")?.tables();
    let radius = |tables: &[rbx::Table]| {
        tables
            .iter()
            .find_map(|t| explorer_base.px(t.borrow().get("CornerRadius")?))
            .context("Explorer search radius")
    };
    let brand_stroke = |tables: &[rbx::Table]| {
        tables
            .iter()
            .find_map(|t| {
                let t = t.borrow();
                let V::Num(n) = t.get("Thickness")? else {
                    return None;
                };
                (text(&t, "Color")? == "$RDLSemanticColorActionPrimaryBrandFill").then_some(*n)
            })
            .context("Explorer brand stroke")
    };
    let rename = module(&explorer, "/Components/RenameBox.style")?;
    let rename_rules = rename.tables();
    let inset = rename_rules
        .iter()
        .find_map(|t| {
            let size = args(t.borrow().get("Size")?, "UDim2.new")?;
            match size.as_ref() {
                [_, V::Num(x), _, V::Num(y)] if x == y && *x < 0. => Some(-x / 2.),
                _ => None,
            }
        })
        .context("Explorer rename inner frame")?;
    // The translucent underlay fills: ParentSelected's tint and its hovered overlay.
    let alpha = |color: &str| {
        underlays.iter().find_map(|t| {
            let t = t.borrow();
            let V::Num(n) = t.get("BackgroundTransparency")? else {
                return None;
            };
            (*n > 0. && text(&t, "BackgroundColor3")? == color).then_some(1. - *n)
        })
    };
    let descendant_alpha = alpha("$ExplorerSelected").context("Explorer selection underlay")?;
    let descendant_hover_alpha =
        alpha("$RDLSemanticColorStatesHover").context("Explorer selection hover overlay")?;
    // A collapsed row holding the selection: `.Explorer-SelectedWithin ::UIStroke` on the
    // Border frame, whose UICorner is the last in the rules.
    let within = underlays
        .iter()
        .find_map(|t| {
            let t = t.borrow();
            let (V::Num(w), V::Num(tr)) = (t.get("Thickness")?, t.get("Transparency")?) else {
                return None;
            };
            (text(&t, "Color")? == "$RDLSemanticColorActionPrimaryBrandFill")
                .then_some([*w, 1. - *tr])
        })
        .context("Explorer SelectedWithin stroke")?;
    let hover_within = underlays
        .iter()
        .find_map(|t| {
            let t = t.borrow();
            let V::Num(w) = t.get("Thickness")? else {
                return None;
            };
            (text(&t, "Color")? == "$RDLSemanticColorStatesHover").then_some(*w)
        })
        .context("Explorer HoveredWithin stroke")?;
    let within_radius = underlays
        .iter()
        .rev()
        .find_map(|t| Sheets::default().px(t.borrow().get("CornerRadius")?))
        .context("Explorer Border corner")?;
    let label = |key: &str| {
        b.text
            .key(&format!("Studio.ExplorerLibrary.{key}"))
            .with_context(|| format!("Explorer {key}"))
    };
    let drag = module(&explorer, "/Explorer/Hooks/useDragAndDrop")?;
    let numbers = module(&explorer, "/Explorer/Util/EdgeScrollingNumbers")?;
    let mut edge_scroll = [0; 5];
    for (value, name) in edge_scroll.iter_mut().zip([
        "GradualStartTime",
        "TimeToPeak",
        "BoundaryHeight",
        "SpeedMinimum",
        "SpeedMaximum",
    ]) {
        *value = numbers
            .fast_int(&format!("ExplorerEdgeScrolling{name}"))
            .with_context(|| format!("Explorer edge scrolling {name}"))?;
    }
    let edge_bar = module(&explorer, "/Explorer/Components/GradualEdgeScroll")?
        .all_calls("math.clamp")
        .iter()
        .find_map(|call| match &*args(call, "math.clamp")? {
            [_, V::Num(low), V::Num(high)] => Some([*low as u32, *high as u32]),
            _ => None,
        })
        .context("Explorer edge scroll bar")?;
    let paging = module(&explorer, "/Explorer/Hooks/usePageScrolling")?;
    let page_scroll =
        ["Delay", "Rate"].map(|name| paging.fast_int(&format!("ExplorerPageScroll{name}Ms")));
    let [Some(delay), Some(rate)] = page_scroll else {
        bail!("missing Explorer page scroll timing");
    };
    let search_ms = [
        module(
            &explorer,
            "/Explorer/Networking/createSession/createSessionSearching",
        )?
        .fast_int("ExplorerHostSearchBudgetMs")
        .context("Explorer host search budget")?,
        module(
            &explorer,
            "/Explorer/Guest/InstanceGuestRPCInterface/createGuestSearching",
        )?
        .fast_int("ExplorerGuestSearchBudgetMs")
        .context("Explorer guest search budget")?,
    ];
    let wheel = (
        module(&explorer, "/Explorer/Util/Constants")?.fast_int("ExplorerScrollRate"),
        module(&explorer, "/Explorer/Components/SessionView")?.k_into("ScrollRate"),
    );
    let (Some(scroll_rate), Some(divisor)) = wheel else {
        bail!("missing Explorer wheel rate");
    };
    ensure!(
        disabled_alpha > 0.,
        "missing Explorer-Content-Disabled ImageTransparency"
    );
    ensure!(box_select[1] > 0., "missing Explorer box select style");
    let tip_settings = module(&explorer, "/UI/Hooks/useTooltip/TooltipSettings")?;
    let tip_delay = |which: &str| {
        let flag = format!("DevFrameworkTooltip{which}DelayMs");
        deployed_int(&format!("FInt{flag}"))
            .or_else(|| tip_settings.fast_int(&flag))
            .context(flag)
    };
    let mut tips = Sheets::default();
    let flag = |name| deployed_flag(name).map_or_else(|| explorer_default("Src", name), Ok);
    let tip_builder = flag("ExplorerUseBuilderSans")?;
    let sharp = "ExplorerFixBlurryTextHopefully";
    tips.add(
        module(&explorer, "/Src/Resources/PluginStyles")?.eval_with(&[
            ("ExplorerUseBuilderSans", tip_builder),
            (sharp, flag(sharp)?),
        ]),
    )?;
    let tip_rule = |selector, key| tips.rule(&[".Component-useTooltip", selector], key);
    let padding = |key| {
        tip_rule(">> .X-PadTooltip ::UIPadding", key)
            .and_then(|v| tips.px(&v))
            .context("Explorer tooltip padding")
    };
    let tip_max = tips
        .rule(
            &[
                ".Component-useTooltip",
                ">> .TooltipTextBounds",
                "::UISizeConstraint",
            ],
            "MaxSize",
        )
        .and_then(|v| args(&v, "Vector2.new"))
        .and_then(|v| tips.px(v.first()?))
        .context("Explorer tooltip width")?;
    let tip_line = if tip_builder {
        // PluginStyles reads round(FoundationDark(1).Typography.BodySmall.FontSize).
        let theme = module(&explorer, "/Style/Themes/FoundationDark")?;
        let body = ["Typography", "BodySmall", "FontSize"]
            .into_iter()
            .try_fold(
                theme.call(&theme.eval(), &[V::Num(1.)]).unwrap_or_default(),
                |v, key| table(&v)?.borrow().get(key).cloned(),
            );
        body.and_then(|v| tips.px(&v))
            .context("Explorer BodySmall")? as f64
    } else if let Some(V::Num(line)) = tip_rule(">> .Text-Label", "TextSize") {
        line
    } else {
        bail!("Explorer tooltip text size");
    };
    let mut tooltip_text = BTreeMap::from([
        ("help", label("SyntaxDropdown.SyntaxGuide")?),
        ("searchHistory", label("SearchBar.SearchHistoryTooltip")?),
        ("findPrevious", label("SearchBrowser.SelectPreviousMatch")?),
        ("findNext", label("SearchBrowser.SelectNextMatch")?),
        ("selectAll", label("SearchBrowser.SelectAllMatches")?),
        ("refresh", label("SearchBrowser.RefreshResults")?),
    ]);
    for key in ["OverrideAdded", "OverrideModified"] {
        tooltip_text.insert(
            key,
            b.text
                .key(&format!("Studio.App.RobloxExplorerWidget.{key}"))
                .with_context(|| format!("Explorer {key}"))?,
        );
    }
    for key in [
        "AuroraScript.BadAuthorityMode",
        "ChatMigration.AutoMigrateWarning",
        "ChatMigration.DeprecationWarning",
        "LiveSync.AncestorErrored",
        "LiveSync.CollaboratorSyncing",
        "LiveSync.CollaboratorSyncingDetail",
        "LiveSync.ScriptSyncing",
        "NegateSelection.PartIsNegated",
        "PackageStatus.AutoUpdateDisabled",
        "PackageStatus.UnpublishedChangesUpdateAvailable",
        "PackageStatus.UnpublishedChanges",
        "PackageStatus.UpdateAvailable",
        "PackageStatus.AutoUpdateOn",
        "PackageStatus.AutoUpdateOff",
    ] {
        tooltip_text.insert(key, label(key)?);
    }
    // getAvatarIcon's two lookup tables key on Enum.AccessoryType.* and class name.
    let mut avatar_icons = BTreeMap::new();
    for table in module(&explorer, "/ExplorerNodeRow/getAvatarIcon")?.tables() {
        let table = table.borrow();
        if table.get("Humanoid").is_some() || table.get("Enum.AccessoryType.Shirt").is_some() {
            for (key, value) in &table.fields {
                if let V::Str(name) = value {
                    avatar_icons.insert(key.to_string(), name.to_string());
                }
            }
        }
    }
    ensure!(
        avatar_icons.contains_key("Humanoid")
            && avatar_icons.contains_key("Enum.AccessoryType.Shirt"),
        "Explorer avatar icon tables"
    );
    // ClassIconTint.getClassIconTint keeps the hue and substitutes S and V for Light, Dark.
    let mut folder_tint = Vec::new();
    module(&explorer, "/ExplorerNodeRow/ClassIconTint")?.visit_calls(false, |name, args| {
        if name == "Color3.fromHSV"
            && let [_, V::Num(s), V::Num(v)] = args
        {
            folder_tint.push([*s, *v]);
        }
    });
    let explorer_ui = Explorer {
        stream: b
            .text
            .key("Studio.ExplorerPlugin.ContextMenu.stream")
            .context("Explorer stream action")?,
        folder_tint: folder_tint
            .try_into()
            .map_err(|_| anyhow::anyhow!("Explorer folder tints"))?,
        avatar_icons,
        syntax,
        syntax_header: label("SyntaxDropdown.SuggestedFilters")?,
        tips: tooltip_text,
        tip_delay: [tip_delay("Show")?, tip_delay("Hide")?],
        tip_padding: [padding("PaddingLeft")?, padding("PaddingTop")?],
        tip_border: tip_rule(".Role-Tooltip", "BorderSizePixel")
            .and_then(|v| tips.px(&v))
            .context("Explorer tooltip border")?,
        tip_builder,
        tip_line,
        tip_max,
        guide_url: syntax_module
            .string_after("ExplorerSyntaxGuideUrl")
            .context("Explorer syntax guide")?,
        drag_threshold: module(&explorer, "/Explorer/Hooks/useWatchForClickOrDrag")?
            .fast_int("ExplorerDragThresholdPixels")
            .context("Explorer drag threshold")?,
        drop_edge: drag
            .fast_int("ExplorerInBetweenThresholdPixels")
            .context("Explorer drop edge")?,
        hover_ms: drag
            .fast_int("ExplorerAutoExpandHoverThresholdMs")
            .context("Explorer hover delay")?,
        edge_scroll,
        edge_bar,
        page_scroll: [delay, rate],
        search_ms,
        wheel: [scroll_rate.into(), divisor],
        box_select,
        icon: constant("iconSize")?,
        field: constant("fieldSize")?,
        guide: constant("indentLineWidth")?,
        border: constant("searchHeaderBottomBorderWidth")?,
        bar: constant("sessionViewScrollBarWidth")?,
        bar_pad: constant("sessionViewScrollBarPadding")?,
        radius: radius(&search)?,
        search_side: explorer_base
            .rule(&[".Explorer-SidePadS ::UIPadding"], "PaddingLeft")
            .and_then(|v| explorer_base.px(&v))
            .context("Explorer search side padding")?,
        search_gap: row_spacing(&mixins)?,
        name_gap: module(&explorer, "/Util/calculateExplorerNodeWidth")?
            .k_into("leftOfName")
            .context("Explorer name gap")?,
        rename_box: [
            -first_offset(&rename).context("Explorer rename background")?[0],
            inset,
            f64::from(radius(&rename_rules)?),
            brand_stroke(&rename_rules)?,
        ],
        override_width: first_offset(&module(&explorer, "/AllFields/PackageOverrideStatus")?)
            .context("Explorer package override frame")?[0],
        dropdown_box: [shrink, pad, title, empty],
        dropdown_list,
        result_radius: radius(&module(&explorer, "/SearchBox/SearchBrowserButton")?.tables())?,
        focus: brand_stroke(&search)?,
        descendant_alpha,
        descendant_hover_alpha,
        within,
        within_radius,
        hover_within,
        disabled_alpha,
        one: label("SearchBrowser.ResultCountSingular")?,
        many: label("SearchBrowser.ResultCountPlural_v2_1")?,
        history_title: label("HistoryDropdown.TitleText")?,
        history_empty: label("HistoryDropdown.PlaceholderText")?,
        increment: label("SettingsDropdown.IncrementNames_v2")?,
        expand: label("SettingsDropdown.ExpandHierarchy_v2")?,
    };
    let dock = |scripts: &BTreeMap<String, Vec<u8>>| -> Result<(Size, Size)> {
        let tables = module(scripts, "/Src/MainPlugin")?.tables();
        let info = tables
            .iter()
            .find(|t| {
                t.borrow().get("InitialDockState").is_some() && t.borrow().get("MinSize").is_some()
            })
            .context("no dock widget info")?;
        let info = info.borrow();
        let size = |key| {
            info.get(key)
                .and_then(|v| Sheets::default().size(v))
                .context(key)
        };
        Ok((size("Size")?, size("MinSize")?))
    };
    let (explorer_dock_size, explorer_dock_min) = dock(&explorer).context("Explorer dock")?;
    let (properties_dock_size, properties_dock_min) =
        dock(&properties).context("Properties dock")?;
    let properties_categories = module(
        &properties,
        "/PropertiesTabsContextProvider/createGeneralFilter",
    )?
    .tables()
    .into_iter()
    .map(|t| {
        t.borrow()
            .fields
            .iter()
            .map(|f| f.0.to_string())
            .collect::<Vec<_>>()
    })
    .find(|keys| keys.iter().any(|k| k == "Appearance") && keys.iter().any(|k| k == "Attributes"))
    .context("no Properties category order")?;
    let visual = module(&properties, "/Properties/Util/getVisualValues")?.tables();
    let property_size = |key| -> Result<u32> {
        let token = visual
            .iter()
            .find_map(|t| match t.borrow().get(key)? {
                V::Path(path) => path.strip_prefix("Size.").map(str::to_owned),
                _ => None,
            })
            .context("Properties size token")?;
        tokens
            .lines()
            .find_map(|line| {
                let (k, v) = line.trim().split_once(" = ")?;
                (k == token)
                    .then_some(v)?
                    .split_whitespace()
                    .next()?
                    .parse()
                    .ok()
            })
            .context(token)
    };
    let label = |key: &str| b.text.key(key).with_context(|| key.to_owned());
    // The AddNewAttributeDialog type table starts with the three primitive Luau types.
    let start = b
        .text
        .refs
        .windows(4)
        .position(|w| {
            w.iter()
                .map(|r| r.1)
                .eq(["string", "boolean", "number", "UDim"])
        })
        .context("Studio attribute type table")?;
    let end = (start..)
        .map_while(|i| b.text.near(start, i))
        .position(|name| name == "Instance")
        .context("Instance attribute")?;
    let attribute_types = b.text.refs[start..=start + end]
        .iter()
        .map(|r| r.1.to_owned())
        .collect();
    let mut labels = BTreeMap::new();
    for key in [
        "Studio.App.Properties.AddAttribute",
        "Studio.App.Properties.MultipleTypes",
        "Studio.App.Properties.NoAttributeAdded",
        "Studio.App.Properties.NoTagsAdded",
        "Studio.App.AddAttributeDialog.AttributeName",
        "Studio.App.AddAttributeDialog.AttributeType",
        "Studio.App.AddAttributeDialog.AttributeAlreadyExists",
        "Studio.App.AddAttributeDialog.AttributeCantStartWithRBX",
        "Studio.App.AddAttributeDialog.ContainsIllegalCharacter",
        "Studio.App.AttributeRenameDialog.AttributeAlphanumberic",
        "Studio.App.AttributeRenameDialog.AttributeContainsIllegalCharacters",
        "Studio.App.AttributeRenameDialog.AttributeLengthAndSuggestion2",
        "Studio.App.AttributeRenameDialog.AttributeNameAlreadyExists",
        "Studio.App.AttributeRenameDialog.AttributeNameCantBeEmpty",
        "Studio.App.AttributeRenameDialog.AttributeNameCantStartWithRBX",
        "Studio.App.AttributeRenameDialog.AttributeNameExceeds1",
        "Studio.App.AttributeRenameDialog.AttributeTryDifferentName",
        "Studio.Common.Action.OK",
        "Studio.Common.Action.Rename",
        "Studio.Common.Action.Save",
        "Studio.Common.Action.Delete",
        "Studio.Common.Action.Reset",
        "Studio.Common.Action.Close",
        "Studio.Common.Action.Value",
        "Studio.App.SplineEditor.Envelope",
        "Studio.App.SplineEditor.Time",
        "Studio.App.RobloxRibbonMainWindow.Color",
        "Studio.App.PopupImagePicker.Url",
        "Studio.App.PopupImagePicker.Search",
        "Studio.App.ImagePickerWidget.AddImageElps",
        "Studio.App.AddImageDialog.ChooseImageUpload",
        "Studio.App.AddImageDialog.Image",
        "Studio.App.AddImageDialog.ChooseFile",
        "Studio.App.AddImageDialog.Name",
        "Studio.SurfaceAppearancePropertyItem.SurfaceSlot.All",
        "Studio.SurfaceAppearancePropertyItem.SurfaceSlot.Invalid",
        "Studio.FontSelection.Action.CopyID",
        "Studio.FontSelection.AddMoreFonts",
        "Studio.IndividuallyRoundedCorners.CornerRadiusWarning",
        "Studio.FontSelection.FontWeightStatus.Procedural",
        "Studio.FontSelection.FontWeightStatus.Unavailable",
        "Studio.App.PropertyItems.MaterialOverride.None",
        "Studio.ParticleSystem.Tooltip.FlipbookLayout.IncompatibleTexture",
        "Studio.RobloxPropertiesWidget.WorkspaceAuthorityModeDepProperty",
        "Studio.DistributedScripts.AddBehaviorBindingPopup.NoBehaviorBindingsCreated",
        "Studio.DistributedScripts.NoBehaviorBindingsLabelItem.NoBehaviorsFound",
        "Studio.Common.Action.Create",
        "Studio.App.AddImageDialog.ImageFileRequired",
        "Studio.App.AddImageDialog.FileDoesNotExist",
        "Studio.Common.Action.Cancel",
        "Studio.App.Property.SelectColor",
        "Studio.App.InstanceSelectionEditor.ClearValue",
        "Studio.App.RobloxRibbonMainWindow.ColorActionAsToolTooltip",
        "Studio.PropertiesLibrary.InstanceRef.Selecting",
        "Studio.RobloxPropertiesWidget.AddTagPopup.LineEditText",
        "Studio.RobloxPropertiesWidget.AddTagPopup.CreateTagFmt1",
        "Studio.RobloxPropertiesWidget.AddTagPopup.NoTagsCreated",
        "Studio.RobloxPropertiesWidget.Color3Picker.HexLabel",
        // The only English swatch label different from BrickColor.Name (0x3427cec).
        "Studio.App.RobloxCustomWidgets.BrickColor361",
        "Studio.App.RobloxCustomWidgets.MoreColors",
        "Studio.App.PropertyItems.LoadStringEnbledWarning",
        "Studio.Common.Action.Copy",
        "Studio.App.RBXMainWindow.GoToReferenceObject",
        "Studio.App.RBXMainWindow.ChooseReferenceObject",
        "Studio.App.ResetModifiedProperty1",
    ] {
        let name = key.trim_end_matches(".Label").rsplit('.').next().unwrap();
        labels.insert(name.to_owned(), label(key)?);
    }
    labels.insert(
        "GradientTime".into(),
        label("Studio.App.GradientEditor.Time")?,
    );
    for style in ["Bold", "Italic"] {
        let key = format!("Studio.App.Properties.Button.FontFamily.{style}.ToolTip");
        labels.insert(style.to_owned(), label(&key)?);
    }
    let mut capabilities = Vec::new();
    labels.insert(
        "BehaviorSearch".into(),
        label("Studio.DistributedScripts.AddBehaviorBindingPopup.LineEditText")?,
    );
    for &(_, key) in &b.text.refs {
        let Some(name) = key.strip_prefix("Studio.CapabilitiesPropertyItem.Capability.") else {
            continue;
        };
        // The tooltip keys retain two old names (0x7c092a4, 0x7c09406).
        let name = match name {
            "AssetRequire" => "LoadUnownedAsset",
            "Avatar" => "AvatarAppearance",
            _ => name,
        };
        if !labels.contains_key(name) {
            capabilities.push(name.to_owned());
            labels.insert(name.to_owned(), label(key)?);
        }
    }
    // CapabilitiesPropertyItem (0x7c07892) puts both script flags before the alphabetic list.
    let rank = |name: &str| match name {
        "RunClientScript" => 0,
        "RunServerScript" => 1,
        _ => 2,
    };
    capabilities.sort_unstable_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
    let mut families = BTreeMap::new();
    let mut font_weights = BTreeMap::new();
    for entry in entries {
        if let Some(path) = entry.path.strip_prefix("content/fonts/families/")
            && path.ends_with(".json")
        {
            let family: serde_json::Value =
                serde_json::from_slice(&fs::read(root.join(&entry.path))?)?;
            if let Some(name) = family["name"].as_str() {
                let uri = format!("rbxasset://fonts/families/{path}");
                // FontWeightsModel (0x7e65193) lists the normal faces only.
                // A face's display name is independent of its numeric weight.
                let weights: Vec<_> = family["faces"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|face| face["style"] == "normal")
                    .filter_map(|face| {
                        let weight = u16::try_from(face["weight"].as_u64()?).ok()?;
                        Some((weight, face["name"].as_str()?.to_owned()))
                    })
                    .collect();
                if !weights.is_empty() {
                    font_weights.insert(uri.clone(), weights);
                }
                families.insert(uri, name.to_owned());
            }
        }
    }
    let qt = fs::read(root.join("Qt5Widgets.dll"))?;
    // SP_LineEditClearButton: QCommonStyle adds both pixmaps to the same icon.
    let widgets = qrc::Resources::new(&qt)?;
    for size in [16, 32] {
        let file = format!("cleartext-{size}.png");
        let path = format!("/qt-project.org/styles/commonstyle/images/{file}");
        b.icons
            .files
            .insert(format!("ui_icons/{file}"), widgets.get(&path)?.into_owned());
    }
    drop(widgets);
    // Qt::OpenHandCursor and ClosedHandCursor, which SystemCursors/OpenHand and ClosedHand name.
    let platform = fs::read(root.join("Plugins/Qt5/platforms/qwindows.dll"))?;
    let platform = qrc::Resources::new(&platform)?;
    for (hand, size) in ["openhand", "closedhand"]
        .into_iter()
        .flat_map(|hand| [32, 48, 64].map(|size| (hand, size)))
    {
        let file = format!("{hand}cursor_{size}.png");
        let path = format!("/qt-project.org/windows/cursors/images/{file}");
        b.icons.files.insert(
            format!("ui_icons/{file}"),
            platform.get(&path)?.into_owned(),
        );
    }
    // RobloxStudioBeta finds QColorDialog's "&HTML:" label to rename it. In Qt5Widgets.dll the
    // dialog's retranslateStrings literals run up to that label; its picking text and window
    // title are the strings stored after it.
    let literals = qrc::literals(&qt)?;
    let html = literals
        .iter()
        .position(|l| l.1 == "&HTML:")
        .filter(|&i| i >= 11)
        .context("QColorDialog labels")?;
    let at = qt
        .windows(7)
        .position(|w| w == b"&HTML:\0")
        .context("QColorDialog strings")?;
    let mut after = qt[at + 7..]
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned());
    let (cursor, title) = (after.next(), after.next());
    let (Some(cursor), Some(title)) = (cursor, title) else {
        anyhow::bail!("QColorDialog title");
    };
    ensure!(
        cursor.contains("%1") && cursor.contains("%2"),
        "QColorDialog cursor text"
    );
    let mut qcolor = vec![title];
    qcolor.extend(literals[html - 11..=html].iter().map(|l| l.1.to_owned()));
    qcolor.push(cursor);
    // colorPickerPopup fills its bottom row from the palette's remainder, then walks a static
    // table of BrickColor numbers through the first rip-relative pointer its constructor takes
    // after naming itself.
    let popup = b
        .text
        .at
        .get("colorPickerPopup")
        .context("colorPickerPopup")?;
    let pe = pelite::pe64::PeFile::from_bytes(host)?;
    let brick_row = popup
        .iter()
        .filter_map(|&k| {
            let base = b.text.refs[k].0;
            Some((
                base,
                pelite::pe64::Pe::derva_slice::<u8>(pe, base, 0x400).ok()?,
            ))
        })
        .flat_map(|(base, code)| {
            (0..=code.len() - 7)
                .filter(|&i| {
                    code[i] & 0xfb == 0x48 && code[i + 1] == 0x8d && code[i + 2] & 0xc7 == 5
                })
                .map(move |i| qrc::rel(code, i, base, 7))
        })
        .find_map(|at| {
            let words = pelite::pe64::Pe::derva_slice::<i32>(pe, at, 16).ok()?;
            let row: Vec<u16> = words
                .iter()
                .map_while(|&n| u16::try_from(n).ok().filter(|n| (1..=1032).contains(n)))
                .collect();
            (row.len() >= 8).then_some(row)
        })
        .context("BrickColor popup row")?;
    // RobloxPropertiesWidget sorts categories by a weight table where unlisted ones weigh 1000.
    // Its inline literals follow the Next Gen filter's order; those it addresses by lea, the run
    // of adjacent category literals holding Tags and Attributes, weigh more, in code order.
    let refs = &b.text.refs;
    let category = |s: &str| {
        b.text
            .english(&format!("Studio.RobloxPropertiesWidget.Category.{s}"))
    };
    let weighted = refs
        .chunk_by(|a, c| category(a.1) && category(c.1) && c.0.wrapping_sub(a.0) < 0x80)
        .find(|run| {
            ["Tags", "Attributes"]
                .iter()
                .all(|n| run.iter().any(|r| r.1 == *n))
        })
        .context("Properties category weights")?;
    let properties_categories: Vec<String> = properties_categories
        .into_iter()
        .take_while(|c| weighted.iter().all(|r| r.1 != c.as_str()))
        .chain(weighted.iter().map(|r| r.1.to_owned()))
        .collect();
    // The category builder, the weight table's caller that names no section, creates the
    // categories it names collapsed.
    let unwind = pelite::pe64::Pe::exception(pe)?.image();
    let function = |rva: u32| {
        let f = &unwind[unwind
            .partition_point(|f| f.BeginAddress <= rva)
            .checked_sub(1)?];
        (rva < f.EndAddress).then_some(f)
    };
    let weigh = function(weighted[0].0)
        .context("category weight table")?
        .BeginAddress;
    let collapsed_categories = qrc::code(pe)
        .flat_map(|(base, code)| {
            (0..code.len().saturating_sub(4))
                .filter(move |&i| code[i] == 0xe8 && qrc::rel(code, i, base, 5) == weigh)
                .map(move |i| base + i as u32)
        })
        .filter_map(function)
        .map(|f| {
            let names = refs
                .iter()
                .filter(|r| (f.BeginAddress..f.EndAddress).contains(&r.0));
            names.map(|r| r.1.to_owned()).collect::<Vec<_>>()
        })
        .find(|names| {
            !names.is_empty()
                && names
                    .iter()
                    .all(|n| weighted.iter().all(|r| r.1 != n.as_str()))
        })
        .context("Properties category builder")?;
    // The label function pairs each category literal with its Category key; keep the labels
    // that differ from the name.
    let category_labels = refs
        .windows(2)
        .filter_map(|w| {
            let text = (w[1]
                .1
                .strip_prefix("Studio.RobloxPropertiesWidget.Category."))
            .and_then(|_| b.text.key(w[1].1))?;
            (!w[0].1.starts_with("Studio.") && w[1].0 - w[0].0 < 0x40 && text != w[0].1)
                .then(|| (w[0].1.to_owned(), text))
        })
        .collect();
    let reflection = fs::read_to_string(root.join("ReflectionMetadata.xml"))?;
    let reflection = xml(&reflection)?;
    // DoublePropertyItem (ctor 0x7be9f50) copies its member's ReflectionMetadata UIMinimum and
    // UIMaximum; createEditor (0x7bea1d0) gives a range a slider instead of the spin box.
    fn metadata_value<'a>(n: roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
        let props = n.children().find(|c| c.has_tag_name("Properties"))?;
        props
            .children()
            .find(|c| c.attribute("name") == Some(name))?
            .text()
    }
    fn metadata_items<'a, 'i>(
        n: roxmltree::Node<'a, 'i>,
        class: &'static str,
    ) -> impl Iterator<Item = roxmltree::Node<'a, 'i>> {
        n.children()
            .filter(move |c| c.attribute("class") == Some(class))
    }
    let mut ranged = BTreeMap::new();
    let mut order = BTreeMap::new();
    let mut editing_disabled = Vec::new();
    let mut property_docs = BTreeMap::new();
    for class in reflection.root_element().descendants() {
        for m in metadata_items(class, "ReflectionMetadataProperties")
            .flat_map(|p| metadata_items(p, "ReflectionMetadataMember"))
        {
            let (Some(c), Some(n)) = (metadata_value(class, "Name"), metadata_value(m, "Name"))
            else {
                continue;
            };
            if let Some(text) = metadata_value(m, "Description") {
                property_docs.insert(format!("{c}.{n}"), property_description(text));
            }
            if metadata_value(m, "EditingDisabled") == Some("true") {
                editing_disabled.push((c.to_owned(), n.to_owned()));
            }
            if let Some(place) = metadata_value(m, "PropertyOrder") {
                order.insert(format!("{c}.{n}"), place.trim().parse()?);
            }
            let bound = |k| metadata_value(m, k).and_then(|v| v.trim().parse::<f64>().ok());
            if let (Some(lo), Some(hi)) = (bound("UIMinimum"), bound("UIMaximum"))
                && lo != hi
            {
                let range = UiRange {
                    min: lo,
                    max: hi,
                    ticks: bound("UINumTicks").unwrap_or(20.),
                    square: metadata_value(m, "SliderScaling") == Some("Square"),
                };
                ranged.insert(format!("{c}.{n}"), range);
            }
        }
    }
    let properties = Properties {
        ranged,
        order,
        editing_disabled,
        category_labels,
        collapsed_categories,
        qcolor,
        brick_row,
        capabilities,
        families,
        font_weights,
        attribute_types,
        labels,
        row_height: property_size("MinHeight")?,
        count: label("Studio.App.RobloxPropertiesWidget.ItemCount1")?,
        named_count: label("Studio.App.RobloxPropertiesWidget.ItemsCount3")?,
        class_count: label("Studio.App.RobloxPropertiesWidget.ItemsCount2")?,
    };

    // MainPlugin sets density and label visibility independently. The caption
    // boxes come from the Foundation hook and share their width with the style.
    let variants = module(&ribbon, "/Hooks/useRibbonButtonVariants")?;
    let (captions, limits) = (
        variants.calls("UDim2.fromOffset"),
        variants.calls("Vector2.new"),
    );
    let token = |name| -> Result<u32> {
        Ok(assignment(&tokens, name)?
            .split_whitespace()
            .next()
            .context("size")?
            .parse()?)
    };
    let toolbar = |sheet: &Sheets, compact: bool| -> Result<[Toolbar; 2]> {
        let size = |name: &str| {
            sheet
                .token(name)
                .and_then(|v| sheet.size(&v))
                .with_context(|| name.to_owned())
        };
        let px = |name: &str| {
            sheet
                .token(name)
                .and_then(|v| sheet.px(&v))
                .with_context(|| name.to_owned())
        };
        let width = size("RibbonButtonWithLabelsLargeMaxSize")?[0];
        let caption = captions
            .iter()
            .filter_map(|v| sheet.size(v))
            .find(|s| s[0] == width)
            .context("RibbonButton caption")?;
        // Under RibbonTextLengthImprovements the caption is auto-x between that
        // size and the hook's next limit for the same density.
        let caption_max = limits
            .iter()
            .filter_map(|v| sheet.size(v))
            .skip_while(|s| *s != caption)
            .nth(1)
            .context("RibbonButton caption limit")?[0];
        let variant = |mode: &str| -> Result<Toolbar> {
            Ok(Toolbar {
                button: size("RibbonButtonWithoutLabelsLargeMaxSize")?,
                caption,
                caption_max,
                label_size: px("RibbonButtonLabelTextSize")?,
                height: size(&format!("Scroller{mode}Size"))?[1],
                pad: [
                    px(&format!("RibbonContents{mode}LeftPadding"))?,
                    px(&format!("RibbonContents{mode}RightPadding"))?,
                ],
                gap: px(&format!("RibbonContents{mode}Padding"))?,
                divider: size(&format!("LargeSeparator{mode}"))?,
                divider_pad: px(&format!("Divider{mode}Padding"))?,
                // useSplitButtonVariants: size-300-400 when compact, else
                // size-400-400 inside padding-x-xxsmall.
                arrow: if compact {
                    [token("Size_300")?, 0]
                } else {
                    [token("Size_400")?, token("XXSmall")?]
                },
                row_pad: sheet
                    .rule(
                        &[".Role-Row", ".ConvertibleToColumn", "::UIPadding"],
                        "PaddingLeft",
                    )
                    .and_then(|v| sheet.px(&v))
                    .context("ConvertibleToColumn padding")?,
            })
        };
        Ok([variant("WithLabels")?, variant("WithoutLabels")?])
    };
    let compact = toolbar(&sheets, true)?;
    let regular = toolbar(&style_sheets("DensityDefault")?, false)?;
    let ribbon_text = |key: &str| {
        b.text
            .key(&format!("Studio.Ribbon.{key}"))
            .with_context(|| key.to_owned())
    };
    let base_menu = entries
        .iter()
        .find(|e| {
            e.path
                .ends_with("/Foundation/Components/BaseMenu/BaseMenu.lua")
        })
        .context("Foundation BaseMenu")?;
    let base_menu = root.join(&base_menu.path);
    let hover = fs::read_to_string(base_menu.with_file_name("useSubmenuHover.lua"))?;
    let base_menu = fs::read_to_string(base_menu)?;
    // Ribbon/Src/Components/SystemMenuItem uses Foundation's XSmall variant.
    let type_size = |variant: &str| -> Result<u32> {
        let (_, body) = tokens
            .split_once(&format!("{variant} = {{"))
            .context("Foundation text variant")?;
        Ok(assignment(body, "FontSize")?
            .split_whitespace()
            .next()
            .context("Foundation font size")?
            .parse()?)
    };
    let delay = |key| -> Result<u32> {
        let token = assignment(&hover, key)?.rsplit('.').next().unwrap();
        Ok((assignment(&tokens, token)?.parse::<f64>()? * 1000.).round() as u32)
    };
    let fast_int = |path, key| -> Result<u32> {
        module(&ribbon, path)?
            .calls("game:DefineFastInt")
            .iter()
            .find_map(|call| {
                let args = args(call, "DefineFastInt")?;
                match &*args {
                    [_, V::Str(name), V::Num(ms)] if &**name == key => Some(*ms as u32),
                    _ => None,
                }
            })
            .with_context(|| format!("{path} {key}"))
    };
    let widget = |path| -> Result<Size> {
        module(&ribbon, path)?
            .calls("Vector2.new")
            .iter()
            .find_map(|call| {
                let args = args(call, "Vector2.new")?;
                match &*args {
                    [V::Num(w), V::Num(h)] => Some([*w as u32, *h as u32]),
                    _ => None,
                }
            })
            .with_context(|| format!("widget size {path}"))
    };
    let row_height = |view: &rbx::Chunk| {
        view.tables()
            .iter()
            .find_map(|t| match t.borrow().get("RowHeight") {
                Some(V::Num(n)) => Some(*n as u32),
                _ => None,
            })
    };
    let manage = module(&ribbon, "/ManageTabs/ManageTabsView")?;
    let tools = module(&ribbon, "/AddTools/AddToolsView")?;
    let tools_mixins = studio_mixins(&ribbon)?;
    let input = module(
        &ribbon,
        "/DeveloperFramework/UI/Components/TextInput/styles",
    )?;
    let tab_limit = |path| -> Result<usize> {
        module(&ribbon, path)?
            .all_calls("string.sub")
            .iter()
            .find_map(|call| match &*args(call, "string.sub")? {
                [_, V::Num(1.), V::Num(limit)] => Some(*limit as usize),
                _ => None,
            })
            .with_context(|| format!("{path} tab length limit"))
    };
    let (registered, storage_of) = host_settings(host)?;
    let static_int =
        |key: &str| deployed_int(&format!("FInt{key}")).or_else(|| registered.get(key).copied());
    let nonzero = |key: &str| static_int(key).filter(|&n| n != 0);
    for key in [
        "ActivityFeedBDISFetchSensitivity",
        "ActivityFeedBDISMinEvents",
        "ActivityFeedEndpointFetchCount",
        "LoginPageRequestTimeoutSeconds",
        "QuickOpenHistoryCount",
        "StudioTeamCreateConflictDelaySec",
        "StudioTeamCreateConflictRetryCount",
    ] {
        if let Some(n) = static_int(key) {
            plugin_metrics.insert(key.into(), n.into());
        }
    }
    let max_snippet = "FindReplaceAllSoftMaxStringLength";
    if let Some(n) = static_int(max_snippet) {
        plugin_metrics.insert(max_snippet.into(), n.into());
    }
    // ViewSelector/Main reads these dynamic integers with game:GetFastInt.
    let axis_color = |key: &'static str| {
        deployed_int(&format!("DFInt{key}"))
            .or_else(|| registered.get(key).copied())
            .context(key)
    };
    let flag_icons = flag_icons(host, &b.text.refs, &storage_of)?;
    let place_icon = match place_icon(host, &b.text.refs, &storage_of, b.icons.exe)? {
        Some(name) => b.icons.host(name)?,
        None => None,
    };
    // CommonStyle::pixelMetric looks up QTabBar for ordinary docking tabs,
    // reserving DockDocumentAreaTabBar for the document strip.
    let tab_space = |class| {
        ["TabBarTabHSpace", "TabBarTabVSpace"].map(|name| {
            metric(&office_style, Some(class), name)
                .or_else(|_| metric(&office_style, None, name))
                .ok()
        })
    };
    let metrics = Metrics {
        mezzanine_h: rule(&[".Role-Mezzanine"], "Size")
            .and_then(|v| sheets.size(&v).context("size"))?[1],
        mezzanine_pad: px("MezzaninePadding")?,
        tab_size: rule(&[".Component-RibbonTab", "::UISizeConstraint"], "MinSize")
            .and_then(|v| sheets.size(&v).context("size"))?,
        tab_gap: px("RibbonTabsSpacing")?,
        tab_overflow: [
            px("RibbonTabsContainerSpacing")?,
            size("TabGradientSize")?[0],
        ],
        tab_text_size: rule(&[".Component-RibbonTab"], "TextSize")
            .and_then(|v| sheets.px(&v).context("px"))?,
        tool_size: size("RibbonButtonSmallMaxSize")?,
        ribbon_gap: px("RibbonContentsWithLabelsPadding")?,
        small_divider_size: size("SmallSeparator")?,
        title_size: px("TitleTextFontSize")?,
        text_size: px("ContentTextFontSize")?,
        spinbox_size: [
            size("SpinboxDefaultSize")?,
            size("SpinboxShortSize")?,
            size("SpinboxWithIconSize")?,
        ],
        spinbox_button: rule(
            &[".Component-RibbonSpinboxController", "> TextButton"],
            "Size",
        )
        .and_then(|v| sheets.size(&v).context("spinbox button"))?,
        spinbox_pad: [px("GlobalSpace25")?, px("GlobalSpace50")?],
        spinbox_ranges: spinbox_ranges(host, &b.text)?,
        test_mode_size: rule(&[".Component-RibbonSelectInput"], "Size")
            .and_then(|v| sheets.size(&v).context("size"))?,
        select_pad: [
            rule(
                &[".Component-RibbonSelectInput", "::UIPadding"],
                "PaddingLeft",
            )
            .and_then(|v| sheets.px(&v).context("px"))?,
            rule(
                &[".Component-RibbonSelectInput", "::UIPadding"],
                "PaddingRight",
            )
            .and_then(|v| sheets.px(&v).context("px"))?,
        ],
        icon_size: size("IconLarge")?[0],
        small_icon_size: size("IconSmall")?[0],
        avatar_size: size("AvatarXS")?[0],
        social: [
            px("GlobalSpace50")?,
            px("GlobalSpace100")?,
            px("FontSize50")?,
            px("FontSize75")?,
            social_width(".Component-CollaboratorThumbnail", "> ImageLabel")?,
            social_width(".Component-CollaboratorThumbnail", "> #ActivityRing")?,
            px("BorderMedium")?,
            social_width(".Component-CollaboratorRibbon", ">> .ThumbnailOverlap")?,
        ],
        corner_radius: px("TabCornerRadius")?,
        menu_pad: px("MenuPadding")?,
        menu_item_pad: [
            px("MenuItemPaddingHorizontal")?,
            px("MenuItemPaddingVertical")?,
        ],
        menu_spacing: [px("ColumnSpacingDefault")?, px("MenuItemSpacing")?],
        splitter_w: metric(&style, None, "SplitterWidth")?,
        dock_button_icon: metric(&office_style, None, "ButtonIconSize")?,
        dock_title_button_size: metric(&office_style, Some("DockTitleBar"), "TitleBarButtonSize")
            .ok(),
        dock_title_margin: metric(&office_style, Some("DockTitleBar"), "DockWidgetTitleMargin")?,
        dock_font_points: registered.get("DockPanelsFontSize").copied(),
        dock_tab_space: tab_space("QTabBar"),
        document_tab_space: tab_space("DockDocumentAreaTabBar"),
        document_font_points: registered.get("DocumentPanelTitleFontSize").copied(),
        selector_axes: [
            axis_color("rbxRed")?,
            axis_color("rbxGreen")?,
            axis_color("rbxBlue")?,
        ],
        max_dock_count: registered.get("StudioMaxDockCount").copied(),
        tab_drag_tolerance: nonzero("TabDragTolerance"),
        menu_bar_spacing: metric(&style, Some("QMenuBar"), "MenuBarItemSpacing")?,
        scrollbar_w: metric(&style, None, "ScrollBarExtent")?,
        explorer_row_h: constant("explorerRowHeight")?,
        explorer_indent_w: constant("indentWidth")?,
        explorer_search_h: constant("searchBarHeight")?,
        explorer_search_pad: constant("searchBarPadding")?,
        explorer_dock_size,
        explorer_dock_min,
        properties_dock_size,
        properties_dock_min,
    };

    // SystemMenu's MainPlugin builds separate arrays for a place and StartPage.
    let system = plugin("/SystemMenu.rbxm")?;
    let defs = module(&system, "/Src/MainPlugin")?.tables();
    let mut menus: Vec<_> = defs
        .iter()
        .filter(|def| {
            def.borrow()
                .items
                .first()
                .and_then(table)
                .is_some_and(|t| t.borrow().get("TitleKey").is_some())
        })
        .collect();
    menus.sort_by_key(|def| def.borrow().items.len());
    let [start_defs, place_defs] = menus.as_slice() else {
        bail!("expected StartPage and place system menus")
    };
    let build_menus = |definitions: &rbx::Table, start: bool| -> Result<Vec<Item>> {
        let xml_source = fs::read_to_string(root.join(if start {
            "StartPageSystemMenu.xml"
        } else {
            "SystemMenu.xml"
        }))?;
        let menu_xml = xml(&xml_source)?;
        let names = menu_xml
            .descendants()
            .filter(|n| n.has_tag_name("Action"))
            .filter_map(|n| n.attribute("name"))
            .map(|s| (action_id(s), s))
            .collect();
        let mut menu_bar = Vec::new();
        for def in &definitions.borrow().items {
            let t = table(def).context("system menu")?;
            let t = t.borrow();
            let id = text(&t, "Id").context("menu id")?;
            let call = t
                .get("Items")
                .and_then(|v| args(v, "require"))
                .context("menu module")?;
            let [V::Path(path)] = &*call else {
                bail!("system menu path {id}")
            };
            let name = path.rsplit('.').next().unwrap();
            let folder = if start && id != "AppMenu" {
                "StartPage/"
            } else {
                ""
            };
            let suffix = format!("/SystemMenuControls/{folder}{name}");
            let data = module(&system, &suffix)?.eval();
            let mut menu = Item {
                // SystemMenuItem uses Definition.Id as the child of the widget URI.
                uri: Some(id.clone()),
                items: b.menu(&data, &names)?,
                ..Item::default()
            };
            if id == "AppMenu" {
                menu.action = Some(id);
            } else {
                let key = text(&t, "TitleKey").context("menu title key")?;
                menu.label = b
                    .text
                    .key(&key)
                    .with_context(|| format!("system menu title {key}"))?;
            }
            menu_bar.push(menu);
        }
        Ok(menu_bar)
    };
    let menu_bar = build_menus(place_defs, false)?;
    let start_menu = build_menus(start_defs, true)?;
    let plugin_actions = {
        fn controls<'a>(c: &'a [Control], out: &mut Vec<&'a str>) {
            for c in c {
                out.extend(c.action.as_deref());
                controls(&c.children, out);
            }
        }
        fn items<'a>(i: &'a [Option<Item>], out: &mut Vec<&'a str>) {
            for i in i.iter().flatten() {
                out.extend(i.uri.as_deref());
                items(&i.items, out);
            }
        }
        let mut keys = Vec::new();
        tabs.iter().for_each(|t| controls(&t.controls, &mut keys));
        mezzanines.values().for_each(|m| controls(m, &mut keys));
        menu_bar.iter().for_each(|m| items(&m.items, &mut keys));
        plugin_actions(&plugins, keys.into_iter())
    };
    // The returned array precedes conditional table.insert calls for
    // internal test templates and experimental permissions. The navigation
    // rail draws NavIcon, a BuilderIcons enum member, instead of the images.
    let pages = module(&start_page, "/Foundation/Components/Pages")?.eval();
    let names = module(&start_page, "/BuilderIcons/BuilderIcons/Icon")?.eval();
    let names = table(&names).context("BuilderIcons Icon enum")?;
    let names = names.borrow();
    // getReachStatusBadgePresentation checks the package's IconName values.
    // These differ from the glyph names in the installed BuilderIcons font.
    let start_icon_names = names
        .fields
        .iter()
        .filter_map(|(_, v)| match v {
            V::Str(name) => Some(name.to_string()),
            _ => None,
        })
        .collect();
    let mut start_pages = Vec::new();
    for page in items(Some(&pages)) {
        let page = table(&page).context("StartPage navigation entry")?;
        let entry = page.borrow();
        let field = |key| text(&entry, key).with_context(|| format!("StartPage {key}"));
        let nav = match entry.get("NavIcon") {
            Some(V::Path(path)) => path.rsplit('.').next().and_then(|n| text(&names, n)),
            _ => None,
        };
        start_pages.push([
            field("TextKey")?,
            field("Icon")?,
            field("ActiveIcon")?,
            nav.unwrap_or_default(),
        ]);
    }
    // Resolve only guards used by the installed controls and system menus.
    let mut keys: std::collections::BTreeSet<_> =
        flag_icons.iter().map(|[flag, ..]| flag.as_str()).collect();
    let mut controls: Vec<_> = tabs
        .iter()
        .flat_map(|t| &t.controls)
        .chain(mezzanines.values().flatten())
        .collect();
    while let Some(c) = controls.pop() {
        controls.extend(&c.children);
        if let (Some(id), Some(icon)) = (&c.action, &c.icon)
            && icon != "Placeholder"
        {
            action_art.entry(id.clone()).or_insert_with(|| icon.clone());
        }
        for [id, _, icon] in &c.choices {
            action_art
                .entry(format!("BuilderTools/Insert/{id}"))
                .or_insert_with(|| icon.clone());
        }
        keys.extend(
            c.when
                .iter()
                .chain(&c.unless)
                .map(|key| key.trim_start_matches('!')),
        );
    }
    let mut menus: Vec<_> = menu_bar.iter().collect();
    while let Some(item) = menus.pop() {
        menus.extend(item.items.iter().flatten());
        keys.extend(item.when.iter().map(|key| key.trim_start_matches('!')));
        if let (Some(uri), Some(name)) = (&item.uri, &item.action)
            && !action_art.contains_key(uri)
        {
            // Scripting commands reference their icon immediately before
            // the text/tooltip pair. QAction registrations put it after.
            let icon = if let Some(cmd) = name.strip_suffix("_ScriptingCmd") {
                let key = format!("Studio.App.ScriptingCmd.{cmd}");
                b.text.at.get(key.as_str()).and_then(|refs| {
                    refs.iter().find_map(|&i| {
                        b.text
                            .near(i, i.checked_sub(1)?)
                            .filter(|s| s.starts_with("Ribbon"))
                    })
                })
            } else {
                b.text.entry(name).and_then(|(_, icon)| icon)
            };
            if let Some(icon) = icon
                && let Some(asset) = b.icons.host(icon)?
            {
                action_art.insert(uri.clone(), asset);
            }
        }
    }
    // SystemMenuItem's scroll limit and UpdateStatus's button visibility.
    keys.extend([
        "RibbonSystemMenuMaxHeight",
        "StudioUpdateStatusV2",
        "StudioDoNotShowUpdateInProgressButton2",
        "StudioDoNotShowUpdateFailedButton2",
    ]);
    // Some guards are declared by a plugin's startup script or shared
    // flag module, outside the table that uses them.
    let validation = plugin("/AssetQualityValidation.rbxm").ok();
    let mut flags = BTreeMap::new();
    for (path, source) in ribbon
        .iter()
        .chain(system.iter())
        .chain(validation.iter().flat_map(|v| v.iter()))
    {
        let token = b"DefineFastFlag";
        if path.contains("/Packages/") || !source.windows(token.len()).any(|s| s == token) {
            continue;
        }
        for call in rbx::load(source)?.all_calls("game:DefineFastFlag") {
            if let V::Call(_, args) = call
                && let [_, V::Str(key), V::Bool(value)] = &*args
                && keys.contains(&**key)
            {
                flags.insert(key.to_string(), *value);
            }
        }
    }
    // TextureGenerator/Bin/defineLuaFlags also gates the Art Style section,
    // which has no standalone SystemMenu action.
    let texture_flags = [
        "EnableTextureGenerator2",
        "TextureGeneratorArtStyle",
        "TextureGeneratorLoadingBarAnimation",
    ];
    keys.extend([
        "EnableAudioActions2",
        "EnableAudioActionFindPlaying",
        "EnableAudioActionInsert",
        "EnableAudioActionInsertFrom",
        "EnableAudioActionMainVolume",
        "EnableAudioActionMigrateSounds",
        "EnableAudioActionSelect",
        "EnableAudioActionStopPlaying",
        "EnableAudioActionWireUp",
        "AudioPlayerEditorEnabledLua",
        "DebugAudioPlayerEditorShowTabs",
    ]);
    keys.extend(texture_flags);
    keys.insert("EnableMaterialGenerator");
    keys.insert("EnableLoadModule");
    keys.insert("DeveloperStorybookFoundationRedesign");
    if deployed_flag("DeveloperStorybookFoundationRedesign") == Some(true) {
        for config in [local, studio] {
            if let Some(map) = config.as_object() {
                keys.extend(
                    map.keys()
                        .filter(|k| k.starts_with("FFlagFoundation"))
                        .map(|k| &k[5..]),
                );
            }
        }
    }
    keys.insert("ActivityHistoryCompactUI");
    keys.insert("AvatarChatMicCameraCouple");
    keys.insert("CAP1481Warning2");
    keys.insert("EnableAnnotationsEditor_Dev");
    keys.insert("DocumentPanelTitleFontToBuilderSans");
    keys.insert("DockPanelsFontToBuilderSans");
    keys.insert("DevFrameworkRemoveStyledDialog");
    keys.insert("DraftsWidgetMigrateStyledDialog");
    keys.insert("InternalAvatarToolsMigrateStyledDialog");
    keys.insert("FixSocialPresenceDropdown");
    keys.insert("RemoveQuestionnaireFromGameSettings");
    keys.insert("RibbonTextLengthImprovements");
    keys.insert("StudioFriendToConnection");
    keys.insert("GameSettingsAddIARCErrorMessaging");
    keys.insert("GameSettingsCollaborationDesign");
    keys.insert("GameSettingsExperienceGuidelines");
    keys.insert("GameSettingsFixMoreLayoutIssues2");
    keys.insert("GameSettingsSduiCommunicationPage");
    keys.insert("GameSettingsSduiGameDetails");
    keys.insert("ExperienceSettingsApiServicesGameToExp");
    keys.insert("GameSettingsGameToExperience");
    keys.insert("GameSettingsEditableApiRemoveIdVerification");
    keys.insert("PublishPlaceAsAudiencesReplacement");
    keys.insert("PublishPlaceAsGameToExperience2");
    keys.insert("PublishPlaceAsRemoveCreator");
    keys.insert("PublishPlaceAsRemoveDescription");
    keys.insert("PublishPlaceAsRemoveDevices");
    keys.insert("StudioUsePublishInProgressScreen2");
    // PageController picks PageNavigationRail over the legacy PageMenu.
    keys.insert("LuaStartPageNavigationRail2");
    keys.insert("IsLuobuBuild");
    keys.insert("LuaStartPageRefreshRecentsOnRegistryUpdate3");
    keys.insert("EnableKnowledgeTutorials2");
    keys.insert("AssistantBuildParityRetryAfterTransientError");
    keys.insert("AssistantChatFollowBottomThreshold");
    keys.insert("AssistantDisableBranching");
    keys.insert("AssistantFeedbackView");
    keys.insert("AssistantHidePinForBuild");
    keys.insert("AssistantRestoreMostRecentThread");
    keys.insert("AssistantEnableRestoreMostRecentThreadForBuildParityUX");
    keys.insert("AssistantRetryMessageLoadWithSmallerLimit");
    keys.insert("AssistantPinForBuildUI");
    keys.insert("AssistantDisableVersionTag");
    keys.insert("AssistantUntitledChatPlaceholder");
    keys.insert("AssistantUseLLMErrorDetail");
    keys.insert("KnowledgeTutorialsAvoidHanging");
    keys.insert("FoundationNavigationRailPixelSnap");
    keys.insert("LuaStartPageGroupSelectorAlignment");
    keys.insert("LuaStartPageBuildSealBadgeIcon");
    keys.insert("MCPContentNormalization");
    keys.insert("EnableFooter");
    keys.insert("MCPClientCountAsASetting");
    keys.insert("StudioAssistantPermissionsXSmallControls");
    // HomePage gives the TutorialBanner slot to PublishEligibilityBanner.
    keys.insert("LuaStartPagePublishEligibilityBanner");
    // Pages adds Background agents; McpPermissionsPage puts PillTabs over McpServerTab.
    keys.insert("StudioStartPageMcpPermissions");
    keys.insert("StudioStartPageMcpServerTab");
    let mut local_flags = BTreeMap::new();
    // HomePage slices Recents and Templates to getFIntLuaStartPageHomeCarouselMaxCount().
    let carousel_key = "FIntLuaStartPageHomeCarouselMaxCount";
    let start_carousel = deployed_int(carousel_key)
        .or_else(|| {
            let flag = module(
                &start_page,
                "/SharedFlags/getFIntLuaStartPageHomeCarouselMaxCount",
            );
            flag.ok()?
                .calls("game:DefineFastInt")
                .iter()
                .find_map(|call| match &*args(call, "DefineFastInt")? {
                    [_, _, V::Num(n)] => Some(*n as u32),
                    _ => None,
                })
        })
        .context(carousel_key)?;
    // GetKnowledgeFeedsResponse's validateThumbnail prefixes a relative thumbnail url with this.
    let start_feed_assets = module(&start_page, "/Models/GetKnowledgeFeedsResponse")?
        .strings()
        .find(|s| s.starts_with("https://"))
        .context("knowledge feed asset host")?
        .to_owned();
    let start_mcp_docs = module(&start_page, "/SharedFlags/getFStringMCPDocsUrl")?
        .string_after("MCPDocsUrl")
        .context("MCPDocsUrl default")?;
    let mut start = start_page::extract(&start_page, root, &shared)?;
    let link = "FStringLuaStartPageOSDeprecationLink";
    if let Some(url) = local[link].as_str().or_else(|| studio[link].as_str()) {
        start.start_os_link = url.to_owned();
    }
    for key in keys {
        // isControlEnabledFromFlags returns the negation bit when the
        // GetFastFlag lookup fails, equivalent to a false base value.
        if let Some(value) = registered.get(key) {
            flags.insert(key.to_owned(), *value != 0);
        } else {
            flags.entry(key.to_owned()).or_default();
        }
        if let Some(value) = deployed_flag(key) {
            local_flags.insert(key.to_owned(), value);
        }
    }
    // getText('Plugin', key) is the common scope; other scopes keep their name.
    // McpServerTab's getExternalText('Studio', 'Assistant', 'McpSetup', key) keeps McpSetup.
    let mut start_text = BTreeMap::new();
    for (key, value) in &b.text.english {
        let Some(name) = key.strip_prefix("Studio.StartPage.").or_else(|| {
            key.strip_prefix("Studio.Assistant.")
                .filter(|name| name.starts_with("McpSetup."))
        }) else {
            continue;
        };
        if value.is_empty() {
            continue;
        }
        match name.strip_prefix("Plugin.") {
            Some(name) => {
                start_text.insert(name.to_owned(), value.clone());
            }
            None => {
                start_text
                    .entry(name.to_owned())
                    .or_insert_with(|| value.clone());
            }
        }
    }
    // ContextMenuActionList inserts categories and sometimes a standalone
    // submenu. Nested categories belong only to their enclosing submenu.
    let mut explorer_menu: Vec<Vec<ExplorerEntry>> = Vec::new();
    let mut menu = ExplorerMenu {
        text: &b.text,
        actions: module(&explorer, "/ContextMenu/ContextMenuActionList")?,
        plugins: explorer
            .iter()
            .filter_map(|(path, src)| {
                let (_, name) = path.rsplit_once("/SharedPluginConstants/plugins/")?;
                Some((
                    name.to_ascii_uppercase(),
                    table(&rbx::load(src).ok()?.eval())?,
                ))
            })
            .collect(),
        flags: BTreeMap::new(),
    };
    let groups = menu.actions.tables();
    let mut nested = std::collections::HashSet::new();
    for group in &groups {
        for child in submenu_groups(group) {
            nested.insert(child.as_ptr());
        }
        for item in &group.borrow().items {
            if let V::Tab(t) = item
                && t.borrow().get("key").is_some()
            {
                nested.insert(t.as_ptr());
            }
        }
    }
    for group in groups {
        if nested.contains(&group.as_ptr()) {
            continue;
        }
        let mut conditions = group.borrow().when.clone();
        for condition in &mut conditions {
            let name = condition.trim_start_matches('!');
            if !name.starts_with("GetEngineFeature/") {
                let path = format!("/Src/Flags/getFFlag{name}");
                if let Some(id) =
                    module(&explorer, &path)?.string_after("DEPRECATED_createGetSafeFFlag")
                {
                    *condition = condition.replace(name, &id);
                }
            }
        }
        let entries: Vec<_> = if group.borrow().get("key").is_some() {
            menu.entry(&V::Tab(group)).into_iter().collect()
        } else {
            group
                .borrow()
                .items
                .iter()
                .filter_map(|v| menu.entry(v))
                .collect()
        };
        if !entries.is_empty() {
            if !conditions.is_empty() {
                menu.flags
                    .insert(explorer_menu.len().to_string(), conditions);
            }
            explorer_menu.push(entries);
        }
    }

    let explorer_flags = menu.flags;
    // Explorer class order.
    // compareDatum applies to every sibling list, not just the service roots.
    let order = module(&explorer, "/Explorer/Util/compareDatum")?
        .tables()
        .into_iter()
        .find(|t| t.borrow().get("Workspace").is_some())
        .context("Explorer order")?;
    let order = order.borrow();
    let mut explorer_order = BTreeMap::new();
    let mut explorer_hidden = Vec::new();
    let favorites: serde_json::Value = serde_json::from_slice(
        &exe.get("/Features/DataModelEditing/InsertObject/StudioFavorites.json")?,
    )?;
    b.icons
        .host_sized("More", ["16", "24", "32"])?
        .context("Insert Object settings icon")?;
    let mut insert = Insert {
        layout: insertion::layout(host, &b.text)?,
        multiple_selection: b
            .text
            .key("Studio.App.InsertObject.MultipleSelectionError")
            .context("insert selection error")?,
        select: b
            .text
            .key("Studio.App.InsertObjectWidget.SelectInsertedObject")
            .context("insert selection")?,
        recommended: b
            .text
            .key("Studio.App.InsertObjectWidget.ShowRecommendedOnly")
            .context("insert recommendations")?,
        unpreferred: b
            .text
            .key("Studio.App.InsertObjectWidget.UnpreferredObjectTooltip")
            .context("unpreferred object tooltip")?,
        preferred_parent: BTreeMap::new(),
        descriptions: BTreeMap::new(),
        hint: b
            .text
            .key("Studio.App.InsertObject.SearchObject1")
            .context("insert search")?,
        frequent: b
            .text
            .key("Studio.App.InsertObjectCategory.FavoritesCategory")
            .context("insert favorites")?,
        no_results: b
            .text
            .key("Studio.App.InsertObjectWidget.NoResultsFound")
            .context("insert results")?,
        favorites: serde_json::from_value(favorites["Favorites"].clone())?,
        categories: BTreeMap::new(),
    };
    for props in reflection
        .descendants()
        .filter(|n| n.attribute("class") == Some("ReflectionMetadataClass"))
        .filter_map(|n| n.children().find(|c| c.has_tag_name("Properties")))
    {
        let field = |name| {
            props
                .children()
                .find(|n| n.attribute("name") == Some(name))
                .and_then(|n| n.text())
        };
        let Some(name) = field("Name") else { continue };
        if field("Insertable") != Some("false")
            && field("Browsable") != Some("false")
            && field("Deprecated") != Some("true")
            && (field("ClassCategory").is_some()
                || field("Insertable") == Some("true")
                || insert.favorites.values().flatten().any(|n| n == name))
        {
            let category = field("ClassCategory").unwrap_or("Uncategorized");
            if let Some(parent) = field("PreferredParent") {
                insert
                    .preferred_parent
                    .insert(name.to_owned(), parent.to_owned());
            }
            let key = format!(
                "Studio.App.InsertObjectCategory.{}",
                category.replace(' ', "")
            );
            let label = b.text.key(&key).unwrap_or_else(|| category.to_owned());
            insert
                .categories
                .entry(label)
                .or_default()
                .push(name.to_owned());
        }
        if field("ExplorerOrder").is_some() || order.get(name).is_some() {
            if field("ServiceVisibility") == Some("2")
                || matches!(
                    name,
                    "CoreGui"
                        | "CorePackages"
                        | "PluginDebugService"
                        | "PluginGuiService"
                        | "RobloxPluginGuiService"
                )
            {
                explorer_hidden.push(name.to_owned());
            }
            let priority = match order.get(name) {
                Some(V::Num(n)) => *n as i32,
                _ => i32::MAX,
            };
            explorer_order.insert(name.into(), priority);
        }
    }

    for classes in insert.categories.values_mut() {
        classes.sort();
    }

    let font = |face: &str| -> Result<String> {
        let path = format!("content/fonts/{face}.otf");
        ensure!(
            entries
                .iter()
                .any(|e| e.path == path && e.decision == Decision::Keep),
            "{path} is not bundled"
        );
        Ok(path)
    };
    let icons = entries
        .iter()
        .find(|e| {
            e.path
                .ends_with("/BuilderIcons/Font/BuilderIcons-Regular.ttf")
                && e.decision == Decision::Keep
        })
        .context("BuilderIcons font")?;
    let bytes = fs::read(root.join(&icons.path))?;
    let face = ttf_parser::Face::parse(&bytes, 0).context("BuilderIcons face")?;
    let glyphs = menu_glyphs(&face).context("missing BuilderIcons menu glyphs")?;
    // SystemMenuItem's XSmall Utility IconButton and BaseMenuItem's
    // check/chevron all draw at Size_400 with the emphasis foreground.
    let menu_icon = token("Size_400")?;
    let mut menu_art_names = BTreeMap::new();
    for (name, &glyph) in &glyphs {
        let asset = format!("BuilderIcon_{}", name.replace('-', "_"));
        for theme in THEMES {
            b.icons.files.insert(
                format!("ui_icons/{theme}/{asset}.png"),
                menu_art(&face, glyph, menu_icon * 2, &themes[theme].emphasis)?,
            );
        }
        menu_art_names.insert(name.clone(), asset);
    }
    let mut ui = UI_FONTS
        .iter()
        .map(|f| font(f))
        .collect::<Result<Vec<_>>>()?;
    // Qt draws weight 600 with StudioFonts' SemiBold face; the engine's fonts have none.
    let semibold = "ui_fonts/BuilderSans-SemiBold.otf";
    b.icons.files.insert(
        semibold.into(),
        fs::read(root.join("StudioFonts/BuilderSans-SemiBold.otf"))?,
    );
    ui.push(semibold.into());
    ui.push(icons.path.clone());
    let picker = plugin("/MaterialPicker.rbxm")?;
    let mut material_colors = BTreeMap::new();
    for t in module(
        &picker,
        "/MaterialFrameworkDeprecated/Util/getMaterialColor",
    )?
    .tables()
    {
        for (k, v) in &t.borrow().fields {
            if let Some(base) = k.strip_prefix("Enum.Material.")
                && let Some(channels) = args(v, "Color3.fromRGB")
                && let [V::Num(r), V::Num(g), V::Num(b)] = &*channels
            {
                material_colors.insert(base.to_owned(), hex(*r as u8, *g as u8, *b as u8, 255));
            }
        }
    }
    ensure!(!material_colors.is_empty(), "missing material colors");
    let manager = plugin("/MaterialManager.rbxm")?;
    let mut material_categories = BTreeMap::new();
    for t in module(&manager, "/Constants/getMaterialPath")?.tables() {
        for (k, v) in &t.borrow().fields {
            if let Some(base) = k.strip_prefix("Enum.Material.")
                && let V::Tab(path) = v
            {
                let path = path.borrow();
                let labels = path
                    .items
                    .iter()
                    .filter_map(|v| match v {
                        V::Str(s) => Some(&**s),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                ensure!(
                    !labels.is_empty() && labels.len() == path.items.len(),
                    "invalid material path for {base}"
                );
                material_categories.insert(base.to_owned(), labels.join("/"));
            }
        }
    }
    ensure!(
        !material_categories.is_empty(),
        "missing material categories"
    );
    let mut material_defaults = BTreeMap::new();
    // Category defaults are independent of membership (Stone defaults to
    // Slate even though Slate is filed under Rock).
    for root in module(&manager, "/Constants/getCategoryDefault")?.tables() {
        for (group, value) in &root.borrow().fields {
            if let V::Tab(categories) = value {
                for (label, value) in &categories.borrow().fields {
                    if let V::Path(value) = value
                        && let Some(base) = value.strip_prefix("Enum.Material.")
                    {
                        material_defaults.insert(format!("{group}/{label}"), base.to_owned());
                    }
                }
            }
        }
    }
    ensure!(!material_defaults.is_empty(), "missing category defaults");
    let mut unsupported_materials = Vec::new();
    for table in module(&manager, "/Constants/getSupportedMaterials")?.tables() {
        for (key, value) in &table.borrow().fields {
            if let V::Bool(false) = value
                && let Some(base) = key.strip_prefix("Enum.Material.")
            {
                unsupported_materials.push(base.to_owned());
            }
        }
    }
    let generator = plugin("/MaterialGenerator.rbxm")?;
    let texture = plugin("/TextureGenerator.rbxm")?;
    let viewer = plugin("/TextureViewer.rbxm")?;
    let mut swatches = Default::default();
    let framework_colors = foundation_raw(&colors_lua);
    let shared_colors = foundation_raw(&tokens);
    let mut material_text = BTreeMap::new();
    for (scripts, name) in [
        (&picker, "MaterialPicker"),
        (&manager, "MaterialManager"),
        (&generator, "MaterialGenerator"),
        (&texture, "TextureGenerator"),
        (&viewer, "TextureViewer"),
    ] {
        let source = scripts
            .get(&format!("{name}/Src/Resources/Localization/SourceStrings"))
            .with_context(|| format!("{name} SourceStrings"))?;
        for row in serde_json::from_slice::<Vec<serde_json::Value>>(source)? {
            if let (Some(key), Some(text)) = (
                row["key"].as_str().and_then(|k| k.strip_prefix("Studio.")),
                row["values"]["en-us"].as_str().or(row["source"].as_str()),
            ) {
                material_text.insert(key.to_owned(), text.to_owned());
            }
        }
    }
    let mut generator_materials = Vec::new();
    for t in module(&generator, "/Src/Util/SupportedMaterials")?.tables() {
        for item in &t.borrow().items {
            if let V::Path(path) = item
                && let Some(base) = path.strip_prefix("Enum.Material.")
            {
                generator_materials.push(base.to_owned());
            }
        }
    }
    ensure!(
        !generator_materials.is_empty(),
        "missing supported materials"
    );
    let avatar_metrics = avatar::extract(root, &avatar, &mut b.icons.files)?;
    let command_limits = ["NumberOfFavoritesLimit", "FavoritesCommandSizeLimit"].map(nonzero);
    let mut errors: Vec<String> = Vec::new();
    macro_rules! try_step {
        ($expr:expr) => {
            match (|| -> Result<_> { Ok($expr) })() {
                Ok(v) => Some(v),
                Err(e) => {
                    errors.push(format!("{e:#}"));
                    None
                }
            }
        };
    }
    let ui_editor_v = try_step!(ui_editor(plugin("/UIEditor.rbxm")?.as_ref())?);
    let tour_v =
        try_step!(tour::extract(plugin("/Tutorials.rbxm")?.as_ref()).context("Tutorials.rbxm")?);
    let knowledge_v = try_step!(
        tour::knowledge(
            plugin("/KnowledgeTutorials.rbxm")?.as_ref(),
            &shared,
            deployed_int("FIntKnowledgeTutorialsAssetScanMaxMs"),
        )
        .context("KnowledgeTutorials.rbxm")?
    );
    let assistant_text_v = try_step!({
        let scripts = plugin("/Assistant.rbxm")?;
        let mut labels = plugin_labels(&scripts, "Assistant")?;
        labels.retain(|key, _| {
            matches!(
                key.split('.').next(),
                Some(
                    "Plugin"
                        | "AssistantMode"
                        | "ThreadsMenu"
                        | "ChatHistory"
                        | "CreditMetering"
                        | "InputArea"
                        | "ErrorMessage"
                        | "FeedbackView"
                        | "FileSearch"
                        | "FromHistory"
                        | "GameTree"
                        | "GenerationIndicator"
                        | "GrepSearch"
                        | "HttpGet"
                        | "Image"
                        | "InspectInstance"
                        | "MessageActions"
                        | "SettingsDialog"
                        | "Summarized"
                        | "Thinking"
                        | "ToolConfirmation"
                        | "ToolContent"
                )
            ) || key == "Common.ErrorModerated"
        });
        if let V::Str(version) = module(&scripts, ASSISTANT_VERSION)?.eval() {
            labels.insert("Version".into(), version.to_string());
        }
        let key = "FStringAssistantUntitledChatPlaceholderText";
        let untitled = local[key]
            .as_str()
            .or_else(|| studio[key].as_str())
            .unwrap_or("Untitled Chat");
        labels.insert("UntitledChatPlaceholder".into(), untitled.into());
        labels
    });
    let dialog_v =
        try_step!(dialog::extract(plugin("/Dialog.rbxm")?.as_ref(), &tokens).context("Dialog")?);
    let prompts = try_step!(dialog::prompts(
        plugin("/Dialog.rbxm")?.as_ref(),
        &shared,
        deployed_flag("DevFrameworkSupportExternalLoc").unwrap_or(false),
    )?);
    let command_paste_v = try_step!({
        let enabled = deployed_flag("StudioCommandBarPasteWarning")
            .unwrap_or_else(|| registered.get("StudioCommandBarPasteWarning") == Some(&1));
        if enabled {
            let level = |key: &'static str| static_int(key).map(|n| n.clamp(1, 3)).context(key);
            Some(dialog::command_paste(
                plugin("/Dialog.rbxm")?.as_ref(),
                deployed_flag("StudioCommandBarPasteWarningDialog").unwrap_or(false),
                level("StudioCommandBarPasteWarningGuardLevel")?,
                level("StudioCommandBarPasteWarningPhraseLevel")?,
            )?)
        } else {
            None
        }
    });
    let legacy_chat_v = try_step!(
        dialog::legacy_chat(plugin("/LegacyChatDeprecation.rbxm")?.as_ref())
            .context("LegacyChatDeprecation.rbxm")?
    );
    let cancellable_dialog_v = try_step!(
        cancellable_dialog::extract(plugin("/CancellableDialog.rbxm")?.as_ref(),)
            .context("CancellableDialog.rbxm")?
    );
    let message_box_v = try_step!(message_box::extract(host, &b.text).context("message_box")?);
    let rui_dialog_v =
        try_step!(message_box::rui(host, &b.text, &mut b.icons).context("rui_dialog")?);
    let studio_settings_v = try_step!(
        studio_settings::extract(host, &b.text, &mut b.icons).context("studio_settings")?
    );
    let foundation_v = try_step!(foundation_tags::extract(root).context("foundation_tags")?);
    let importer_v = try_step!(asset_import::extract(root, entries).context("asset_import")?);
    let exporter_v =
        try_step!(asset_import::export_strings(root, entries).context("asset_export")?);
    let asset_config_v = try_step!(asset_config::extract(root, entries).context("asset config")?);
    let localization_v = try_step!(localization::extract(root, entries).context("localization")?);
    let selector_faces_v = try_step!(
        selector_faces(plugin("/ViewSelector.rbxm")?.as_ref()).context("ViewSelector.rbxm")?
    );
    let ribbon_name_limit_v =
        try_step!(tab_limit("/Hooks/useTabController").context("useTabController")?);
    let ribbon_filename_limit_v = try_step!(
        tab_limit("/Util/generateCustomTabIdentifier").context("generateCustomTabIdentifier")?
    );
    let ribbon_menu_max_height_v = try_step!(
        module(&ribbon, "/SystemMenu/SystemMenuItem")
            .context("SystemMenuItem")?
            .optional_integer("maxHeight")
            .map(|h| h as u32)
    );
    if !errors.is_empty() {
        bail!(
            "{} ui_spec extraction error(s):\n  - {}",
            errors.len(),
            errors.join("\n  - ")
        );
    }
    let mut spec = UiSpec {
        avatar_strings: b
            .text
            .english
            .iter()
            .filter_map(|(key, text)| {
                Some((
                    key.strip_prefix("Studio.AvatarSettings.")?.to_owned(),
                    text.clone(),
                ))
            })
            .collect(),
        avatar_metrics,
        generator_materials,
        material_text,
        manager_colors: framework::colors(
            &manager,
            "MaterialManager/Src/Resources/MakeTheme",
            &framework_colors,
            &shared_colors,
            Some(&mut swatches),
        )?,
        texture_colors: framework::colors(
            &texture,
            "TextureGenerator/Src/Resources/MakeTheme",
            &framework_colors,
            &shared_colors,
            None,
        )?,
        material_style: {
            let mut style = BTreeMap::new();
            let cap = module(
                &texture,
                "/Flags/getFIntTextureGeneratorMaxConcurrentGenerations",
            )?;
            let limit = deployed_int("FIntTextureGeneratorMaxConcurrentGenerations")
                .or_else(|| cap.fast_int("TextureGeneratorMaxConcurrentGenerations"))
                .context("TextureGeneratorMaxConcurrentGenerations")?;
            style.insert("Texture.MaxConcurrentGenerations".into(), limit.into());
            for (prefix, scripts, suffix, section) in [
                (
                    "",
                    &manager,
                    "MaterialManager/Src/Resources/MakeTheme",
                    "MaterialBrowser",
                ),
                (
                    "State.",
                    &manager,
                    "MaterialManager/Src/Reducers/MaterialBrowserReducer",
                    "MaterialBrowserLayout",
                ),
                (
                    "Generator.",
                    &generator,
                    "MaterialGenerator/Src/Resources/Theme",
                    "Editor",
                ),
                (
                    "Generator.",
                    &generator,
                    "MaterialGenerator/Src/Util/Constants",
                    "SUPPORTED_MATERIALS",
                ),
                (
                    "Grid.",
                    &generator,
                    "MaterialGrid/style",
                    "GridItemLabelPadding",
                ),
                (
                    "Texture.",
                    &texture,
                    "TextureGenerator/Src/Resources/Theme",
                    "PreviewArea",
                ),
                (
                    "Viewer.",
                    &viewer,
                    "TextureViewer/Src/Resources/MakeTheme",
                    "TextureTable",
                ),
            ] {
                let found = framework::style(scripts, suffix, section)?;
                style.extend(found.into_iter().map(|(k, v)| (format!("{prefix}{k}"), v)));
            }
            // MainPlugin takes both dimensions from Util/Constants after the loader creates the dock.
            let dock = docks_map
                .get_mut("MaterialGenerator")
                .context("MaterialGenerator dock")?;
            for (key, target) in [
                ("Generator.PLUGIN_SIZE", &mut dock.size),
                ("Generator.PLUGIN_MIN_SIZE", &mut dock.min),
            ] {
                let size: [f64; 2] = serde::Deserialize::deserialize(style.get(key).context(key)?)?;
                *target = size.map(|n| n as u32);
            }
            // MaterialGenerator/Util/getSampleCount falls back to GENERATION_SAMPLES at zero.
            if let Some(n) = deployed_int("FIntMaterialGeneratorSampleCount").filter(|&n| n > 0) {
                style.insert("Generator.GENERATION_SAMPLES".into(), n.into());
            }
            for key in [
                "MaterialBrowser.MaterialEditorWidth",
                "State.MaterialTileSize",
                "Generator.Editor.PreviewHeight",
                "Generator.EDITOR_WIDTH",
                "Generator.INSTANCE_NAME_MAX_LENGTH",
                "Grid.GridItemSize",
                "Texture.PreviewArea.GenerateButtonSize",
                "Viewer.TextureTable.RowHeight",
            ] {
                ensure!(style.contains_key(key), "material style {key}");
            }
            style
        },
        material_colors,
        material_categories,
        material_defaults,
        unsupported_materials,
        ui_editor: ui_editor_v.unwrap(),
        tour: tour_v.unwrap(),
        knowledge: knowledge_v.unwrap(),
        assistant_text: assistant_text_v.unwrap(),
        // AssistantUI/Flags defines both limits with a fallback of five.
        assistant_limits: [
            deployed_int("FIntAssistantPersistenceThreadLoadLimit").unwrap_or(5),
            deployed_int("FIntAssistantPersistenceMessageLoadLimit").unwrap_or(5),
        ],
        dialog: dialog_v.unwrap(),
        dialog_prompts: prompts.unwrap(),
        command_paste: command_paste_v.unwrap(),
        legacy_chat: legacy_chat_v.unwrap(),
        cancellable_dialog: cancellable_dialog_v.unwrap(),
        message_box: message_box_v.unwrap(),
        rui_dialog: rui_dialog_v.unwrap(),
        beta_features: beta_features::extract(host, &b.text, &storage_of, &mut b.icons)
            .context("beta_features")?,
        studio_settings: studio_settings_v.unwrap(),
        schema: 1,
        cloud_text,
        foundation: foundation_v.unwrap(),
        quick_open: quick_open::extract(
            host,
            &map(&root.join("Qt5Gui.dll"))?,
            &b.text,
            &mut b.icons,
        )
        .context("quick_open")?,
        desktop: [
            "AutoSaveDialog.OpenRobloxFile",
            "PlaceManager.SaveChangesTo1",
            "RobloxStudioVerbs.InsertOpenFile",
            "RobloxStudioVerbs.InsertOpenModel",
            "FileType.RobloxAllModelFiles",
            "ScriptCommandHandler.OpenScriptFile",
            "FileType.ScriptFiles",
            "FileType.AllFiles",
            "FileType.RobloxAllFiles",
            "FileType.RobloxAllPlaceFiles",
            "FileType.RobloxPlaceFiles",
            "FileType.RobloxXMLPlaceFiles",
            "MainWindow.AboutRobloxStudio",
            "MainWindow.RobloxStudio",
            "MainWindow.Version1",
            "MainWindow.64BitParens",
            "MainWindow.Channel1",
            "MainWindow.CopyrightRobloxCorporation2",
            "AboutStudioDialog.AmongRegisteredTrademarks",
            "AboutStudioDialog.UpdatesNotAvailableForBuild",
            "AboutStudioDialog.ContactUs",
            "AboutStudioDialog.PrivacyPolicy",
        ]
        .into_iter()
        .filter_map(|key| Some((key, b.text.key(&format!("Studio.App.{key}"))?)))
        .chain(
            ["OK", "Save", "Cancel"]
                .into_iter()
                .filter_map(|key| Some((key, b.text.key(&format!("Studio.Common.Action.{key}"))?))),
        )
        .chain(
            [
                "Close",
                "Collapse",
                "Expand",
                "Float",
                "Dock",
                "WindowPosition",
            ]
            .into_iter()
            .filter_map(|key| {
                Some((
                    key,
                    b.text
                        .key(&format!("Studio.WindowManagement.DockPanelAction.{key}"))?,
                ))
            }),
        )
        .chain(
            b.text
                .key("Studio.PlaceManagement.Action.DontSave")
                .map(|v| ("DontSave", v)),
        )
        .chain([("version", crate::pe::version(host)?)])
        .collect(),
        command_limits,
        history_close_ms: nonzero("FixCommandHistoryMenuClose"),
        history_size_warning: if let Some(limit) = nonzero("HistoryCommandSizeLimit") {
            // The run handler logs this printf format before registering the dialog actions.
            let format = b
                .text
                .at
                .get("CommandBarContoller/Continue")
                .and_then(|refs| {
                    refs.iter().find_map(|&k| {
                        b.text
                            .near(k, k.checked_sub(1)?)
                            .filter(|s| s.contains("%d"))
                    })
                })
                .context("command history size warning")?;
            Some((limit, format.replace("%d", &limit.to_string())))
        } else {
            None
        },
        output_labels: {
            // The command bar's history button takes QToolBar::tr("Command History"), the literal
            // after its objectName and Recent icon; nothing reads the CommandHistoryTooltip key.
            let mut labels = script_labels(&b.text.english, monitor);
            let tip = b
                .text
                .at
                .get("commandBarContainerHistoryButton")
                .and_then(|k| b.text.near(k[0], k[0] + 2))
                .context("history button tooltip")?;
            labels.insert("CommandHistoryTooltip".into(), tip.into());
            // The count warning follows Bookmark. The BookmarkFilled branch with
            // its tooltip may be before that pair or between it and the size warning.
            let warnings = b.text.at.get("BookmarkFilled").and_then(|refs| {
                refs.iter().find_map(|&k| {
                    if b.text.near(k, k + 2) == Some("Bookmark") {
                        Some([b.text.near(k, k + 3), b.text.near(k, k + 4)])
                    } else if b.text.near(k, k.checked_sub(2)?) == Some("Bookmark") {
                        Some([b.text.near(k, k - 1), b.text.near(k, k + 2)])
                    } else {
                        None
                    }
                })
            });
            for (i, key) in ["SavedCountLimit", "SavedSizeLimit"]
                .into_iter()
                .enumerate()
            {
                if let Some(limit) = command_limits[i] {
                    let format = warnings
                        .and_then(|w| w[i])
                        .filter(|s| s.contains("{}"))
                        .context(key)?;
                    labels.insert(key.into(), format.replace("{}", &limit.to_string()));
                }
            }
            labels
        },
        plugin_metrics,
        toolbox_categories,
        explorer: explorer_ui,
        importer: importer_v.unwrap(),
        exporter: exporter_v.unwrap(),
        asset_config: asset_config_v.unwrap(),
        localization: localization_v.unwrap(),
        command_hint: b
            .text
            .key("Studio.CommandBar.Label.PlaceholderTextWithShortcut")
            .context("Command Bar shortcut hint")?,
        explorer_hint: b
            .text
            .key("Studio.ExplorerLibrary.SearchBar.PlaceholderText")
            .context("Explorer search hint")?,
        properties_hint: b
            .text
            .key("Studio.App.RobloxPropertiesWidget.FilterPlaceholder1")
            .context("Properties search hint")?,
        properties,
        fonts: Fonts {
            ui,
            mono: MONO_FONTS.iter().map(|f| font(f)).collect::<Result<_>>()?,
        },
        themes,
        studio_colors,
        modeling,
        modeling_style,
        dock_icons: DOCK_ICONS,
        metrics,
        selector_faces: selector_faces_v.unwrap(),
        menu_bar,
        start_menu,
        start_pages,
        start_icon_names,
        start_text,
        start_carousel,
        start_feed_assets,
        start_mcp_docs,
        start,
        docks: docks_map,
        storybooks: storybook::books(plugin("/DeveloperStorybook.rbxm")?.as_ref(), swatches),
        storybook_platforms: [local, studio].into_iter().find_map(|s| {
            s["FStringDebugStorybookPlatformList"]
                .as_str()
                .map(str::to_owned)
        }),
        explorer_menu,
        audio_columns,
        audio_strings: b
            .text
            .english
            .iter()
            .filter_map(|(key, value)| {
                Some((
                    key.strip_prefix("Studio.AudioActivityMonitor.")
                        .or_else(|| {
                            key.strip_prefix("Studio.").filter(|k| {
                                k.starts_with("AudioDiscovery.")
                                    || k.starts_with("AttenuationCurveEditor.")
                                    || k.starts_with("DirectionalCurveEditor.")
                                    || k.starts_with("AudioCompressorEditor.")
                                    || k.starts_with("AudioActions.")
                                    || k.starts_with("AudioPlayerEditor.")
                                    || k.starts_with("AudioEqualizerEditor.")
                            })
                        })?
                        .to_owned(),
                    value.clone(),
                ))
            })
            .collect(),
        audio_styles,
        visualization,
        explorer_flags,
        ribbon: Ribbon {
            glyphs,
            menu_art: menu_art_names,
            action_art,
            flags,
            local_flags,
            flag_icons,
            plugin_actions,
            place_icon,
            name_limit: ribbon_name_limit_v.unwrap(),
            filename_limit: ribbon_filename_limit_v.unwrap(),
            lowercase_guid: deployed_bool("DFFlagHttpServiceGenerateGuidLowercase").unwrap_or_else(
                || {
                    registered
                        .get("HttpServiceGenerateGuidLowercase")
                        .is_some_and(|v| *v != 0)
                },
            ),
            menu_width: assignment(&base_menu, "MIN_WIDTH")?.parse()?,
            menu_max_width: assignment(&base_menu, "MAX_WIDTH")?.parse()?,
            menu_max_height: ribbon_menu_max_height_v.unwrap(),
            menu_row: token("Size_600")?,
            menu_gap: token("Size_150")?,
            menu_check: token("Size_500")?,
            menu_icon,
            menu_pad: token("XSmall")?,
            title_pad: token("Medium")?,
            title_font: type_size("TitleSmall")?,
            // PluginStyles gives every TextLabel, TextButton and TextBox a base
            // Font, which replaces the weight of Foundation's text-* tags.
            text_weight: match rule(&["TextLabel, TextButton, TextBox"], "Font")? {
                V::Str(token) => token
                    .strip_prefix('$')
                    .and_then(|t| sheets.token(t))
                    .and_then(|v| match v {
                        V::Path(font) => Some(font),
                        _ => None,
                    })
                    .and_then(|font| {
                        Some(match font.strip_prefix("Enum.Font.BuilderSans")? {
                            "" => 400,
                            "Medium" => 500,
                            "Bold" => 700,
                            "ExtraBold" => 800,
                            _ => return None,
                        })
                    }),
                _ => None,
            }
            .context("ribbon text font")?,
            menu_font: type_size("LabelSmall")?,
            caption_small: type_size("CaptionSmall")?,
            menu_button_pad: token("Small")?,
            submenu_ms: [delay("hoverOpenDelay")?, delay("hoverCloseDelay")?],
            floating_ms: [
                fast_int("/Src/MainPlugin", "RibbonFloatingShowDelayMillis")?,
                fast_int("/Util/FloatingRibbonHider", "RibbonFloatingHideDelayMillis")?,
            ],
            save_ms: deployed_int("FIntRibbonSaveDelayMilliseconds")
                .or_else(|| {
                    module(&ribbon, "/SharedFlags/getFIntRibbonSaveDelayMilliseconds")
                        .ok()?
                        .fast_int("RibbonSaveDelayMilliseconds")
                })
                .context("RibbonSaveDelayMilliseconds")?,
            // With Studio's custom window chrome, MainView keeps both spacers this wide.
            spacer_min: fast_int("/Src/Components/MainView", "RibbonSpacerMinSize")?,
            manage_size: widget("/ManageTabs/createWidget")?,
            manage_tree: first_offset(&manage)
                .context("ManageTabs tree")?
                .map(|n| n as u32),
            manage_row: row_height(&manage).context("ManageTabs row height")?,
            manage_select: rule(&[".Component-RibbonSelectInput", ".Size-Large"], "Size")
                .and_then(|v| sheets.size(&v).context("size"))?,
            tools_size: widget("/AddTools/createWidget")?,
            tools_row: row_height(&tools).context("AddTools row height")?,
            tools_item: [
                module(&ribbon, "/AddTools/ToolRow")?
                    .multiplier("Depth")
                    .context("ToolRow indentation")? as u32,
                px("FontSize75")?,
                px("FontSize25")?,
            ],
            tools_spacing: [
                tools_mixins
                    .rule(&[".X-PadXS ::UIPadding"], "PaddingLeft")
                    .and_then(|v| tools_mixins.px(&v))
                    .context("AddTools outer padding")?,
                row_spacing(&tools_mixins)?,
                px("GlobalSpace100")?,
                px("GlobalSpace200")?,
            ],
            tools_search: [
                tools
                    .calls("UDim2.new")
                    .iter()
                    .find_map(|v| match &*args(v, "UDim2.new")? {
                        [V::Num(1.), V::Num(0.), V::Num(0.), V::Num(h)] => Some(*h as u32),
                        _ => None,
                    })
                    .context("AddTools search height")?,
                input
                    .tables()
                    .iter()
                    .find_map(|t| sheets.px(t.borrow().get("InputTextSize")?))
                    .context("TextInput size")?,
            ],
            custom: [
                "StudsFormat",
                "DegreesFormat",
                "Tab_Hide",
                "Tab_Duplicate",
                "Tab_Rename",
                "Tab_Delete",
                "Tab_Untitled",
                "InviteCollaborators",
                "InviteCollaboratorsTooltip",
                "ManageCollaborators",
                "ManageCollaboratorsTooltip",
                "ManageTabs",
                "ManageTabs_Title",
                "DeleteTab",
                "ReloadTabs",
                "ReloadTabsTooltip",
                "TabLocation",
                "TabLocation_Center",
                "TabLocation_Left",
                "AddTools",
                "AddTools_Title",
                "AddSeparator",
                "DeleteSeparator",
                "DeleteTool",
                "ResetTabs",
                "ResetTabs_Text",
                "ResetTabs_Title",
                "DeleteTab_Title",
                "DeleteTab_Text",
                "MoveLeft",
                "MoveRight",
                "MoveUp",
                "MoveDown",
                "Search",
                "Filter_AllCreators",
                "Filter_RobloxStudio",
                "Filter_AllPlugins",
                "Filter_CloudPlugins",
                "Filter_LocalPlugins",
                "SortBy_AZ",
                "SortBy_ZA",
                "DataModels_All",
                "AddTools_Edit",
                "AddTools_PlayClientOnly",
                "AddTools_PlayServerOnly",
                "ToolPluginName",
            ]
            .into_iter()
            .map(|k| Ok((k.into(), ribbon_text(&format!("Plugin.{k}"))?)))
            // UpdateStatusButtonV2's labels and tooltips.
            .chain(
                [
                    "Action.UpdateFailed",
                    "Action.PreparingUpdate",
                    "Action.UpdateReady",
                    "Action.UpdateAvailable",
                    "Tooltip.UpdateFailed",
                    "Tooltip.UpdateInProgress",
                    "Tooltip.UpdateReady",
                    "Tooltip.UpdateAvailable",
                ]
                .into_iter()
                .map(|k| Ok((k.into(), ribbon_text(k)?))),
            )
            .chain(
                [
                    ("Cancel", "Studio.Common.Action.Cancel"),
                    ("CloseTab", "Studio.App.DocTabManager.CloseTab"),
                    ("CloseTabsRight", "Studio.App.DocTabManager.CloseTabsRight"),
                    ("CloseTabsOther", "Studio.App.DocTabManager.CloseTabsOther"),
                    (
                        "ShowInExplorer",
                        "Studio.App.RobloxScriptDoc.ShowInExplorer",
                    ),
                    ("DockTab", "Studio.App.RobloxScriptDoc.DockTab"),
                    (
                        "CloseAllScripts",
                        "Studio.App.RBXMainWindow.CloseAllScripts",
                    ),
                    ("MenuUntitled", "Studio.SystemMenu.Title.Untitled"),
                    ("OK", "Studio.Common.Action.OK"),
                    ("NewTab", "Studio.Ribbon.Tooltip.AddNewTab"),
                    ("AddTab", "Studio.Ribbon.Action.AddTab"),
                    (
                        "Collaborate",
                        "Studio.Ribbon.Plugin.SocialPresence.Collaborate",
                    ),
                    (
                        "LiveCollaborators",
                        "Studio.SystemMenu.Title.LiveCollaborators",
                    ),
                    (
                        "LiveCollaboratorsTooltip",
                        "Studio.Actions.Tooltip.LiveCollaborators",
                    ),
                ]
                .into_iter()
                .map(|(key, path)| Ok((key.into(), b.text.key(path).context(path)?))),
            )
            .collect::<Result<_>>()?,
            compact,
            regular,
            collapse_label: ribbon_text("Action.CollapseToolbar")?,
            compact_label: ribbon_text("Action.CompactDensity")?,
            labels_label: ribbon_text("Action.Labels")?,
            // PlayTestModesController registers the setting values with the host's
            // TestingControls translations. Visibility is place-dependent.
            test_modes: [
                "Test",
                "TestHere",
                "Run",
                "TeamTest",
                "ServerAndClients",
                "DebugPlugin",
            ]
            .into_iter()
            .map(|id| {
                let field = |key| {
                    b.text
                        .key(&format!("Studio.TestingControls.{key}.{id}"))
                        .context("testing mode text")
                };
                Ok([id.into(), field("Title")?, field("Tooltip")?])
            })
            .collect::<Result<_>>()?,
            tabs,
            mezzanines,
        },
        properties_categories,
        explorer_order,
        explorer_hidden,
        insert,
    };
    check(&serde_json::to_value(&spec)?, "ui_spec")?;
    for name in EXTRA_ICONS {
        let _ = b.icons.host(name)?;
    }
    // ScriptBreakpointsComponent paints the unthemed @3x pixmaps; hover and
    // FoldingIndicatorsComponent use the 16 px theme art instead.
    for suffix in [
        "/RibbonBar/images/Studio Ribbon Icons/about.png",
        "/DebuggerUI/icons/breakpoint_enabled@3x.png",
        "/DebuggerUI/icons/breakpoint_disabled@3x.png",
        "/DebuggerUI/icons/conditional_enabled@3x.png",
        "/DebuggerUI/icons/conditional_disabled@3x.png",
        "/DebuggerUI/icons/logpoint_enabled@3x.png",
        "/DebuggerUI/icons/logpoint_disabled@3x.png",
        "/DebuggerUI/icons/invalid_breakpoint@3x.png",
        "/32x32/images/Studio 2.0 icons/32x32/debugger_arrow.png",
        "/16x16/images/Studio 2.0 icons/16x16/debugger_arrow_curve_left.png",
        "/16x16/images/Studio 2.0 icons/16x16/delete_x_16_h.png",
        "/16x16/images/Studio 2.0 icons/16x16/warning_16.png",
        "/16x16/images/Studio 2.0 icons/16x16/folder_open_16.png",
    ] {
        if let Some(path) = exe.find(suffix) {
            let _ = b.icons.host(&format!(":{path}"))?;
        }
    }
    for theme in THEMES {
        for name in ["Breakpoint", "ArrowRight", "ArrowDown", "Copy"] {
            let suffix = format!("/icons/{theme}/Roblox/16/2x/{name}.png");
            if let Some(path) = exe.find(&suffix) {
                b.icons.files.insert(
                    format!("ui_icons/{theme}/Script{name}.png"),
                    exe.get(path)?.into_owned(),
                );
            }
        }
    }
    // ObjectBrowserItem takes 16px tiles from img_classtree. Studio's pixmap
    // loader (0x7521e70) masks the color at (0,0) of each individual tile.
    if let Some(path) = exe.find("/images/img_classtree.bmp") {
        let strip = image::load_from_memory(&exe.get(path)?)?;
        for (i, kind) in [
            (3, "Class"),
            (4, "Method"),
            (6, "Property"),
            (9, "Enum"),
            (10, "Item"),
            (11, "Event"),
        ] {
            let mut tile = strip.crop_imm(i * 16, 0, 16, 16).into_rgba8();
            let key = *tile.get_pixel(0, 0);
            for pixel in tile.pixels_mut() {
                if *pixel == key {
                    pixel[3] = 0;
                }
            }
            let mut png = std::io::Cursor::new(Vec::new());
            tile.write_to(&mut png, image::ImageFormat::Png)?;
            for theme in THEMES {
                b.icons.files.insert(
                    format!("ui_icons/{theme}/Browser{kind}.png"),
                    png.get_ref().clone(),
                );
            }
        }
    }
    // The script editor's ColorPreviewWidget buttons: its color wheel and the 16 px
    // QIcon::fromTheme("Warning"), which QIconLoader takes from the theme's 16 px 2x directory.
    b.icons
        .host(":/images/color_wheel.png")?
        .context("color_wheel.png")?;
    b.icons
        .host_sized("Warning", ["16", "24", "32"])?
        .context("Warning icon")?;
    if let Some(path) = exe.find("/RobloxStudio_32.png") {
        let png = exe.get(path)?.into_owned();
        for theme in THEMES {
            b.icons
                .files
                .insert(format!("ui_icons/{theme}/RobloxStudio.png"), png.clone());
        }
    }

    let mut files = b.icons.files;
    files.insert(
        crate::SKILLS.into(),
        serde_json::to_vec(&plugin_flags.skills)?,
    );
    files.insert(
        crate::PLUGIN_FLAGS.into(),
        serde_json::to_vec(&plugin_flags)?,
    );
    // LoadLocalAsset and the native image loader both resolve rbxasset:// under content.
    for entry in entries {
        let Some(path) = entry.path.strip_prefix("StudioContent/") else {
            continue;
        };
        if (path.starts_with("models/LayeredClothingEditor/")
            && path.ends_with(".rbxm")
            && !path.ends_with("_mock.rbxm"))
            || (path.starts_with("textures/LayeredClothingEditor/") && path.ends_with(".png"))
            || matches!(
                path,
                "textures/AvatarCompatibilityPreviewer/user.png"
                    | "textures/AssetImport/btn_dark_resetcam_28x28.png"
                    | "textures/AssetImport/btn_light_resetcam_28x28.png"
                    | "textures/StudioToolbox/AssetConfig/recent.png"
            )
        {
            files.insert(format!("content/{path}"), fs::read(root.join(&entry.path))?);
        }
    }
    // The embed installer needs the original package graph, including
    // ModuleScript sources. Keep it outside the plugin startup folders.
    files.insert(
        "content/models/DeveloperStorybook/Runtime.rbxm".into(),
        find("/DeveloperStorybook.rbxm")?,
    );
    // The RCC endpoint accepts the plugin's public StringValue, not its ModuleScript bytecode.
    files.insert(
        "explorer_remote.luau".into(),
        explorer
            .get(EXPLORER_COMMAND)
            .context(EXPLORER_COMMAND)?
            .clone(),
    );
    files.insert(
        "collaboration_join.json".into(),
        serde_json::to_vec(&plugin_labels(
            plugin("/TeamCreateCollaborators.rbxm")?.as_ref(),
            "TeamCreateCollaborators",
        )?)?,
    );
    files.insert(
        "moderation_dialog.json".into(),
        serde_json::to_vec(&plugin_labels(
            plugin("/ModerationDialog.rbxm")?.as_ref(),
            "ModerationDialog",
        )?)?,
    );
    let search =
        fs::read(root.join("StudioContent/textures/DeveloperFramework/StudioTheme/search_16.png"))?;
    for theme in THEMES {
        files.insert(
            format!("ui_icons/{theme}/AddToolsSearch.png"),
            search.clone(),
        );
    }
    files.extend(audio_icons);
    files.insert(
        "view_selector.json".into(),
        plugin("/ViewSelector.rbxm")?
            .get("ViewSelector/Resources/Localization/LocalizedStrings")
            .context("ViewSelector camera labels")?
            .clone(),
    );
    if entries.iter().any(|e| e.plugin("/VRStatus.rbxm")) {
        files.insert(
            "vr_status.json".into(),
            plugin("/VRStatus.rbxm")?
                .get("VRStatus/Src/Resources/Localization/LocalizedStrings")
                .context("VRStatus LocalizedStrings")?
                .clone(),
        );
    }
    let scene = plugin("/SceneAnalysis.rbxm")?;
    files.insert("scene_analysis.json".into(), scene::extract(&scene)?);
    files.insert(
        "collection_debugger.json".into(),
        collections::extract(plugin("/CollectionDebugger.rbxm")?.as_ref())?,
    );
    let flags = plugin("/FlagEditor.rbxm")?;
    let mut labels = plugin_labels(&flags, "FlagEditor")?;
    let strings = module(
        &flags,
        "/FlagEditor/Generated/Translations/GeneratedTranslations",
    )?
    .eval();
    for row in items(Some(&strings)).iter().filter_map(table) {
        let row = row.borrow();
        let Some(key) = text(&row, "Key") else {
            continue;
        };
        let Some(values) = row.get("Values").and_then(table) else {
            continue;
        };
        if let (Some(key), Some(value)) = (
            key.strip_prefix("Studio.FlagEditor."),
            text(&values.borrow(), "en-us"),
        ) {
            labels.insert(key.to_owned(), value);
        }
    }
    ensure!(
        labels.contains_key("column.name"),
        "FlagEditor translations"
    );
    // FlagRow's Icons are Size XSmall, Foundation's Size_300.
    labels.insert("Size_300".into(), token("Size_300")?.to_string());
    files.insert("flag_editor.json".into(), serde_json::to_vec(&labels)?);
    let manager = plugin_management::extract(
        plugin("/PluginManagement.rbxm")?.as_ref(),
        root,
        &tokens,
        &fs::read_to_string(&colors)?,
        &mut files,
    )?;
    files.insert("plugin_management.json".into(), manager);
    let terrain = terrain::extract(
        &find("/TerrainEditor.rbxm")?,
        &find("/TerrainPaletteEditor.rbxm")?,
        root,
        &lua,
        &shared,
        &mut files,
    )?;
    files.insert("terrain.json".into(), terrain);
    for entry in entries.iter().filter(|e| {
        e.path
            .starts_with("StudioContent/textures/TerrainTools/mtrl_")
            && e.path.ends_with("_2022.png")
    }) {
        files.insert(
            entry
                .path
                .replace("StudioContent/textures/TerrainTools/", "ui_icons/Terrain/"),
            fs::read(root.join(&entry.path))?,
        );
    }
    let tables = module(&styles, "/Src/Resources/PluginStyles")?.tables();
    let metric = |key: &str| {
        tables
            .iter()
            .find_map(|t| t.borrow().get(key).and_then(|v| Sheets::default().px(v)))
            .with_context(|| format!("StyleEditor.{key}"))
    };
    let strings: BTreeMap<_, _> = b
        .text
        .english
        .iter()
        .filter_map(|(k, v)| k.strip_prefix("Studio.StyleEditor.").map(|key| (key, v)))
        .collect();
    let mut rules = Vec::new();
    module(&styles, "/Src/Util/createBlankSystem")?.visit_calls(false, |_, args| {
        if let [V::Str(class), V::Tab(props)] = args
            && let Some(V::Num(priority)) = props.borrow().get("StyleRule_Priority")
        {
            rules.push((class.to_string(), *priority as i32));
        }
    });
    ensure!(!rules.is_empty(), "StyleEditor blank rules");
    let base = module(&styles, "/Src/Util/createStudioDefaultStyleSheet")?.tables();
    let defaults = base
        .iter()
        .find(|t| t.borrow().get("UIListLayout").is_some())
        .context("StyleEditor base properties")?;
    let ignore = base
        .iter()
        .find(|t| matches!(t.borrow().get("BorderColor"), Some(V::Bool(true))))
        .context("StyleEditor ignored properties")?;
    // The New menu's MenuHelpers lists and BuiltinStyleQueryCategories. Guards resolve through
    // the Src/Flags getters to what the backend probes: `GetEngineFeature/X`, or a fast flag
    // the plugin defines with a false default.
    let menu = module(&styles, "/Src/Util/MenuHelpers")?;
    const BUILTIN_QUERY: &str = "StyleEditorBuiltinStyleQuery";
    let mut probes = BTreeSet::new();
    let defines_false = |chunk: &rbx::Chunk| {
        chunk
            .calls("game:DefineFastFlag")
            .iter()
            .all(|c| matches!(c, V::Call(_, a) if matches!(a.get(2), Some(V::Bool(false)))))
    };
    ensure!(defines_false(&menu), "MenuHelpers flag default");
    let flag = |guard: &str| -> Result<String> {
        let (not, name) = guard.strip_prefix('!').map_or(("", guard), |n| ("!", n));
        let prefix = if name.starts_with("get") {
            ""
        } else {
            "getFFlag"
        };
        let path = format!("/Src/Flags/{prefix}{name}");
        // Defined inline, as MenuHelpers does with DefineFastFlag.
        if !styles.keys().any(|p| p.ends_with(&path)) {
            return Ok(guard.to_owned());
        }
        let getter = module(&styles, &path)?;
        ensure!(defines_false(&getter), "{name} default");
        match getter.closure(&getter.eval()) {
            Some(V::Call(f, a)) => match (f.rsplit(':').next(), a.get(1)) {
                (Some("GetEngineFeature"), Some(V::Str(n))) => {
                    Ok(format!("{not}GetEngineFeature/{n}"))
                }
                (Some("GetFastFlag"), Some(V::Str(n))) => Ok(format!("{not}{n}")),
                _ => bail!("flag getter {name}"),
            },
            _ => bail!("flag getter {name}"),
        }
    };
    fn guarded(v: &V, flag: &dyn Fn(&str) -> Result<String>) -> Result<(String, Vec<String>)> {
        match v {
            V::Str(s) => Ok((s.to_string(), Vec::new())),
            V::Guard(g, v) => guarded(v, flag).and_then(|(s, mut when)| {
                when.push(flag(g)?);
                Ok((s, when))
            }),
            _ => bail!("StyleEditor menu item {v:?}"),
        }
    }
    let read = |flags: &[(&str, bool)], key: &str| -> Result<rbx::Table> {
        let lists = table(&menu.eval_with(flags)).context("MenuHelpers")?;
        let list = lists.borrow().get(key).and_then(table);
        list.with_context(|| format!("MenuHelpers.{key}"))
    };
    let list = |t: &rbx::Table| -> Result<Vec<_>> {
        t.borrow().items.iter().map(|v| guarded(v, &flag)).collect()
    };
    let mut new = serde_json::Map::new();
    for (name, key) in [
        ("classes", "Classes"),
        ("pseudo", "PseudoInstances"),
        ("multi", "MultiPseudoInstanceTypes"),
        ("states", "GuiStates"),
    ] {
        let base = read(&[], key)?;
        let when = base
            .borrow()
            .when
            .first()
            .map(|f| f.trim_start_matches('!').to_owned());
        let items = match when {
            None => list(&base)?,
            // Whole lists chosen by a flag: keep both, each item guarded by its arm.
            Some(f) => {
                let on = list(&read(&[(f.as_str(), true)], key)?)?;
                let mut off = list(&read(&[(f.as_str(), false)], key)?)?;
                let f = flag(&f)?;
                let not = |mut item: (String, Vec<String>)| {
                    item.1.push(format!("!{f}"));
                    item
                };
                let mut out = Vec::new();
                for mut item in on {
                    match off.iter().position(|o| o.0 == item.0) {
                        Some(k) => {
                            out.extend(off.drain(..k).map(&not));
                            off.remove(0);
                        }
                        None => item.1.push(f.clone()),
                    }
                    out.push(item);
                }
                out.extend(off.into_iter().map(&not));
                out
            }
        };
        probes.extend(items.iter().flat_map(|i| &i.1).cloned());
        new.insert(name.into(), serde_json::to_value(items)?);
    }
    // Builtin style query categories: a literal selector list, or `@` .. prefix .. item name
    // for each item of the enum its `pcall(function() return Enum[name] end)` reads. The
    // module adds an enum category only when that enum exists, which the backend probes, so
    // the categories are the tables it builds rather than its list.
    let builtin = module(&styles, "/Src/Util/BuiltinStyleQueryCategories")?;
    let mut enums = BTreeMap::new();
    let mut read_enum = None;
    builtin.visit_calls(true, |f, args| match (f, args) {
        ("pcall", [V::Call(c, captured)]) if &**c == "function" => {
            read_enum = captured.first().cloned()
        }
        ("?", [V::Str(prefix), ..]) => {
            if let Some(V::Str(name)) = read_enum.take() {
                enums.insert(prefix.clone(), name);
            }
        }
        _ => {}
    });
    let mut categories = Vec::new();
    for t in builtin.scan_tables(true) {
        let t = t.borrow();
        let Some(name) = text(&t, "Name") else {
            continue;
        };
        let when = t.when.iter().map(|g| flag(g)).collect::<Result<Vec<_>>>()?;
        let mut category = serde_json::json!({"name": name, "when": when});
        match t.get("Selectors") {
            Some(V::Tab(list)) => {
                let list = list.borrow();
                let list = list.items.iter().map(|v| match v {
                    V::Str(s) => Ok(s.to_string()),
                    _ => bail!("builtin query {name} selector"),
                });
                category["selectors"] = list.collect::<Result<Vec<_>>>()?.into();
            }
            Some(V::Call(_, args)) => {
                let Some(V::Str(prefix)) = args.first() else {
                    bail!("builtin query {name} prefix")
                };
                let source = enums.get(prefix).with_context(|| format!("{name} enum"))?;
                category["prefix"] = format!("@{prefix}").into();
                category["enum"] = source.to_string().into();
                probes.insert(format!("Enum/{source}"));
            }
            _ => bail!("builtin query {name}"),
        }
        probes.extend(when);
        categories.push(category);
    }
    ensure!(!categories.is_empty(), "builtin query categories");
    new.insert("categories".into(), categories.into());
    for (key, name) in [
        ("query", "StyleQuery"),
        ("builtin", BUILTIN_QUERY),
        ("folder", "StyleEditorCreateFolder"),
    ] {
        let name = flag(name)?;
        probes.insert(name.clone());
        new.insert(key.into(), name.into());
    }
    for key in [
        "",
        ".Name",
        ".Tag",
        ".Class",
        ".Empty",
        ".PseudoInstance",
        ".Enumerator",
        ".Child",
        ".Descendant",
        ".Query.Builtin",
        ".Query.Custom",
        ".Transition",
    ] {
        let key = format!("ContextMenu.New{key}");
        ensure!(strings.contains_key(key.as_str()), "StyleEditor {key}");
    }
    ensure!(
        strings.contains_key("ContextMenu.Insert"),
        "StyleEditor Insert"
    );
    // ShowStyleRuleMenu's Insert ▸ New Transition sets TransitionParamUtil's default transition
    // while every fast flag and engine feature its getters read holds: each is an `a and b`.
    let requires = |name: &str| -> Result<Vec<String>> {
        let getter = module(&styles, &format!("/Src/Flags/getFFlag{name}"))?;
        ensure!(defines_false(&getter), "{name} default");
        let mut all = Vec::new();
        getter.visit_calls(false, |f, a| match (f.rsplit(':').next(), a.get(1)) {
            (Some("GetFastFlag"), Some(V::Str(n))) => all.push(n.to_string()),
            (Some("GetEngineFeature"), Some(V::Str(n))) => {
                all.push(format!("GetEngineFeature/{n}"))
            }
            _ => {}
        });
        all.dedup();
        ensure!(!all.is_empty(), "{name} flags");
        Ok(all)
    };
    let transitions = table(&module(&styles, "/Src/Util/TransitionParamUtil")?.eval());
    let default = transitions.and_then(|t| text(&t.borrow(), "DEFAULT_TRANSITION_NAME"));
    let when = [
        requires("StyleEditorSupportTransitions")?,
        requires("StyleEditorShowDefaultTransitions")?,
    ]
    .concat();
    let icon = requires("StyleEditorTransitionsIcon")?;
    probes.extend(when.iter().chain(&icon).cloned());
    new.insert(
        "insert".into(),
        serde_json::json!({"when": when, "icon": icon,
            "name": default.context("default transition name")?}),
    );
    let probes: BTreeSet<_> = probes.iter().map(|p| p.trim_start_matches('!')).collect();
    new.insert("probes".into(), serde_json::to_value(probes)?);
    // Tree rows draw a selector as DeveloperFramework Breadcrumb parts: split at SelectorSchema's
    // delimiters (Lua patterns of escaped literals), each part with GetSelectorIcon unless it
    // follows a delimiter breadcrumbGetImageProps leaves iconless, spaced as the X-RowS mixin.
    let schema = module(&styles, "/Src/Util/StyleSchema")?.tables();
    let delimiters = schema
        .iter()
        .find_map(|t| {
            let t = t.borrow();
            (text(&t, "Type")? == "Breadcrumb" && text(&t, "Name")? == "Selector")
                .then(|| items(t.get("Delimiters")))
        })
        .context("SelectorSchema delimiters")?;
    let delimiters = delimiters
        .iter()
        .map(|d| {
            let V::Str(pattern) = d else {
                bail!("delimiter {d:?}")
            };
            let mut plain = String::new();
            let mut chars = pattern.chars();
            while let Some(c) = chars.next() {
                match c {
                    '%' => plain.extend(chars.next()),
                    '^' | '$' | '(' | ')' | '.' | '[' | ']' | '*' | '+' | '-' | '?' => {
                        bail!("delimiter pattern {pattern}")
                    }
                    c => plain.push(c),
                }
            }
            Ok(plain)
        })
        .collect::<Result<Vec<_>>>()?;
    let iconless = module(&styles, "/Src/Util/breadcrumbGetImageProps")?
        .tables()
        .iter()
        .find_map(|t| {
            let t = t.borrow();
            let set = !t.fields.is_empty() && t.fields.iter().all(|f| matches!(f.1, V::Bool(true)));
            set.then(|| t.fields.iter().map(|f| f.0.to_string()).collect::<Vec<_>>())
        })
        .context("breadcrumbGetImageProps delimiters")?;
    let spacing = row_spacing(&studio_mixins(&styles)?)?;
    // MainPage's tree and details SplitPane: its initial and minimum sizes, and the
    // DragBar between them (Weight wide, painted $ForegroundMain) in a gap of its own.
    let udims = |t: &rbx::Table| -> Option<Vec<[f64; 2]>> {
        let t = t.borrow();
        let udim = |v: &V| match v {
            V::Call(f, a) if f.ends_with("UDim.new") => match &a[..] {
                [V::Num(scale), V::Num(offset)] => Some([*scale, *offset]),
                _ => None,
            },
            _ => None,
        };
        (t.items.len() == 2).then(|| t.items.iter().map(udim).collect())?
    };
    let tables = module(&styles, "/Src/Components/MainPage")?.tables();
    let sizes = tables
        .iter()
        .find_map(|t| udims(&table(t.borrow().get("PaneSizes")?)?))
        .context("StyleEditor PaneSizes")?;
    let min = tables
        .iter()
        .filter_map(udims)
        .find(|m| *m != sizes && m.iter().all(|u| u[0] == 0.))
        .context("StyleEditor MinSizes")?;
    ensure!(
        sizes[0][0] == 0. && sizes[1] == [1., -sizes[0][1]],
        "StyleEditor panes {sizes:?}"
    );
    let weight = module(&styles, "/DeveloperFramework/UI/Components/DragBar/styles")?
        .tables()
        .iter()
        .find_map(|t| match t.borrow().get("Weight") {
            Some(V::Num(w)) => Some(*w),
            _ => None,
        })
        .context("DragBar weight")?;
    // SplitPane's render moves each later pane past a UDim.new(0, gap) for the bar before it.
    let mut gaps = BTreeSet::new();
    module(&styles, "/DeveloperFramework/UI/Components/SplitPane")?.visit_calls(false, |f, a| {
        if let ("UDim.new", [V::Num(scale), V::Num(gap)]) = (f, a)
            && *scale == 0.
            && *gap > 0.
        {
            gaps.insert(*gap as u32);
        }
    });
    ensure!(gaps.len() == 1, "SplitPane bar gap {gaps:?}");
    let split = serde_json::json!({"tree":sizes[0][1],"min":[min[0][1],min[1][1]],"bar":weight,
        "gap":gaps.first(),"color":animation::styling_color(&styles, "ForegroundMain")?});
    let data = serde_json::json!({"row":metric("RowHeight")?, "button":metric("ButtonHeight")?,
        "search":metric("SearchBarHeight")?,"pad":metric("Padding")?,"strings":strings,"new":new,
        "crumbs":{"delimiters":delimiters,"iconless":iconless,"spacing":spacing},"split":split,
        "rules":rules,"defaults":style_default(&V::Tab(defaults.clone()))?,
        "ignore":ignore.borrow().fields.iter().map(|(key,_)| (key.to_string(),true)).collect::<BTreeMap<_,_>>()});
    files.insert(
        "ui_icons/StyleEditor/layout.json".into(),
        serde_json::to_vec(&data)?,
    );
    files.insert(
        "ui_icons/StyleEditor/onboarding.png".into(),
        fs::read(root.join("StudioContent/textures/StyleEditor/onboarding.png"))?,
    );
    for theme in ["Light", "Dark"] {
        let dir = root.join(format!(
            "content/studio_svg_textures/Lua/StyleEditor/{theme}/Standard"
        ));
        for name in ["GridPattern", "More", "InsertS", "StylingTransition"] {
            files.insert(
                format!("ui_icons/StyleEditor/{theme}/{name}.png"),
                fs::read(dir.join(format!("{name}.png")))?,
            );
        }
    }
    let theme = module(&tags, "/Src/Resources/MakeTheme")?.tables();
    let dim = |key: &str| {
        theme
            .iter()
            .find_map(|t| t.borrow().get(key).and_then(|v| Sheets::default().size(v)))
            .with_context(|| format!("TagEditor.{key}"))
    };
    let icon = module(&tags, "/Src/TagManager")?
        .tables()
        .iter()
        .find_map(|t| {
            let t = t.borrow();
            t.get("DrawType").and_then(|_| text(&t, "Icon"))
        })
        .context("TagEditor default icon")?;
    let strings: BTreeMap<_, _> = b
        .text
        .english
        .iter()
        .filter_map(|(k, v)| k.strip_prefix("Studio.TagEditor.").map(|key| (key, v)))
        .collect();
    let sprites = table(&module(&tags, "/Src/FamFamFam/SpritesheetData")?.eval())
        .context("TagEditor sprites")?;
    let sprites: BTreeMap<_, _> = sprites
        .borrow()
        .fields
        .iter()
        .filter_map(|(name, v)| {
            let coords = items(Some(v));
            let [V::Num(x), V::Num(y)] = coords.as_slice() else {
                return None;
            };
            Some((name.to_string(), [*x as u32, *y as u32]))
        })
        .collect();
    let emoji: Vec<_> = module(&tags, "/Emoji/Emoji/Data")?
        .tables()
        .iter()
        .filter_map(|t| {
            let t = t.borrow();
            let base = text(&t, "base")?;
            let mut variants = vec![base];
            variants.extend(items(t.get("alts")).iter().filter_map(|v| match v {
                V::Str(s) => Some(s.to_string()),
                _ => None,
            }));
            Some((text(&t, "name")?, variants))
        })
        .collect();
    let part_limit = module(&tags, "/Src/Constants")?
        .tables()
        .iter()
        .find_map(|t| {
            t.borrow()
                .get("AdornedPartLimit")
                .and_then(|v| Sheets::default().px(v))
        })
        .context("TagEditor.WorldProvider.AdornedPartLimit")?;
    let layout = serde_json::json!({"strings":strings,"default_icon":icon,"sprites":sprites,"emoji":emoji,"part_limit":part_limit,
        "row":dim("CheckboxSize")?,"world":dim("WorldViewButtonSize")?,"icon":dim("IconSize")?});
    files.insert(
        "ui_icons/TagEditor/layout.json".into(),
        serde_json::to_vec(&layout)?,
    );
    files.insert(
        "ui_icons/TagEditor/ArrowDownIconWhite.png".into(),
        fs::read(root.join("StudioContent/textures/StudioToolbox/ArrowDownIconWhite.png"))?,
    );
    for file in fs::read_dir(root.join("StudioContent/textures/TagEditor"))? {
        let file = file?;
        let name = file.file_name();
        if file.path().is_file() {
            files.insert(
                format!("ui_icons/TagEditor/{}", name.to_string_lossy()),
                fs::read(file.path())?,
            );
        }
    }
    let constants =
        table(&module(&slice, "/Src/Util/Constants")?.eval()).context("9SliceEditor.Constants")?;
    let constants = constants.borrow();
    let sheets = Sheets::default();
    let metric = |name: &str| {
        constants
            .get(name)
            .and_then(|v| sheets.px(v))
            .with_context(|| format!("9SliceEditor.{name}"))
    };
    let strings: BTreeMap<_, _> = b
        .text
        .english
        .iter()
        .filter_map(|(k, v)| k.strip_prefix("Studio.9SliceEditor.").map(|name| (name, v)))
        .collect();
    let layout = serde_json::json!({
        "size":constants.get("WIDGET_SIZE").and_then(|v|sheets.size(v)).context("9SliceEditor widget")?,
        "padding":metric("IMAGE_PREVIEW_WINDOW_PADDING")?,
        "text_width":metric("TEXTEDITOR_XSIZE")?,
        "text_size":metric("TEXTSIZE")?,
        "strings":strings
    });
    files.insert(
        "ui_icons/9SliceEditor/layout.json".into(),
        serde_json::to_vec(&layout)?,
    );
    for file in fs::read_dir(root.join("StudioContent/textures/9SliceEditor"))? {
        let file = file?;
        let name = file.file_name();
        let name = name.to_string_lossy();
        if name == "GridPattern.png" || name.starts_with("Dragger2") && !name.contains('@') {
            files.insert(
                format!("ui_icons/9SliceEditor/{name}"),
                fs::read(file.path())?,
            );
        }
    }
    let editor = root.join("StudioContent/textures/StudioUIEditor");
    for name in [
        "resizeHandleDropShadow",
        "valueBoxRoundedRectangle",
        "icon_resize1",
        "icon_resize2",
        "icon_resize3",
        "icon_resize4",
    ] {
        files.insert(
            format!("ui_icons/StudioUIEditor/{name}.png"),
            fs::read(editor.join(format!("{name}.png")))?,
        );
    }
    // The engine eagerly parses a whole locale at document open. Keep the entries
    // the native Object Browser and editor use outside its runtime content tree.
    let docs: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("content/api_docs/en-us.json"))?)?;
    // ReflectionMetadata populates class descriptions from @roblox/globaltype/.
    // InsertObjectModel exposes the same description through Qt::ToolTipRole.
    for name in spec.insert.categories.values().flatten() {
        if let Some(text) = docs[format!("@roblox/globaltype/{name}")]["documentation"]
            .as_str()
            .filter(|s| !s.is_empty())
        {
            spec.insert
                .descriptions
                .insert(name.clone(), text.to_owned());
        }
    }
    let mut help = std::collections::BTreeMap::new();
    // What each parameter is, without the object a method belongs to.
    let parameters = |entry: &serde_json::Value| -> Vec<String> {
        let all = entry["params"].as_array().into_iter().flatten();
        let own = all.filter(|p| p["name"] != "self");
        let text =
            |p: &serde_json::Value| docs[p["documentation"].as_str()?]["documentation"].as_str();
        own.map(|p| text(p).unwrap_or_default().to_owned())
            .collect()
    };
    for (path, entry) in docs.as_object().context("Studio API docs")? {
        let Some((kind, key)) = path
            .strip_prefix("@roblox/")
            .or_else(|| path.strip_prefix("@luau/"))
            .and_then(|s| s.split_once('/'))
        else {
            continue;
        };
        if key.contains('/') {
            continue;
        }
        let name = if kind == "enum" {
            format!("Enum.{key}")
        } else {
            key.to_owned()
        };
        let mut text = name.clone();
        if let Some(params) = entry["params"].as_array() {
            let names: Vec<_> = params
                .iter()
                .filter_map(|p| p["name"].as_str())
                .filter(|n| *n != "self")
                .collect();
            text.push_str(&format!("({})", names.join(", ")));
        }
        // How it is called, what it does then, and what its parameters are.
        let mut forms = Vec::new();
        if let Some(overloads) = entry["overloads"].as_object() {
            for (call, form) in overloads {
                let form = &docs[form.as_str().unwrap_or_default()];
                forms.push((call, form["documentation"].as_str(), parameters(form)));
            }
            text = overloads
                .keys()
                .map(|args| format!("{name}{args}"))
                .collect::<Vec<_>>()
                .join("\n");
        }
        if let Some(summary) = entry["documentation"].as_str().filter(|s| !s.is_empty()) {
            // ReflectionMetadata (0x7536dc6..0x7536f86) only overwrites an
            // XML description when the localized member entry is nonempty.
            if kind == "globaltype"
                && key.contains('.')
                && entry.get("params").is_none()
                && entry.get("keys").is_none()
            {
                property_docs.insert(name.clone(), property_description(summary));
            }
            text.push('\n');
            text.push_str(summary);
        }
        // LearnMoreLinkLabel accepts only HTTPS links to Creator Hub. Keep the
        // relative path in the index shared by the two completion menus.
        let link = entry["learn_more_link"]
            .as_str()
            .and_then(|url| url.strip_prefix("https://create.roblox.com/"))
            .unwrap_or_default();
        let sample = entry["code_sample"].as_str().unwrap_or_default();
        // A constructor table and the type it constructs can share a name.
        // Keep both entries for script lookups and Object Browser declarations.
        let id = if kind == "global" && docs.get(format!("@roblox/globaltype/{key}")).is_some() {
            path.clone()
        } else {
            name
        };
        help.insert(id, (text, link, sample, parameters(entry), forms));
    }
    files.insert(
        "property_docs.json".into(),
        serde_json::to_vec(&property_docs)?,
    );
    files.insert("script_docs.json".into(), serde_json::to_vec(&help)?);
    for path in [
        "AudioDiscovery/ok.png",
        "AudioDiscovery/error.png",
        "AudioDiscovery/done.png",
        "AnimationEditor/button_control_play.png",
        "AnimationEditor/button_pause_white@2x.png",
    ] {
        let name = format!("textures/{path}");
        files.insert(
            format!("content/{name}"),
            fs::read(root.join("StudioContent").join(name))?,
        );
    }
    if let Some(path) = exe.find("/StudioLogoAssets/RobloxStudio_128.png") {
        files.insert(
            "ui_icons/RobloxStudio_128.png".into(),
            exe.get(path)?.into_owned(),
        );
    }
    // HomePage, its tiles and the Discover placeholders draw rbxasset://textures/StartPage/*.
    for asset in fs::read_dir(root.join("StudioContent/textures/StartPage"))? {
        let asset = asset?;
        files.insert(
            format!("ui_icons/StartPage/{}", asset.file_name().to_string_lossy()),
            fs::read(asset.path())?,
        );
    }
    for theme in THEMES {
        for name in ["List", "List-Selected", "Close", "Checkmark"] {
            let path =
                format!("content/studio_svg_textures/Lua/Tutorials/{theme}/Standard/{name}@2x.png");
            files.insert(
                format!("ui_icons/{theme}/Tutorials{name}.png"),
                fs::read(root.join(path))?,
            );
        }
    }
    animation::extract(root, entries, [studio, local], &mut files)?;
    adaptive_animation::extract(root, entries, &mut files)?;
    files.insert(
        "graph_editor.json".into(),
        animation_graph::extract(root, entries)?,
    );
    device_frames(root, &exe, &mut files)?;
    let languages = exe.languages().filter(|(name, _)| !name.starts_with("en-"));
    files.extend(languages.map(|(name, table)| (format!("languages/{name}"), table.to_vec())));
    if let Ok(scripts) = plugin("/ControlsEmulator.rbxm") {
        controller_assets(root, &scripts, &mut files)?;
    }
    // DeveloperFramework/Style/Themes, ToggleButton and Checkbox.
    for (folder, states) in [
        (
            "RoactStudioWidgets",
            &[
                "toggle_on",
                "toggle_off",
                "toggle_disable",
                "toggle_on_disable",
            ][..],
        ),
        (
            "DeveloperFramework",
            &[
                "checkbox_checked",
                "checkbox_unchecked",
                "checkbox_unchecked_disabled",
            ][..],
        ),
    ] {
        for state in states {
            for theme in ["dark", "light"] {
                let file = format!("{state}_{theme}.png");
                let path = root.join(format!("StudioContent/textures/{folder}/{file}"));
                if path.is_file() {
                    files.insert(format!("ui_icons/player/{file}"), fs::read(path)?);
                }
            }
        }
    }
    // KnowledgeTutorials/TutorialCompletionDialog uses the same graphic at 0 and 180 degrees.
    let votes = "textures/DeveloperFramework/Votes";
    let thumb = fs::read(root.join(format!("StudioContent/{votes}/rating_up_white.png")))?;
    let mut png = std::io::Cursor::new(Vec::new());
    image::load_from_memory(&thumb)?
        .rotate180()
        .write_to(&mut png, image::ImageFormat::Png)?;
    files.insert(format!("content/{votes}/rating_up_white.png"), thumb);
    files.insert(
        format!("content/{votes}/rating_down_white.png"),
        png.into_inner(),
    );
    // DeveloperFramework TableHeaderCell rotates the same image by -90 or +90 degrees.
    let arrow = root.join("StudioContent/textures/DeveloperFramework/Table/sort_arrow.png");
    if arrow.is_file() {
        let arrow = image::open(arrow)?;
        for (name, image) in [("up", arrow.rotate270()), ("down", arrow.rotate90())] {
            let mut png = std::io::Cursor::new(Vec::new());
            image.write_to(&mut png, image::ImageFormat::Png)?;
            files.insert(
                format!("content/textures/DeveloperFramework/Table/sort_{name}.png"),
                png.into_inner(),
            );
        }
    }
    for e in entries {
        if let Some(path) = e.path.strip_prefix("StudioContent/textures/")
            && (path.starts_with("MaterialGenerator/Materials/")
                || path.starts_with("MaterialManager/")
                || path.starts_with("TextureViewer/")
                || path == "GameSettings/ModeratedAsset.jpg"
                || path == "GameSettings/ToolbarIcon.png"
                || path == "GameSettings/Warning.png"
                || path == "Cursors/FocusLocation.png"
                || path == "DeviceEmulator/emulator.png"
                || path.starts_with("StudioCameraUI/")
                || path.starts_with("UserInputPlaybackPlugin/")
                || path.starts_with("VRStatus/")
                || path == "LoginPage/Background.png"
                || path == "LoginPage/RobloxStudioLockupLoginPage.png"
                || path == "StudioSharedUI/ready@2x.png"
                || path == "StudioSharedUI/Undo.png"
                || path == "StudioSharedUI/MeatballMenu.png"
                || path == "StudioSharedUI/arrowSpritesheet.png"
                || path == "StudioSharedUI/alert_error@2x.png"
                || path == "StudioSharedUI/alert_warning@2x.png"
                || path.starts_with("CollisionGroupsEditor/")
                || path.starts_with("Debugger/")
                || path.starts_with("DeveloperFramework/checkbox_")
                || path.starts_with("DeveloperFramework/PageNavigation/")
                || path == "DeveloperFramework/close.png"
                || path == "StudioToolbox/ArrowDownIconWhite.png"
                || path == "StudioToolbox/Clear.png"
                || path == "StudioToolbox/ClearHover.png"
                || path == "StudioToolbox/DeleteButton.png"
                || path == "StudioToolbox/alert-icon-small.png"
                || path == "StudioToolbox/AssetPreview/close.png"
                || path == "StudioToolbox/AssetPreview/play_button.png"
                || path == "StudioToolbox/AssetPreview/MAGNIFIER_PH.png"
                || path == "StudioToolbox/AssetPreview/pause_button.png")
        {
            files.insert(
                format!("content/textures/{path}"),
                fs::read(root.join(&e.path))?,
            );
        }
    }
    files.insert(
        "rig_generator.json".into(),
        rig::extract(root, entries, &shared)?,
    );
    for tab in [
        "Tabs/Shop",
        "Tabs/Inventory",
        "Tabs/Recent",
        "Tabs/MyCreations",
        "List",
        "Gallery",
        "ArrowDownIconWhite",
    ] {
        let path = root.join(format!("StudioContent/textures/StudioToolbox/{tab}.png"));
        if path.is_file() {
            let name = tab.trim_start_matches("Tabs/");
            let bytes = fs::read(path)?;
            if name == "ArrowDownIconWhite" {
                // DropdownMenu rotates its arrow by 180 degrees while open.
                let mut png = std::io::Cursor::new(Vec::new());
                image::load_from_memory(&bytes)?
                    .rotate180()
                    .write_to(&mut png, image::ImageFormat::Png)?;
                files.insert(
                    "ui_icons/Dark/ToolboxArrowUpIconWhite.png".into(),
                    png.into_inner(),
                );
            }
            files.insert(format!("ui_icons/Dark/Toolbox{name}.png"), bytes);
        }
    }
    for face in [
        "FiraMono-Regular.ttf",
        "FiraMono-Bold.ttf",
        "SourceSansPro-Regular.ttf",
        "SourceSansPro-Bold.ttf",
    ] {
        let path = root.join("StudioFonts").join(face);
        if path.is_file() {
            files.insert(format!("ui_fonts/{face}"), fs::read(path)?);
        }
    }
    for (name, png) in &mut files {
        if name.starts_with("ui_icons/")
            && ["nchecked", "RadioOff"].iter().any(|n| name.contains(n))
            && let Some(strong) = strong_box(png)?
        {
            *png = strong;
        }
    }
    let shared = |dir: &'static str, names: &'static [&'static str]| {
        THEMES.iter().flat_map(move |theme| {
            names.iter().flat_map(move |name| {
                ["", "@2x"].map(|scale| {
                    format!("studio_svg_textures/{dir}/{theme}/Standard/{name}{scale}.png")
                })
            })
        })
    };
    for name in ["dark", "light", "disabled_dark", "disabled_light"]
        .map(|n| format!("textures/DeveloperFramework/checkbox_unchecked_{n}.png"))
        .into_iter()
        .chain(shared("Shared/Utility", &["RadioOff", "CheckboxOff"]))
        .chain(shared(
            "Lua/Explorer",
            &["checkBox_unchecked", "uncheckedBox"],
        ))
        .chain(shared("Lua/FindReplaceAll", &["CheckboxOff"]))
    {
        let read = |dir: &&str| fs::read(root.join(dir).join(&name)).ok();
        if let Some(png) = ["content", "StudioContent"].iter().find_map(read)
            && let Some(strong) = strong_box(&png)?
        {
            files.insert(format!("ui_icons/strong/{name}"), strong);
        }
    }
    files.insert(FILE.into(), serde_json::to_vec(&spec)?);
    for name in [
        FILE,
        "animation.json",
        "avatar_colors.json",
        "plugin_management.json",
        "terrain.json",
    ] {
        if let Some(bytes) = files.get_mut(name) {
            let mut v = serde_json::from_slice(bytes)?;
            keep_text_readable(&mut v);
            *bytes = serde_json::to_vec(&v)?;
        }
    }
    Ok(files.into_iter().collect())
}

// ControlsEmulator/Resources/DeviceControlData declares the layout for each
// controller. Preserve the normalized coordinates and enum names from Studio.
fn controller_assets(
    root: &Path,
    scripts: &BTreeMap<String, Vec<u8>>,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    use serde_json::{Value, json};
    fn literal(value: &V) -> Value {
        match value {
            V::Num(n) => json!(n),
            V::Bool(b) => json!(b),
            V::Str(s) => json!(s.as_ref()),
            V::Path(p) => json!(p.rsplit('.').next()),
            V::Call(_, args) => Value::Array(args.iter().map(literal).collect()),
            V::Tab(t) => Value::Object(
                t.borrow()
                    .fields
                    .iter()
                    .map(|(k, v)| (k.to_string(), literal(v)))
                    .collect(),
            ),
            V::Guard(_, value) => literal(value),
            V::Nil | V::Closure(_) => Value::Null,
        }
    }
    let definitions = module(scripts, "/Util/KeyNamesConstants")?.eval();
    let mut controllers = BTreeMap::new();
    for (name, data) in scripts
        .iter()
        .filter(|(p, _)| p.contains("/Src/Resources/DeviceControlData/"))
    {
        let id = name.rsplit('/').next().unwrap();
        let layout = rbx::load(data)?.eval();
        controllers.insert(id, literal(&layout));
    }
    let info =
        json!({"layouts":controllers, "keys":literal(&definitions)["KEY_NAMES_DEFINITIONS"]});
    files.insert(
        "ui_icons/controllers.json".into(),
        serde_json::to_vec(&info)?,
    );
    for entry in fs::read_dir(root.join("StudioContent/textures/ControlsEmulator"))? {
        let file = entry?.path();
        if file.extension().is_some_and(|ext| ext == "png") {
            files.insert(
                format!(
                    "ui_icons/controllers/{}",
                    file.file_name().unwrap().to_string_lossy()
                ),
                fs::read(file)?,
            );
        }
    }
    Ok(())
}

// The engine reports logical screen dimensions, but the bezels and their insets
// live in Qt resources and are specified in image pixels.
fn device_frames(
    root: &Path,
    exe: &qrc::Resources<'_>,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    // Builder Icons are addressed by name. Their private-use codepoints can move.
    let font = root.join("ExtraContent/LuaPackages/Packages/_Index/BuilderIcons/BuilderIcons/Font/BuilderIcons-Regular.ttf");
    if let Ok(bytes) = fs::read(font)
        && let Ok(face) = ttf_parser::Face::parse(&bytes, 0)
        && let Some(map) = face.tables().cmap
        && let Some(post) = face.tables().post
        && let Some(raw) = face.raw_face().table(ttf_parser::Tag::from_bytes(b"post"))
        && raw.starts_with(&[0, 2, 0, 0])
    {
        // BuilderIcons has an empty .notdef name. ttf-parser's names iterator
        // returns None for that entry, so advance it once per PostScript name.
        let mut names = post.names();
        let names: Vec<_> = (0..face.number_of_glyphs()).map(|_| names.next()).collect();
        let name = |id: ttf_parser::GlyphId| {
            let i = 34 + usize::from(id.0) * 2;
            let index = u16::from_be_bytes(raw.get(i..i + 2)?.try_into().ok()?);
            *names.get(usize::from(index.checked_sub(258)?))?
        };
        let mut glyphs = BTreeMap::new();
        for table in map.subtables.into_iter().filter(|t| t.is_unicode()) {
            table.codepoints(|cp| {
                if let Some(name) = table.glyph_index(cp).and_then(name)
                    && let Some(ch) = char::from_u32(cp)
                {
                    glyphs.insert(name, ch);
                }
            });
        }
        files.insert("ui_icons/builder.json".into(), serde_json::to_vec(&glyphs)?);
    }
    let Some(path) = exe.find("/EmulatedDevices.xml") else {
        return Ok(());
    };
    let bytes = exe.get(path)?;
    let doc = xml(std::str::from_utf8(&bytes)?)?;
    let mut frames = BTreeMap::new();
    for node in doc.descendants().filter(|n| n.has_tag_name("Device")) {
        let picture = node
            .attribute("wireframe_image_filename")
            .and_then(|file| Some((file, exe.find(&format!("/DeviceWireframes/{file}"))?)));
        let id = node.attribute("device_id").context("missing device id")?;
        let number = |name| node.attribute(name).and_then(|v| v.parse::<f32>().ok());
        frames.insert(
            id,
            serde_json::json!({
                "image": picture.map(|(file, _)| file),
                "origin": [number("wireframe_screen_x").unwrap_or(0.0), number("wireframe_screen_y").unwrap_or(0.0)],
                "scale": number("wireframe_scale").unwrap_or(1.0),
                "resolution": number("resolution_scale").unwrap_or(1.0),
            }),
        );
        if let Some((file, image)) = picture {
            files.insert(
                format!("ui_icons/devices/{file}"),
                exe.get(image)?.into_owned(),
            );
        }
    }
    files.insert("ui_icons/devices.json".into(), serde_json::to_vec(&frames)?);
    Ok(())
}
