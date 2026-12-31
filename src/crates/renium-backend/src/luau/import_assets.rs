//! Shared AssetInsertFramework and Reimport decisions on the editing VM's
//! tables. Instances and draft data never need to leave the document.
use super::*;

fn array(s: S, len: usize) -> c_int {
    unsafe { (api().createtable)(s.0, len as c_int, 0) };
    s.top()
}

fn index(s: S, table: c_int, i: c_int) -> c_int {
    unsafe { (api().rawgeti)(s.0, table, i) };
    s.top()
}

fn ids(s: S, values: &[f64]) {
    let list = array(s, values.len());
    for (index, &id) in values.iter().enumerate() {
        s.int(index as i64 + 1);
        s.num(id);
        unsafe { (api().rawset)(s.0, list) };
    }
}

// AssetQualityValidation/FaceWireframe collects edges separately for the
// normal and highlighted faces. Shared boundary edges occur once in each
// pass. VertexIncidentEdges instead tests only the two endpoints.
pub(super) unsafe extern "C-unwind" fn validation_edges(l: L) -> c_int {
    let s = S(l);
    let kind = s.text(3);
    let mut marked = HashSet::new();
    for i in 1..=unsafe { (api().objlen)(l, 2) } {
        marked.insert(s.number(index(s, 2, i)) as i64);
        s.truncate(3);
    }
    let mut seen = HashSet::new();
    let mut edges = [Vec::new(), Vec::new()];
    for i in 1..=unsafe { (api().objlen)(l, 1) } {
        let face = index(s, 1, i);
        let [a, b, c, id] = [1, 2, 3, 4].map(|n| s.number(index(s, face, n)) as i64);
        let highlight = match kind.as_deref() {
            Some("faces") => marked.contains(&id),
            Some("incident") => {
                // FaceColorHeatmap averages three binary vertex scores. Preserve
                // the numerator on the temporary face for the four color bins.
                s.int(5);
                s.int([a, b, c].iter().filter(|v| marked.contains(*v)).count() as i64);
                unsafe { (api().rawset)(l, face) };
                false
            }
            _ => [a, b, c].iter().any(|v| marked.contains(v)),
        };
        s.truncate(3);
        for (u, v) in [(a, b), (b, c), (a, c)] {
            let bad = highlight
                || (kind.as_deref() == Some("incident")
                    && (marked.contains(&u) || marked.contains(&v)));
            if seen.insert((u.min(v), u.max(v), bad)) {
                edges[bad as usize].extend([u as f64, v as f64]);
            }
        }
    }
    for pass in &edges {
        ids(s, pass);
    }
    2
}

// publishUploadResultsForInsert supplies no ModerationStatus, so even a
// numbered draft must go through PublishLatestDraftsAndWaitAsync.
pub(super) unsafe extern "C-unwind" fn publish_plan(l: L) -> c_int {
    let s = S(l);
    let kind = s.text(2);
    let owner = s.number(3);
    let cap = match s.number(4) as usize {
        0 => 50,
        n => n,
    };
    let mut all = Vec::new();
    let mut drafts = Vec::new();
    for i in 1..=unsafe { (api().objlen)(l, 1) } {
        // {assetId, creatorTypeName, creatorId, isPublished}. Keep sparse fields.
        let row = index(s, 1, i);
        let id = s.number(index(s, row, 1));
        let source = s.text(index(s, row, 2));
        let creator = s.number(index(s, row, 3));
        let state = index(s, row, 4);
        let valid = |ty: &Option<String>, id: f64| {
            matches!(ty.as_deref(), Some("User" | "Group")) && id != 0.
        };
        let known = valid(&kind, owner) && valid(&source, creator);
        let same = kind == source && owner == creator;
        let published = s.kind(state) == T_BOOLEAN && unsafe { (api().toboolean)(l, state) } != 0;
        all.push(id);
        if !known || (!same && !published) {
            drafts.push(id);
        }
        s.truncate(row - 1);
    }
    ids(s, &all);
    let batches = array(s, drafts.len().div_ceil(cap));
    for (i, batch) in drafts.chunks(cap).enumerate() {
        s.int(i as i64 + 1);
        ids(s, batch);
        unsafe { (api().rawset)(l, batches) };
    }
    2
}

/// AssetUri.extractAssetId accepts a version suffix, and ignores local files.
fn asset_id(uri: &str) -> Option<u64> {
    uri.match_indices("rbxassetid://").find_map(|(i, prefix)| {
        let rest = &uri[i + prefix.len()..];
        let len = rest.bytes().take_while(u8::is_ascii_digit).count();
        rest[..len].parse().ok()
    })
}

/// InjectVersionedAssetIds and Networking.getAssetCreatorIdsAsync. Annotate
/// assignments in place, then query each distinct source id once, 50 per GET.
pub(super) unsafe extern "C-unwind" fn sources(l: L) -> c_int {
    let s = S(l);
    let mut seen = HashSet::new();
    let mut keys = Vec::new();
    for i in 1..=unsafe { (api().objlen)(l, 1) } {
        let row = index(s, 1, i);
        if let Some(id) = s.text(s.field(row, c"uri")).as_deref().and_then(asset_id) {
            s.num(id as f64);
            s.set(row, c"assetId");
            if seen.insert(id) {
                keys.push(id.to_string());
            }
        }
        s.truncate(row - 1);
    }
    let batches = array(s, keys.len().div_ceil(50));
    for (i, batch) in keys.chunks(50).enumerate() {
        s.int(i as i64 + 1);
        s.str(&batch.join(","));
        unsafe { (api().rawset)(l, batches) };
    }
    1
}
