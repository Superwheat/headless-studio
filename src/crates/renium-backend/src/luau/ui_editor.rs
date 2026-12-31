//! UIEditor/Plugin/Convert.convertAbsolutePositionToScaleOrOffset.
use super::*;
use renium_ipc::GuiObject;

fn udim(s: S, owner: c_int, key: &CStr, size: f32) -> f32 {
    let top = s.top();
    let dim = s.field(owner, key);
    let scale = s.number(s.field(dim, c"Scale")) as f32;
    let offset = s.number(s.field(dim, c"Offset")) as f32;
    s.truncate(top);
    scale * size + offset
}

fn parent_content(s: S, parent: c_int, obj: &GuiObject, fix_scroll: bool) -> Option<[f32; 4]> {
    let [_, _, w, h] = obj.parent_rect;
    let [mut sx, mut sy] = obj.span;
    let pad = s.method(parent, c"FindFirstChildWhichIsA", 1, |s| {
        s.str("UIPadding");
        1
    });
    let mut x = 0.;
    let mut y = 0.;
    if s.kind(pad) != T_NIL {
        x = -udim(s, pad, c"PaddingLeft", w);
        y = -udim(s, pad, c"PaddingTop", h);
    }
    if bytes(s, s.field(parent, c"ClassName")) == b"ScrollingFrame" {
        let pos = s.field(parent, c"CanvasPosition");
        x += s.number(s.field(pos, c"X")) as f32;
        y += s.number(s.field(pos, c"Y")) as f32;
        if fix_scroll {
            let canvas = s.field(parent, c"CanvasSize");
            let outer = s.method(parent, c"FindFirstAncestorWhichIsA", 1, |s| {
                s.str("GuiBase2d");
                1
            });
            let size = s.field(outer, c"AbsoluteSize");
            let width = s.number(s.field(size, c"X")) as f32;
            let height = s.number(s.field(size, c"Y")) as f32;
            sx += (udim(s, canvas, c"X", width) - w).max(0.);
            sy += (udim(s, canvas, c"Y", height) - h).max(0.);
        }
    } else if s.kind(pad) == T_NIL {
        return None;
    }
    Some([x, y, sx, sy])
}

pub(super) fn content(l: L, objects: &mut [GuiObject]) {
    let mut parents = HashMap::new();
    let _ = run(l, |t| {
        let s = S(t);
        let flag = s.method(s.global(c"game"), c"DefineFastFlag", 1, |s| {
            s.str("UIEditorFixScrollingFrame");
            unsafe { (api().pushboolean)(t, 0) };
            2
        });
        let fix_scroll = unsafe { (api().toboolean)(t, flag) } != 0;
        let objs = s.field(REGISTRY, c"renium.objs");
        for obj in objects.iter_mut() {
            obj.content = *parents.entry(obj.parent).or_insert_with(|| {
                let parent = instance_with(s, objs, obj.parent);
                let content = parent_content(s, parent, obj, fix_scroll);
                s.truncate(objs);
                content
            });
        }
    });
}
