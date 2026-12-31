//! The patch's scripts, 58,000 with their folders, taken apart. A server uses a fifth of them and
//! a client two thirds, so a test reads what is in a package once something looks there.
//! `patch/tree.rs` in the backend reads what this writes.
use super::rbx::{Reader, largest_chunk};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, HashMap},
    ops::Range,
};

/// How many instances such a package has, itself among them. The larger ones are the folders that
/// Studio puts together with those of the DataModel. It also looks itself into the top folders, and
/// games see what is in the smaller of those, so all packages are inside the larger. In a tool of
/// Studio's, a much smaller file, that is the folder which holds most of it.
fn package(instances: usize) -> Range<usize> {
    5..(instances / 4).min(2000)
}

/// How a chunk's rows lie after its head, one for each instance of the class.
enum Rows<'a> {
    /// The chunk belongs to no class.
    None,
    /// The numbers of the instances.
    Ids,
    /// One after the other, and what follows them.
    Each(Vec<&'a [u8]>, &'a [u8]),
    /// So many bytes each: the first of all rows, then the second of all, and what follows them.
    Wide(usize, &'a [u8]),
}

struct Chunk<'a> {
    name: [u8; 4],
    raw: &'a [u8],
    class: u32,
    /// Its head's length. The number of rows, where it is written, is the head's `count` on.
    head: usize,
    count: Option<usize>,
    rows: Rows<'a>,
}

/// The instances of a part in the order of the tree, and those among them whose contents are
/// another part.
#[derive(Default)]
struct Part {
    top: i32,
    len: u32,
    packages: Vec<[u32; 2]>,
}

