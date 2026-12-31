//! Studio Assistant's public feed. A session reads it only on first use.
use super::Studio;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const URL: &str = "https://create.roblox.com/docs/best-practices.json";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Guide {
    schema_version: u32,
    updated_at: Option<String>,
    features: Vec<Feature>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Feature {
    id: String,
    name: String,
    area: String,
    status: String,
    summary: String,
    apis: Vec<String>,
    replaces: Vec<String>,
    guidance: String,
    docs_url: String,
    guide_url: String,
}

impl Studio {
    pub(super) fn practices(&mut self, a: &Value) -> Result<Value, String> {
        if self.practices.is_none() {
            let body = renium_fetch::text(URL).map_err(|e| e.to_string())?;
            let mut guide: Guide = serde_json::from_str(&body).map_err(|e| e.to_string())?;
            guide.features.retain(|f| {
                !f.id.is_empty()
                    && !f.name.is_empty()
                    && !f.summary.is_empty()
                    && matches!(f.status.as_str(), "" | "stable" | "beta" | "deprecated")
            });
            if guide.schema_version != 1 || guide.features.is_empty() {
                return Err(format!("Unrecognized best practices feed at {URL}"));
            }
            self.practices = Some(guide);
        }
        Ok(self.practices.as_ref().unwrap().search(
            a["query"].as_str().unwrap_or_default(),
            a["area"].as_str().unwrap_or_default(),
        ))
    }
}

impl Guide {
    fn search(&self, query: &str, area: &str) -> Value {
        let lower = query.to_lowercase();
        let words: BTreeSet<_> = lower.split_whitespace().collect();
        let mut found = Vec::new();
        let mut areas = BTreeSet::new();
        for f in &self.features {
            if !f.area.is_empty() {
                areas.insert(f.area.as_str());
            }
            if !area.is_empty() && !f.area.eq_ignore_ascii_case(area) {
                continue;
            }
            let hits = f.score(&words);
            if hits > 0 || words.is_empty() {
                found.push((std::cmp::Reverse(hits), f));
            }
        }
        // Equal scores keep the publisher's order.
        found.sort_by_key(|x| x.0);
        let total = found.len();
        if !words.is_empty() {
            found.truncate(5);
        }
        let mut result = vec![match &self.updated_at {
            Some(date) => format!("Roblox best practices, updated {date}."),
            None => "Roblox best practices.".into(),
        }];
        if found.is_empty() || found.len() > 15 {
            let areas = areas.into_iter().collect::<Vec<_>>().join(", ");
            if found.is_empty() {
                result.push(format!(
                    "No listed feature matches. Available areas: {areas}. Every listed feature:"
                ));
                result.push(headlines(self.features.iter()));
            } else {
                result.push(headlines(found.iter().map(|(_, f)| *f)));
                result.push(format!("For APIs and guidance, call this tool again with query, or with area (one of {areas})."));
            }
        } else {
            result.push(
                "Prefer these APIs over older equivalents you know. Avoid deprecated APIs.".into(),
            );
            result.extend(found.iter().map(|(_, f)| f.card()));
            let omitted = total - found.len();
            if omitted > 0 {
                result.push(format!(
                    "{omitted} more features matched. Use a narrower query to see them."
                ));
            }
            result.push("Load relevant skills with get_roblox_skill before building. For features without a skill, use http_get to read the Guide or Docs.".into());
        }
        let ids: Vec<_> = found.iter().map(|(_, f)| &f.id).collect();
        json!({"text": result.join("\n\n"), "structuredContent":{"updatedAt":self.updated_at, "features":ids}})
    }
}

fn headlines<'a>(features: impl Iterator<Item = &'a Feature>) -> String {
    let mut lines = vec![];
    for f in features {
        let mut line = format!("- {}", f.name);
        if f.status == "deprecated" {
            let apis = f.apis[..f.apis.len().min(3)].join(", ");
            line += &format!(" [DEPRECATED] Don't use {apis}");
        }
        if !f.replaces.is_empty() {
            let old = f.replaces[..f.replaces.len().min(2)].join(", ");
            line += &format!(" (replaces {old})");
        }
        lines.push(line);
    }
    lines.join("\n")
}

impl Feature {
    fn score(&self, words: &BTreeSet<&str>) -> usize {
        if words.is_empty() {
            return 0;
        }
        let fields = [
            &self.name,
            &self.id,
            &self.area,
            &self.summary,
            &self.guidance,
        ];
        let mut text = String::new();
        for field in fields.into_iter().chain(&self.apis).chain(&self.replaces) {
            text.push_str(field);
            text.push('\n');
        }
        let lower = text.to_lowercase();
        words.iter().filter(|&&w| lower.contains(w)).count()
    }

    fn card(&self) -> String {
        let mut tags = vec![];
        match self.status.as_str() {
            "beta" => tags.push("BETA"),
            "deprecated" => tags.push("DEPRECATED"),
            _ => {}
        }
        if !self.area.is_empty() {
            tags.push(&self.area);
        }
        let mut title = format!("## {}", self.name);
        if !tags.is_empty() {
            title += &format!(" ({})", tags.join(", "));
        }
        let mut lines = vec![title, self.summary.clone()];
        let apis = if self.status == "deprecated" {
            "Deprecated, don't use"
        } else {
            "APIs"
        };
        for (label, text) in [
            (apis, &self.apis.join(", ")),
            ("Instead of", &self.replaces.join("; ")),
            ("Guidance", &self.guidance),
            ("Docs", &self.docs_url),
            ("Guide", &self.guide_url),
        ] {
            if !text.is_empty() {
                lines.push(format!("{label}: {text}"));
            }
        }
        if self.status == "beta" {
            lines.push(
                "Check whether this beta is enabled for the place before debugging it.".into(),
            );
        }
        lines.join("\n")
    }
}

#[test]
fn matches_distinct_words_and_keeps_feed_order_for_ties() {
    let guide: Guide = serde_json::from_value(json!({"schemaVersion":1, "features":[
        {"id":"a","area":"input","apis":["First"]},
        {"id":"b","area":"input","replaces":["First"], "guidance":"second"},
        {"id":"c","area":"input","summary":"second"},
        {"id":"d","area":"input2","name":"First Second"}
    ]}))
    .unwrap();
    let result = guide.search("SECOND second first", "Input");
    assert_eq!(
        result["structuredContent"]["features"],
        json!(["b", "a", "c"])
    );
}
