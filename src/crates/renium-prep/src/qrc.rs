//! Qt resources compiled into a module (`rcc` tree, names and data blobs) and the string
//! literals its code addresses. Both are located structurally: resources through the
//! `qRegisterResourceData` calls, literals through RIP-relative `lea` operands.
pub(crate) use crate::pe::{code, rel};
use anyhow::{Context, Result, ensure};
use memchr::memmem::Finder;
use pelite::image::{IMAGE_SCN_CNT_INITIALIZED_DATA, IMAGE_SCN_MEM_EXECUTE, IMAGE_SCN_MEM_WRITE};
use pelite::pe64::{Pe, PeFile, imports::Import};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::borrow::Cow;

const SCAN_CHUNK: usize = 1 << 20;

pub struct Resources<'a> {
    /// Path to (compressed, payload).
    files: FxHashMap<String, (bool, &'a [u8])>,
    /// Studio's texts, a compressed table for each of its languages, all under one path.
    languages: Vec<&'a [u8]>,
}

pub(crate) fn be32(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(
        b.get(at..at + 4).context("truncated")?.try_into()?,
    ))
}

/// File bytes from `rva` to the end of its section.
fn tail(pe: PeFile<'_>, rva: u32) -> Result<&[u8]> {
    let s = pe
        .section_headers()
        .by_rva(rva)
        .context("rva outside sections")?;
    pe.get_section_bytes(s)?
        .get((rva - s.VirtualAddress) as usize..)
        .context("rva outside file")
}

/// What `f` makes of each place in `bytes` that starts with `lead` and has `width` bytes, in their order.
pub(crate) fn scan_slice<T: Send>(
    base: u32,
    bytes: &[u8],
    lead: &[u8],
    width: usize,
    f: impl Fn(u32, &[u8]) -> Option<T> + Sync,
) -> Vec<T> {
    let lead = Finder::new(lead);
    let end = bytes.len().saturating_sub(width - 1);
    (0..end)
        .step_by(SCAN_CHUNK)
        .collect::<Vec<_>>()
        .into_par_iter()
        .flat_map(|s| {
            let stop = (s + SCAN_CHUNK).min(end);
            // The lead alone may still reach into the next part.
            let part = &bytes[s..stop + lead.needle().len() - 1];
            let mut from = 0;
            let mut found = Vec::new();
            while let Some(k) = lead.find(&part[from..]) {
                let at = s + from + k;
                found.extend(f(base + at as u32, &bytes[at..at + width]));
                from += k + 1;
            }
            found
        })
        .collect()
}

impl<'a> Resources<'a> {
    pub fn new(bytes: &'a [u8]) -> Result<Self> {
        let pe = PeFile::from_bytes(bytes)?;
        let mut slot = None;
        for desc in pe.imports()? {
            let iat = desc.image().FirstThunk;
            for (i, import) in desc.int()?.enumerate() {
                if let Ok(Import::ByName { name, .. }) = import
                    && name.to_str()?.contains("qRegisterResourceData")
                {
                    slot = Some(iat + 8 * i as u32);
                }
            }
        }
        let slot = slot.context("no qRegisterResourceData import")?;
        let mut files = FxHashMap::default();
        let mut languages = Vec::new();
        let mut path_buf = String::with_capacity(128);
        for (base, code) in code(pe) {
            let end = code.len().saturating_sub(4);
            if end <= 26 {
                continue;
            }
            let scan_chunks = |from: usize, scan: &(dyn Fn(usize, usize) -> Vec<usize> + Sync)| {
                let starts: Vec<usize> = (from..end).step_by(SCAN_CHUNK).collect();
                if starts.len() > 1 {
                    starts
                        .into_par_iter()
                        .map(|s| scan(s, (s + SCAN_CHUNK).min(end)))
                        .collect::<Vec<_>>()
                        .into_iter()
                        .flatten()
                        .collect()
                } else {
                    scan(from, end)
                }
            };
            let thunks: Vec<u32> = scan_chunks(0, &|start, stop| {
                let mut out = Vec::new();
                for i in start..stop {
                    if code[i + 1] == 0x25
                        && code[i] == 0xff
                        && i + 6 <= code.len()
                        && rel(code, i, base, 6) == slot
                    {
                        out.push(i);
                    }
                }
                out
            })
            .into_iter()
            .map(|i| base + i as u32)
            .collect();
            let single_thunk = (thunks.len() == 1).then(|| thunks[0]);
            let sites = scan_chunks(26, &|start, stop| {
                let mut out = Vec::new();
                for i in start..stop {
                    let hit = match code[i] {
                        0xff => {
                            code[i + 1] == 0x15
                                && i + 6 <= code.len()
                                && rel(code, i, base, 6) == slot
                        }
                        0xe8 | 0xe9 => match single_thunk {
                            Some(t) => rel(code, i, base, 5) == t,
                            None => !thunks.is_empty() && thunks.contains(&rel(code, i, base, 5)),
                        },
                        _ => false,
                    };
                    if hit {
                        out.push(i);
                    }
                }
                out
            });
            for i in sites {
                // rcc's initializer: lea r9, data; lea r8, names; lea rdx, tree; mov ecx, version.
                let (mut data, mut names, mut tree, mut version) = (None, None, None, None);
                for j in i.saturating_sub(48)..=i - 5 {
                    match code[j..j + 3] {
                        [0x4c, 0x8d, 0x0d] => data = Some(rel(code, j, base, 7)),
                        [0x4c, 0x8d, 0x05] => names = Some(rel(code, j, base, 7)),
                        [0x48, 0x8d, 0x15] => tree = Some(rel(code, j, base, 7)),
                        [0xb9, v, 0] if v <= 3 && code[j + 3..j + 5] == [0, 0] => version = Some(v),
                        _ => {}
                    }
                }
                if let (Some(data), Some(names), Some(tree), Some(version)) =
                    (data, names, tree, version)
                {
                    let blobs = [tree, names, data].map(|rva| tail(pe, rva));
                    let [tree, names, data] = blobs;
                    path_buf.clear();
                    walk(
                        &mut files,
                        &mut languages,
                        (tree?, names?, data?),
                        version,
                        0,
                        &mut path_buf,
                    )?;
                }
            }
        }
        ensure!(!files.is_empty(), "no Qt resources");
        Ok(Self { files, languages })
    }

