//! The Start Page's Home: Discover's fallback list, InfoTile's PluginStyles colours and
//! metrics, the pages Pages inserts after its list, and the em of a Roblox TextSize.
use super::*;

#[derive(Serialize)]
pub(super) struct Spec {
    start_colors: BTreeMap<&'static str, BTreeMap<&'static str, String>>,
    start_shimmer: BTreeMap<&'static str, Vec<[f64; 2]>>,
    start_spinner: Vec<(String, [u32; 4])>,
    start_close: Vec<(String, [u32; 4])>,
    pub(super) start_os_link: String,
    tutorial_success: Vec<(String, [u32; 4])>,
    start_placeholders: Vec<[String; 4]>,
    start_tile: Tile,
    start_empty: NoResults,
    start_group_menu: BTreeMap<&'static str, u32>,
    /// Builder Sans draws a Roblox TextSize as its line box: ascender to descender. A
    /// TextSize is this many em.
    builder_em: f64,
    /// Pages' conditional `table.insert` entries: TextKey, Icon, ActiveIcon.
    start_inserted: Vec<[String; 3]>,
}

/// PluginStyles: TilePadding, DescPadding (top, bottom), RoundedCorner8, TextSize, the
/// FontBold and Font line heights, SearchResultRowColumn's gap and PadScrollingCarouselLeft.
#[derive(Serialize)]
struct Tile {
    padding: u32,
    desc: [u32; 2],
    corner: u32,
    text: u32,
    bold_line: f64,
    line: f64,
    gap: u32,
    carousel_left: u32,
}

#[derive(Serialize)]
struct NoResults {
    image: BTreeMap<&'static str, String>,
    size: Size,
    place: u64,
    universe: u64,
}

/// A Link: a literal, or composeUrl of a base (CREATOR_HUB_URL, left relative) and a path.
fn link(v: &V) -> Option<String> {
    match v {
        V::Str(s) => Some(s.to_string()),
        V::Call(f, a) if f.ends_with("composeUrl") => {
            let base = match a.first() {
                Some(inner @ V::Call(..)) => link(inner)?,
                _ => String::new(),
            };
            let sep = if base.is_empty() || base.ends_with('/') {
                ""
            } else {
                "/"
            };
            match a.get(1) {
                Some(V::Str(path)) => Some(format!("{base}{sep}{path}")),
                _ => None,
            }
        }
        _ => None,
    }
}

/// The table arguments of a module's `table.insert(list, [pos,] item)` calls, in order.
fn inserts(m: &rbx::Chunk) -> Vec<Vec<V>> {
    let mut found = Vec::new();
    m.visit_calls(false, |f, a| {
        if f == "table.insert" {
            found.push(a.to_vec());
        }
    });
    found
}

