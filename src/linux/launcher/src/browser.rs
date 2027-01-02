//! Roblox's sign-in page in the person's own browser, for `rodium --sign-in`. It ends with a link for Studio, which the
//! desktop gives to the first program that its mimeapps.list names for such links. While somebody signs in that is this
//! one, before the Studio that was there, and links for that one go on to it. Afterwards the list is as it was. If we
//! are killed in between, the next link or sign-in puts it right, and without our files the desktop passes over us.
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, io, thread};

const LINK: &str = "x-scheme-handler/roblox-studio-auth";
const ENTRY: &str = "rodium-sign-in.desktop";
const SECTIONS: [&str; 2] = ["[Default Applications]", "[Added Associations]"];
const WAITS: &str = "waits-";

struct Desktop {
    list: PathBuf,
    entry: PathBuf,
    /// Renium's own folder.
    own: PathBuf,
}

/// The desktop's list with us in front.
fn with_us(list: &str) -> String {
    let mut lines: Vec<String> = without_us(list).split_inclusive('\n').map(Into::into).collect();
    let ours = format!("{LINK}={ENTRY};");
    for section in SECTIONS {
        let Some(at) = lines.iter().position(|line| line.trim() == section) else {
            if let Some(last) = lines.last_mut().filter(|last| !last.ends_with('\n')) {
                last.push('\n');
            }
            lines.push(format!("{section}\n{ours}\n"));
            continue;
        };
        let rest = lines[at + 1..].iter().take_while(|line| !line.starts_with('['));
        match rest.enumerate().find_map(|(i, line)| Some((i, line.strip_prefix(LINK)?.strip_prefix('=')?))) {
            Some((i, others)) => lines[at + 1 + i] = format!("{ours}{others}"),
            None => {
                if !lines[at].ends_with('\n') {
                    lines[at].push('\n');
                }
                lines.insert(at + 1, format!("{ours}\n"));
            }
        }
    }
    lines.concat()
}

fn without_us(list: &str) -> String {
    let mut rest = String::new();
    let mut lines = list.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        let others = line.strip_prefix(LINK).and_then(|l| l.strip_prefix('=')?.strip_prefix(ENTRY)?.strip_prefix(';'));
        match others {
            None => rest.push_str(line),
            Some(others) if !others.trim().is_empty() => rest.push_str(&format!("{LINK}={others}")),
            // A section that only we needed goes, too.
            Some(_) => {
                let empty = lines.peek().is_none_or(|next| next.starts_with('['));
                let before = SECTIONS.iter().find_map(|s| rest.strip_suffix(&format!("{s}\n")));
                if let Some(before) = before.filter(|_| empty) {
                    rest.truncate(before.len());
                }
            }
        }
    }
    rest
}

/// What tells one sign-in from another, in the page's address and in the link it ends with: its letters and digits.
/// Studio's ends with a line break, `%0A`, and Roblox does not give everything else back as it came.
fn state(url: &str) -> Option<String> {
    let mut parts = url.split(['?', '&', '#']).find_map(|part| part.strip_prefix("state="))?.split('%');
    let mut plain = parts.next()?.as_bytes().to_vec();
    for part in parts {
        let letter = part.get(..2).and_then(|hex| u8::from_str_radix(hex, 16).ok());
        plain.extend(letter);
        plain.extend(&part.as_bytes()[if letter.is_some() { 2 } else { 0 }..]);
    }
    plain.retain(u8::is_ascii_alphanumeric);
    String::from_utf8(plain).ok()
}

/// A path for the line `Exec`. Quoted only where it has to be: xdg-open on a desktop it does not know takes the quotes
/// for part of the name.
fn quoted(path: &str) -> String {
    if path.chars().all(|c| c.is_ascii_alphanumeric() || "_/.+-".contains(c)) {
        return path.into();
    }
    let letters = path.chars().map(|c| match c {
        '\\' => r"\\\\".into(),
        '"' | '`' | '$' => format!(r"\\{c}"),
        '%' => "%%".into(),
        c => c.to_string(),
    });
    format!("\"{}\"", letters.collect::<String>())
}

/// Whatever stands for this address on the desktop, without what the starter set up for our Wine.
fn open(url: &str) -> io::Result<Child> {
    let mut command = Command::new("xdg-open");
    for (name, _) in env::vars_os() {
        let ours = ["WINE", "RENIUM_", "DXVK_", "MALLOC_", "GLIBC_TUNABLES"];
        if ours.iter().any(|start| name.to_string_lossy().starts_with(start)) {
            command.env_remove(name);
        }
    }
    command.arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

/// In one piece: whoever looks for it finds it whole.
fn put(file: &Path, text: &str) -> io::Result<()> {
    // A list of settings can be a link into a folder that somebody keeps them in.
    let file = fs::canonicalize(file).unwrap_or(file.into());
    let new = file.with_added_extension("rodium");
    fs::write(&new, text)?;
    if let Ok(known) = fs::metadata(&file) {
        let _ = fs::set_permissions(&new, known.permissions());
    }
    fs::rename(new, file)
}

impl Desktop {
    fn new() -> Self {
        let folder = |name, usual| {
            let set = env::var_os(name).filter(|folder| !folder.is_empty());
            set.map_or_else(|| Path::new(&env::var_os("HOME").unwrap_or_default()).join(usual), PathBuf::from)
        };
        let data = folder("XDG_DATA_HOME", ".local/share");
        Self {
            list: folder("XDG_CONFIG_HOME", ".config").join("mimeapps.list"),
            entry: data.join("applications").join(ENTRY),
            own: data.join("renium-studio"),
        }
    }

    fn change(&self, how: fn(&str) -> String) -> Result<()> {
        let lock = fs::File::create(self.own.join("link.lock"))?;
        lock.lock()?;
        let list = match fs::read_to_string(&self.list) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            list => list?,
        };
        let new = how(&list);
        if new.is_empty() && !list.is_empty() {
            fs::remove_file(&self.list)?;
        } else if new != list {
            fs::create_dir_all(self.list.parent().unwrap())?;
            put(&self.list, &new)?;
        }
        Ok(())
    }

    /// Who waits for a link: the folder for it, and the sign-in's state.
    fn waiting(&self) -> Vec<(PathBuf, String)> {
        let files = fs::read_dir(&self.own).into_iter().flatten().flatten();
        let wait = files.filter_map(|file| {
            let name = file.file_name().into_string().ok()?;
            let text = fs::read_to_string(Path::new("/proc").join(name.strip_prefix(WAITS)?).join("stat"));
            let (ask, state) =
                fs::read_to_string(file.path()).ok()?.split_once('\n').map(|(a, s)| (a.into(), s.into()))?;
            let ask: PathBuf = ask;
            if text.is_ok() && ask.is_dir() {
                return Some((ask, state));
            }
            let _ = fs::remove_dir_all(ask);
            let _ = fs::remove_file(file.path());
            None
        });
        wait.collect()
    }

    fn give_back(&self) -> Result<()> {
        self.change(without_us)?;
        let _ = fs::remove_file(&self.entry);
        Ok(())
    }
}

