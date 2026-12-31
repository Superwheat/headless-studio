//! DraggerSchemaCore.beginBoxSelect and DraggerFramework.DragSelector.
use super::*;

// Only the DataModel on view can own a marquee. The original instances stay
// in its registry so looking at a scene doesn't assign ids to every part.
static ACTIVE: Mutex<Option<DragSelection>> = Mutex::new(None);
const OBJECTS: &CStr = c"renium.dragSelection";

pub(super) fn reset() {
    *ACTIVE.lock().unwrap() = None;
}

#[derive(Default)]
struct DragSelection {
    points: Vec<([f32; 3], Option<bool>)>,
    order: Vec<usize>,
    initial: Vec<u64>,
    initial_indices: HashMap<u64, usize>,
    selected: Vec<u64>,
    extend: Option<bool>,
    rubber_count: Option<usize>,
}

impl DragSelection {
    fn begin(&mut self, s: S, alt: bool) -> c_int {
        let source = if self.rubber_count.is_some() {
            c"_rubberCandidates"
        } else {
            c"_boxCandidates"
        };
        let objects = s.field(s.field(REGISTRY, c"renium.lua"), source);
        unsafe {
            (api().pushboolean)(s.0, c_int::from(alt));
            (api().call)(s.0, 1, 2);
        }
        let centers = objects + 1;
        let count = unsafe { (api().objlen)(s.0, centers) };
        self.points.reserve(count as usize);
        for i in 1..=count {
            unsafe { (api().rawgeti)(s.0, centers, i) };
            let center = read_vec3(s, s.top(), [c"X", c"Y", c"Z"]);
            self.points.push((center, None));
            s.pop(1);
        }
        s.pop(1);
        objects
    }

    fn remember_selection(&mut self, s: S) {
        let objs = s.field(REGISTRY, c"renium.objs");
        let ids = s.field(REGISTRY, c"renium.ids");
        let list = s.method(s.service(c"Selection"), c"Get", 1, |_| 0);
        for i in 1..=unsafe { (api().objlen)(s.0, list) } {
            unsafe { (api().rawgeti)(s.0, list, i) };
            self.initial.push(id_of_with(s, ids, objs, s.top()));
            s.pop(1);
        }
    }

    // Keep entrants in traversal order, appending re-entries at the end.
    // A center on a plane belongs to the box (updateDrag rejects only < 0).
    fn update(&mut self, origin: [f32; 3], planes: &[[f32; 4]; 4]) -> bool {
        let mut changed = false;
        for (i, (center, inside)) in self.points.iter_mut().enumerate() {
            let [x, y, z] = std::array::from_fn(|j| center[j] - origin[j]);
            let hit = planes
                .iter()
                .all(|&[a, b, c, d]| a * x + b * y + c * z >= d);
            if inside.replace(hit) != Some(hit) {
                changed = true;
                if hit {
                    self.order.push(i);
                }
            }
        }
        if changed {
            self.order.retain(|&i| self.points[i].1 == Some(true));
        }
        changed
    }

    // PrecisionDragger.Rubberband rejects the edges and points behind the
    // camera. Only count changes preview. Release always commits tree order.
    fn rubberband(&mut self, origin: [f32; 3], planes: &[[f32; 4]; 4], back: [f32; 3]) -> bool {
        self.order.clear();
        let [u, v, w] = back;
        for (i, (center, _)) in self.points.iter().enumerate() {
            let [x, y, z] = std::array::from_fn(|j| center[j] - origin[j]);
            if u * x + v * y + w * z < 0.
                && planes.iter().all(|&[a, b, c, d]| a * x + b * y + c * z > d)
            {
                self.order.push(i);
            }
        }
        self.rubber_count.replace(self.order.len()) != Some(self.order.len())
    }