pub(super) fn extract(
    start_page: &BTreeMap<String, Vec<u8>>,
    root: &Path,
    shared: &BTreeMap<(String, String), String>,
) -> Result<Spec> {
    // PlaceholderMomentumContent, which Discover shows when the feed request fails: its list,
    // then its inserts in order (SketchSeries first). The Studio Tour item, which the shell
    // adds itself, is left out.
    let calls = inserts(&module(
        start_page,
        "/Resources/PlaceholderMomentumContent",
    )?);
    let mut cells = match calls.first().and_then(|a| a.first()) {
        Some(V::Tab(list)) => list.borrow().items.clone(),
        _ => bail!("PlaceholderMomentumContent list"),
    };
    for call in &calls {
        match &call[1..] {
            [V::Num(at), item] => cells.insert(*at as usize - 1, item.clone()),
            [item] => cells.push(item.clone()),
            _ => bail!("PlaceholderMomentumContent insert"),
        }
    }
    let key = |t: &rbx::Tab, field: &str| match t.get(field) {
        Some(V::Call(f, a)) if f.ends_with("getText") => match a.last() {
            Some(V::Str(key)) => Some(key.to_string()),
            _ => None,
        },
        _ => None,
    };
    let start_placeholders = cells
        .iter()
        .filter_map(table)
        .filter(|t| t.borrow().get("LaunchTutorialOnClick").is_none())
        .map(|t| {
            let t = t.borrow();
            Some([
                text(&t, "ImageUrl")?,
                key(&t, "Name")?,
                key(&t, "Description")?,
                link(t.get("Link")?)?,
            ])
        })
        .collect::<Option<Vec<_>>>()
        .context("PlaceholderMomentumContent item")?;
    ensure!(!start_placeholders.is_empty(), "PlaceholderMomentumContent");

    // InfoTile's colours: StartPage's theme tokens, which its createStyleSheet snaps.
    let start_palette = palette::Palette::load(start_page)?;
    let mut sheet = Sheets::default();
    sheet.add(module(start_page, "/Resources/PluginStyles")?.eval())?;
    let mut start_colors = BTreeMap::new();
    let mut start_shimmer = BTreeMap::new();
    let mut image = BTreeMap::new();
    for theme in THEMES {
        let mut themed = Sheets::default();
        themed.add(module(start_page, &format!("/Resources/PluginStyles{theme}Theme"))?.eval())?;
        let sequence = themed
            .token("ShimmerGradientTransparency")
            .and_then(|v| table(&v))
            .context("StartPage ShimmerGradientTransparency")?;
        let mut keys = Vec::new();
        for point in &sequence.borrow().items {
            match args(point, "NumberSequenceKeypoint.new").as_deref() {
                Some([V::Num(t), V::Num(v), ..]) => keys.push([*t, *v]),
                _ => bail!("StartPage {theme} ShimmerGradientTransparency keypoint"),
            }
        }
        ensure!(
            keys.len() >= 2,
            "StartPage {theme} ShimmerGradientTransparency"
        );
        start_shimmer.insert(theme, keys);
        let Some(V::Str(asset)) = themed.token("NoExperiences") else {
            bail!("StartPage {theme} NoExperiences");
        };
        let file = asset
            .strip_prefix("rbxasset://textures/StartPage/")
            .context("NoExperiences texture")?;
        // Light asks for videoGameExp_leight.png, which is not there under this name.
        let file = &file.replace("leight", "light");
        if root
            .join("StudioContent/textures/StartPage")
            .join(file)
            .is_file()
        {
            image.insert(theme, file.clone());
        }
        let mut colors = BTreeMap::new();
        for key in [
            "TileBackground",
            "Border",
            "TextColor",
            "SemanticColorContentMuted",
            "Standard",
            "StandardDark",
            "TeamCreatePresenceOnlineColor",
            "ShimmerBackground",
            "ShimmerForeground",
            "PageBackground",
            "Contrast",
        ] {
            let color = themed
                .token(key)
                .or_else(|| sheet.token(key))
                .with_context(|| format!("StartPage {theme} {key}"))?;
            let literal = match (args(&color, "fromHex"), args(&color, "fromRGB")) {
                (Some(a), _) => match a.first() {
                    Some(V::Str(s)) => s.to_string(),
                    _ => bail!("StartPage {key} hex"),
                },
                (_, Some(a)) => match &a[..] {
                    [V::Num(r), V::Num(g), V::Num(b)] => hex(*r as u8, *g as u8, *b as u8, 255),
                    _ => bail!("StartPage {key} rgb"),
                },
                _ => bail!("StartPage {key} colour"),
            };
            let mut color = start_palette.snap(&literal)?;
            // A `<key>Transparency` token is the colour's alpha (ShimmerBackgroundTransparency).
            if let Some(V::Num(t)) = themed.token(&format!("{key}Transparency")) {
                color.push_str(&format!("{:02X}", ((1. - t) * 255.).round() as u8));
            }
            colors.insert(key, color);
        }
        // Foundation/Components/Alert's default type uses Extended.Yellow directly.
        let (bg, icon) = if theme == "Dark" {
            (1300, 500)
        } else {
            (200, 600)
        };
        for (key, step) in [("AlertBackground", bg), ("AlertIcon", icon)] {
            let yellow = shared
                .get(&("Extended".into(), format!("Yellow.Yellow_{step}")))
                .with_context(|| format!("StartPage Alert Yellow_{step}"))?;
            colors.insert(key, yellow.clone());
        }
        start_colors.insert(theme, colors);
    }

    let px = |path: &[&str], key: &str| {
        sheet
            .rule(path, key)
            .and_then(|v| sheet.px(&v))
            .with_context(|| format!("StartPage {path:?} {key}"))
    };
    let number = |path: &[&str], key: &str| match sheet.rule(path, key) {
        Some(V::Num(n)) => Ok(n),
        _ => bail!("StartPage {path:?} {key}"),
    };
    let token = |name: &str| {
        sheet
            .token(name)
            .and_then(|v| sheet.px(&v))
            .with_context(|| format!("StartPage token {name}"))
    };
    let start_tile = Tile {
        padding: px(&[".StartPage-TilePadding ::UIPadding"], "PaddingTop")?,
        desc: [
            px(&[".StartPage-DescPadding ::UIPadding"], "PaddingTop")?,
            px(&[".StartPage-DescPadding ::UIPadding"], "PaddingBottom")?,
        ],
        corner: px(&[".StartPage-RoundedCorner8 ::UICorner"], "CornerRadius")?,
        text: token("TextSize")?,
        bold_line: number(&[".StartPage-FontBold"], "LineHeight")?,
        line: number(&[".StartPage-Font"], "LineHeight")?,
        gap: px(
            &[".StartPage-SearchResultRowColumn", "::UIListLayout"],
            "Padding",
        )?,
        carousel_left: px(
            &[".StartPage-PadScrollingCarouselLeft ::UIPadding"],
            "PaddingLeft",
        )?,
    };

    // NoResultsFound.onActivated opens its own template, independently of New's default.
    let mut template = None;
    module(start_page, "/Foundation/Components/NoResultsFound")?.visit_calls(false, |f, args| {
        if f.ends_with(":openPlace")
            && let [_, V::Num(place), V::Num(universe), ..] = args
        {
            template = Some((*place as u64, *universe as u64));
        }
    });
    let (place, universe) = template.context("NoResultsFound openPlace")?;
    let size = sheet
        .rule(&[".StartPage-NoExperiences"], "Size")
        .and_then(|v| sheet.size(&v))
        .context("StartPage-NoExperiences size")?;
    let start_empty = NoResults {
        image,
        size,
        place,
        universe,
    };

    // Builder Sans' hhea ascender and descender against its units per em.
    let font = fs::read(root.join("content/fonts/BuilderSans-Regular.otf"))?;
    let word = |at: usize| -> Result<u16> {
        Ok(u16::from_be_bytes(
            font.get(at..at + 2)
                .context("truncated BuilderSans")?
                .try_into()?,
        ))
    };
    let count = word(4)? as usize;
    let table_at = |tag: &[u8]| -> Result<usize> {
        let r = (0..count)
            .map(|i| 12 + 16 * i)
            .find(|&r| font.get(r..r + 4) == Some(tag))
            .with_context(|| format!("BuilderSans {}", String::from_utf8_lossy(tag)))?;
        Ok(qrc::be32(&font, r + 8)? as usize)
    };
    let (head, hhea) = (table_at(b"head")?, table_at(b"hhea")?);
    let units = word(head + 18)?;
    let height = word(hhea + 4)? as i16 as i32 - word(hhea + 6)? as i16 as i32;
    ensure!(units > 0 && height > 0, "invalid BuilderSans metrics");
    let builder_em = f64::from(units) / f64::from(height);

    let start_inserted = inserts(&module(start_page, "/Foundation/Components/Pages")?)
        .iter()
        .filter_map(|a| table(a.get(1)?))
        .map(|t| {
            let t = t.borrow();
            Some([
                text(&t, "TextKey")?,
                text(&t, "Icon")?,
                text(&t, "ActiveIcon")?,
            ])
        })
        .collect::<Option<Vec<_>>>()
        .context("Pages insert")?;
    let menu = table(&module(start_page, "/Foundation/Components/PageMenu/Constants")?.eval())
        .context("PageMenu.Constants")?;
    let menu = menu.borrow();
    let mut start_group_menu = BTreeMap::new();
    for key in [
        "MENU_CONTENT_WIDTH",
        "GROUP_MENU_WIDTH",
        "GROUP_SORT_MENU_WIDTH",
        "MENU_MAX_HEIGHT",
        "GROUP_LIST_MAX_HEIGHT",
        "GROUP_SEARCH_THRESHOLD",
    ] {
        let Some(V::Num(n)) = menu.get(key) else {
            bail!("PageMenu.Constants.{key}");
        };
        start_group_menu.insert(key, *n as u32);
    }

    // FoundationImages.GetImageSetData defines one rectangle per resolution.
    let atlases = module(start_page, "/FoundationImages/Generated/GetImageSetData")?.tables();
    let sprites = |name: &str| -> Result<Vec<(String, [u32; 4])>> {
        let mut frames = Vec::new();
        for atlas in &atlases {
            let Some(sprite) = atlas.borrow().get(name).and_then(table) else {
                continue;
            };
            let sprite = sprite.borrow();
            let vector = |key| match sprite
                .get(key)
                .and_then(|v| args(v, "Vector2.new"))
                .as_deref()
            {
                Some([V::Num(x), V::Num(y)]) => Ok([*x as u32, *y as u32]),
                _ => bail!("Foundation {name} {key}"),
            };
            let Some(V::Str(sheet)) = sprite.get("ImageSet") else {
                bail!("Foundation {name} ImageSet");
            };
            let [x, y] = vector("ImageRectOffset")?;
            let [w, h] = vector("ImageRectSize")?;
            frames.push((sheet.to_string(), [x, y, w, h]));
        }
        frames.sort_by_key(|(_, rect)| rect[2]);
        ensure!(!frames.is_empty(), "Foundation {name}");

        Ok(frames)
    };

    Ok(Spec {
        start_colors,
        start_spinner: sprites("icons/status/loading_large")?,
        start_close: sprites("icons/navigation/close")?,
        start_os_link: module(
            start_page,
            "/SharedFlags/getFStringLuaStartPageOSDeprecationLink",
        )?
        .string_after("LuaStartPageOSDeprecationLink")
        .context("LuaStartPageOSDeprecationLink default")?,
        tutorial_success: sprites("icons/graphic/success_xlarge")?,
        start_shimmer,
        start_placeholders,
        start_tile,
        start_empty,
        start_group_menu,
        builder_em,
        start_inserted,
    })
}
