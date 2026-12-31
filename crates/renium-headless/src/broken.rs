//! What can't be a place is turned away before an engine starts for it.
use std::fs::File;
use std::io::{BufReader, ErrorKind, Read, Result, Seek};
use std::path::Path;

const DAMAGED: &str = "The file is damaged or not whole.";

/// Why Studio won't take this file, if it doesn't even begin like a place or lacks a part of itself.
/// What is wrong inside a part or in one of text Studio finds, and also why it can't read a file.
pub fn place(path: &Path) -> Option<&'static str> {
    let file = File::open(path).ok()?;
    match look(BufReader::new(file)) {
        Err(e) if e.kind() == ErrorKind::UnexpectedEof => Some(DAMAGED),
        found => found.ok().flatten(),
    }
}

fn look(mut file: impl Read + Seek) -> Result<Option<&'static str>> {
    let mut all = Vec::new();
    if file.by_ref().take(8).read_to_end(&mut all)? == 0 {
        return Ok(Some("The file is empty."));
    }
    // Studio takes nothing in front of a place of text, not even a mark of its encoding.
    if all[0] != b'<' {
        return Ok(Some("The file is no Roblox place."));
    }
    if all.len() < 8 {
        return Ok(Some(DAMAGED));
    }
    if all != b"<roblox!" {
        return Ok(None);
    }
    let mut head = [0; 24];
    file.read_exact(&mut head)?;
    if head[..6] != *b"\x89\xff\r\n\x1a\n" {
        return Ok(Some(DAMAGED));
    }
    if head[6..8] != [0; 2] {
        return Ok(None); // of a later version
    }
    // The parts, each behind its name and its size as it is in the file, or as it was if it isn't packed.
    loop {
        let mut part = [0; 16];
        file.read_exact(&mut part)?;
        let size = |at| u32::from_le_bytes([part[at], part[at + 1], part[at + 2], part[at + 3]]);
        let size = if size(4) == 0 { size(8) } else { size(4) };
        if let Some(last) = i64::from(size).checked_sub(1) {
            file.seek_relative(last)?;
            file.read_exact(&mut [0])?;
        }
        if part[..4] == *b"END\0" {
            return Ok(None); // Studio reads no further
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    fn look(file: &[u8]) -> Option<&'static str> {
        super::look(Cursor::new(file)).unwrap_or(Some(super::DAMAGED))
    }

    /// As Studio itself does with each of these.
    #[test]
    fn only_what_studio_refuses_is_turned_away() {
        let part = |name: &[u8; 4], packed: u32, whole: u32, inside: &[u8]| {
            let mut part = name.to_vec();
            part.extend(packed.to_le_bytes());
            part.extend(whole.to_le_bytes());
            part.extend([0; 4]);
            part.extend(inside);
            part
        };
        let mut file = b"<roblox!\x89\xff\r\n\x1a\n\0\0".to_vec();
        file.extend([1; 16]);
        file.extend(part(b"INST", 5, 90, b"12345"));
        file.extend(part(b"PRNT", 0, 0, b""));
        file.extend(part(b"END\0", 0, 9, b"</roblox>"));
        assert_eq!(look(&file), None);
        assert_eq!(look(&[&file[..], b"more"].concat()), None);
        for to in 1..file.len() {
            assert_eq!(look(&file[..to]), Some(super::DAMAGED), "{to}");
        }
        let mut other = file.clone();
        other[9] = 0;
        assert_eq!(look(&other), Some(super::DAMAGED));
        file[14] = 1;
        assert_eq!(look(&file[..40]), None);

        let text = b"<roblox version=\"4\"></roblox>";
        assert_eq!(look(text), None);
        assert_eq!(look(b"<!-- mine --><roblox version=\"4\"></roblox>"), None);
        for before in [&b"\xef\xbb\xbf"[..], b"\n", b"words ", &[0; 20]] {
            let found = look(&[before, text].concat());
            assert_eq!(found, Some("The file is no Roblox place."));
        }
        assert_eq!(look(b""), Some("The file is empty."));
    }
}