/// Opens the page whose address is in the folder `ask` in Renium's own, and waits until the link is there or the
/// program `driver` has gone. Where nothing opens, the answer is "none".
pub fn browse(ask: &str, starter: &str, driver: &str) -> Result<()> {
    let desktop = Desktop::new();
    let (ask, driver) = (desktop.own.join(ask), Path::new("/proc").join(driver));
    let page = fs::read_to_string(ask.join("address"))?;
    let wait = desktop.own.join(format!("{WAITS}{}", std::process::id()));
    let begin = || {
        let state = state(&page).context("the address has no state")?;
        fs::write(&wait, format!("{}\n{state}", ask.display()))?;
        fs::create_dir_all(desktop.entry.parent().unwrap())?;
        let run = quoted(starter);
        let tried = starter.replace('\\', r"\\");
        put(
            &desktop.entry,
            &format!(
                "[Desktop Entry]\nType=Application\nName=Rodium\nExec={run} %u\nTryExec={tried}\nMimeType={LINK};\nNoDisplay=true\n"
            ),
        )?;
        desktop.change(with_us)?;
        anyhow::Ok(open(&page)?)
    };
    let (mut browser, began) = (begin(), Instant::now());
    while ask.is_dir() && driver.exists() && !ask.join("answer").exists() {
        // Some desktops have it run as long as the browser does.
        let failed = match &mut browser {
            Ok(opening) => opening.try_wait()?.is_some_and(|end| !end.success()) && began.elapsed().as_secs() < 20,
            Err(_) => true,
        };
        if failed {
            put(&ask.join("answer"), "none")?;
        }
        thread::sleep(Duration::from_millis(200));
    }
    let _ = fs::remove_file(wait);
    // Nobody else clears up behind a driver that was ended.
    if !driver.exists() {
        let _ = fs::remove_dir_all(&ask);
    }
    if desktop.waiting().is_empty() {
        desktop.give_back()?;
    }
    browser.map(|_| ())
}

/// The browser hands over a link: for the sign-in that waits for it, else for the program that had such links before.
pub fn link(link: &str) -> Result<()> {
    let desktop = Desktop::new();
    let (waiting, state) = (desktop.waiting(), state(link));
    if let Some((ask, _)) = waiting.iter().find(|(_, theirs)| state.as_ref() == Some(theirs)) {
        return Ok(put(&ask.join("answer"), link)?);
    }
    let entry = fs::read_to_string(&desktop.entry);
    desktop.give_back()?;
    open(link)?;
    if !waiting.is_empty() {
        thread::sleep(Duration::from_secs(3));
        put(&desktop.entry, &entry?)?;
        desktop.change(with_us)?;
    }
    Ok(())
}

#[test]
fn the_list_is_as_before() {
    let ours = format!("{LINK}={ENTRY};");
    for list in [
        "",
        "[Default Applications]\ntext/html=firefox.desktop\n",
        "[Added Associations]\ntext/html=a.desktop;\n\n[Default Applications]\nx-scheme-handler/roblox-studio-auth=vinegar.desktop\ntext/html=b.desktop\n",
        "[Default Applications]\nx-scheme-handler/roblox-studio-auth=vinegar.desktop;other.desktop;\n\n[Added Associations]\nx-scheme-handler/roblox-studio-auth=vinegar.desktop;\n",
        "[Default Applications]\ntext/html=a.desktop\n\n[Added Associations]\n\ntext/html=a.desktop;\n",
        "# mine\n[Removed Associations]\nx-scheme-handler/roblox-studio-auth=old.desktop;\n",
    ] {
        let changed = with_us(list);
        assert_eq!(changed.matches(&ours).count(), 2, "{changed}");
        assert_eq!(with_us(&changed), changed);
        assert_eq!(without_us(&changed), list);
    }
    assert_eq!(state("https://a/b?c=1&state=x%2Fy%0A&d=2").as_deref(), Some("xy"));
    assert_eq!(state("roblox-studio-auth:/?state=x/y&code=3").as_deref(), Some("xy"));
    assert_eq!(quoted("/home/me/rodium"), "/home/me/rodium");
    assert_eq!(quoted("/home/a b$/rodium"), r#""/home/a b\\$/rodium""#);
}
