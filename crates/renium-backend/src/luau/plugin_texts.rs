//! The user's local plugins and the Source chunks they have in common with places.
use std::borrow::Cow;
use std::path::Path;

/// No plugin is near this. A broken file could name any size.
const MOST: usize = 256 << 20;

/// Those of all plugins that start with a place.
pub fn all() -> Vec<String> {
    let files = crate::fs::plugin_files().into_iter();
    files.flat_map(|f| of(&f).unwrap_or_default()).collect()
}

fn of(file: &Path) -> Option<Vec<String>> {
    match file.extension()?.to_ascii_lowercase().to_str()? {
        "lua" | "luau" => Some(vec![std::fs::read_to_string(file).ok()?]),
        "rbxm" => model(&std::fs::read(file).ok()?),
        _ => None,
    }
}

fn take<'a>(from: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (taken, rest) = from.split_at_checked(n)?;
    *from = rest;
    Some(taken)
}

fn word(from: &mut &[u8]) -> Option<usize> {
    let word = take(from, 4)?.try_into().unwrap();
    Some(u32::from_le_bytes(word) as usize)
}

fn model(bytes: &[u8]) -> Option<Vec<String>> {
    let mut chunks = bytes.strip_prefix(b"<roblox!")?.get(24..)?;
    let mut texts = Vec::new();
    while let Some(kind) = take(&mut chunks, 4) {
        let (packed, size, _) = (word(&mut chunks)?, word(&mut chunks)?, word(&mut chunks)?);
        let body = take(&mut chunks, if packed == 0 { size } else { packed })?;
        if kind != b"PROP" || size > MOST {
            continue;
        }
        let body = match packed {
            0 => Cow::Borrowed(body),
            _ => Cow::Owned(unpack(body, size)?),
        };
        sources(&body, |s| texts.extend(String::from_utf8(s.to_vec())))?;
    }
    Some(texts)
}

/// A PROP chunk has its class, name and type, then a text for each script.
pub(super) fn sources(body: &[u8], mut take_source: impl FnMut(&[u8])) -> Option<()> {
    let mut body = body.get(4..)?;
    let len = word(&mut body)?;
    if take(&mut body, len)? == b"Source" {
        take(&mut body, 1)?;
        while !body.is_empty() {
            let len = word(&mut body)?;
            take_source(take(&mut body, len)?);
        }
    }
    Some(())
}

fn unpack(packed: &[u8], size: usize) -> Option<Vec<u8>> {
    if !packed.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        return lz4(packed, size);
    }
    let mut out = vec![0; size];
    let mut decoder = ruzstd::decoding::FrameDecoder::new();
    (decoder.decode_all(packed, &mut out).ok()? == size).then_some(out)
}

fn lz4(mut packed: &[u8], size: usize) -> Option<Vec<u8>> {
    fn len(from: &mut &[u8], short: u8) -> Option<usize> {
        let mut len = usize::from(short);
        let mut more = if short == 15 { 255 } else { 0 };
        while more == 255 {
            more = take(from, 1)?[0];
            len += usize::from(more);
        }
        Some(len)
    }
    let mut out = Vec::with_capacity(size);
    while out.len() < size {
        let token = take(&mut packed, 1)?[0];
        let n = len(&mut packed, token >> 4)?;
        out.extend_from_slice(take(&mut packed, n)?);
        if packed.is_empty() {
            break;
        }
        let back = u16::from_le_bytes(take(&mut packed, 2)?.try_into().unwrap());
        let start = out.len().checked_sub(back.into())?;
        let n = len(&mut packed, token & 15)? + 4;
        if out.len() + n > size {
            return None;
        }
        for i in start..start + n {
            out.push(*out.get(i)?);
        }
    }
    (out.len() == size).then_some(out)
}

#[test]
fn finds_the_texts_of_a_packed_model() {
    let mut file = b"<roblox!\x89\xff\r\n\x1a\n\0\0".to_vec();
    file.resize(32, 0);
    let mut chunk = |body: &[u8], size: u32, packed: u32| {
        file.extend(b"PROP");
        file.extend([packed, size, 0].into_iter().flat_map(u32::to_le_bytes));
        file.extend(body);
    };
    let plain = b"\x01\0\0\0\x06\0\0\0Source\x01\x02\0\0\0hi\0\0\0\0";
    chunk(plain, plain.len() as u32, 0);
    chunk(b"\x01\0\0\0\x04\0\0\0Name\x01", 13, 0);
    // 22 bytes as they are, the last three of them again and again.
    let packed = b"\xf5\x07\x01\0\0\0\x06\0\0\0Source\x1d\x0c\0\0\0abc\x03\0";
    chunk(packed, 31, packed.len() as u32);
    assert_eq!(model(&file).unwrap(), ["hi", "", "abcabcabcabc"]);
    assert_eq!(lz4(b"\x35abc\x03\0", 12).unwrap(), b"abcabcabcabc");
    assert_eq!(
        lz4(b"\xf0\x01abcdefghijklmnop", 16).unwrap(),
        b"abcdefghijklmnop"
    );
    assert!(lz4(b"\x35abc\x04\0", 12).is_none() && lz4(b"\x35abc\x03\0", 11).is_none());
}
