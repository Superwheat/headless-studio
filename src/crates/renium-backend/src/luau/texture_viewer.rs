//! TextureViewer/Src/Util/{Constants,Stats,Utils,WorkspaceOperations}.
use super::*;
use renium_ipc::materials::{Generation, TextureRow, ViewerRequest};
use std::collections::HashMap;

fn properties(class: &[u8]) -> &'static [&'static CStr] {
    match class {
        b"Texture" | b"Decal" | b"ParticleEmitter" | b"Beam" | b"Trail" => &[c"Texture"],
        b"MeshPart" => &[c"TextureID"],
        b"SurfaceAppearance" | b"MaterialVariant" => {
            &[c"ColorMap", c"NormalMap", c"MetalnessMap", c"RoughnessMap"]
        }
        b"TerrainDetail" => &[c"ColorMap", c"MetalnessMap", c"NormalMap", c"RoughnessMap"],
        b"ImageLabel" => &[c"Image"],
        b"AdGui" => &[c"FallbackImage"],
        b"ClickDetector" => &[c"CursorIcon"],
        b"ImageButton" => &[c"HoverImage", c"PressedImage", c"Image"],
        b"Sky" => &[
            c"MoonTextureId",
            c"SkyboxBk",
            c"SkyboxDn",
            c"SkyboxFt",
            c"SkyboxLf",
            c"SkyboxRt",
            c"SkyboxUp",
            c"SunTextureId",
        ],
        b"Shirt" => &[c"ShirtTemplate"],
        b"Pants" => &[c"PantsTemplate"],
        b"SpecialMesh" => &[c"TextureId"],
        b"ScrollingFrame" => &[c"BottomImage", c"MidImage", c"TopImage"],
        _ => &[],
    }
}

fn alias_id(uri: &str) -> &str {
    uri.split_once("?id=")
        .or_else(|| uri.split_once("rbxassetid://"))
        .map_or(uri, |(_, id)| id)
}

fn visit(s: S, mut f: impl FnMut(c_int, &CStr, String)) {
    let all = s.method(s.global(c"workspace"), c"GetDescendants", 1, |_| 0);
    for i in 1..=unsafe { (api().objlen)(s.0, all) } {
        unsafe { (api().rawgeti)(s.0, all, i) };
        let inst = s.top();
        for field in properties(bytes(s, s.field(inst, c"ClassName"))) {
            if let Some(uri) = s.text(s.field(inst, field)).filter(|u| !u.is_empty()) {
                f(inst, field, uri);
            }
            s.truncate(inst);
        }
        s.truncate(all);
    }
    s.pop(2);
}

fn sizes(s: S) -> HashMap<String, u64> {
    let mut sizes = HashMap::new();
    let stats = s.service(c"Stats");
    let kinds = s.field(s.global(c"Enum"), c"TextureQueryType");
    for kind in [c"NonHumanoid", c"NonHumanoidOrphaned"] {
        let page = s.method(stats, c"GetPaginatedMemoryByTexture", 1, |s| {
            s.field(kinds, kind);
            s.int(0);
            s.int(10_000);
            3
        });
        let rows = s.field(page, c"Results");
        for i in 1..=unsafe { (api().objlen)(s.0, rows) } {
            unsafe { (api().rawgeti)(s.0, rows, i) };
            let row = s.top();
            let mut id = s.text(s.field(row, c"TextureId")).unwrap_or_default();
            // Stats uses %d+[^%d]*$ for query URLs, unlike parseIdFromTextureAlias.
            if id.contains("?id=")
                && let Some(end) = id.as_bytes().iter().rposition(u8::is_ascii_digit)
            {
                let start = id.as_bytes()[..end]
                    .iter()
                    .rposition(|b| !b.is_ascii_digit())
                    .map_or(0, |i| i + 1);
                id.drain(..start);
            }
            let size = s.number(s.field(row, c"MemoryInBytes")) as u64;
            let peak = sizes.entry(id).or_insert(0);
            *peak = size.max(*peak);
            s.truncate(rows);
        }
        s.truncate(kinds);
    }
    sizes
}