    fn apply(&mut self, s: S, objects: c_int, extend: bool) {
        // Most samples replace the selection. Copy straight from the snapshot
        // and let the usual SelectionChanged flush assign ids once.
        if !extend || self.initial.is_empty() {
            s.method(s.service(c"Selection"), c"Set", 0, |s| {
                unsafe { (api().createtable)(s.0, self.order.len() as c_int, 0) };
                let list = s.top();
                for (j, &i) in self.order.iter().enumerate() {
                    s.int(j as i64 + 1);
                    unsafe {
                        (api().rawgeti)(s.0, objects, i as c_int + 1);
                        (api().rawset)(s.0, list);
                    }
                }
                1
            });
            return;
        }
        let objs = s.field(REGISTRY, c"renium.objs");
        let ids = s.field(REGISTRY, c"renium.ids");
        if self.initial_indices.is_empty() {
            self.initial_indices
                .extend(self.initial.iter().enumerate().map(|(i, &id)| (id, i)));
        }
        self.selected.clone_from(&self.initial);
        for &i in &self.order {
            unsafe { (api().rawgeti)(s.0, objects, i as c_int + 1) };
            let id = id_of_with(s, ids, objs, s.top());
            s.pop(1);
            if let Some(&j) = self.initial_indices.get(&id) {
                self.selected[j] = 0;
            } else {
                self.selected.push(id);
            }
        }
        self.selected.retain(|&id| id != 0);
        set_selection(s, objs, &self.selected);
    }
}

pub(super) fn live(l: L, request: u64, step: renium_ipc::SelectionDrag) {
    use renium_ipc::SelectionDrag;
    let result = match step {
        SelectionDrag::Begin { alt, transform } => {
            let mut drag = DragSelection::default();
            run(l, |t| {
                let s = S(t);
                if transform {
                    let list = s.method(s.service(c"Selection"), c"Get", 1, |_| 0);
                    drag.rubber_count = Some(unsafe { (api().objlen)(t, list) } as usize);
                } else {
                    drag.remember_selection(s);
                }
                let objects = drag.begin(s, alt);
                s.dup(objects);
                s.set(REGISTRY, OBJECTS);
            })
            .map(|()| *ACTIVE.lock().unwrap() = Some(drag))
        }
        SelectionDrag::Update {
            origin,
            planes,
            back,
            extend,
        } => {
            let Some(mut drag) = ACTIVE.lock().unwrap().take() else {
                return;
            };
            let changed = if drag.rubber_count.is_some() {
                drag.rubberband(origin, &planes, back)
            } else {
                drag.update(origin, &planes) || drag.extend != Some(extend)
            };
            drag.extend = Some(extend);
            let result = if changed {
                run(l, |t| {
                    let s = S(t);
                    let objects = s.field(REGISTRY, OBJECTS);
                    if s.kind(objects) == T_TABLE {
                        drag.apply(s, objects, extend);
                    }
                })
            } else {
                Ok(())
            };
            *ACTIVE.lock().unwrap() = Some(drag);
            result
        }
        SelectionDrag::End => {
            let mut last = ACTIVE
                .lock()
                .unwrap()
                .take()
                .filter(|d| d.rubber_count.is_some());
            run(l, |t| {
                let s = S(t);
                if let Some(drag) = &mut last {
                    drag.apply(s, s.field(REGISTRY, OBJECTS), false);
                }
                unsafe { (api().pushnil)(t) };
                s.set(REGISTRY, OBJECTS);
            })
        }
    };
    if let Err(e) = result {
        fail(request, &e);
    }
}

pub(super) fn select(
    l: L,
    request: u64,
    origin: [f32; 3],
    planes: [[f32; 4]; 4],
    initial: Vec<u64>,
    alt: bool,
) {
    let mut drag = DragSelection {
        initial,
        ..Default::default()
    };
    match run(l, |t| {
        let s = S(t);
        let objects = drag.begin(s, alt);
        drag.update(origin, &planes);
        drag.apply(s, objects, !drag.initial.is_empty());
    }) {
        Ok(()) => answer_after_flush(l, request, Reply::Selection),
        Err(e) => fail(request, &e),
    }
}
