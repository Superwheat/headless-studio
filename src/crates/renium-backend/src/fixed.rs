//! Older manifests have no locations for the fixes here. Keep their two verified
//! layouts. On another build, use only complete groups found by the preparer.
mod addresses;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;

#[derive(Deserialize)]
pub struct Place {
    at: usize,
    #[serde(default)]
    start: usize,
    #[serde(default)]
    fields: BTreeMap<usize, usize>,
    #[serde(default)]
    calls: Vec<usize>,
}

struct Image {
    base: usize,
    moved: Option<bool>,
    places: BTreeMap<usize, Place>,
}
static IMAGE: OnceLock<Image> = OnceLock::new();

pub fn identify(base: usize, sha: &str, places: BTreeMap<usize, Place>) {
    let moved = addresses::moved(sha);
    if moved.is_none() {
        crate::trace::line(format_args!(
            "found {} locations for Studio fixes",
            places.len()
        ));
    }
    let _ = IMAGE.set(Image {
        base,
        moved,
        places,
    });
}

pub fn known() -> bool {
    IMAGE.get().is_some_and(|i| i.moved.is_some())
}

/// Older manifests lack these sites. Only a recognized executable can
/// supply a fallback, and callers need the whole group to agree.
pub fn sites<const N: usize>(
    base: usize,
    offsets: [u32; N],
    old: [usize; N],
) -> Option<[usize; N]> {
    if offsets.contains(&0) {
        return known().then(|| old.map(at));
    }
    Some(offsets.map(|rva| base + rva as usize))
}

pub fn has(rva: usize) -> bool {
    known() || IMAGE.get().is_some_and(|i| i.places.contains_key(&rva))
}

pub fn at(rva: usize) -> usize {
    let i = IMAGE.get().unwrap();
    i.base
        + match i.moved {
            Some(moved) => addresses::rva(rva, moved),
            None => i.places[&rva].at,
        }
}

pub fn calls(rva: usize, old: &[usize]) -> Vec<usize> {
    let image = IMAGE.get().unwrap();
    if image.moved.is_some() {
        return old.iter().copied().map(at).collect();
    }
    image
        .places
        .get(&rva)
        .into_iter()
        .flat_map(|p| &p.calls)
        .map(|site| image.base + site)
        .collect()
}

/// A whole number of position-independent instructions, checked for this build.
pub fn start(rva: usize, old: usize) -> Option<(usize, usize)> {
    let i = IMAGE.get()?;
    let n = if i.moved.is_some() {
        old
    } else {
        i.places.get(&rva)?.start
    };
    (n != 0).then(|| (at(rva), n))
}

/// The displacement used by Studio itself in the matching function.
pub fn field(rva: usize, old: usize) -> usize {
    match IMAGE.get() {
        Some(i) if i.moved.is_none() => i.places[&rva].fields[&old],
        _ => old,
    }
}