fn refresh(s: S) -> Vec<TextureRow> {
    let sizes = sizes(s);
    // Group by original property value. Two aliases can display the same id.
    let mut uses = HashMap::<String, Vec<u64>>::new();
    visit(s, |inst, _, uri| {
        uses.entry(uri).or_default().push(id_of(s, inst))
    });
    let mut rows: Vec<_> = uses
        .into_iter()
        .map(|(uri, instances)| {
            let (texture, id) = if uri.bytes().any(|b| b.is_ascii_digit()) {
                let id = alias_id(&uri);
                (format!("rbxassetid://{id}"), id.to_owned())
            } else {
                (uri.clone(), uri)
            };
            TextureRow {
                size: sizes.get(&id).copied().unwrap_or_default(),
                id,
                texture,
                instances,
            }
        })
        .collect();
    rows.sort_unstable_by(|a, b| {
        (b.size, b.instances.len(), &b.id).cmp(&(a.size, a.instances.len(), &a.id))
    });
    rows
}

fn zoom(s: S, id: u64) {
    let objs = s.field(REGISTRY, c"renium.objs");
    let inst = instance_with(s, objs, id);
    let base = |s: S| {
        s.str("BasePart");
        1
    };
    let is_part = s.method(inst, c"IsA", 1, base);
    let part = if unsafe { (api().toboolean)(s.0, is_part) } != 0 {
        inst
    } else {
        s.method(inst, c"FindFirstAncestorWhichIsA", 1, base)
    };
    let camera = s.field(s.global(c"workspace"), c"CurrentCamera");
    s.method(camera, c"zoomToExtents", 0, |s| {
        s.field(part, c"CFrame");
        s.field(part, c"Size");
        2
    });
    set_selection(s, objs, &[id]);
}

pub(super) fn handle(l: L, request: u64, action: ViewerRequest) {
    let respond = |data| send(request, renium_ipc::Message::Generation(data));
    let enabled = internal_tool_allowed(l, "EnableTextureViewer", action == ViewerRequest::Check);
    if !enabled || action == ViewerRequest::Check {
        return respond(Generation::ViewerAccess(enabled));
    }
    match action {
        ViewerRequest::Select(ids) => return execute(l, request, Job::Select(ids)),
        ViewerRequest::Zoom(id) => {
            if run(l, |t| zoom(S(t), id)).is_ok() {
                return execute(l, request, Job::QueryCamera);
            }
            // App:error refreshes the workspace when an instance can't be framed.
        }
        ViewerRequest::Filter { term, textures } => {
            // App uses Luau patterns. Keep the ordinary substring path local to the UI.
            let mut indices = Vec::new();
            if run(l, |t| {
                let s = S(t);
                for (i, texture) in textures.iter().enumerate() {
                    let matched = s.call_global(c"string", c"find", 1, |s| {
                        s.str(&texture.to_ascii_lowercase());
                        s.str(&term);
                        2
                    });
                    if s.kind(matched) != T_NIL {
                        indices.push(i);
                    }
                    s.pop(2);
                }
            })
            .is_err()
            {
                indices.clear();
            }
            return respond(Generation::TextureMatches { term, indices });
        }
        ViewerRequest::Replace { id, texture } => {
            if let Err(e) = run(l, |t| {
                let s = S(t);
                visit(s, |inst, field, uri| {
                    if uri == id || alias_id(&uri) == id {
                        s.str(&texture);
                        s.set(inst, field);
                    }
                });
            }) {
                return fail(request, &e);
            }
        }
        ViewerRequest::Refresh | ViewerRequest::Check => {}
    }
    let mut rows = Vec::new();
    match run(l, |t| rows = refresh(S(t))) {
        Ok(()) => respond(Generation::Textures(rows)),
        Err(e) => fail(request, &e),
    }
}