    /// Studio's texts in each of its languages: its name, as in de-de, and the table as Qt packed it.
    pub fn languages(&self) -> impl Iterator<Item = (String, &'a [u8])> {
        self.languages.iter().filter_map(|&payload| {
            // Key,Context,Example,Source and the language's name head the table.
            let start = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&payload[4..], 64);
            let start = start.unwrap_or_else(|limit| limit.output);
            let head = std::str::from_utf8(start.split(|&b| b == b'\r' || b == b'\n').next()?);
            let name = head.ok()?.strip_prefix("Key,Context,Example,Source,")?;
            let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
            (!name.is_empty() && name.bytes().all(plain)).then(|| (name.to_lowercase(), payload))
        })
    }

    pub fn get(&self, path: &str) -> Result<Cow<'a, [u8]>> {
        let &(compressed, payload) = self.files.get(path).with_context(|| format!(":{path}"))?;
        if !compressed {
            return Ok(Cow::Borrowed(payload));
        }
        Ok(Cow::Owned(
            expand(payload).with_context(|| format!(":{path}"))?,
        ))
    }

    pub fn contains(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

    pub fn find(&self, suffix: &str) -> Option<&str> {
        self.files
            .keys()
            .filter(|p| p.ends_with(suffix))
            .min()
            .map(String::as_str)
    }
}

type Blobs<'a> = (&'a [u8], &'a [u8], &'a [u8]);

fn walk<'a>(
    files: &mut FxHashMap<String, (bool, &'a [u8])>,
    languages: &mut Vec<&'a [u8]>,
    (tree, names, data): Blobs<'a>,
    version: u8,
    node: usize,
    path: &mut String,
) -> Result<()> {
    let stride = if version == 1 { 14 } else { 22 };
    let at = node * stride;
    let flags = u16::from_be_bytes(tree.get(at + 4..at + 6).context("tree")?.try_into()?);
    if flags & 2 != 0 {
        let (count, first) = (be32(tree, at + 6)? as usize, be32(tree, at + 10)? as usize);
        ensure!(count < 1 << 20 && first > node, "resource tree");
        for child in first..first + count {
            let name_at = be32(tree, child * stride)? as usize;
            let len = u16::from_be_bytes(
                names
                    .get(name_at..name_at + 2)
                    .context("names")?
                    .try_into()?,
            ) as usize;
            let raw = names
                .get(name_at + 6..name_at + 6 + 2 * len)
                .context("names")?;
            let saved = path.len();
            path.push('/');
            let utf16 = raw
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_be_bytes);
            for ch in char::decode_utf16(utf16) {
                path.push(ch?);
            }
            walk(files, languages, (tree, names, data), version, child, path)?;
            path.truncate(saved);
        }
    } else {
        let offset = be32(tree, at + 10)? as usize;
        let size = be32(data, offset)? as usize;
        let payload = data.get(offset + 4..offset + 4 + size).context("data")?;
        if path == "/AllStringsTranslated/studio_translations.csv" && flags & 1 != 0 {
            languages.push(payload);
        }
        // Later locales of the same path are translations.
        if !files.contains_key(path.as_str()) {
            files.insert(path.clone(), (flags & 1 != 0, payload));
        }
    }
    Ok(())
}

