//! CancellableDialog.rbxm: MainPlugin's open-place dialog as its components style it. Each
//! component's sheet gives the layout; the plugin's theme sheets and DeveloperFramework's tokens
//! give the colours, which createStyleSheet snaps to the palette.
use super::*;

#[derive(Serialize)]
pub(super) struct Spec {
    /// DialogContainer's Title, getText("Plugin", "Title"): useDialogWidget's caption.
    title: String,
    /// DialogContainer: MinimumDialogSize, its UIPadding and list padding.
    size: Size,
    padding: u32,
    gap: u32,
    /// ThumbnailAndTextInfo: ThumbnailSize, the Thumbnail's corner, ThumbnailToContentPadding.
    thumbnail: Size,
    corner: u32,
    thumbnail_gap: u32,
    /// TextInfo: list padding, IconSize, IconToContentPadding, the StatusTextFrame's height
    /// and list padding.
    text_gap: u32,
    icon: Size,
    icon_gap: u32,
    status: [u32; 2],
    /// CancelButton: UIPadding (top, left) and X-Corner's radius.
    button: [u32; 2],
    button_corner: u32,
    /// PluginStyles: NormalTextSize and TextDisabledTransparency.
    text: u32,
    disabled: f64,
    /// Shimmer: RoundedCorner8 and its UIGradient's transparency keypoints.
    shimmer_corner: u32,
    shimmer: Vec<[f64; 2]>,
    /// TextInfo's spinner tween, in seconds per turn.
    spin: f64,
    cancel: String,
    themes: BTreeMap<&'static str, Theme>,
}

#[derive(Serialize)]
struct Theme {
    spinner: String,
    /// CancelButton's UIStroke: thickness and transparency.
    stroke: [f64; 2],
    colors: BTreeMap<&'static str, String>,
}