/// The offsets and lengths of the first part's chunks, then of the other parts as models of their
/// own, each with its packages and its number of instances. The largest chunk's rows are those of
/// `texts`, from `patch_pack`, whose last bytes tell the patch from another version's here too.
pub fn pack(patch: &[u8], texts: &[u8]) -> Result<Vec<u8>> {
    let word = |at: usize| u32::from_le_bytes(texts[at..at + 4].try_into().unwrap()) as usize;
    let (source, stamp) = texts[word(word(0) - 4)..].split_at(texts.len() - 16 - word(word(0) - 4));
    let mut raws = Vec::new();
    let mut rest = patch.get(32..).context("short patch")?;
    let largest = largest_chunk(patch)?.1.as_ptr();
    while let Some(head) = rest.get(..16) {
        let packed = u32::from_le_bytes(head[4..8].try_into()?) as usize;
        let size = u32::from_le_bytes(head[8..12].try_into()?) as usize;
        let len = if packed == 0 { size } else { packed };
        let body = rest.get(16..16 + len).context("short chunk")?;
        let mut raw = vec![0; size];
        if body.as_ptr() == largest {
            raw = source.to_vec();
        } else if packed == 0 {
            raw.copy_from_slice(body);
        } else {
            let n = ruzstd::decoding::FrameDecoder::new()
                .decode_all(body, &mut raw)
                .map_err(|e| anyhow::anyhow!("patch: {e:?}"))?;
            ensure!(n == size, "chunk size mismatch");
        }
        raws.push((<[u8; 4]>::try_from(&head[..4])?, raw));
        rest = &rest[16 + len..];
    }
    let mut classes = BTreeMap::new();
    let mut parents = Vec::new();
    let chunks = (raws.iter())
        .map(|(name, raw)| chunk(*name, raw, &mut classes, &mut parents))
        .collect::<Result<Vec<_>>>()?;

    let mut children = BTreeMap::<i32, Vec<i32>>::new();
    for &[id, parent] in &parents {
        children.entry(parent).or_default().push(id);
    }
    ensure!(children[&-1].len() == 1, "the patch has no one root");
    let mut place = HashMap::new();
    let mut parts = vec![Part {
        top: -1,
        ..Part::default()
    }];
    let count = classes.values().map(Vec::len).sum::<usize>();
    let sizes = package(count);
    divide(&children, -1, false, &sizes, 0, &mut parts, &mut place);
    ensure!(place.len() == count, "instances outside the tree");

    let mut rows = vec![BTreeMap::<u32, Vec<usize>>::new(); parts.len()];
    for (&class, ids) in &classes {
        for (row, id) in ids.iter().enumerate() {
            rows[place[id].0].entry(class).or_default().push(row);
        }
    }
    let mut pairs = vec![Vec::new(); parts.len()];
    for pair in parents {
        pairs[place[&pair[0]].0].push(pair);
    }

    let table = 8 + 8 * chunks.len() + 20 * parts.len();
    let mut out = vec![0; table];
    let put = |out: &mut Vec<u8>, at: usize, value: usize| -> Result<()> {
        out[at..at + 4].copy_from_slice(&u32::try_from(value)?.to_le_bytes());
        Ok(())
    };
    put(&mut out, 0, chunks.len())?;
    put(&mut out, 4, parts.len())?;
    for (n, part) in parts.iter().enumerate() {
        let entry = 8 + 8 * chunks.len() + 20 * n;
        let start = out.len();
        if n > 0 {
            out.extend(&patch[..20]);
            out.extend(part.len.to_le_bytes());
            out.extend([0; 8]);
        }
        for (i, chunk) in chunks.iter().enumerate() {
            let own = rows[n].get(&chunk.class);
            let raw = match (&chunk.rows, own) {
                _ if &chunk.name == b"PRNT" => links(&pairs[n], part.top, &place),
                (Rows::None, _) if n == 0 || chunk.name.starts_with(b"SIG") => continue,
                (Rows::None, _) => chunk.raw.to_vec(),
                (_, None) => {
                    if n == 0 {
                        put(&mut out, 8 + 8 * i, 1)?;
                    }
                    continue;
                }
                (_, Some(own)) => chunk.with(own, &classes[&chunk.class], &place),
            };
            if n > 0 {
                out.extend(chunk.name);
                out.extend([0; 4]);
                out.extend(u32::try_from(raw.len())?.to_le_bytes());
                out.extend([0; 4]);
            } else {
                let at = out.len();
                put(&mut out, 8 + 8 * i, at)?;
                put(&mut out, 12 + 8 * i, raw.len())?;
            }
            out.extend(raw);
        }
        let end = out.len();
        out.extend(part.packages.iter().flatten().flat_map(|n| n.to_le_bytes()));
        let values = [start, end - start, end, part.packages.len()];
        for (i, value) in values.into_iter().chain([part.len as usize]).enumerate() {
            put(&mut out, entry + 4 * i, value)?;
        }
    }
    out.extend(stamp);
    Ok(out)
}

