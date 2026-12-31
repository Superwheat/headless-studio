//! A SurfaceGui is only laid out while Studio draws it: while it is enabled, in the view, turned to the
//! camera and near enough. Without that a script never hears that its objects have new places or sizes,
//! and finds none of them at a point. So a frame that nobody draws has Studio draw the SurfaceGuis on a
//! canvas that only knows the camera and what it sees, and leaves out their objects.
use std::mem::transmute;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// See `Headless::surfaces` in renium-prep.
struct Rules {
    list: usize,
    items: usize,
    surface: usize,
    project: usize,
    holders: [usize; 12],
    board: usize,
    methods: [usize; 128],
}

static RULES: OnceLock<Rules> = OnceLock::new();
static OBJECTS: AtomicUsize = AtomicUsize::new(0);

/// Which method of what is drawn draws it.
const DRAW: usize = 7;

/// What a SurfaceGui is drawn on, as far as it looks into it.
#[repr(C)]
struct Canvas {
    methods: *const usize,
    none: [usize; 63],
    camera: usize,
    /// What a point is multiplied with, row by row, for its place in the view.
    view: [[f32; 4]; 4],
}

type Get = extern "C-unwind" fn(usize) -> usize;

pub(crate) fn install(
    base: usize,
    [
        list,
        items,
        surface,
        objects,
        n,
        project,
        sees,
        holders @ ..,
        board,
    ]: [u32; 20],
) {
    if surface == 0 {
        return;
    }
    let mut methods = [nothing as *const () as usize; 128];
    methods[0] = camera as *const () as usize;
    methods[sees as usize] = self::sees as *const () as usize;
    let _ = RULES.set(Rules {
        list: list as usize,
        items: items as usize,
        surface: base + surface as usize,
        project: base + project as usize,
        holders: std::array::from_fn(|i| {
            // Those that are functions, and the vftable.
            let start = if matches!(i, 0 | 3 | 5 | 7 | 8 | 10) {
                base
            } else {
                0
            };
            start + holders[i] as usize
        }),
        board: base + board as usize,
        methods,
    });
    let hook = self::objects as *const () as usize;
    // SAFETY: a function of the mapped host image, per the manifest, which has not run.
    unsafe { crate::frame::detour(base + objects as usize, n as usize, hook, &OBJECTS) };
}

extern "C-unwind" fn nothing() -> usize {
    0
}

extern "C-unwind" fn camera(canvas: &Canvas) -> usize {
    canvas.camera
}

/// If the camera sees a box between two corners that lies `at` a turn and a place. Studio asks that of
/// the box around it that is not turned.
extern "C-unwind" fn sees(canvas: &Canvas, corners: &[[f32; 3]; 2], at: &[f32; 12]) -> bool {
    let (mut middle, mut half) = ([at[9], at[10], at[11]], [0.; 3]);
    for (i, turn) in at[..9].iter().enumerate() {
        let (low, high) = (corners[0][i % 3], corners[1][i % 3]);
        middle[i / 3] += turn * (low + high) / 2.;
        half[i / 3] += turn.abs() * (high - low) / 2.;
    }
    let [x, y, z, deep] = canvas.view;
    [(x, 1.), (x, -1.), (y, 1.), (y, -1.), (z, -1.)]
        .iter()
        .all(|(side, sign)| {
            let side: [f32; 4] = std::array::from_fn(|i| deep[i] + sign * side[i]);
            let reach = |i: usize| side[i] * middle[i] + side[i].abs() * half[i];
            side[3] + reach(0) + reach(1) + reach(2) >= 0.
        })
}

/// Draws the objects of an interface.
unsafe extern "C-unwind" fn objects(part: usize, canvas: *const *const usize, all: usize) {
    // SAFETY: the engine's own call, with its canvas or with ours.
    unsafe {
        if *canvas != RULES.get().unwrap().methods.as_ptr() {
            type Draw = extern "C-unwind" fn(usize, usize, usize);
            transmute::<usize, Draw>(OBJECTS.load(Relaxed))(part, canvas as usize, all);
        }
    }
}

