//! ConstraintTool/Bin/main and Src/Util/WeldInitiator.
use super::*;
use avatar::{each, is_a, new_instance, parent};

/// ConstraintData. Ribbon insert IDs omit the class suffix, and BallInSocket
/// has a different display name. Other object inserts keep their engine action.
pub(crate) fn insert(uri: &str) -> Option<Job> {
    let id = uri.strip_prefix("BuilderTools/Insert/")?;
    let name = id.strip_prefix("Constraint").unwrap_or(id);
    let kind = if name == "BallInSocket" {
        "BallSocket"
    } else {
        name
    };
    let class = [
        "Attachment",
        "Bone",
        "WeldConstraint",
        "NoCollisionConstraint",
        "AlignPosition",
        "AlignOrientation",
        "AngularVelocity",
        "AnimationConstraint",
        "BallSocketConstraint",
        "CylindricalConstraint",
        "HingeConstraint",
        "LinearVelocity",
        "LineForce",
        "PlaneConstraint",
        "PrismaticConstraint",
        "RigidConstraint",
        "RodConstraint",
        "RopeConstraint",
        "SpringConstraint",
        "Torque",
        "TorsionSpringConstraint",
        "UniversalConstraint",
        "VectorForce",
    ]
    .into_iter()
    .find(|c| *c == kind || (name != id && c.strip_suffix("Constraint") == Some(kind)))?;
    Some(
        if matches!(class, "WeldConstraint" | "NoCollisionConstraint") {
            Job::Weld(class)
        } else {
            interactive(class)
        },
    )
}

fn interactive(class: &str) -> Job {
    use serde_json::json;
    let properties = match class {
        "SpringConstraint" | "TorsionSpringConstraint" => json!({"Stiffness":1000,"Damping":2}),
        "AlignOrientation" => json!({"MaxTorque":20000}),
        "Torque" => json!({"Torque":[2000,0,0]}),
        "AngularVelocity" => json!({"AngularVelocity":[0,1,0],"MaxTorque":20000}),
        "LinearVelocity" => json!({"MaxForce":10000,"VectorVelocity":[0,1,0]}),
        _ => json!(null),
    };
    let one = matches!(
        class,
        "Attachment" | "Bone" | "VectorForce" | "Torque" | "AngularVelocity" | "LinearVelocity"
    );
    let same = matches!(class, "RopeConstraint" | "SpringConstraint");
    let args = json!({"constraint":{"class":class,"one":one,"same":same,"properties":properties}});
    Job::Lua {
        name: "modeling",
        args: args.to_string(),
        raw: Raw(Vec::new()),
    }
}

fn weld(s: S, class: &str, a: c_int, b: c_int) {
    let joint = new_instance(s, class);
    bind(s, joint, a, b);
    parent(s, joint, a);
}

fn bind(s: S, joint: c_int, a: c_int, b: c_int) {
    s.dup(a);
    s.set(joint, c"Part0");
    s.dup(b);
    s.set(joint, c"Part1");
}

// GetConnectedParts must follow each overlap query. A joint created on a
// previous iteration can already connect this part to one of its neighbors.
fn weld_touching(s: S, parts: c_int) -> bool {
    let world = s.global(c"workspace");
    let filter = s.call_global(c"OverlapParams", c"new", 1, |_| 0);
    s.field(s.field(s.global(c"Enum"), c"RaycastFilterType"), c"Include");
    s.set(filter, c"FilterType");
    s.truncate(filter);
    s.num(0.001);
    s.set(filter, c"Tolerance");
    s.dup(parts);
    s.set(filter, c"FilterDescendantsInstances");
    let mut changed = false;
    each(s, s.dup(parts), |part| {
        let hits = s.method(world, c"GetPartsInPart", 1, |s| {
            s.dup(part);
            s.dup(filter);
            2
        });
        unsafe { (api().createtable)(s.0, 0, 0) };
        let connected = s.top();
        each(s, s.method(part, c"GetConnectedParts", 1, |_| 0), |other| {
            s.dup(other);
            s.int(1);
            unsafe { (api().rawset)(s.0, connected) };
        });
        each(s, s.dup(hits), |other| {
            s.dup(other);
            unsafe { (api().rawget)(s.0, connected) };
            if s.kind(-1) == T_NIL {
                weld(s, "WeldConstraint", part, other);
                changed = true;
            }
        });
    });
    changed
}

