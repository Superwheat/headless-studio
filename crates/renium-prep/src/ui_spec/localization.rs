//! LocalizationTools before its package is stripped: strings and
//! `Src/Resources/PluginTheme` per theme over the DeveloperFramework styles
//! of the controls it draws (BaseTheme, TextLabel, LinkText, Button, ToggleButton).
use super::*;
use framework::Framework;
use serde_json::Value;

#[derive(Serialize)]
pub(super) struct Spec {
    strings: BTreeMap<String, String>,
    /// `Component.key` (and `Component.&Style.key`) to a color, number, text or enum item.
    styles: BTreeMap<&'static str, BTreeMap<String, Value>>,
}

pub(super) fn extract(root: &Path, entries: &[Entry]) -> Result<Spec> {
    let path = entries
        .iter()
        .find(|e| e.path.starts_with("BuiltIn") && e.path.ends_with("/LocalizationTools.rbxm"))
        .context("no LocalizationTools")?;
    let scripts = rbx::strings(&fs::read(root.join(&path.path))?)?;
    // The root maps component names to styles. The shell selects the themed arrow images.
    let tables = module(&scripts, "LocalizationTools/Src/Resources/PluginTheme")?.tables();
    let theme = tables
        .iter()
        .find(|t| t.borrow().get("MainView").is_some())
        .context("PluginTheme styles")?;
    let framework = Framework::load(&scripts)?;
    let mut base = Vec::new();
    for (prefix, suffix) in [
        ("", "Style/Themes/BaseTheme"),
        ("TextLabel.", "UI/Components/TextLabel/style"),
        ("LinkText.", "UI/Components/LinkText/style"),
        ("Button.", "UI/Components/DEPRECATED_Button/style"),
        ("ToggleButton.", "UI/Components/ToggleButton/style"),
    ] {
        let chunk = module(&scripts, &format!("/DeveloperFramework/{suffix}"))?;
        let style = table(&chunk.eval())
            .or_else(|| {
                chunk.tables().into_iter().find(|t| {
                    let t = t.borrow();
                    t.get("Font").is_some() || t.get("Size").is_some()
                })
            })
            .with_context(|| format!("DeveloperFramework {suffix}"))?;
        base.push((prefix, style));
    }
    let mut styles = BTreeMap::new();
    for (i, name) in THEMES.iter().enumerate() {
        let mut out = BTreeMap::new();
        for (prefix, style) in &base {
            framework.flatten(i, &style.borrow(), prefix, &mut out);
        }
        // The plugin joins its overrides over each control's own style.
        framework.flatten(i, &theme.borrow(), "", &mut out);
        styles.insert(*name, out);
    }
    Ok(Spec {
        strings: plugin_labels(&scripts, "LocalizationTools")?,
        styles,
    })
}
