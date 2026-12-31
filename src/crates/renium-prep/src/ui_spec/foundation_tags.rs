//! Foundation's style tags as Studio's desktop renders them: `Foundation/Generated/StyleRules`
//! holds every tag's properties (`CommonAttribute`, `DesktopAttribute`, the default typography
//! variant's `DesktopAttribute` and the Default theme's Dark/Light colours) as Lua literals.
use super::*;

/// `(pseudo instance or "Self", property, value)`. Values are numbers, booleans, strings, UDim,
/// UDim2 and Vector2 component lists, `#rrggbb` colours and the last segment of enums.
type Rule = (String, String, serde_json::Value);

#[derive(Serialize, Default)]
pub(super) struct Spec {
    tags: BTreeMap<String, Vec<Rule>>,
    dark: BTreeMap<String, Vec<Rule>>,
    light: BTreeMap<String, Vec<Rule>>,
}

#[derive(Debug)]
enum L {
    Table(Vec<(L, L)>),
    Str(String),
    Num(f64),
    Bool(bool),
    Call(String, Vec<L>),
    Name(String),
}

struct Parser<'a>(&'a [u8], usize);

impl Parser<'_> {
    fn skip(&mut self) {
        loop {
            while self.1 < self.0.len() && self.0[self.1].is_ascii_whitespace() {
                self.1 += 1;
            }
            if self.0[self.1..].starts_with(b"--") {
                while self.1 < self.0.len() && self.0[self.1] != b'\n' {
                    self.1 += 1;
                }
            } else {
                return;
            }
        }
    }

    fn eat(&mut self, c: u8) -> bool {
        self.skip();
        let hit = self.0.get(self.1) == Some(&c);
        self.1 += usize::from(hit);
        hit
    }

    fn value(&mut self) -> Result<L> {
        self.skip();
        let start = self.1;
        match *self.0.get(start).context("Lua literal ends early")? {
            b'{' => {
                self.1 += 1;
                let mut entries = Vec::new();
                let mut index = 0.;
                while !self.eat(b'}') {
                    let key = if self.eat(b'[') {
                        let key = self.value()?;
                        ensure!(self.eat(b']') && self.eat(b'='), "table key at {}", self.1);
                        key
                    } else {
                        index += 1.;
                        L::Num(index)
                    };
                    entries.push((key, self.value()?));
                    let _ = self.eat(b',') || self.eat(b';');
                }
                Ok(L::Table(entries))
            }
            b'"' => {
                let mut s = String::new();
                self.1 += 1;
                while let Some(&c) = self.0.get(self.1) {
                    self.1 += 1;
                    match c {
                        b'"' => return Ok(L::Str(s)),
                        b'\\' => {
                            s.push(char::from(*self.0.get(self.1).context("escape")?));
                            self.1 += 1;
                        }
                        _ => s.push(char::from(c)),
                    }
                }
                bail!("unterminated string")
            }
            c if c == b'-' || c.is_ascii_digit() => {
                self.1 += 1;
                while self
                    .0
                    .get(self.1)
                    .is_some_and(|c| c.is_ascii_digit() || b".eE+-".contains(c))
                {
                    self.1 += 1;
                }
                Ok(L::Num(
                    std::str::from_utf8(&self.0[start..self.1])?.parse()?,
                ))
            }
            c if c.is_ascii_alphabetic() => {
                while self
                    .0
                    .get(self.1)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || b"._".contains(c))
                {
                    self.1 += 1;
                }
                let name = std::str::from_utf8(&self.0[start..self.1])?.to_owned();
                if !self.eat(b'(') {
                    return Ok(match name.as_str() {
                        "true" | "false" => L::Bool(name == "true"),
                        _ => L::Name(name),
                    });
                }
                let mut args = Vec::new();
                while !self.eat(b')') {
                    args.push(self.value()?);
                    let _ = self.eat(b',');
                }
                Ok(L::Call(name, args))
            }
            c => bail!("unexpected {:?} at {start}", char::from(c)),
        }
    }
}

fn parse(source: &str) -> Result<L> {
    let body = source.split_once("return ").context("no return")?.1;
    Parser(body.as_bytes(), 0).value()
}

