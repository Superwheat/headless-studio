//! DeveloperStorybook/Src/Util/findStorybooks. Collect the built-in libraries
//! before their packages are stripped. No module source enters the UI spec.
use super::*;

#[derive(Serialize)]
pub(super) struct Item {
    name: String,
    icon: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<Item>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    examples: Vec<(String, String)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    swatches: framework::Swatches,
    #[serde(skip_serializing_if = "String::is_empty")]
    title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    summary: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    docs: Vec<[String; 4]>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    controls: BTreeMap<String, serde_json::Value>,
}

pub(super) fn optional_cell(at: &str, value: &serde_json::Value) -> bool {
    let Some((row, column)) = at.rsplit_once("][") else {
        return false;
    };
    match column {
        "1]" if row.contains(".examples[") => value == "",
        "1]" | "2]" | "3]" if row.contains(".docs[") => value == "",
        "1]" if row.contains(".swatches[") => value.as_array().is_some_and(Vec::is_empty),
        _ => false,
    }
}

impl Item {
    fn new(name: &str, icon: &'static str) -> Self {
        Self {
            name: name.into(),
            icon,
            children: Vec::new(),
            examples: Vec::new(),
            swatches: Vec::new(),
            title: String::new(),
            summary: String::new(),
            docs: Vec::new(),
            controls: BTreeMap::new(),
        }
    }

    fn insert(&mut self, path: &str, source: &[u8]) -> &mut Item {
        if let Some((folder, path)) = path.split_once('/') {
            if self
                .children
                .last()
                .is_none_or(|c| c.name != folder || c.icon != "Folder")
            {
                self.children.push(Self::new(folder, "Folder"));
            }
            self.children.last_mut().unwrap().insert(path, source)
        } else {
            let mut item = Self::new(path, "Story");
            // InfoPanel's static subdefinitions, without evaluating Luau.
            if let Ok(source) = std::str::from_utf8(source) {
                if let Some((_, fields)) = source.rsplit_once("\nreturn {") {
                    if let Some((_, body)) = fields.split_once("\tcontrols = {")
                        && let Some((body, _)) = body.split_once("\n\t}")
                    {
                        for line in body.lines() {
                            let Some((name, value)) =
                                line.trim().trim_end_matches(',').split_once(" = ")
                            else {
                                continue;
                            };
                            let value = match value {
                                "{ TextSplitByEnum.Word, TextSplitByEnum.Symbol }" => {
                                    serde_json::json!(["Word", "Symbol"])
                                }
                                _ => match serde_json::from_str(value) {
                                    Ok(v) => v,
                                    Err(_) => continue,
                                },
                            };
                            item.controls.insert(name.to_owned(), value);
                        }
                    }
                    for line in fields.lines() {
                        if let Some(name) = literal(line, "\tname = ") {
                            item.title = name.into();
                        } else if let Some(summary) = literal(line, "\tsummary = ") {
                            item.summary = summary.into();
                        }
                    }
                    if let Some((_, list)) = fields.split_once("\tstories = {")
                        && let Some((list, _)) = list.split_once("\n\t}")
                    {
                        for line in list.lines() {
                            // Named components can be functions, elements or factory results.
                            if let Some((key, value)) =
                                line.strip_prefix("\t\t").and_then(|s| s.split_once(" = "))
                                && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                                && !matches!(value.trim_end_matches(','), "{" | "false" | "nil")
                            {
                                item.examples.push((key.into(), String::new()));
                            }
                        }
                        item.examples.sort_by(|a, b| a.0.cmp(&b.0));
                    }
                }
                let mut lines = source.lines().map(str::trim).peekable();
                while let Some(line) = lines.next() {
                    let Some(name) = literal(line, "name = ") else {
                        continue;
                    };
                    let summary = lines
                        .peek()
                        .copied()
                        .and_then(|line| literal(line, "summary = "));
                    if summary.is_some() {
                        lines.next();
                    }
                    // Description isn't Summary. List and TimeProgressBar
                    // include this extra field before their story component.
                    lines.next_if(|line| line.starts_with("description = "));
                    if lines.peek().is_some_and(|s| s.starts_with("story = ")) {
                        item.examples
                            .push((name.into(), summary.unwrap_or_default().into()));
                    }
                }
            }
            self.children.push(item);
            self.children.last_mut().unwrap()
        }
    }

    fn compact(&mut self) {
        for child in &mut self.children {
            child.compact();
        }
        self.children.sort_by(|a, b| a.name.cmp(&b.name));
        if self.icon == "Folder" && self.children.len() == 1 {
            let mut child = self.children.pop().unwrap();
            if child.name == "__stories__" {
                child.name = std::mem::take(&mut self.name);
            }
            *self = child;
        }
    }
}

fn literal<'a>(line: &'a str, field: &str) -> Option<&'a str> {
    line.strip_prefix(field)?
        .strip_prefix('"')?
        .strip_suffix("\",")
}