pub(super) fn extract(scripts: &BTreeMap<String, Vec<u8>>) -> Result<Spec> {
    let mut sheet = Sheets::default();
    for m in [
        "Resources/PluginStyles",
        "Components/DialogContainer/styles",
        "Components/ThumbnailAndTextInfo/styles",
        "Components/TextInfo/styles",
        "Components/CancelButton/styles",
        "Components/Shimmer/styles",
    ] {
        // A component's styles module is one createStyleRule; its fourth argument holds the
        // attributes the component reads (MinimumDialogSize, ThumbnailSize…).
        let v = module(scripts, &format!("CancellableDialog/Src/{m}"))?.eval();
        match args(&v, "createStyleRule") {
            Some(a) => {
                sheet.tokens.extend(a.get(3).and_then(table));
                sheet.rules.push(v);
            }
            None => sheet.add(v).with_context(|| m.to_owned())?,
        }
    }
    // StudioMixins is a list of rules, X-Corner's among them.
    let mixins = module(scripts, "/DeveloperFramework/Styling/StudioMixins")?.eval();
    sheet.rules.extend(items(Some(&mixins)));
    let rule = |path: &[&str], key: &str| {
        sheet
            .rule(path, key)
            .with_context(|| format!("CancellableDialog {path:?} {key}"))
    };
    let px = |path: &[&str], key: &str| {
        sheet
            .px(&rule(path, key)?)
            .with_context(|| format!("CancellableDialog {path:?} {key} px"))
    };
    let size = |name: &str| {
        (sheet.token(name).and_then(|v| sheet.size(&v)))
            .with_context(|| format!("CancellableDialog {name}"))
    };
    let number = |name: &str| match sheet.resolve(V::Str(format!("${name}").into())) {
        Some(V::Num(n)) => Ok(n),
        _ => bail!("CancellableDialog {name}"),
    };
    let (container, info, text, cancel) = (
        ".Component-DialogContainer",
        ".Component-ThumbnailAndTextInfo",
        ".Component-TextInfo",
        [".Component-CancelButton", ">> .Cancel-Button"],
    );
    let chunk = |m: &str| module(scripts, &format!("CancellableDialog/Src/Components/{m}"));
    let mut shimmer = Vec::new();
    chunk("Shimmer")?.visit_calls(false, |f, a| {
        if let ("NumberSequenceKeypoint.new", [V::Num(t), V::Num(v)]) = (f, a) {
            shimmer.push([*t, *v]);
        }
    });
    let mut spin = None;
    chunk("TextInfo")?.visit_calls(false, |f, a| {
        if let ("TweenInfo.new", [V::Num(s), ..]) = (f, a) {
            spin = Some(*s);
        }
    });
    let strings = (scripts.iter())
        .find(|(p, _)| p.ends_with("CancellableDialog/Src/Resources/Localization/SourceStrings"))
        .context("CancellableDialog SourceStrings")?
        .1;
    let strings = serde_json::from_slice::<Vec<serde_json::Value>>(strings)?;
    let string = |key: &str| {
        (strings.iter())
            .find(|s| s["key"] == format!("Studio.CancellableDialog.{key}"))
            .and_then(|s| s["values"]["en-us"].as_str().or(s["source"].as_str()))
            .map(str::to_owned)
            .with_context(|| format!("CancellableDialog {key}"))
    };
    let cancel_text = string("Button.Cancel")?;

    let palette = palette::Palette::load(scripts)?;
    let mut themes = BTreeMap::new();
    for theme in THEMES {
        let style = module(scripts, &format!("/Src/Resources/PluginStyles{theme}Theme"))?;
        let mut sheet = Sheets::default();
        sheet.add(style.eval())?;
        let tokens = avatar::tokens(scripts, theme, &style)?;
        let mut colors = BTreeMap::new();
        for (role, path, key) in [
            ("Background", &[container][..], "BackgroundColor3"),
            ("Title", &[text, ">> .TitleText"], "TextColor3"),
            ("Subtitle", &[text, ">> .SubtitleText"], "TextColor3"),
            (
                "Status",
                &[text, ">> .StatusTextFrame", ">> .StatusText"],
                "TextColor3",
            ),
            ("Button", &cancel, "BackgroundColor3"),
            ("ButtonText", &cancel, "TextColor3"),
            (
                "ButtonHover",
                &[cancel[0], cancel[1], ".Enabled :hover"],
                "BackgroundColor3",
            ),
            ("Stroke", &[cancel[0], cancel[1], "::UIStroke"], "Color"),
            (
                "Shimmer",
                &[".Component-Shimmer", ">> .ShimmerForeground"],
                "BackgroundColor3",
            ),
        ] {
            let c = (tokens.rgba(&rule(path, key)?, false))
                .with_context(|| format!("CancellableDialog {theme} {role}"))?
                .map(|c| (c * 255.).round() as u8);
            colors.insert(role, palette.snap(&hex(c[0], c[1], c[2], 255))?);
        }
        let n = |name: &str| match sheet.resolve(V::Str(format!("${name}").into())) {
            Some(V::Num(n)) => Ok(n),
            _ => bail!("CancellableDialog {theme} {name}"),
        };
        let Some(V::Str(spinner)) = sheet.token("LoadingSpinnerImage") else {
            bail!("CancellableDialog {theme} LoadingSpinnerImage")
        };
        themes.insert(
            theme,
            Theme {
                spinner: spinner.trim_start_matches("rbxasset://").to_owned(),
                stroke: [
                    n("CancelButtonBorderSizePixel")?,
                    n("CancelButtonBorderTransparency")?,
                ],
                colors,
            },
        );
    }
    Ok(Spec {
        title: string("Plugin.Title")?,
        size: size("MinimumDialogSize")?,
        padding: px(&[container, "::UIPadding"], "PaddingTop")?,
        gap: px(&[container, "::UIListLayout"], "Padding")?,
        thumbnail: size("ThumbnailSize")?,
        corner: px(&[info, ">> .Thumbnail", "::UICorner"], "CornerRadius")?,
        thumbnail_gap: sheet
            .token("ThumbnailToContentPadding")
            .and_then(|v| sheet.px(&v))
            .context("ThumbnailToContentPadding")?,
        text_gap: px(&[text, "::UIListLayout"], "Padding")?,
        icon: size("IconSize")?,
        icon_gap: sheet
            .token("IconToContentPadding")
            .and_then(|v| sheet.px(&v))
            .context("IconToContentPadding")?,
        status: [
            sheet
                .size(&rule(&[text, ">> .StatusTextFrame"], "Size")?)
                .context("StatusTextFrame Size")?[1],
            px(&[text, ">> .StatusTextFrame", "::UIListLayout"], "Padding")?,
        ],
        button: [
            px(&[cancel[0], cancel[1], "::UIPadding"], "PaddingTop")?,
            px(&[cancel[0], cancel[1], "::UIPadding"], "PaddingLeft")?,
        ],
        button_corner: px(&[".X-Corner ::UICorner"], "CornerRadius")?,
        text: number("NormalTextSize")? as u32,
        disabled: number("TextDisabledTransparency")?,
        // No sheet defines $CornerSize8: the UICorner keeps its default radius.
        shimmer_corner: rule(
            &[".Component-Shimmer", ">> .RoundedCorner8 ::UICorner"],
            "CornerRadius",
        )
        .map(|v| sheet.px(&v).unwrap_or(8))?,
        shimmer,
        spin: spin.context("TextInfo TweenInfo")?,
        cancel: cancel_text,
        themes,
    })
}