fn chunk<'a>(
    name: [u8; 4],
    raw: &'a [u8],
    classes: &mut BTreeMap<u32, Vec<i32>>,
    parents: &mut Vec<[i32; 2]>,
) -> Result<Chunk<'a>> {
    let mut r = Reader(raw, 0);
    let (mut class, mut count, mut rows) = (0, None, Rows::None);
    match &name {
        b"INST" => {
            class = r.u32()?;
            r.blob()?;
            ensure!(r.u8()? == 0, "a service in the patch");
            count = Some(r.1);
            let n = r.u32()? as usize;
            rows = Rows::Ids;
            classes.insert(class, r.referents(n)?);
            ensure!(r.1 == raw.len(), "unknown instances");
            r.1 -= 4 * n;
        }
        // One for each script's text, in the same order.
        b"HASH" => {
            count = Some(0);
            let n = r.u32()? as usize;
            ensure!(r.take(2)? == [16, 0], "unknown hashes");
            class = *(classes.iter())
                .find(|(_, ids)| ids.len() == n)
                .context("hashes of no class")?
                .0;
            let head = r.1;
            let each = (0..n).map(|_| r.take(16)).collect::<Result<_>>()?;
            rows = Rows::Each(each, &raw[r.1..]);
            r.1 = head;
        }
        b"PROP" => {
            class = r.u32()?;
            let n = classes.get(&class).context("property of no class")?.len();
            r.blob()?;
            let kind = r.u8()?;
            let head = r.1;
            let width = match kind {
                1 | 0x1d => 0,
                2 => 1,
                0x12 | 0x1c | 0x22 => 4,
                0x1b | 0x21 => 8,
                0xc => 12,
                _ => bail!("unknown property type {kind:#x}"),
            };
            if width == 0 {
                let each = (0..n).map(|_| {
                    let at = r.1;
                    r.blob()?;
                    Ok(&raw[at..r.1])
                });
                rows = Rows::Each(each.collect::<Result<_>>()?, &[]);
            } else {
                r.take(width * n)?;
                let rest = &raw[r.1..];
                // Without addresses three empty lists follow the kinds of the contents.
                if kind == 0x22 {
                    ensure!(raw[head..].iter().all(|&b| b == 0), "contents in the patch");
                    ensure!(rest.len() == 12, "unknown contents");
                }
                rows = Rows::Wide(width, rest);
            }
            ensure!(kind == 0x22 || r.1 == raw.len(), "unknown property");
            r.1 = head;
        }
        b"PRNT" => {
            ensure!(r.u8()? == 0, "unknown parents");
            let n = r.u32()? as usize;
            let ids = r.referents(n)?;
            parents.extend(ids.into_iter().zip(r.referents(n)?).map(|(a, b)| [a, b]));
        }
        b"SSTR" | b"SIGU" | b"SIGN" | b"END\0" => {}
        _ => bail!("unknown chunk {:?}", name.escape_ascii().to_string()),
    }
    Ok(Chunk {
        name,
        raw,
        class,
        head: r.1,
        count,
        rows,
    })
}

/// Which part each instance is in, and its number there.
fn divide(
    children: &BTreeMap<i32, Vec<i32>>,
    id: i32,
    large: bool,
    package: &Range<usize>,
    part: usize,
    parts: &mut Vec<Part>,
    place: &mut HashMap<i32, (usize, i32)>,
) {
    for &child in children.get(&id).map_or(&[][..], Vec::as_slice) {
        let own = &mut parts[part];
        let at = own.len;
        own.len += 1;
        place.insert(child, (part, at as i32));
        let mut below = part;
        let size = size(children, child);
        if large && package.contains(&size) {
            below = parts.len();
            parts[part].packages.push([at, below as u32]);
            parts.push(Part {
                top: child,
                ..Part::default()
            });
        }
        let large = large || id != -1 && size >= package.end;
        divide(children, child, large, package, below, parts, place);
    }
}

fn size(children: &BTreeMap<i32, Vec<i32>>, id: i32) -> usize {
    let own = children.get(&id).into_iter().flatten();
    1 + own.map(|&c| size(children, c)).sum::<usize>()
}

/// The parents of a part's instances, the ones at its top last.
fn links(own: &[[i32; 2]], top: i32, place: &HashMap<i32, (usize, i32)>) -> Vec<u8> {
    let (tops, mut pairs): (Vec<&[i32; 2]>, Vec<_>) =
        own.iter().partition(|[_, parent]| *parent == top);
    pairs.extend(tops);
    let mut out = vec![0];
    out.extend((pairs.len() as u32).to_le_bytes());
    out.extend(referents(pairs.iter().map(|[id, _]| place[id].1)));
    let parent = |p: i32| if p == top { -1 } else { place[&p].1 };
    out.extend(referents(pairs.iter().map(|[_, p]| parent(*p))));
    out
}

/// What `Reader::referents` reads.
fn referents(ids: impl Iterator<Item = i32>) -> Vec<u8> {
    let mut last = 0;
    let deltas: Vec<_> = ids
        .map(|id| {
            let delta = id - std::mem::replace(&mut last, id);
            ((delta << 1) ^ (delta >> 31)).to_be_bytes()
        })
        .collect();
    (0..4)
        .flat_map(|k| deltas.iter().map(move |d| d[k]))
        .collect()
}

