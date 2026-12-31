//! Tutorials' StudioTour3, the tour TutorialService launches in the place that
//! StartPageService:startTutorial opens. The steps keep the module's own fields: the shell
//! hands them to the backend's runner (`tour.luau`) and draws the TourWidget from its state.
use super::*;

#[derive(Serialize)]
pub(super) struct Spec {
    /// `allowedPlaceIds`: the places the tour runs in.
    places: Vec<u64>,
    steps: Vec<serde_json::Value>,
    /// Tutorials' SourceStrings below `Studio.Tutorials.`.
    text: BTreeMap<String, String>,
}

/// Paths, unevaluated calls and closures stay recognisable for the shell.
fn json(v: &V) -> serde_json::Value {
    use serde_json::{Value, json};
    match v {
        V::Nil => Value::Null,
        V::Bool(b) => json!(b),
        V::Num(n) => json!(n),
        V::Str(s) => json!(&**s),
        V::Path(p) => json!({ "path": &**p }),
        V::Call(f, args) => {
            json!({ "call": &**f, "args": args.iter().map(json).collect::<Vec<_>>() })
        }
        V::Guard(_, v) => json(v),
        V::Closure(_) => json!({ "fn": true }),
        V::Tab(t) => {
            let t = t.borrow();
            if t.fields.is_empty() {
                Value::Array(t.items.iter().map(json).collect())
            } else {
                Value::Object(
                    t.fields
                        .iter()
                        .map(|(k, v)| (k.to_string(), json(v)))
                        .collect(),
                )
            }
        }
    }
}

pub(super) fn extract(scripts: &BTreeMap<String, Vec<u8>>) -> Result<Spec> {
    // The flag's DefineFastFlag default; no rollout sets it.
    let tour = module(scripts, "/Src/Tutorials/StudioTour3")?
        .eval_with(&[("TutorialsFixUnsupportedRibbonHomeWidget", false)]);
    let tour = table(&tour).context("StudioTour3")?;
    let tour = tour.borrow();
    let places = items(tour.get("allowedPlaceIds"))
        .iter()
        .filter_map(|v| match v {
            V::Num(n) => Some(*n as u64),
            _ => None,
        })
        .collect();
    let steps: Vec<_> = items(tour.get("steps")).iter().map(json).collect();
    ensure!(!steps.is_empty(), "StudioTour3 steps");
    Ok(Spec {
        places,
        steps,
        text: plugin_labels(scripts, "Tutorials")?,
    })
}

pub(super) const HIGHLIGHTER_LANGUAGE: &str = "/DeveloperFramework/Util/Highlighter/Lexer/Language";

#[derive(Serialize)]
pub(super) struct KnowledgeSpec {
    text: BTreeMap<String, String>,
    creators: serde_json::Value,
    language: serde_json::Value,
    scan_ms: u32,
    up: String,
    down: String,
    complete: String,
}

pub(super) fn knowledge(
    scripts: &BTreeMap<String, Vec<u8>>,
    tokens: &BTreeMap<(String, String), String>,
    scan_ms: Option<u32>,
) -> Result<KnowledgeSpec> {
    // Keep the full numeric CreatorTargetId, including the IDs above u32::MAX.
    let creators = json(&module(scripts, "/Src/Util/getTutorialSource/trustedCreators")?.eval());
    ensure!(
        creators.as_array().is_some_and(|a| !a.is_empty()),
        "KnowledgeTutorials trustedCreators"
    );
    let mut language = json(&module(scripts, HIGHLIGHTER_LANGUAGE)?.eval());
    let libraries = language["libraries"]
        .as_object_mut()
        .context("KnowledgeTutorials highlighter libraries")?;
    // Language fills this table with Enum:GetEnums() at runtime. An absent
    // library has the same member lookup as its empty static placeholder.
    if matches!(libraries.get("Enum"), Some(serde_json::Value::Array(a)) if a.is_empty()) {
        libraries.remove("Enum");
    }
    let extended = |color: &str| {
        tokens
            .get(&("Extended".into(), color.into()))
            .cloned()
            .with_context(|| format!("KnowledgeTutorials Extended.{color}"))
    };
    Ok(KnowledgeSpec {
        text: plugin_labels(scripts, "KnowledgeTutorials")?,
        creators,
        language,
        // Bin/defineLuaFlags: KnowledgeTutorialsAssetScanMaxMs.
        scan_ms: scan_ms.unwrap_or(5),
        up: extended("Green.Green_500")?,
        down: extended("Red.Red_600")?,
        complete: extended("Green.Green_600")?,
    })
}