// The two results are independent. Two or more expanded parts consume the
// click even if none touch, while NoCollision only accepts a direct pair.
fn initiate(s: S, class: &str) -> (bool, bool) {
    let selected = s.method(s.service(c"Selection"), c"Get", 1, |_| 0);
    let count = unsafe { (api().objlen)(s.0, selected) };
    if count == 2 {
        unsafe {
            (api().rawgeti)(s.0, selected, 1);
            (api().rawgeti)(s.0, selected, 2);
        }
        let (a, b) = (selected + 1, selected + 2);
        if is_a(s, a, "BasePart") && is_a(s, b, "BasePart") {
            weld(s, class, a, b);
            return (true, true);
        }
        s.truncate(selected);
    }
    if count == 0 || class == "NoCollisionConstraint" {
        return (false, false);
    }
    unsafe { (api().createtable)(s.0, count, 0) };
    let parts = s.top();
    let mut n = 0;
    let mut add = |item| {
        if is_a(s, item, "BasePart") {
            n += 1;
            s.int(n);
            s.dup(item);
            unsafe { (api().rawset)(s.0, parts) };
        }
    };
    each(s, s.dup(selected), |item| {
        if is_a(s, item, "Model") {
            each(s, s.method(item, c"GetDescendants", 1, |_| 0), &mut add);
        } else {
            add(item);
        }
    });
    s.truncate(parts);
    let changed = weld_touching(s, parts);
    (n >= 2, n >= 2 && changed)
}

mod attachment;
mod connection;
pub(super) use attachment::{axes, ghost, turn};
use renium_ipc::ConstraintInput;

const TOOL: &CStr = c"renium.constraint";

#[derive(Default)]
pub(super) struct Update {
    active: bool,
    redraw: bool,
    changed: bool,
    recording: Option<String>,
}

impl Update {
    fn begin(&mut self, s: S, placing: Option<&str>) {
        let base = s.top();
        let history = s.service(c"ChangeHistoryService");
        reset_first_recording(s, history);
        self.recording = s.text(s.method(history, c"TryBeginRecording", 1, |s| {
            if let Some(class) = placing {
                s.str(&format!("ConstraintToolDragging_{class}"));
                s.str("Placing Constraint");
                return 2;
            }
            s.str("WeldTool");
            1
        }));
        s.truncate(base);
    }

    fn end(&mut self, l: L, result: Result<(), String>, commit: bool) -> Result<(), String> {
        if let Some(token) = self.recording.take() {
            run(l, |t| {
                let s = S(t);
                let history = s.service(c"ChangeHistoryService");
                let ops = s.field(s.global(c"Enum"), c"FinishRecordingOperation");
                s.method(history, c"FinishRecording", 0, |s| {
                    s.str(&token);
                    s.field(
                        ops,
                        if commit && result.is_ok() {
                            c"Commit"
                        } else {
                            c"Cancel"
                        },
                    );
                    2
                });
            })?;
        }
        result
    }

    pub(super) fn finish(mut self, l: L, request: u64, result: Result<(), String>) {
        if let Err(e) = self.end(l, result, self.changed) {
            return fail(request, &e);
        }
        if self.changed {
            answer_after_flush(l, request, Reply::Committed);
        }
        send(
            if self.changed { 0 } else { request },
            renium_ipc::Message::ConstraintTool {
                active: self.active,
                redraw: self.redraw,
            },
        );
    }

    pub(super) fn pointer(&mut self, s: S, input: ConstraintInput, hit: c_int) {
        s.truncate(hit + 1);
        let state = s.field(REGISTRY, TOOL);
        if s.kind(state) == T_NIL {
            return;
        }
        if input == ConstraintInput::Close {
            connection::close(s, state);
            self.redraw = true;
            return;
        }
        self.active = true;
        if input == ConstraintInput::Press && s.kind(hit) != T_NIL {
            self.place(s, state, hit);
            s.truncate(state);
        }
        self.redraw |= connection::preview(s, state, hit);
    }

    fn place(&mut self, s: S, state: c_int, hit: c_int) {
        let first = s.field(state, c"first");
        if connection::same(s, hit, first) {
            return;
        }
        let class = s.text(s.field(state, c"class")).unwrap();
        s.pop(1);
        self.begin(s, Some(&class));
        if s.kind(first) == T_NIL {
            connection::anchor(s, state, hit);
        } else {
            // In the interactive path Studio parents before assigning the two parts.
            let joint = s.call_global(c"Instance", c"new", 1, |s| {
                s.str(&class);
                s.dup(first);
                2
            });
            bind(s, joint, first, hit);
            let id = id_of(s, joint);
            set_selection(s, s.field(REGISTRY, c"renium.objs"), &[id]);
            connection::clear(s, state);
            self.changed = true;
        }
        self.redraw = true;
    }
}

pub(super) fn open(l: L, request: u64, class: &str) {
    let fix_undo = emulation::plugin_flag(l, "FixConstraintToolWeldUndoBug");
    let mut update = Update::default();
    let mut handled = true;
    let result = run(l, |t| {
        let s = S(t);
        let state = s.field(REGISTRY, TOOL);
        if s.kind(state) != T_NIL {
            let toggle = s.text(s.field(state, c"class")).as_deref() == Some(class);
            connection::close(s, state);
            update.redraw = true;
            if toggle {
                return;
            }
        }
        s.truncate(0);
        update.begin(s, None);
        if update.recording.is_some() {
            (handled, update.changed) = initiate(s, class);
        }
    });
    let mut result = update.end(l, result, fix_undo || update.changed);
    if result.is_ok() && !handled {
        result = run(l, |t| connection::start(S(t), class));
        update.active = result.is_ok();
        update.redraw = true;
    }
    update.finish(l, request, result);
}