/// What holds the interfaces that Studio draws in `data_model`, whose window is on the screen, and if it
/// draws those in the world. `None` where that isn't known.
///
/// # Safety
/// As [`frame`].
pub(crate) unsafe fn holders(data_model: usize) -> Option<(Vec<usize>, bool)> {
    let rules = RULES.get()?;
    let [
        service,
        only_core,
        shown,
        players,
        local,
        edits,
        children,
        player_gui,
        starter,
        develops,
        core,
        _,
    ] = rules.holders;
    let place = data_model + crate::luau::instance();
    // SAFETY: the locked place, its services and what they hold, and the engine's own functions.
    unsafe {
        let get = |f: usize, of: usize| transmute::<usize, Get>(f)(of);
        let word = |at: usize| *(at as *const usize);
        let is = |at: usize| *(at as *const u8) != 0;
        let service = get(service, place);
        if service == 0 {
            return None;
        }
        let mut all = vec![get(core, place)];
        let world = !is(service + only_core) && is(service + shown);
        if world {
            let player = match get(players, place) {
                0 => 0,
                players => word(players + local),
            };
            if player == 0 || get(edits, player) as u8 != 0 {
                let starter = get(starter, place);
                if starter != 0 && is(starter + develops) {
                    all.push(starter);
                }
            } else {
                let held = word(player + children);
                if held != 0 {
                    let children = (word(held)..word(held + 8)).step_by(16).map(word);
                    all.extend(children.filter(|&child| child != 0 && word(child) == player_gui));
                }
            }
        }
        all.retain(|&holder| holder != 0);
        Some((all, world))
    }
}

/// The lists of what is in the world of `data_model`, as Studio goes through them to draw it.
///
/// # Safety
/// As [`frame`].
unsafe fn lists(rules: &Rules, data_model: usize) -> Vec<usize> {
    // SAFETY: the locked place, and where each of these has its list.
    unsafe {
        let Some((holders, world)) = holders(data_model) else {
            return Vec::new();
        };
        let word = |at: usize| *(at as *const usize);
        let holds = rules.holders[11];
        let mut lists: Vec<_> = holders.iter().map(|holder| word(holder + holds)).collect();
        if world {
            let workspace = crate::headless::workspace_of(data_model);
            lists.push(if workspace == 0 {
                0
            } else {
                word(workspace + rules.list)
            });
        }
        lists.retain(|&list| list != 0);
        lists
    }
}

/// A frame of `data_model` that nobody draws, where Studio's view would prepare it.
///
/// # Safety
/// `data_model` is locked, by this thread or by the job that waits for it.
pub(crate) unsafe fn frame(data_model: usize) {
    let Some(rules) = RULES.get() else {
        return;
    };
    let word = |at: usize| unsafe { *(at as *const usize) };
    // SAFETY: the locked place, its lists, whose entries are there while they are in one, and the
    // engine's own functions. Nothing that this draws adds to a list or takes from it.
    unsafe {
        let (mut surfaces, mut boards) = (Vec::new(), Vec::new());
        for list in lists(rules, data_model) {
            for part in (word(list + rules.items)..word(list + rules.items + 8)).step_by(8) {
                let part = word(part);
                // AdGui shares the drawing method with SurfaceGui but needs a real canvas.
                let table = word(part);
                if table == rules.surface {
                    surfaces.push(part);
                } else if table == rules.board {
                    boards.push(part);
                }
            }
        }
        crate::boards::look(data_model, boards, rules.holders[6]);
        if surfaces.is_empty() {
            return;
        }
        let camera = crate::headless::camera_of(data_model);
        if camera == 0 {
            return;
        }
        let mut canvas = Canvas {
            methods: rules.methods.as_ptr(),
            none: [0; 63],
            camera,
            view: [[0.; 4]; 4],
        };
        type Project = extern "C-unwind" fn(usize, &mut [[f32; 4]; 4]) -> usize;
        transmute::<usize, Project>(rules.project)(camera, &mut canvas.view);
        let work = || {
            type Draw = extern "C-unwind" fn(usize, &Canvas);
            let draw = transmute::<usize, Draw>(word(rules.surface + DRAW * 8));
            for part in surfaces {
                draw(part, &canvas);
            }
        };
        crate::headless::borrowed(data_model, work);
    }
}