fn get<'a>(table: &'a L, key: &str) -> Option<&'a L> {
    let L::Table(entries) = table else {
        return None;
    };
    entries
        .iter()
        .find_map(|(k, v)| matches!(k, L::Str(s) if s == key).then_some(v))
}

fn json(value: &L) -> serde_json::Value {
    let nums = |args: &[L]| -> Vec<f64> {
        args.iter()
            .filter_map(|a| match a {
                L::Num(n) => Some(*n),
                _ => None,
            })
            .collect()
    };
    let hex = |c: &[f64]| format!("#{:02x}{:02x}{:02x}", c[0] as u8, c[1] as u8, c[2] as u8);
    match value {
        L::Num(n) => (*n).into(),
        L::Bool(b) => (*b).into(),
        L::Str(s) => s.as_str().into(),
        L::Name(path) => path.rsplit('.').next().unwrap_or(path).into(),
        L::Call(name, args) => match name.as_str() {
            "Color3.new" => hex(&nums(args)
                .iter()
                .map(|c| (c * 255.).round())
                .collect::<Vec<_>>())
            .into(),
            "Color3.fromRGB" => hex(&nums(args)).into(),
            "Color3.fromHex" => args.first().map_or(serde_json::Value::Null, json),
            // FontFace keeps the weight: the family is Foundation's BuilderSans throughout.
            "Font.new" => args.get(1).map_or(serde_json::Value::Null, json),
            _ => nums(args).into(),
        },
        L::Table(_) => serde_json::Value::Null,
    }
}

/// One rule entry: its attributes resolve the `$Name` references of its properties.
fn flatten(entry: &L, out: &mut Vec<Rule>) {
    let pseudo = match get(entry, "pseudo") {
        Some(L::Str(p)) => p.clone(),
        _ => "Self".to_owned(),
    };
    let mut attributes = BTreeMap::new();
    if let Some(L::Table(list)) = get(entry, "attributes") {
        for (_, a) in list {
            if let (Some(L::Str(name)), Some(value)) = (get(a, "name"), get(a, "value")) {
                attributes.insert(name.as_str(), value);
            }
        }
    }
    if let Some(L::Table(properties)) = get(entry, "properties") {
        for (key, value) in properties {
            let L::Str(property) = key else { continue };
            let value = match value {
                L::Str(s) if s.starts_with('$') => match attributes.get(&s[1..]) {
                    Some(v) => *v,
                    None => continue,
                },
                v => v,
            };
            out.push((pseudo.clone(), property.clone(), json(value)));
        }
    }
    if let Some(L::Table(children)) = get(entry, "children") {
        for (_, child) in children {
            flatten(child, out);
        }
    }
}

fn rules(path: &Path, into: &mut BTreeMap<String, Vec<Rule>>) -> Result<()> {
    let source = fs::read_to_string(path).with_context(|| path.display().to_string())?;
    let L::Table(tags) = parse(&source).with_context(|| path.display().to_string())? else {
        bail!("{} is not a table", path.display());
    };
    for (key, entry) in &tags {
        if let L::Str(tag) = key {
            flatten(entry, into.entry(tag.clone()).or_default());
        }
    }
    // Tags that only set what the shell does not draw carry no rules.
    into.retain(|_, rules| !rules.is_empty());
    Ok(())
}

pub(super) fn extract(root: &Path) -> Result<Spec> {
    let dir = root.join(
        "ExtraContent/LuaPackages/Packages/_Index/Foundation/Foundation/Generated/StyleRules",
    );
    let variants = parse(&fs::read_to_string(dir.join("TypographyVariants.lua"))?)?;
    let Some(L::Str(typography)) = get(&variants, "Default") else {
        bail!("Foundation has no Default typography variant");
    };
    let mut spec = Spec::default();
    for file in ["CommonAttribute.lua", "DesktopAttribute.lua"] {
        rules(&dir.join(file), &mut spec.tags)?;
    }
    rules(
        &dir.join(format!("Typography/{typography}/DesktopAttribute.lua")),
        &mut spec.tags,
    )?;
    rules(&dir.join("Default/DarkAttribute.lua"), &mut spec.dark)?;
    rules(&dir.join("Default/LightAttribute.lua"), &mut spec.light)?;
    Ok(spec)
}