/// What qCompress made of a file: big-endian expanded size, then a zlib stream.
pub fn expand(payload: &[u8]) -> Result<Vec<u8>> {
    let size = be32(payload, 0)? as usize;
    if size == 0 && payload.len() == 4 {
        return Ok(Vec::new());
    }
    let data = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&payload[4..], size)
        .map_err(|e| anyhow::anyhow!("{:?}", e.status))?;
    ensure!(data.len() == size, "decompressed size mismatch");
    Ok(data)
}

/// `lea reg, [rip+x]` operands that address a NUL-delimited printable string of at least
/// three characters in read-only data, as (instruction rva, text) in code order.
pub fn literals(bytes: &[u8]) -> Result<Vec<(u32, &str)>> {
    let pe = PeFile::from_bytes(bytes)?;
    let mut data: Vec<_> = pe
        .section_headers()
        .iter()
        .filter(|s| {
            s.Characteristics & IMAGE_SCN_CNT_INITIALIZED_DATA != 0
                && s.Characteristics & (IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_MEM_WRITE) == 0
        })
        .filter_map(|s| Some((s.VirtualAddress, pe.get_section_bytes(s).ok()?)))
        .collect();
    data.sort_unstable_by_key(|(_, b)| std::cmp::Reverse(b.len()));
    let min_rva = data.iter().map(|&(base, _)| base).min().unwrap_or(u32::MAX);
    let max_rva = data
        .iter()
        .map(|&(base, b)| base + b.len() as u32)
        .max()
        .unwrap_or(0);
    let text = |rva: u32| -> Option<&str> {
        if rva < min_rva || rva >= max_rva {
            return None;
        }
        let (base, b) = data
            .iter()
            .find(|(base, b)| (*base..*base + b.len() as u32).contains(&rva))?;
        let at = (rva - base) as usize;
        if at != 0 && b[at - 1] != 0 {
            return None;
        }
        let s = &b[at..];
        let limit = s.len().min(512);
        let mut len = 0;
        while len < limit {
            let c = s[len];
            if c == 0 {
                // SAFETY: every byte in `s[..len]` was checked to lie in `0x20..0x7f`.
                return (len > 2).then(|| unsafe { std::str::from_utf8_unchecked(&s[..len]) });
            }
            if !(0x20..0x7f).contains(&c) {
                return None;
            }
            len += 1;
        }
        None
    };
    let mut jobs = Vec::new();
    for (base, code) in code(pe) {
        let limit = code.len().saturating_sub(6);
        let mut start = 0;
        while start < limit {
            let stop = (start + SCAN_CHUNK).min(limit);
            jobs.push((base, code, start, stop));
            start = stop;
        }
    }
    let parts: Vec<Vec<(u32, &str)>> = jobs
        .into_par_iter()
        .map(|(base, code, start, stop)| {
            let mut local = Vec::new();
            for i in start..stop {
                if code[i + 1] == 0x8d
                    && code[i] & 0xfb == 0x48
                    && code[i + 2] & 0xc7 == 5
                    && let Some(s) = text(rel(code, i, base, 7))
                {
                    local.push((base + i as u32, s));
                }
            }
            local
        })
        .collect();
    let total: usize = parts.iter().map(Vec::len).sum();
    let mut out = Vec::with_capacity(total);
    for part in parts {
        out.extend(part);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scan_finds_each_lead_once_wherever_the_parts_meet() {
        let mut bytes = vec![7; 2 * SCAN_CHUNK + 9];
        let last = bytes.len() - 5;
        let places = [0, 2, SCAN_CHUNK - 1, 2 * SCAN_CHUNK - 2, last];
        for at in places {
            bytes[at..at + 3].copy_from_slice(&[1, 1, 1]);
        }
        // Four in a row hold the lead twice, and the last one lacks a byte.
        bytes[SCAN_CHUNK + 2] = 1;
        bytes.extend([1, 1, 1, 7]);
        let found = scan_slice(100, &bytes, &[1, 1, 1], 5, |at, w| {
            assert_eq!(w, &bytes[at as usize - 100..][..5]);
            Some(at as usize - 100)
        });
        let slow = bytes.windows(5).enumerate();
        let slow = slow.filter(|(_, w)| w.starts_with(&[1, 1, 1]));
        assert_eq!(found, slow.map(|(at, _)| at).collect::<Vec<_>>());
        assert!(found.contains(&SCAN_CHUNK) && found.contains(&last));
    }
}