// DeveloperFramework/Util/Typecheck/DocParser. A malformed header causes
// mapDefinition's protected parse to leave the original story untouched.
fn docs(
    source: &str,
    parent: &str,
    scripts: &BTreeMap<String, Vec<u8>>,
) -> Option<(String, Vec<[String; 4]>)> {
    let (comments, _) = source.strip_prefix("--[[")?.split_once("]]")?;
    let name = parent.rsplit('/').next()?;
    let defaults = source
        .split_once(&format!("{name}.defaultProps = {{"))
        .and_then(|(_, s)| s.strip_prefix('\n')?.split_once("\n}"))
        .map_or("", |(s, _)| s);
    let mut summary = Vec::new();
    let mut props = Vec::new();
    let mut style = Vec::new();
    let mut section = "";
    for line in comments.lines() {
        let text = line.trim_start_matches('\t');
        let tabs = line.len() - text.len();
        if text.is_empty() {
            continue;
        }
        if matches!(
            text,
            "Required Props:" | "Optional Props:" | "Style Values:"
        ) {
            section = text;
            continue;
        }
        let rows: &mut Vec<[String; 4]> = if section == "Style Values:" {
            &mut style
        } else {
            &mut props
        };
        match tabs {
            1 if section.is_empty() && !text.contains(':') => summary.push(text),
            2 if !section.is_empty() => {
                let (field, comment) = text.split_once(':')?;
                let (ty, key) = field.split_once(' ')?;
                if key.contains(' ') {
                    return None;
                }
                let optional = section != "Required Props:";
                let default = if optional {
                    let prefix = format!("{key} = ");
                    defaults
                        .lines()
                        // Studio's default pattern is unanchored, even for
                        // keys like Position that also match CameraPosition.
                        .find_map(|s| s.split_once(&prefix)?.1.strip_suffix(','))
                } else {
                    None
                };
                let label = if optional {
                    format!("{key}?")
                } else {
                    key.into()
                };
                rows.push([
                    label,
                    ty.into(),
                    default.unwrap_or_default().into(),
                    comment.strip_prefix(' ').unwrap_or(comment).into(),
                ]);
            }
            3.. if !section.is_empty() => {
                let comment = &mut rows.last_mut()?[3];
                comment.push('\n');
                comment.push_str(text);
            }
            _ => return None,
        }
    }

    // PropsList rows are [label, type, default, comment]. Section headings
    // have no type, so the shell can render the same variable-height list.
    let heading = |label: &str, description: &str| {
        [
            label.to_owned(),
            String::new(),
            String::new(),
            description.to_owned(),
        ]
    };
    props.insert(0, heading("Props", ""));
    let styles = scripts
        .get(&format!("{parent}/style"))
        .and_then(|b| std::str::from_utf8(b).ok())
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            line.trim()
                .strip_prefix("[\"&")?
                .split_once("\"] = ")
                .map(|s| s.0)
        })
        .collect::<Vec<_>>();
    let text = if styles.is_empty() {
        "Only the Default style is defined for this component.".into()
    } else {
        format!(
            "In addition to Default, these Styles are defined for this component:\n{}",
            styles.join(", ")
        )
    };
    props.push(heading("Styles", &text));
    props.push(heading(
        "Style Values",
        "These values make up the component's Style table, which can be extended:",
    ));
    props.extend(style);
    Some((summary.join("\n"), props))
}

pub(super) fn books(
    scripts: &BTreeMap<String, Vec<u8>>,
    mut colors: [framework::Swatches; 2],
) -> Vec<Item> {
    let mut books = Vec::new();
    for (library, title) in [
        ("DeveloperFramework", "Developer Framework"),
        (
            "MaterialFrameworkDeprecated",
            "Material Framework (Deprecated)",
        ),
        ("MaterialFramework", "Material Framework"),
        ("ViewportToolingFramework", "Viewport Tooling Framework"),
        ("Markdown", "Markdown"),
    ] {
        let root = format!("DeveloperStorybook/Packages/_Index/{library}/{library}/");
        let mut book = Item::new(title, "Storybook");
        for (path, source) in scripts {
            if let Some(story) = path
                .strip_prefix(&root)
                .and_then(|s| s.strip_suffix(".story"))
                && !story.split('/').any(|s| s == "_Index")
            {
                let item = book.insert(story, source);
                if let Some(i) = [
                    "Style/ColorSystem/ColorSystem",
                    "Style/ColorSystem/StudioColorClasses",
                ]
                .iter()
                .position(|&s| s == story)
                {
                    item.examples.clear();
                    item.swatches = std::mem::take(&mut colors[i]);
                }
                if !matches!(library, "Markdown" | "MaterialFramework")
                    && let Some((parent, _)) = path.rsplit_once('/')
                    && let Some(component) = scripts
                        .get(parent)
                        .and_then(|b| std::str::from_utf8(b).ok())
                    && let Some((summary, rows)) = docs(component, parent, scripts)
                {
                    if library != "DeveloperFramework" || item.summary.is_empty() {
                        item.summary = summary;
                    }
                    item.docs = rows;
                }
            }
        }
        book.compact();
        if !book.children.is_empty() {
            books.push(book);
        }
    }
    books
}