impl Chunk<'_> {
    fn with(&self, own: &[usize], ids: &[i32], place: &HashMap<i32, (usize, i32)>) -> Vec<u8> {
        let mut out = self.raw[..self.head].to_vec();
        if let Some(at) = self.count {
            out[at..at + 4].copy_from_slice(&(own.len() as u32).to_le_bytes());
        }
        match &self.rows {
            Rows::None => {}
            Rows::Ids => out.extend(referents(own.iter().map(|&row| place[&ids[row]].1))),
            Rows::Each(rows, rest) => {
                out.extend(own.iter().flat_map(|&row| rows[row]));
                out.extend(*rest);
            }
            Rows::Wide(width, rest) => {
                let rows = &self.raw[self.head..];
                out.extend(
                    (0..*width).flat_map(|k| own.iter().map(move |&r| rows[k * ids.len() + r])),
                );
                out.extend(*rest);
            }
        }
        out
    }
}

#[test]
fn a_package_leaves_the_tree() {
    // 0 has 1 and 2050, 1 has 2 and 42 to 2049, 2 has 3 to 41.
    let ids = 0..2100i32;
    let parent = |id: i32| match id {
        0 => -1,
        1 | 2050 => 0,
        3..=41 => 2,
        2051.. => 2050,
        _ => 1,
    };
    let text = |id: i32| format!("return {id:0200}");
    let property = |name: &str, kind: u8, value: &dyn Fn(i32) -> String| {
        let mut raw = vec![0; 4];
        raw.extend((name.len() as u32).to_le_bytes());
        raw.extend(name.as_bytes());
        raw.push(kind);
        for id in ids.clone() {
            raw.extend((value(id).len() as u32).to_le_bytes());
            raw.extend(value(id).as_bytes());
        }
        raw
    };
    let mut instances = b"\0\0\0\0\x06\0\0\0Folder\0\x34\x08\0\0".to_vec();
    instances.extend(referents(ids.clone()));
    let mut parents = b"\0\x34\x08\0\0".to_vec();
    parents.extend(referents(ids.clone()));
    parents.extend(referents(ids.clone().map(parent)));
    let mut patch =
        b"<roblox!\x89\xff\x0d\x0a\x1a\x0a\0\0\x01\0\0\0\x34\x08\0\0\0\0\0\0\0\0\0\0".to_vec();
    let chunks = [
        (b"INST", instances),
        (b"PROP", property("Name", 1, &|id| id.to_string())),
        (b"PROP", property("Source", 0x1d, &text)),
        (b"PRNT", parents),
        (b"END\0", b"</roblox>".to_vec()),
    ];
    for (name, raw) in &chunks {
        patch.extend(*name);
        patch.extend([0; 4]);
        patch.extend((raw.len() as u32).to_le_bytes());
        patch.extend([0; 4]);
        patch.extend(raw);
    }
    // The texts as they are, without marks.
    let mut texts = 4u32.to_le_bytes().to_vec();
    texts.extend(&chunks[2].1);
    texts.extend([7; 16]);
    let pack = pack(&patch, &texts).unwrap();

    let word = |at: usize| u32::from_le_bytes(pack[at..at + 4].try_into().unwrap()) as usize;
    assert_eq!((word(0), word(4)), (5, 2));
    let part = |n: usize| [0, 1, 2, 3, 4].map(|i| word(48 + 20 * n + 4 * i));
    let [_, _, packages, many, left] = part(0);
    assert_eq!((many, left), (1, 2061));
    assert_eq!((word(packages), word(packages + 4)), (2, 1));
    let name = &pack[word(16)..][..word(20)];
    assert!(
        name[4 + 4 + 4 + 1..].starts_with(b"\x01\0\0\x000\x01\0\0\x001\x01\0\0\x002\x02\0\0\x0042")
    );
    let [model, len, _, many, own] = part(1);
    assert_eq!((many, own), (0, 39));
    let names = super::rbx::strings(&pack[model..model + len]).unwrap();
    assert_eq!(names["17"], text(17).as_bytes());
    assert_eq!(names.len(), 39);
    assert!(pack.ends_with(&[7; 16]));
}
