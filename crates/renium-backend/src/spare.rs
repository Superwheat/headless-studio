//! What ends ordinary Studio because some of its functions take for granted that their object is in
//! a place, or that it is there at all, or that a size is one. A game's own script can bring each of
//! these about.
use crate::fixed;
use crate::forget::{Strong, count_of, hold_weak, lock_weak, release_weak};
use crate::navigate::searching;
use std::cell::{Cell, RefCell, UnsafeCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::CString;
use std::hash::{BuildHasherDefault, DefaultHasher, Hash, Hasher};
use std::sync::atomic::{
    AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize,
    Ordering::{AcqRel, Acquire, Relaxed, Release},
};
use std::sync::{Mutex, OnceLock};

/// Studio's own functions behind the hooks, in the order of [`hooks`].
static OWN: [AtomicUsize; 79] = [const { AtomicUsize::new(0) }; 79];

fn hooks() -> [(usize, usize, usize); 79] {
    [
        (0xc38890, 16, spawn_leaves as *const () as usize),
        (0x5129660, 15, camera_moves as *const () as usize),
        (0x465ff30, 18, profile_asked as *const () as usize),
        (0xb2d5c0, 16, others_touch as *const () as usize),
        (0xb279a0, 15, pair_tried as *const () as usize),
        (0xd67f60, 16, link_moves as *const () as usize),
        (0xc123b0, 15, block_cast as *const () as usize),
        (0xb36430, 18, ground_in as *const () as usize),
        (0x6619ce0, 19, laid_out as *const () as usize),
        (0x3422830, 16, property_changed as *const () as usize),
        (0x6605bb0, 15, page_turns::<10> as *const () as usize),
        (0x6605dd0, 15, page_turns::<11> as *const () as usize),
        (0x664f7b0, 15, row_measured as *const () as usize),
        (0x661d3e0, 15, node_placed as *const () as usize),
        (0xc07bf0, 18, bodies_of as *const () as usize),
        (0x5170af0, 16, steps_bodies::<15> as *const () as usize),
        (0xc15e60, 15, steps_bodies::<16> as *const () as usize),
        (0xc16380, 15, world_steps as *const () as usize),
        (0x4138e00, 15, hull_of as *const () as usize),
        (0x5cf9d80, 15, humanoid_comes as *const () as usize),
        (0x2216d70, 15, air_worked_out as *const () as usize),
        (0x5dd94f0, 15, track_comes as *const () as usize),
        (0x2d01de0, 18, listens as *const () as usize),
        (0x2d010c0, 15, listens_no_more as *const () as usize),
        (0x2d004f0, 17, hears as *const () as usize),
        (0x7423440, 14, plan_cancelled as *const () as usize),
        (0x1ae07d0, 15, team_heard::<26> as *const () as usize),
        (0x1ae10b0, 15, team_heard::<27> as *const () as usize),
        (0x1ae1a50, 15, team_heard::<28> as *const () as usize),
        (0x28246b0, 18, script_there as *const () as usize),
        (0x86cb8c0, 16, script_opens as *const () as usize),
        (0x42f2690, 15, flags_counted as *const () as usize),
        (0x6637220, 15, layout_sorts as *const () as usize),
        (0x54be1a0, 21, place_shown as *const () as usize),
        (0x730f3c0, 15, drag_follows as *const () as usize),
        (0x73011e0, 15, ui_drag_follows as *const () as usize),
        (0x51737a0, 16, parts_fall as *const () as usize),
        (0x516fa10, 15, touches_told as *const () as usize),
        (0x1caa5f0, 15, uploads_before_file as *const () as usize),
        (0xc72bb0, 14, upload_key as *const () as usize),
        (0x9478800, 15, part_swept as *const () as usize),
        (0x5f22570, 16, pose_of as *const () as usize),
        (0x410a520, 16, shape_worked_out as *const () as usize),
        (0x48ca7c0, 18, panel_told as *const () as usize),
        (0x51793e0, 16, scripted_steps as *const () as usize),
        (0x4c18580, 16, history_forgotten as *const () as usize),
        (0x86c4080, 14, script_tab as *const () as usize),
        (0x86c46c0, 14, tab_opens as *const () as usize),
        (0x731e400, 15, ui_drag_moves::<48> as *const () as usize),
        (0x731e5e0, 15, ui_drag_moves::<49> as *const () as usize),
        (0x4b4e130, 15, objects_read as *const () as usize),
        (0x7304e50, 15, ui_drag_set as *const () as usize),
        (0x7301a50, 14, ui_drag_ends as *const () as usize),
        (0x437ab40, 16, table_goes as *const () as usize),
        (0x4937730, 14, selectors_read as *const () as usize),
        (0x40b8560, 15, solids_joined as *const () as usize),
        (0x492a640, 15, operand_read as *const () as usize),
        (0x4929530, 15, solids_asked as *const () as usize),
        (0x49297c0, 15, solids_done as *const () as usize),
        (0x463d3d0, 15, answer_made as *const () as usize),
        (0x463cf00, 15, script_sleeps as *const () as usize),
        (0x3acc780, 15, errors_end as *const () as usize),
        (0x5fdad90, 15, look_done as *const () as usize),
        (0x973660, 21, union_mesh as *const () as usize),
        (0x2824020, 15, copies_end as *const () as usize),
        (0x2824160, 16, copies_in as *const () as usize),
        (0x2823b40, 16, script_copied as *const () as usize),
        (0x2823970, 15, copy_gone as *const () as usize),
        (0x1577320, 15, sent_elsewhere as *const () as usize),
        (0x170fa90, 15, link_changes as *const () as usize),
        (0xc0eb40, 16, moves_by_joints as *const () as usize),
        (0x5fbb490, 14, animators_step as *const () as usize),
        (0x652eec0, 15, queue_text as *const () as usize),
        (0x4d40350, 16, network_rate::<73> as *const () as usize),
        (0x4d41eb0, 16, network_rate::<74> as *const () as usize),
        (0x8899710, 15, refresh_details as *const () as usize),
        (0x6593bf0, 14, measure_text::<76> as *const () as usize),
        (0x6593ef0, 14, measure_text::<77> as *const () as usize),
        (0x65a17c0, 15, measure_text::<78> as *const () as usize),
    ]
}

/// Before Studio makes anything of a place. On a new version this installs only
/// the complete groups from prep. Hooks with their own rules go in separately.
pub fn install(base: usize) {
    for ((at, n, hook), own) in hooks().into_iter().zip(&OWN) {
        if let Some((at, n)) = fixed::start(at, n) {
            // SAFETY: whole instructions at the start of a function that nobody runs yet.
            unsafe { crate::frame::detour(at, n, hook, own) }
        }
    }
    // A plugin's edit opens the script's tab again if it was closed meanwhile, and holds the lock of the
    // place while it does. The tool bar beside the old tabs can go in that moment, and it ends the
    // program if its thread holds such a lock, which it has no use for.
    if fixed::has(0x7f5b864) {
        // SAFETY: just the call of that check, in code that nobody runs yet.
        unsafe {
            crate::net::patch_code(fixed::at(0x7f5b864), &[0x90; 5]);
        }
    }
    // A listener of `PreSimulation` can take a WorldModel out of the place in the middle of its
    // `StepPhysics`, and Studio ended the program for that. Now this `je` goes to where the step ends.
    if fixed::has(0xc160a0) {
        let at = fixed::at(0xc160a0);
        let by = (fixed::at(0xc160cf) - (at + 6)) as u32;
        // SAFETY: the displacement of the checked near jump, before the first step.
        unsafe {
            crate::net::patch_code(at + 2, &by.to_le_bytes());
        }
    }
    for (at, hook, own) in [
        (0x9e82890, body_heard as *const () as usize, &BODY_HEARD),
        (0xa0f5800, view_told as *const () as usize, &VIEW_TOLD),
    ] {
        if fixed::has(at) {
            // SAFETY: a virtual function of the mapped host image.
            unsafe { crate::frame::replace_slots(fixed::at(at), [hook], own) }
        }
    }
    static CALLED: AtomicUsize = AtomicUsize::new(0);
    for (at, hook) in [
        (0xb14cbb, joint_leaves as *const () as usize),
        (0xb163bc, joint_leaves as *const () as usize),
        (0xb16450, joint_leaves as *const () as usize),
        (0xb163e5, joint_enters as *const () as usize),
        (0xb1647c, joint_enters as *const () as usize),
        (0x54c0e5b, asked_again as *const () as usize),
        (0x54c64bd, asked_again as *const () as usize),
        (0x4668acb, debugger_pauses as *const () as usize),
        (0x4b4d89b, objects_checked as *const () as usize),
        (0x8200fc, about_to_quit as *const () as usize),
        // What is in the mesh of an operand, and that as a union takes it.
        (0x492ae97, mesh_itself as *const () as usize),
        (0x492aea6, operand_taken as *const () as usize),
        // What a Humanoid does as it comes into a world.
        (0x5cf7d69, humanoid_listed as *const () as usize),
        (0x5cf7d79, world_settings as *const () as usize),
        (0x5cf7e6a, world_takes as *const () as usize),
    ] {
        if fixed::has(at) {
            // SAFETY: a call that nobody runs yet. Each hook knows what it was to.
            unsafe { crate::frame::redirect_call(base, fixed::at(at), hook, &CALLED) }
        }
    }
    // A stop, a continuation or a new connection can race the debugger closing.
    let send = debugger_told as *const () as usize;
    for at in fixed::calls(
        0x942bcd0,
        &[0x4691e6d, 0x4691fc6, 0x46b1f9d, 0x46b4b45, 0x46ab184],
    ) {
        // SAFETY: all direct calls of the same Studio method, before it runs.
        unsafe { crate::frame::redirect_call(base, at, send, &CALLED) }
    }
    if fixed::known() {
        install_history(
            base,
            [
                0x4c1ab0d, 0x4c15c54, 0x4c15d11, 0x4c10ddd, 0x4c1ab66, 0x4c15d69, 0x4c10e0d,
            ]
            .map(crate::fixed::at),
        );
    }
    crate::navigate::install(base);
}

/// # Safety
/// `F` is the type of the function at this place of the list.
unsafe fn own<F: Copy>(which: usize) -> F {
    unsafe { std::mem::transmute_copy(&OWN[which].load(Acquire)) }
}

/// # Safety
/// `F` is the type of Studio's function there.
pub(crate) unsafe fn studio<F: Copy>(at: usize) -> F {
    unsafe { std::mem::transmute_copy(&crate::fixed::at(at)) }
}

/// # Safety
/// `F` is the type of this virtual function of Studio's object.
unsafe fn method<F: Copy>(object: usize, slot: usize) -> F {
    unsafe { std::mem::transmute_copy(&*((*(object as *const usize) + slot * 8) as *const usize)) }
}

static DATA_MODEL: AtomicUsize = AtomicUsize::new(0);
static WORKSPACE: AtomicUsize = AtomicUsize::new(0);
static SORT_ORDER: AtomicUsize = AtomicUsize::new(0);
static CELLS: AtomicUsize = AtomicUsize::new(0);
static ASK_WAY: AtomicUsize = AtomicUsize::new(0);
static READ_NAMES: AtomicUsize = AtomicUsize::new(0);
static CONTACT_FILTER: AtomicUsize = AtomicUsize::new(0);
static TOUCHES_TERRAIN: AtomicUsize = AtomicUsize::new(0);
static INSTANCE_MOVED: AtomicUsize = AtomicUsize::new(0);
static TRACK_ERROR: AtomicUsize = AtomicUsize::new(0);
static GIVEN_BYTES: AtomicUsize = AtomicUsize::new(0);
static SWEEP_ERROR: AtomicUsize = AtomicUsize::new(0);
static ATTACHMENT_PART: AtomicUsize = AtomicUsize::new(0);
static MEASURE: AtomicUsize = AtomicUsize::new(0);
static DRAG_ASKS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static DRAG_TURN: AtomicUsize = AtomicUsize::new(0);

pub fn install_checks(base: usize, rules: &crate::frame::Rules) {
    install_materials(base, rules.materials, rules.pack_shift as usize);
    // Studio replaces negative costs with one. NaN makes its search run forever.
    // Reverse the operands of comiss and use jae so NaN takes the same fallback.
    if let Some([at]) = crate::fixed::sites(base, [rules.path_cost], [0x17180cb]) {
        // SAFETY: three-byte comiss xmm7, xmmN followed by a short jbe.
        unsafe {
            let cost = *((at + 2) as *const u8) & 7;
            crate::net::patch_code(at + 2, &[0xc7 | cost << 3, 0x73]);
        }
    }
    if let Some([table]) = crate::fixed::sites(base, [rules.given_bytes], [0x9e3e790]) {
        GIVEN_BYTES.store(table, Relaxed);
    }
    // A union made anew can come apart into fewer pieces. Keep Studio's check
    // for an invalid index even when SimCsgSplitSingleChildComponentNodes is off.
    if let Some([at]) = crate::fixed::sites(base, [rules.component_check], [0x49071c8]) {
        // SAFETY: just the branch round the check, in code that nobody runs yet.
        unsafe { crate::net::patch_code(at, &[0x90; 6]) };
    }
    let address = |at: u32| if at == 0 { 0 } else { base + at as usize };
    let [cells, first, second, names, order, model, workspace] = if crate::fixed::known() {
        [
            0x51d7479, 0x170a79e, 0x1719766, 0x5d52430, 0x6638740, 0x48d8290, 0x5171610,
        ]
        .map(crate::fixed::at)
    } else {
        let [cells, first, second, names, order] = rules.checked_calls;
        let (model, workspace) = (rules.world_step[1], rules.humanoid_workspace);
        [cells, first, second, names, order, model, workspace].map(address)
    };
    DATA_MODEL.store(model, Relaxed);
    WORKSPACE.store(workspace, Relaxed);
    SORT_ORDER.store(order, Relaxed);
    let [save, n, key, key_n, wait, forget, text, add] = rules.union_uploads;
    let [wait, forget, text, add] = if crate::fixed::known() {
        [0x5221407, 0x52215af, 0x42e14c0, 0x883340].map(crate::fixed::at)
    } else {
        [wait, forget, text, add].map(address)
    };
    if text != 0 {
        // SAFETY: the two reads and insertion of a pair were matched in both branches of the key.
        unsafe {
            let _ = KEY_DATA.set((
                std::mem::transmute::<usize, ReadText>(text),
                std::mem::transmute::<usize, AddKey>(add),
            ));
        }
    }
    for (at, hook, target) in [
        (cells, cells_of as *const () as usize, &CELLS),
        (first, way_asked as *const () as usize, &ASK_WAY),
        (second, way_asked as *const () as usize, &ASK_WAY),
        (names, marker_names as *const () as usize, &READ_NAMES),
        (wait, upload_ends as *const () as usize, &END_UPLOAD),
        (
            forget,
            uploads_forgotten as *const () as usize,
            &FORGET_UPLOADS,
        ),
    ] {
        if at != 0 {
            // SAFETY: the two path requests call the same function. The others have their own.
            unsafe { crate::frame::redirect_call(base, at, hook, target) }
        }
    }
    let [part, part_n, pair, pair_n, filter, terrain] = rules.terrain_contacts;
    let [link, link_n, moved] = rules.style_link;
    let [track, track_n, print] = rules.animation_track;
    let [row, row_n, measure] = rules.table_row;
    let [sweep, sweep_n, error] = rules.sweep_part;
    let [pose, pose_n, a, b] = rules.joint_pose;
    let [filter, terrain, moved, print, voice, measure, error] = if crate::fixed::known() {
        [
            0xb27430, 0xb2db20, 0x349fa20, 0x344f230, 0xa3cfd70, 0x664afc0, 0x4931e30,
        ]
        .map(crate::fixed::at)
    } else {
        [
            filter,
            terrain,
            moved,
            print,
            rules.voice_speed,
            measure,
            error,
        ]
        .map(address)
    };
    SWEEP_ERROR.store(error, Relaxed);
    if let Some(calls) = crate::fixed::sites(base, [a, b], [0x610b1e4, 0x610b1f7]) {
        for at in calls {
            // SAFETY: both calls ask an attachment for its part, through the same function.
            unsafe {
                crate::frame::redirect_call(
                    base,
                    at,
                    part_of as *const () as usize,
                    &ATTACHMENT_PART,
                )
            }
        }
    }
    CONTACT_FILTER.store(filter, Relaxed);
    TOUCHES_TERRAIN.store(terrain, Relaxed);
    INSTANCE_MOVED.store(moved, Relaxed);
    TRACK_ERROR.store(print, Relaxed);
    MEASURE.store(measure, Relaxed);
    if voice != 0 {
        let hook = voice_speeds as *const () as usize;
        // SAFETY: the channel method and both pitch offsets were checked together.
        unsafe { crate::frame::replace_slots(voice, [hook], &VOICE_SPEEDS) }
    }
    for (i, (fixed, hook)) in [
        (0x730f884, drag_asks::<0x3d0, 0> as *const () as usize),
        (0x730167c, drag_asks::<0x1f0, 1> as *const () as usize),
    ]
    .into_iter()
    .enumerate()
    {
        let at = if crate::fixed::known() {
            crate::fixed::at(fixed)
        } else {
            address(rules.drag_detectors[i][2])
        };
        if at != 0 {
            // SAFETY: the query and the mover that follows it were matched together.
            unsafe { crate::frame::redirect_call(base, at, hook, &DRAG_ASKS[i]) }
        }
    }
    if rules.drag_turn != 0 {
        let hook = drag_turn as *const () as usize;
        // SAFETY: the call whose result the drag takes off its own turn.
        unsafe { crate::frame::redirect_call(base, address(rules.drag_turn), hook, &DRAG_TURN) }
    }
    let resets = crate::fixed::known() || !rules.history_steps.contains(&0);
    if crate::headless::no_shell() && resets && !rules.open_history.contains(&0) {
        let [a, b, told, m, clear, begin, end, n, note, k] = rules.open_history;
        CLEAR_HISTORY.store(address(clear), Relaxed);
        // SAFETY: prep matched the calls enabling Edit, SetEnabled's own, the two recording signals
        // and the whole instructions that two of the functions begin with.
        unsafe {
            for at in std::iter::once(a).chain((b != a).then_some(b)) {
                crate::frame::redirect_call(
                    base,
                    address(at),
                    empty_history as *const () as usize,
                    &SET_HISTORY,
                );
            }
            // rbx compares SetEnabled itself.
            crate::frame::redirect_from(
                base,
                &[address(told)],
                m as usize,
                history_switched as *const () as usize,
                &HISTORY_SWITCHED,
            );
            crate::frame::redirect_call(
                base,
                address(begin),
                begin_recording as *const () as usize,
                &BEGIN_RECORDING,
            );
            crate::frame::detour(
                address(end),
                n as usize,
                end_recording as *const () as usize,
                &END_RECORDING,
            );
            crate::frame::detour(
                address(note),
                k as usize,
                parts_noted as *const () as usize,
                &NOTE_PARTS,
            );
        }
    }
    if crate::fixed::known() {
        return; // install takes care of every method in hooks.
    }
    let hooks = hooks();
    let refuse = REFUSE.load(Acquire);
    let install = |[at, n]: [u32; 2], index: usize, needs: usize| {
        if at != 0 && n != 0 && needs != 0 {
            // SAFETY: whole instructions at the start of the method identified by the preparer.
            unsafe { crate::frame::detour(address(at), n as usize, hooks[index].2, &OWN[index]) }
        }
    };
    for (method, (index, needs)) in rules.checked_methods.into_iter().zip([
        (1, model),
        (2, refuse),
        (6, refuse),
        (7, refuse),
        (25, 1),
        (32, order),
    ]) {
        install(method, index, needs);
    }
    install([part, part_n], 3, terrain);
    install([pair, pair_n], 4, filter);
    install([link, link_n], 5, moved);
    install([row, row_n], 12, measure);
    if !rules.history_steps.contains(&0) {
        let [reset, n, calls @ ..] = rules.history_steps;
        install([reset, n], 45, 1);
        install_history(base, calls.map(address));
    }
    install(rules.layout_parent, 13, 1);
    let [layout, enter, leave] = rules.layout_checks;
    if rules.property_calls[0] != 0 && rules.layout_checks.iter().all(|m| !m.contains(&0)) {
        install(layout, 8, 1);
        install(enter, 10, 1);
        install(leave, 11, 1);
    }
    install([save, n], 38, wait);
    install([key, key_n], 39, add);
    install([sweep, sweep_n], 40, error);
    install([pose, pose_n], 41, 1);
    install(rules.collision_shape, 42, 1);
    install(rules.scripted_step, 44, model);
    install(rules.nesting[0], 53, 1);
    install(rules.nesting[1], 54, refuse);
    for (method, index) in rules.drag_changes.into_iter().zip([48, 49, 51, 52]) {
        install(method, index, rules.drag_detectors[1][0] as usize);
    }
    let [bodies, n, step_workspace, w, step_model, m, slot] = rules.physics_steps;
    if slot != 0 {
        install([bodies, n], 14, slot as usize);
        install([step_workspace, w], 15, bodies as usize);
        install([step_model, m], 16, bodies as usize);
        // SAFETY: the preparer checked the notifier's list, lock and empty notifications.
        unsafe {
            crate::frame::replace_slots(
                address(slot),
                [body_heard as *const () as usize],
                &BODY_HEARD,
            )
        }
    }
    install([track, track_n], 21, print);
    for (method, (index, needs)) in rules.object_checks.into_iter().zip([
        (0, 1),
        (17, model),
        (19, if fixed::has(0x5cf7d72) { workspace } else { 0 }),
        (29, 1),
        (30, model),
        (31, 1),
    ]) {
        install(method, index, needs);
    }
    for (i, [at, n, ask]) in rules.drag_detectors.into_iter().enumerate() {
        install([at, n], 34 + i, ask as usize);
    }
}

static REFUSE: AtomicUsize = AtomicUsize::new(0);
static MAY_MOVE: AtomicUsize = AtomicUsize::new(0);
static HEARD: AtomicUsize = AtomicUsize::new(0);

pub fn install_moves(base: usize, calls: [u32; 6]) {
    let [may, out, destroy, into, notify, refuse] = if calls[0] != 0 {
        calls.map(|at| base + at as usize)
    } else if crate::fixed::known() {
        // Earlier manifests on a known image.
        [
            0x34a377b, 0x3494ad0, 0x34a0fa7, 0x3495062, 0x34a02e9, 0x42c2ee0,
        ]
        .map(crate::fixed::at)
    } else {
        return;
    };
    REFUSE.store(refuse, std::sync::atomic::Ordering::Release);
    static UNUSED: AtomicUsize = AtomicUsize::new(0);
    for (at, hook, target) in [
        (may, may_move as *const () as usize, &MAY_MOVE),
        (out, goes as *const () as usize, &UNUSED),
        (destroy, goes as *const () as usize, &UNUSED),
        (into, comes as *const () as usize, &UNUSED),
        (notify, heard as *const () as usize, &HEARD),
    ] {
        // SAFETY: the preparer checked the instance layout and the two walks together.
        unsafe { crate::frame::redirect_call(base, at, hook, target) }
    }
}

/// Studio's own way to make a script's error, which copies the text.
unsafe fn fail(why: &std::ffi::CStr) -> ! {
    // SAFETY: as the caller says, on a thread that runs a script.
    unsafe {
        let refuse: unsafe extern "C-unwind" fn(*const i8) -> ! =
            std::mem::transmute(REFUSE.load(Acquire));
        refuse(why.as_ptr().cast())
    }
}

/// What an object finds through the place it is in, or 0 without one.
unsafe fn found(finds: &AtomicUsize, object: usize) -> usize {
    // SAFETY: Studio's own function on its own live object.
    unsafe {
        let find: unsafe extern "C-unwind" fn(usize) -> usize =
            std::mem::transmute(finds.load(Relaxed));
        find(object)
    }
}

/// The place that a live object is in, or 0.
pub(crate) unsafe fn place_of(object: usize) -> usize {
    // SAFETY: as above.
    unsafe { found(&DATA_MODEL, object) }
}

/// A SpawnLocation that is destroyed signs off at its SpawnerService, which can be gone before it.
unsafe extern "C-unwind" fn spawn_leaves(service: usize, spawn: usize) {
    if service != 0 {
        // SAFETY: Studio's own function and arguments.
        unsafe { own::<unsafe extern "C-unwind" fn(usize, usize)>(0)(service, spawn) }
    }
}

/// `Camera:Interpolate` listens to the frames of its place. A camera without one has none.
unsafe extern "C-unwind" fn camera_moves(camera: usize) {
    // SAFETY: as above.
    unsafe {
        if place_of(camera) != 0 {
            own::<unsafe extern "C-unwind" fn(usize)>(1)(camera)
        }
    }
}

/// To open a script, Studio looks for the same one in the place its script tabs belong to. A plugin can
/// open one while its test closes, when they belong to none any more. Then it is not there, for which
/// Studio opens nothing.
unsafe extern "C-unwind" fn script_there(
    finds: usize,
    there: *mut [usize; 2],
    script: *mut [usize; 2],
    place: usize,
) -> *mut [usize; 2] {
    type Finds = unsafe extern "C-unwind" fn(
        usize,
        *mut [usize; 2],
        *mut [usize; 2],
        usize,
    ) -> *mut [usize; 2];
    // SAFETY: as above. The function gets the script for itself and lets go of it.
    unsafe {
        if place != 0 {
            return own::<Finds>(29)(finds, there, script, place);
        }
        *there = [0; 2];
        let [_, count] = std::mem::take(&mut *script);
        drop((count != 0).then(|| Strong(count)));
    }
    there
}

/// The main thread opens a script in a task of its own, a little after a plugin asked for it. The test
/// that the script belongs to can be over by then.
unsafe extern "C-unwind" fn script_opens(manager: usize, script: *mut [usize; 2], line: u32) {
    type Opens = unsafe extern "C-unwind" fn(usize, *mut [usize; 2], u32);
    // SAFETY: as above.
    unsafe {
        let model = match (*script)[0] {
            0 => 0,
            object => place_of(object),
        };
        if !crate::closing::opens(model, || own::<Opens>(30)(manager, script, line)) {
            let [_, count] = std::mem::take(&mut *script);
            drop((count != 0).then(|| Strong(count)));
        }
    }
}

/// Studio looks for the open tab of a script that is in no place among those of the edited place, but
/// files a new one under the place that is shown. In a test it finds none, opens a second tab for the
/// same script, and two tabs with one address end the program.
unsafe extern "C-unwind" fn script_tab(tabs: usize, script: usize) -> usize {
    // SAFETY: Studio's own functions and objects, on the main thread. There is a list of tabs for each
    // of the four kinds of place, with the numbers of its first item and of the one after its last.
    unsafe {
        let tab = own::<unsafe extern "C-unwind" fn(usize, usize) -> usize>(46)(tabs, script);
        let object = *((script + 0x50) as *const usize);
        if tab != 0 || object == 0 {
            return tab;
        }
        let same: unsafe extern "C-unwind" fn(usize, usize) -> bool = studio(0x8811ce0);
        (0..4)
            .flat_map(|kind| {
                let list = *((tabs + 0x28 + kind * 8) as *const usize);
                let [from, to] = *((list + 8) as *const [i32; 2]);
                (from..to).map(move |n| *((list + 0x10) as *const usize).offset(n as isize))
            })
            .find(|tab| same(tab + 0x98, script))
            .unwrap_or(0)
    }
}

/// Once the place of a test's program has closed there is no kind of place to file a tab under, so a
/// plugin that goes on opening the same script got a second tab for it here too. It gets none, which
/// each caller knows as a script that could not be opened.
unsafe extern "C-unwind" fn tab_opens(tabs: usize, script: usize, always: bool) -> usize {
    const NO_PLACE: u32 = 4;
    // SAFETY: as above. The function gets the script for itself and lets go of it.
    unsafe {
        let [shown, object] =
            [tabs + fixed::field(0x86c46c0, 0x128), script + 0x50].map(|at| *(at as *const usize));
        if shown as u32 == NO_PLACE && object != 0 {
            studio::<unsafe extern "C-unwind" fn(usize)>(0x2813390)(script);
            return 0;
        }
        own::<unsafe extern "C-unwind" fn(usize, usize, bool) -> usize>(47)(tabs, script, always)
    }
}

/// A test server that greets a player counts the flags it is about to send. Every other function of
/// that table takes its lock, this one meets the flag that a script defines at the same moment.
unsafe extern "C-unwind" fn flags_counted(flags: usize, kind: u32) -> u32 {
    // SAFETY: Studio's own functions and table.
    unsafe {
        crate::unknown::with_lock(flags, || {
            own::<unsafe extern "C-unwind" fn(usize, u32) -> u32>(31)(flags, kind)
        })
    }
}

/// The world that a Humanoid counts itself to, or 0.
unsafe fn world_of(humanoid: usize) -> usize {
    // SAFETY: a live Humanoid.
    unsafe { *((humanoid + fixed::field(0x5cf7d72, 0x8c0)) as *const usize) }
}

/// A Humanoid that hears of its new parents asks its Workspace who moves it. A script that heard of them
/// first can have taken it out again. So can one that hears of the weld that an accessory gets in the
/// middle of this. Then the Humanoid has left its world already, and what it does there was only begun
/// after that.
unsafe extern "C-unwind" fn humanoid_comes(humanoid: usize) {
    // SAFETY: as above, and the shared pointer to what it does is the Humanoid's own.
    unsafe {
        if world_of(humanoid) == 0 {
            let task = humanoid + fixed::field(0x5cf7d72, 0x8c0) + 8;
            *(task as *mut usize) = 0;
            let count = std::mem::take(&mut *((task + 8) as *mut usize));
            drop((count != 0).then(|| Strong(count)));
        } else if found(&WORKSPACE, humanoid) != 0 {
            own::<unsafe extern "C-unwind" fn(usize)>(19)(humanoid)
        }
    }
}

/// Such a Humanoid isn't put on the list of those in the place either,
unsafe extern "C-unwind" fn humanoid_listed(list: usize, humanoid: usize) {
    // SAFETY: as above.
    unsafe {
        if world_of(humanoid) != 0 {
            studio::<unsafe extern "C-unwind" fn(usize, usize)>(0x5fbc540)(list, humanoid)
        }
    }
}

/// gets the answer of a world without settings of its own,
unsafe extern "C-unwind" fn world_settings(world: usize, to: usize) -> usize {
    // SAFETY: as above. Both write to `to`, which is the caller's, and return it.
    unsafe {
        if world != 0 {
            return studio::<unsafe extern "C-unwind" fn(usize, usize) -> usize>(0xa781c0)(
                world, to,
            );
        }
        studio::<unsafe extern "C-unwind" fn(usize, usize) -> usize>(0x33db3b0)(to, 0);
        to
    }
}

/// and is not one of those that the world moves.
unsafe extern "C-unwind" fn world_takes(world: usize, humanoid: *const [usize; 2]) {
    // SAFETY: as above. The shared pointer is handed over.
    unsafe {
        if world != 0 {
            return studio::<unsafe extern "C-unwind" fn(usize, *const [usize; 2])>(0xa80c30)(
                world, humanoid,
            );
        }
        let count = (*humanoid)[1];
        drop((count != 0).then(|| Strong(count)));
    }
}

type Put = unsafe extern "C-unwind" fn(usize, usize, *mut [usize; 4]);
struct Events {
    lists: usize,
    defer: unsafe extern "C-unwind" fn(usize) -> bool,
    cleanup: Put,
    normal: Put,
    work: unsafe extern "C-unwind" fn() -> *mut [usize; 7],
    wait: Call,
}
static EVENTS: OnceLock<Events> = OnceLock::new();

pub fn install_events(base: usize, [lists, calls @ ..]: [u32; 12]) {
    let (lists, calls) = if lists != 0 {
        (lists as usize, calls.map(|at| base + at as usize))
    } else if crate::fixed::known() {
        (
            0x1140,
            [
                0x4630b93, 0x4631283, 0x463259a, 0x4632b2e, 0x5185b10, 0x475b660, 0x475b9d0,
                0x3415c30, 0x462a500, 0x462bbb0, 0x462be80,
            ]
            .map(crate::fixed::at),
        )
    } else {
        return;
    };
    let [a, b, test, put, originals @ ..] = calls;
    let [defer, cleanup, normal, work, run, copy, end] = originals;
    // SAFETY: the two listeners, wait callback, and queues are located and checked together.
    unsafe {
        use std::mem::transmute;
        let _ = EVENTS.set(Events {
            lists,
            defer: transmute::<usize, unsafe extern "C-unwind" fn(usize) -> bool>(defer),
            cleanup: transmute::<usize, Put>(cleanup),
            normal: transmute::<usize, Put>(normal),
            work: transmute::<usize, unsafe extern "C-unwind" fn() -> *mut [usize; 7]>(work),
            wait: Call {
                run: transmute::<usize, unsafe extern "C-unwind" fn(usize)>(run),
                copy: transmute::<usize, unsafe extern "C-unwind" fn(usize, usize)>(copy),
                none: 0,
                end: transmute::<usize, unsafe extern "C-unwind" fn(usize)>(end),
            },
        });
        static UNUSED: AtomicUsize = AtomicUsize::new(0);
        for (at, hook) in [
            (a, told_later as *const () as usize),
            (b, told_later as *const () as usize),
            (test, goes_on_later as *const () as usize),
            (put, put_off as *const () as usize),
        ] {
            crate::frame::redirect_call(base, at, hook, &UNUSED);
        }
    }
}

/// Studio lets no script run while it deletes an object, and ends itself if one is about to. But an
/// object can change its place as it goes: a Humanoid that was out of the Workspace takes along the
/// TouchInterests it had put into parts, and a script can hear of those. So it hears of them a little
/// later, the way it does everything where `Workspace.SignalBehavior` is Deferred. The same goes for
/// what happens while Studio looks for the next object to select.
unsafe extern "C-unwind" fn told_later(workspace: usize) -> bool {
    // SAFETY: Studio's own function and argument.
    unsafe { (EVENTS.get().unwrap().defer)(workspace) || deleting() || searching() }
}

/// The same for a thread that waits for an event. Studio has a list for what comes while other threads
/// clean up its Luau, and empties it when they are done.
unsafe extern "C-unwind" fn goes_on_later(scripts: usize) -> bool {
    // SAFETY: as above.
    unsafe { cleaned_by_others(scripts) || deleting() || searching() }
}

/// Nobody empties that list otherwise, so this takes the one of [`told_later`]. What Studio puts there
/// knows the wait only weakly. The event has let go of it by now, and without it the thread would never
/// go on, so the call holds it.
unsafe extern "C-unwind" fn put_off(lists: usize, event: usize, call: *mut [usize; 4]) {
    // SAFETY: as above. The two functions take the same, and the lists are a part of the ScriptContext.
    // A call is what it holds, two sizes, and its functions with three bits of their own.
    unsafe {
        let [held, _, _, does] = &mut *call;
        if hold(*held) {
            *does = &raw const PUT_OFF as usize | *does & 7;
        }
        let e = EVENTS.get().unwrap();
        let put = if cleaned_by_others(lists - e.lists) {
            e.cleanup
        } else {
            e.normal
        };
        put(lists, event, call)
    }
}

/// Studio's own functions of such a call, around what [`hold`] adds.
#[repr(C)]
struct Call {
    run: unsafe extern "C-unwind" fn(usize),
    copy: unsafe extern "C-unwind" fn(usize, usize),
    none: usize,
    end: unsafe extern "C-unwind" fn(usize),
}
static PUT_OFF: Call = {
    unsafe extern "C-unwind" fn run(held: usize) {
        // SAFETY: as below.
        unsafe { (EVENTS.get().unwrap().wait.run)(held) }
    }
    unsafe extern "C-unwind" fn copy(to: usize, from: usize) {
        // SAFETY: as below. `from` holds the wait.
        unsafe {
            (EVENTS.get().unwrap().wait.copy)(to, from);
            hold(to);
        }
    }
    unsafe extern "C-unwind" fn end(held: usize) {
        // SAFETY: Studio's own function and argument, whose second field is the wait's counts.
        unsafe {
            let wait = *((held + 8) as *const usize);
            (EVENTS.get().unwrap().wait.end)(held);
            crate::release_shared(wait);
        }
    }
    Call {
        run,
        copy,
        none: 0,
        end,
    }
};

/// Makes what such a call holds keep its wait, unless that is gone.
unsafe fn hold(held: usize) -> bool {
    // SAFETY: the caller's call has a weak pointer to the wait there.
    unsafe { lock_weak(*((held + 8) as *const usize)) }
        .map(std::mem::forget)
        .is_some()
}

unsafe fn cleaned_by_others(scripts: usize) -> bool {
    // SAFETY: a field of Studio's ScriptContext.
    unsafe { *((scripts + 0x199) as *const u8) != 0 }
}

/// Whether this thread is in the middle of deleting an object.
unsafe fn deleting() -> bool {
    // SAFETY: Studio's record of what the thread is at, which every thread has.
    unsafe { (*(EVENTS.get().unwrap().work)())[4] & 4 != 0 }
}

/// `ScriptProfilerService:ClientRequestData` on the server, for no player: the two calls beside it
/// tell the script so.
unsafe extern "C-unwind" fn profile_asked(service: usize, player: *const usize) {
    // SAFETY: as above.
    unsafe {
        if *player == 0 {
            fail(c"First argument to ScriptProfilerClientRequestData must be a valid Player");
        }
        own::<unsafe extern "C-unwind" fn(usize, *const usize)>(2)(service, player)
    }
}

/// Studio switches fibers in the middle of all that follows here, and one can go on on another
/// thread. The top of its stack tells it from the others.
fn fiber() -> usize {
    let top;
    // SAFETY: a field of every thread's block, which Studio sets anew with each fiber.
    unsafe {
        std::arch::asm!("mov {}, gs:[8]", out(reg) top, options(nostack, readonly, preserves_flags))
    };
    top
}

/// What moves on one fiber.
struct Moving {
    fiber: usize,
    /// What leaves something, one inside the other, each with its new parent or 0.
    going: Vec<[usize; 2]>,
    /// Its [`Told`], which only the fiber itself looks at.
    told: usize,
}

static MOVING: Mutex<Vec<Moving>> = Mutex::new(Vec::new());

/// When a player leaves with a big interface, every object in it is told of each one that it leaves.
/// Nobody chooses their addresses, so they need no hash that withstands an attack.
#[derive(Default)]
struct Addresses(u64);
impl Hasher for Addresses {
    fn write(&mut self, _: &[u8]) {
        unreachable!("only addresses")
    }
    fn write_usize(&mut self, at: usize) {
        self.0 = (self.0.rotate_left(5) ^ at as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 32
    }
}
type ByAddress = BuildHasherDefault<Addresses>;

/// Who has been told what in the moves that a fiber is in.
#[derive(Default)]
struct Told {
    /// How many moves it is in, one inside the other, and how many there have been.
    depth: usize,
    moves: usize,
    /// While nothing has moved inside the outermost one: what has been told that it leaves, which
    /// ones it leaves, and how many of those the last one has been told of.
    gone: Vec<usize>,
    ways: Vec<usize>,
    at: usize,
    /// From then on: who was told that it left which one, and not that it came back.
    left: Option<HashSet<(usize, usize), ByAddress>>,
    /// So that none of those in it can be another object soon.
    held: HashMap<usize, Option<Strong>, ByAddress>,
    /// No script is to hear of what is told now.
    quiet: bool,
}
impl Told {
    unsafe fn left(&mut self, object: usize, above: usize) {
        if let Some(left) = &mut self.left {
            left.insert((object, above));
            for one in [object, above] {
                // SAFETY: as above, a live object.
                let hold = || unsafe { lock_weak(*((one + 0x10) as *const usize)) };
                self.held.entry(one).or_insert_with(hold);
            }
        }
    }
}

/// One of the moves. An error can end it at any point.
struct Move<'a> {
    told: *mut Told,
    going: usize,
    // Keep an outer move's storage alive until it has left MOVING.
    local: Option<&'a UnsafeCell<Told>>,
}
impl<'a> Move<'a> {
    unsafe fn new(leaves: Option<[usize; 2]>, local: Option<&'a UnsafeCell<Told>>) -> Self {
        let fiber = fiber();
        let mut all = MOVING.lock().unwrap();
        let at = all.iter().position(|m| m.fiber == fiber);
        let at = at.unwrap_or_else(|| {
            all.push(Moving {
                fiber,
                going: Vec::new(),
                told: local.map_or_else(|| Box::into_raw(Box::<Told>::default()), UnsafeCell::get)
                    as usize,
            });
            all.len() - 1
        });
        let around = all[at].going.len();
        all[at].going.extend(leaves);
        let told = all[at].told as *mut Told;
        drop(all);
        // SAFETY: it is there until the outermost one is over, and nobody else looks at it.
        unsafe {
            let told = &mut *told;
            if told.depth != 0 && told.left.is_none() {
                told.left = Some(HashSet::default());
                let (gone, ways) = (
                    std::mem::take(&mut told.gone),
                    std::mem::take(&mut told.ways),
                );
                for (k, object) in gone.iter().enumerate() {
                    let of = if k + 1 == gone.len() {
                        told.at
                    } else {
                        ways.len()
                    };
                    for above in &ways[..of] {
                        told.left(*object, *above);
                    }
                }
            }
            told.depth += 1;
            told.moves += 1;
        }
        Self {
            told,
            going: around,
            local,
        }
    }

    fn walk<'m>(
        &'m self,
        object: usize,
        at: usize,
        other: usize,
        ways: &'m [(usize, Strong)],
    ) -> Walk<'m> {
        Walk {
            told: self.told,
            // SAFETY: this move holds the fiber's record for the whole walk.
            moves: unsafe { (*self.told).moves },
            object,
            at,
            other,
            ways,
        }
    }
}
impl Drop for Move<'_> {
    fn drop(&mut self) {
        let fiber = fiber();
        let mut all = MOVING.lock().unwrap();
        let Some(at) = all.iter().position(|m| m.fiber == fiber) else {
            return;
        };
        all[at].going.truncate(self.going);
        // SAFETY: as above. What it holds goes when nothing is locked.
        unsafe {
            (*self.told).depth -= 1;
            if (*self.told).depth == 0 {
                all.swap_remove(at);
                drop(all);
                if self.local.is_none() {
                    drop(Box::from_raw(self.told));
                }
            }
        }
    }
}

unsafe fn within(mut object: usize, above: usize) -> bool {
    // SAFETY: as above. The field is the parent of any object.
    unsafe {
        while object != 0 && object != above {
            object = *((object + 0x60) as *const usize);
        }
    }
    object != 0
}

/// How many objects may lie in one another. Studio goes through them by calls in calls until its stack is
/// full, which in ordinary Studio takes some 700 for a test and 2,800 for a move. With `THREAD_STACK` all
/// of it holds this many, and a script gets an error for more.
const DEEPEST: usize = 2000;

/// Whether there would be more than that with `object` in `to`.
unsafe fn too_deep(object: usize, mut to: usize) -> bool {
    let mut above = 1;
    // SAFETY: as above. Behind the parent is the list of children, which nobody has touched yet: pointers
    // that hold an object each.
    unsafe {
        while to != 0 {
            above += 1;
            to = *((to + 0x60) as *const usize);
        }
        // The children that are still to be looked at, on each level of the way down.
        let mut ways: Vec<[usize; 2]> = Vec::new();
        let mut at = object;
        loop {
            let list = *((at + 0x70) as *const *const [usize; 2]);
            if let Some([first, end]) = list.as_ref().filter(|[first, end]| first != end) {
                ways.push([*first, *end]);
            }
            if above + ways.len() > DEEPEST {
                return true;
            }
            while ways.pop_if(|[next, end]| next == end).is_some() {}
            let Some([next, _]) = ways.last_mut() else {
                return false;
            };
            at = *(*next as *const usize);
            *next += 0x10;
        }
    }
}

/// The first look at a place or a model that is saved as text goes into its objects by calls in calls,
/// too, and so does the reading of them below.
unsafe extern "C-unwind" fn objects_checked(element: usize, all: usize) {
    // SAFETY: Studio's own function and arguments. Its callers expect errors of the file here.
    unsafe {
        file_too_deep();
        studio::<unsafe extern "C-unwind" fn(usize, usize)>(0x4b4d790)(element, all)
    }
}

/// # Safety
/// Only where Studio expects errors of a file.
unsafe fn file_too_deep() {
    if stack_left() < 0x80000 {
        unsafe { fail(c"The file has too many objects inside one another") }
    }
}

/// Each object is put into its parent only when what is in it has been read.
unsafe extern "C-unwind" fn objects_read(
    into: usize,
    element: usize,
    links: usize,
    kind: u32,
    how: u32,
) -> usize {
    type Reads = unsafe extern "C-unwind" fn(usize, usize, usize, u32, u32) -> usize;
    // SAFETY: as above.
    unsafe {
        file_too_deep();
        own::<Reads>(50)(into, element, links, kind, how)
    }
}

/// Studio looks whether an object would come into itself before it tells anybody of the move. A script
/// that hears of it can put the new parent into the object then: a circle, through which Studio walks
/// up for good. What is on its way counts here as there already.
unsafe extern "C-unwind" fn may_move(object: usize, from: usize, to: usize, a: u8, locked: u8) {
    type May = unsafe extern "C-unwind" fn(usize, usize, usize, u8, u8);
    // SAFETY: as above, on the thread that runs the script.
    unsafe {
        let circle = {
            let all = MOVING.lock().unwrap();
            let going = || all.iter().flat_map(|m| &m.going);
            let mut above = Vec::new();
            if going().next().is_some() {
                above.push(to);
            }
            loop {
                let Some(mut at) = above.pop() else {
                    break false;
                };
                while at != 0 && at != object {
                    above.extend(going().filter(|[what, _]| *what == at).map(|[_, to]| *to));
                    at = *((at + 0x60) as *const usize);
                }
                if at != 0 {
                    break true;
                }
            }
        };
        if circle && to != object {
            fail(c"Attempt to set parent would result in circular reference, the new parent is moving into the object");
        }
        let check: May = std::mem::transmute(MAY_MOVE.load(Acquire));
        check(object, from, to, a, locked);
        if to != 0 && too_deep(object, to) {
            fail(c"Attempt to set parent would put more than 2000 objects inside one another");
        }
    }
}

/// What an object in `at` is in, from there on up to the first that `other` is in as well.
unsafe fn ways(mut at: usize, other: usize) -> Vec<(usize, Strong)> {
    let mut ways = Vec::new();
    // SAFETY: as above.
    unsafe {
        while at != 0 && !within(other, at) {
            let Some(held) = lock_weak(*((at + 0x10) as *const usize)) else {
                break;
            };
            ways.push((at, held));
            at = *((at + 0x60) as *const usize);
        }
    }
    ways
}

/// The shared pointers to what is directly in an object, as long as that changes nothing in it. For
/// longer than that, the second is to be held.
unsafe fn children<'a>(object: usize) -> (&'a [[usize; 2]], usize) {
    // SAFETY: as above. The list has a shared pointer of its own, and one that is held stays as it is.
    unsafe {
        let [list, count] = *((object + 0x70) as *const [usize; 2]);
        if list == 0 {
            return (&[], 0);
        }
        let [begin, end] = *(list as *const [*const [usize; 2]; 2]);
        if begin == end {
            return (&[], 0);
        }
        let len = end.offset_from(begin) as usize;
        (std::slice::from_raw_parts(begin, len), count)
    }
}

/// Before an object leaves something, Studio tells each one that it was in of the object and of all
/// that is in it, and when it has come into something else, each of those. The scripts that hear of
/// it can move all of them about meanwhile. In Studio, one that a script takes out before it is told
/// of the rest hears of it all the same, and one that comes into what leaves, or that has been told
/// already when a script puts what it is in into a place, never hears that it left: a WorldModel is
/// then still stepped, and a controller still hears of frames.
struct Walk<'a> {
    told: *mut Told,
    /// How many moves there had been when it began.
    moves: usize,
    object: usize,
    /// Its parent, and the one that it leaves that for, or the one it had.
    at: usize,
    other: usize,
    ways: &'a [(usize, Strong)],
}
impl Walk<'_> {
    /// Nothing has to be looked at while nothing else moved.
    unsafe fn alone(&self) -> bool {
        // SAFETY: as [`Move`] says.
        unsafe { (*self.told).moves == self.moves }
    }

    unsafe fn leaves(&self, what: *const [usize; 2]) {
        // SAFETY: as above, with shared pointers to live objects.
        unsafe {
            let object = (*what)[0];
            if !self.alone() && !within(object, self.object) {
                return;
            }
            let told = &mut *self.told;
            if told.left.is_none() {
                told.gone.push(object);
                told.at = 0;
            }
            let now;
            let ways = if self.alone() {
                self.ways
            } else {
                now = ways(self.at, self.other);
                &now
            };
            for (above, _) in ways {
                if !self.alone() && !(within(object, self.object) && within(self.at, *above)) {
                    break;
                }
                self.left(what, *above);
            }
            let (all, count) = children(object);
            let _held = lock_weak(count);
            for child in all {
                self.leaves(child);
            }
        }
    }

    unsafe fn left(&self, what: *const [usize; 2], above: usize) {
        type Leaves = unsafe extern "C-unwind" fn(usize, *const [usize; 2]);
        // SAFETY: as above.
        unsafe {
            let told = &mut *self.told;
            told.at += 1;
            told.left((*what)[0], above);
            method::<Leaves>(above, 62)(above, what)
        }
    }

    /// Who in an object has not been told that it leaves which one.
    unsafe fn missing(&self, what: [usize; 2], ways: &[(usize, Strong)], all: &mut Vec<Missing>) {
        // SAFETY: as above. Nothing of Studio's runs meanwhile.
        unsafe {
            let Some(left) = &(*self.told).left else {
                return;
            };
            for (above, _) in ways {
                if !left.contains(&(what[0], *above))
                    && let Some(held) = lock_weak(what[1])
                {
                    all.push((what, held, *above));
                }
            }
            for child in children(what[0]).0 {
                self.missing(*child, ways, all);
            }
        }
    }

    unsafe fn comes(&self, object: usize) {
        type Comes = unsafe extern "C-unwind" fn(usize, usize);
        // SAFETY: as above.
        unsafe {
            let now;
            let ways = if self.alone() {
                self.ways
            } else {
                now = ways(self.at, self.other);
                &now
            };
            for (above, _) in ways {
                if self.alone() || object != *above && within(object, *above) {
                    if let Some(left) = &mut (*self.told).left {
                        left.remove(&(object, *above));
                    }
                    method::<Comes>(*above, 61)(*above, object)
                }
            }
            let (all, count) = children(object);
            let _held = lock_weak(count);
            for [child, _] in all {
                self.comes(*child);
            }
        }
    }
}
type Missing = ([usize; 2], Strong, usize);

unsafe extern "C-unwind" fn goes(what: *const [usize; 2], from: usize, to: usize) {
    // SAFETY: as above, with shared pointers to live objects.
    unsafe {
        let object = (*what)[0];
        let leaving = Move::new(Some([object, to]), None);
        let told = leaving.told;
        let held = ways(from, to);
        let walk = leaving.walk(object, from, to, &held);
        if (*told).left.is_none() {
            (*told).ways = walk.ways.iter().map(|way| way.0).collect();
        }
        walk.leaves(what);
        // The second time it is what a script put in when it heard of the first. One that does so for
        // each that leaves would go on for good.
        for turn in 0..100 {
            let now = (*told).moves;
            if now == walk.moves {
                break;
            }
            let (ways, mut missing) = (ways(from, to), Vec::new());
            walk.missing(*what, &ways, &mut missing);
            if missing.is_empty() {
                break;
            }
            let _quiet = (turn != 0).then(|| Quiet::new(told));
            for (what, _held, above) in missing {
                let left = || {
                    let left = (*told).left.as_ref();
                    left.is_some_and(|left| left.contains(&(what[0], above)))
                };
                if (*told).moves == now
                    || within(what[0], object)
                        && within(from, above)
                        && !within(to, above)
                        && !left()
                {
                    walk.left(&what, above);
                }
            }
        }
    }
}

/// How many fibers have something to tell that no script is to hear of.
static QUIET: AtomicUsize = AtomicUsize::new(0);
struct Quiet(*mut Told, bool);
impl Quiet {
    unsafe fn new(told: *mut Told) -> Self {
        QUIET.fetch_add(1, AcqRel);
        // SAFETY: as [`Move`] says.
        Self(told, unsafe { std::mem::replace(&mut (*told).quiet, true) })
    }
}
impl Drop for Quiet {
    fn drop(&mut self) {
        // SAFETY: as above.
        unsafe { (*self.0).quiet = self.1 }
        QUIET.fetch_sub(1, AcqRel);
    }
}

/// What tells the scripts that something leaves an object, or 0 when none listens.
unsafe extern "C-unwind" fn heard(object: usize) -> usize {
    // SAFETY: as above, and as [`Move`] says.
    unsafe {
        let quiet = || {
            let (fiber, all) = (fiber(), MOVING.lock().unwrap());
            let mine = all.iter().find(|m| m.fiber == fiber);
            mine.is_some_and(|m| (*(m.told as *const Told)).quiet)
        };
        if QUIET.load(Acquire) != 0 && quiet() {
            return 0;
        }
        let listen: unsafe extern "C-unwind" fn(usize) -> usize =
            std::mem::transmute(HEARD.load(Acquire));
        listen(object)
    }
}

/// The file puts most children in a parent that hasn't itself been placed
/// yet. Hold that one parent and the outer move here, including across fiber
/// switches. A nested move still uses the outer fiber's record as usual.
#[inline(never)]
unsafe fn attach(object: usize, to: usize) {
    // SAFETY: as in comes. The guard leaves the registry before fresh drops.
    unsafe {
        let fresh = UnsafeCell::new(Told::default());
        let coming = Move::new(None, Some(&fresh));
        let one = lock_weak(*((to + 0x10) as *const usize)).map(|held| (to, held));
        coming.walk(object, to, 0, one.as_slice()).comes(object);
    }
}

/// Studio leaves this out for one that moves up to something above it.
unsafe extern "C-unwind" fn comes(object: usize, to: usize, from: usize) {
    // SAFETY: as above.
    unsafe {
        if from == 0
            && to != 0
            && *((to + 0x60) as *const usize) == 0
            && crate::headless::no_shell()
            && crate::speed::Speed::MoveStack.on()
        {
            return attach(object, to);
        }
        let coming = Move::new(None, None);
        coming.walk(object, to, from, &ways(to, from)).comes(object)
    }
}

thread_local! {
    /// While the terrain is asked for what touches it: how far a part has to be inside, and
    /// whether one is.
    static GROUND: Cell<Option<(f32, bool)>> = const { Cell::new(None) };
}

/// The byte is the kind of a part's shape.
unsafe fn is_terrain(part: usize) -> bool {
    // SAFETY: as above.
    unsafe { *((part + 0x1bf) as *const u8) == 5 }
}

/// `ArePartsTouchingOthers` asks for each of its parts whether another one touches it.
unsafe extern "C-unwind" fn others_touch(
    world: usize,
    part: usize,
    but: usize,
    inside: f32,
    collide: u8,
) -> bool {
    type Touch = unsafe extern "C-unwind" fn(usize, usize, usize, f32, u8) -> bool;
    // SAFETY: as above.
    unsafe {
        let ask = || own::<Touch>(3)(world, part, but, inside, collide);
        if !is_terrain(part) {
            return ask();
        }
        GROUND.set(Some((inside, false)));
        let touched = ask();
        GROUND.take().is_some_and(|(_, tried)| tried) || touched
    }
}

/// It tries the shapes of the part and of each one near it, and the terrain has none. Each of the
/// others can be asked whether it touches the terrain. 0 is Studio's own answer for a pair that
/// is not to be tried.
unsafe extern "C-unwind" fn pair_tried(world: usize, a: usize, b: usize, checks: u8) -> usize {
    type Pair = unsafe extern "C-unwind" fn(usize, usize, usize, u8) -> usize;
    type Passes = unsafe extern "C-unwind" fn(usize, usize, usize) -> bool;
    type Touches = unsafe extern "C-unwind" fn(usize, usize, f32) -> bool;
    // SAFETY: as above.
    unsafe {
        if !is_terrain(a) && !is_terrain(b) {
            return own::<Pair>(4)(world, a, b, checks);
        }
        let passes: Passes = std::mem::transmute(CONTACT_FILTER.load(Relaxed));
        if let Some((inside, false)) = GROUND.get()
            && (checks == 0 || !passes(world, a, b))
        {
            let touches: Touches = std::mem::transmute(TOUCHES_TERRAIN.load(Relaxed));
            GROUND.set(Some((inside, touches(world, b, inside))));
        }
        0
    }
}

/// Whether a place has Team Create, that it begins and that it is off: Studio's three functions for
/// this look at the open place. Roblox's answer can come after that has closed, as when another
/// editor of the experience switches Team Create off at the same moment. All others beside them
/// look whether there still is one.
unsafe extern "C-unwind" fn team_heard<const OWN: usize>(teams: usize, on: usize, place: usize) {
    type Open = unsafe extern "C-unwind" fn(usize, usize) -> usize;
    // SAFETY: as above, with all that any of the three takes. The fields are the open places and the
    // name of the one in front.
    unsafe {
        if studio::<Open>(0x1adf7f0)(teams + 0x38, teams + 0x60) != 0 {
            own::<unsafe extern "C-unwind" fn(usize, usize, usize)>(OWN)(teams, on, place)
        }
    }
}

/// A StyleLink hears that something above it moved: `moved` is that, its old parent and its new
/// one. The script of an object before it can have taken the link out by then, which it was told
/// already. Studio looks for the styles of the parent that it has no more.
unsafe extern "C-unwind" fn link_moves(link: usize, moved: *const [usize; 3]) {
    type Moves = unsafe extern "C-unwind" fn(usize, *const [usize; 3]);
    // SAFETY: as above. The field is the parent of any object.
    unsafe {
        let alone = *((link + 0x60) as *const usize) == 0;
        if alone && (*moved)[0] != link {
            // What every object does.
            std::mem::transmute::<usize, Moves>(INSTANCE_MOVED.load(Relaxed))(link, moved)
        } else {
            own::<Moves>(5)(link, moved)
        }
    }
}

/// An AnimationTrack that was made outside the place asks for its clip when it comes in. For an id
/// that no asset can have Studio throws, as `LoadAnimation` does inside the place. No script waits
/// here for that error, so it goes to the output.
unsafe extern "C-unwind" fn track_comes(track: usize, from: usize, to: usize) {
    type Print = unsafe extern "C" fn(i32, *const i8, ...);
    /// Studio's `MessageError`.
    const ERROR: i32 = 3;
    // SAFETY: as above, with Studio's own way to print, which copies the text.
    unsafe {
        let comes = || own::<unsafe extern "C-unwind" fn(usize, usize, usize)>(21)(track, from, to);
        if let Err(why) = crate::task::told(comes)
            && let Ok(why) = CString::new(why)
        {
            let print: Print = std::mem::transmute(TRACK_ERROR.load(Relaxed));
            print(ERROR, c"%s".as_ptr().cast(), why.as_ptr())
        }
    }
}

/// `Blockcast` refuses a side over 512, but takes a negative one of any length and walks through
/// the space it spans: a few milliseconds down to here, seconds soon after, and for good at last.
unsafe extern "C-unwind" fn block_cast(
    hit: usize,
    shape: usize,
    from: usize,
    size: *const [f32; 3],
    along: usize,
    options: usize,
    rules: usize,
) -> usize {
    type Cast = unsafe extern "C-unwind" fn(
        usize,
        usize,
        usize,
        *const [f32; 3],
        usize,
        usize,
        usize,
    ) -> usize;
    // SAFETY: as above.
    unsafe {
        if (*size)
            .iter()
            .any(|side| side.is_finite() && *side < -16384.)
        {
            fail(c"Invalid size, no side can be less than -16384");
        }
        own::<Cast>(6)(hit, shape, from, size, along, options, rules)
    }
}

/// `IsRegion3Empty` goes through the terrain of the region in blocks of 128 studs. Studio itself
/// refuses a region whose three sides are huge, but not one with two: this many blocks take it
/// some seconds, and those of a region across the whole space hours. The size is behind the CFrame.
unsafe extern "C-unwind" fn ground_in(world: usize, region: usize) -> bool {
    // SAFETY: as above.
    unsafe {
        let size = &*((region + 0x30) as *const [f32; 3]);
        if size
            .iter()
            .map(|side| f64::from(*side) / 128. + 1.)
            .product::<f64>()
            > 268435456.
        {
            fail(c"Region is too large");
        }
        own::<unsafe extern "C-unwind" fn(usize, usize) -> bool>(7)(world, region)
    }
}

/// The layouts that a fiber is in, one inside the other, and what the scripts are to hear of when
/// they are over, with the object it is about. What moves the parts of a rig counts as one.
struct Layouts {
    fiber: usize,
    depth: usize,
    news: Vec<(News, Strong)>,
}

static LAYOUTS: Mutex<Vec<Layouts>> = Mutex::new(Vec::new());
/// How many fibers are in one. Most of the time none is.
static LAYING: AtomicUsize = AtomicUsize::new(0);

enum News {
    /// Of this object, this property.
    Changed(usize, usize),
    /// Which function tells of the page, its first argument and the page.
    Turned(usize, usize, [usize; 2]),
}

/// Nothing of Studio's may run in `of`, nor may it let go of an object.
fn layouts<R>(of: impl FnOnce(&mut Layouts) -> R) -> Option<R> {
    if LAYING.load(Acquire) == 0 {
        return None;
    }
    let fiber = fiber();
    let mut all = LAYOUTS.lock().unwrap();
    all.iter_mut().find(|l| l.fiber == fiber).map(of)
}

struct Layout;
impl Layout {
    fn new() -> Self {
        if layouts(|l| l.depth += 1).is_none() {
            LAYOUTS.lock().unwrap().push(Layouts {
                fiber: fiber(),
                depth: 1,
                news: Vec::new(),
            });
            LAYING.fetch_add(1, AcqRel);
        }
        Self
    }

    fn end() -> Vec<(News, Strong)> {
        let fiber = fiber();
        let mut all = LAYOUTS.lock().unwrap();
        let Some(at) = all.iter().position(|l| l.fiber == fiber) else {
            return Vec::new();
        };
        all[at].depth -= 1;
        if all[at].depth != 0 {
            return Vec::new();
        }
        LAYING.fetch_sub(1, AcqRel);
        all.swap_remove(at).news
    }
}
impl Drop for Layout {
    fn drop(&mut self) {
        drop(Self::end());
    }
}

/// Lets the scripts hear of what changes in `does` when it is over, and in others around it.
///
/// # Safety
/// `does` is a function of Studio's with its own arguments.
unsafe fn tells_after(does: impl FnOnce()) {
    let layout = Layout::new();
    does();
    std::mem::forget(layout);
    for (news, _held) in Layout::end() {
        // SAFETY: as above, with an object that is held.
        unsafe {
            match news {
                News::Changed(object, property) => tell(object, property),
                News::Turned(which, pages, page) => own::<Turns>(which)(pages, &page),
            }
        }
    }
}

/// A layout measures an interface and goes through it to give each object its place. What needs
/// another layout by that gets it at once, and what changes tells the scripts, while the layout
/// around it goes on through lists that they may have changed, with nodes that they may have
/// destroyed. They hear of it when the outermost layout is over, which is still before anybody
/// has an answer from it.
unsafe extern "C-unwind" fn laid_out(node: usize, a: usize, why: usize, all: u8) {
    type Lays = unsafe extern "C-unwind" fn(usize, usize, usize, u8);
    static LOCK: AtomicUsize = AtomicUsize::new(1);
    static OWNER: AtomicUsize = AtomicUsize::new(0);
    // SAFETY: as above. In parallel Studio already queues notifications.
    unsafe {
        let lay = || own::<Lays>(8)(node, a, why, all);
        if OWN[76].load(Relaxed) == 0 || !parallel() {
            return tells_after(lay);
        }
        // A query can lay out an entire tree. Another Actor sees the in-progress
        // marker and returns the old size. Let only the same task nest its queries.
        let this = fiber();
        if OWNER.load(Relaxed) == this {
            return lay();
        }
        crate::unknown::with_lock_at(LOCK.as_ptr() as usize, || {
            OWNER.store(this, Relaxed);
            let _done = crate::luau::Defer(|| OWNER.store(0, Relaxed));
            lay()
        })
    }
}

/// Studio gives each parallel task a queue for its events.
fn parallel() -> bool {
    // SAFETY: installed together with the property notifications.
    unsafe { !(CHANGES.get().unwrap().list)().is_null() }
}

/// `WorldRoot:IKMoveTo` goes through the parts it has moved and tells of each. A script that took one
/// of them away then ended Studio, which looks at the rest of them, and at the world of the first.
unsafe extern "C-unwind" fn moves_by_joints(
    world: usize,
    part: usize,
    to: usize,
    stiff: f32,
    turning: f32,
    collisions: u32,
) {
    type Moves = unsafe extern "C-unwind" fn(usize, usize, usize, f32, f32, u32);
    // SAFETY: as above.
    unsafe { tells_after(|| own::<Moves>(70)(world, part, to, stiff, turning, collisions)) }
}

/// The IKControls of all Animators in a step of the game. Each goes through what is in its chain and
/// tells of every part and Attachment as it moves that. A script that gave the IKControl another
/// chain then ended Studio, which went on with the old one.
unsafe extern "C-unwind" fn animators_step(all: usize) {
    // SAFETY: as above.
    unsafe { tells_after(|| own::<unsafe extern "C-unwind" fn(usize)>(71)(all)) }
}

/// TextBounds and TextFits share one measurement. The control clears its
/// dirty bit before publishing the new size, so a second Actor can get the old one.
unsafe extern "C-unwind" fn measure_text<const N: usize>(
    text: usize,
    out: usize,
    room: usize,
    font: usize,
    draw: u8,
) -> usize {
    type Measure = unsafe extern "C-unwind" fn(usize, usize, usize, usize, u8) -> usize;
    static LOCKS: [AtomicUsize; 256] = [const { AtomicUsize::new(1) }; 256];
    // SAFETY: the original measurement and its arguments. Keep independent
    // controls parallel. A serial listener can measure the same text again.
    unsafe {
        let measure = || own::<Measure>(N)(text, out, room, font, draw);
        if !parallel() {
            return measure();
        }
        let lock = &LOCKS[(text >> 11) % LOCKS.len()];
        crate::unknown::with_lock_at(lock.as_ptr() as usize, measure)
    }
}

/// Reading TextBounds in parallel can add different controls to the same LayerCollector's
/// list. Two writers can both grow it, or leave a hole that PreRender reads as a weak pointer.
unsafe extern "C-unwind" fn queue_text(layer: usize, item: usize) {
    static WRITER: Mutex<()> = Mutex::new(());
    let _writer = WRITER.lock().unwrap();
    // SAFETY: the original append takes this layer and a temporary weak reference.
    unsafe { own::<unsafe extern "C-unwind" fn(usize, usize)>(72)(layer, item) }
}

/// Reading the network rates on Stats refreshes the same counters and their formatted
/// strings. Parallel Actors can otherwise reallocate a string while another writes to it.
unsafe extern "C-unwind" fn network_rate<const N: usize>(stats: usize, name: usize) -> f32 {
    // Both getters share one Studio lock. A task can resume on another thread.
    static WRITER: AtomicUsize = AtomicUsize::new(1);
    // SAFETY: 1 is the unlocked state. Neither getter calls the other.
    unsafe {
        crate::unknown::with_lock_at(WRITER.as_ptr() as usize, || {
            own::<unsafe extern "C-unwind" fn(usize, usize) -> f32>(N)(stats, name)
        })
    }
}

// The timer reads beta features through the runtime that aboutToQuit destroys.
// Drain any refresh already running, then leave the report and its final flush to Studio.
static DETAILS_ENDED: AtomicBool = AtomicBool::new(false);

fn with_details_lock(f: impl FnOnce()) {
    static LOCK: AtomicUsize = AtomicUsize::new(1);
    // SAFETY: 1 is unlocked. A Studio task can resume on a different thread.
    unsafe { crate::unknown::with_lock_at(LOCK.as_ptr() as usize, f) }
}

unsafe extern "C-unwind" fn refresh_details() {
    with_details_lock(|| {
        if !DETAILS_ENDED.load(Relaxed) {
            // SAFETY: Studio's parameterless report updater.
            unsafe { own::<unsafe extern "C-unwind" fn()>(75)() }
        }
    });
}

pub(crate) fn end_details() {
    if fixed::has(0x8899710) {
        with_details_lock(|| DETAILS_ENDED.store(true, Relaxed));
    }
}

unsafe extern "C-unwind" fn about_to_quit(service: usize) {
    end_details();
    // SAFETY: forward the original call before the handler tears down the runtime.
    unsafe { studio::<unsafe extern "C-unwind" fn(usize)>(0x75cd4a0)(service) }
}

/// The layouts that sort right now, and whether each has to do it once more.
struct Sorting;
thread_local!(static SORTING: RefCell<Vec<(usize, bool)>> = const { RefCell::new(Vec::new()) });
impl Drop for Sorting {
    fn drop(&mut self) {
        SORTING.with_borrow_mut(Vec::pop);
    }
}

/// A layout with a sort function sorts anew for each object that comes into it. One that the function
/// itself takes out and puts back has that begin inside the sort, and each of those begins others, so
/// there is no end of it. The running one does it once more instead.
unsafe extern "C-unwind" fn layout_sorts(layout: usize) {
    let inside = SORTING.with_borrow_mut(|all| {
        if let Some((_, again)) = all.iter_mut().find(|(sorts, _)| *sorts == layout) {
            *again = true;
            return true;
        }
        all.push((layout, false));
        false
    });
    if inside {
        return;
    }
    let _sorting = Sorting;
    // SAFETY: as above. The second function tells the order, which is 1 with a sort function.
    unsafe {
        let sort = own::<unsafe extern "C-unwind" fn(usize)>(32);
        sort(layout);
        let again = SORTING.with_borrow(|all| all.last().is_some_and(|(_, again)| *again));
        let order: unsafe extern "C-unwind" fn(usize) -> u32 =
            std::mem::transmute(SORT_ORDER.load(Relaxed));
        if again && order(layout + 0x38) == 1 {
            sort(layout)
        }
    }
}

/// Stands in for what moves a dragged object once a script has ended the drag. It moves nothing.
static NO_MOVER: [unsafe extern "C-unwind" fn(usize, usize, usize) -> usize; 8] =
    [moves_nothing; 8];
static NOBODY: &[unsafe extern "C-unwind" fn(usize, usize, usize) -> usize; 8] = &NO_MOVER;
unsafe extern "C-unwind" fn moves_nothing(_: usize, _: usize, _: usize) -> usize {
    0
}

/// Whether the drag was over before the object could move. The place of its mover is empty again then.
unsafe fn drag_over(mover: usize) -> bool {
    let mover = mover as *mut usize;
    // SAFETY: as the caller says, the field of a live detector.
    unsafe {
        let over = *mover == (&raw const NOBODY) as usize;
        if over {
            *mover = 0
        }
        over
    }
}

/// The last thing Studio asks a detector before it moves the object, after a script's constraint and
/// style. If these destroyed the detector or took it out, the drag is over and its mover gone, but
/// Studio uses it all the same. A DragDetector (at 0x3d0) says here whether the server moves it, and
/// has no mover then.
unsafe extern "C-unwind" fn drag_asks<const MOVER: usize, const ASKS: usize>(
    detector: usize,
    what: usize,
) -> usize {
    // SAFETY: a live detector, which the function around this call holds, and Studio's own function.
    unsafe {
        let ask: unsafe extern "C-unwind" fn(usize, usize) -> usize =
            std::mem::transmute(DRAG_ASKS[ASKS].load(Acquire));
        let asked = ask(detector, what);
        let mover = (detector + MOVER) as *mut usize;
        if *mover == 0 && !(MOVER == 0x3d0 && asked as u8 != 0) {
            *mover = (&raw const NOBODY) as usize
        }
        asked
    }
}

/// A DragDetector follows the pointer. False: there is no drag, as for one that nobody drags.
unsafe extern "C-unwind" fn drag_follows(
    detector: usize,
    player: usize,
    ray: usize,
    camera: usize,
    keys: usize,
    fast: usize,
) -> bool {
    type Follows = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize) -> bool;
    // SAFETY: Studio's own function and arguments.
    unsafe {
        own::<Follows>(34)(detector, player, ray, camera, keys, fast) & !drag_over(detector + 0x3d0)
    }
}

/// A UIDragDetector whose mover Studio uses right now, on this thread. Scripts hear of each step. If one
/// of them ends the drag, the steps that are left get the mover that moves nothing.
struct Dragging(usize);
thread_local!(static DRAGS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) });
impl Dragging {
    fn new(detector: usize) -> Self {
        DRAGS.with_borrow_mut(|all| all.push(detector));
        Self(detector)
    }
}
impl Drop for Dragging {
    fn drop(&mut self) {
        let last = DRAGS.with_borrow_mut(|all| {
            all.pop();
            !all.contains(&self.0)
        });
        if last {
            // SAFETY: the caller of what uses the mover holds the detector.
            unsafe { drag_over(self.0 + 0x1f0) };
        }
    }
}

/// The same for a UIDragDetector.
unsafe extern "C-unwind" fn ui_drag_follows(detector: usize, at: usize) -> bool {
    let _drag = Dragging::new(detector);
    // SAFETY: as above.
    unsafe {
        own::<unsafe extern "C-unwind" fn(usize, usize) -> bool>(35)(detector, at)
            && *((detector + 0x1f0) as *const usize) != (&raw const NOBODY) as usize
    }
}

/// A property of a UIDragDetector is another one now. Its element moves with it then, drag or not.
unsafe extern "C-unwind" fn ui_drag_set(detector: usize, property: usize) {
    let _drag = Dragging::new(detector);
    // SAFETY: Studio's own function and arguments.
    unsafe { own::<unsafe extern "C-unwind" fn(usize, usize)>(51)(detector, property) }
}

unsafe extern "C-unwind" fn ui_drag_ends(detector: usize) -> bool {
    let drag = Dragging::new(detector);
    // SAFETY: as above, and the mover is a field of the live detector.
    unsafe {
        let ends = own::<unsafe extern "C-unwind" fn(usize) -> bool>(52)(detector);
        drop(drag);
        let mover = (detector + 0x1f0) as *mut usize;
        if *mover == 0 && DRAGS.with_borrow(|all| all.contains(&detector)) {
            *mover = (&raw const NOBODY) as usize
        }
        ends
    }
}

/// A SharedTable that goes lets go of those in it, and Studio does that by calls in calls: its stack was
/// full at some thousand in one another. One that goes inside another waits here for its end.
unsafe extern "C-unwind" fn table_goes(table: usize) {
    type Table = [usize; 9];
    thread_local!(static GOING: RefCell<Option<Vec<Table>>> = const { RefCell::new(None) });
    // SAFETY: Studio's own function on a table that nobody else holds. It reads what kind of table it is
    // and where its contents are, all of which a copy has too.
    unsafe {
        let own = own::<unsafe extern "C-unwind" fn(usize)>(53);
        let waits = GOING.with_borrow_mut(|going| {
            if let Some(going) = going {
                going.push(*(table as *const Table));
                return true;
            }
            *going = Some(Vec::new());
            false
        });
        if waits {
            return;
        }
        own(table);
        while let Some(mut next) = GOING.with_borrow_mut(|all| all.as_mut().and_then(Vec::pop)) {
            own(next.as_mut_ptr() as usize)
        }
        GOING.set(None)
    }
}

/// Reads the selectors of a style rule or a query up to the end of their brackets, and by calls in calls
/// those in the brackets among them. Ordinary Studio's stack is full at some 800.
unsafe extern "C-unwind" fn selectors_read(into: usize, text: usize, inside: usize) -> u32 {
    thread_local!(static LEVEL: Cell<usize> = const { Cell::new(0) });
    struct Level;
    impl Drop for Level {
        fn drop(&mut self) {
            LEVEL.set(LEVEL.get() - 1)
        }
    }
    LEVEL.set(LEVEL.get() + 1);
    let _level = Level;
    // SAFETY: Studio's own function and arguments. Its callers expect errors of the text here.
    unsafe {
        if LEVEL.get() > 800 {
            fail(c"Selector error: more than 800 selectors inside one another");
        }
        own::<unsafe extern "C-unwind" fn(usize, usize, usize) -> u32>(54)(into, text, inside)
    }
}

/// Studio leaves out the numbers of a solid's faces if nothing it is made of has normals, UVs or
/// colours, and reads them all the same. They count only for faces of the first operand, and with
/// nothing to tell the operands apart there are none.
unsafe extern "C-unwind" fn solids_joined(
    made: usize,
    first: usize,
    rest: usize,
    how: u32,
) -> usize {
    // SAFETY: Studio's own function and arguments. Both fields are Studio's own vectors.
    unsafe {
        let told = own::<unsafe extern "C-unwind" fn(usize, usize, usize, u32) -> usize>(55)(
            made, first, rest, how,
        );
        let long =
            |at: usize| (*((made + at + 8) as *const usize) - *((made + at) as *const usize)) / 4;
        let faces = long(fixed::field(0x40b8560, 0x60)) / 3;
        let numbers = fixed::field(0x40b6f20, 0x150);
        if long(numbers) < faces {
            studio::<unsafe extern "C-unwind" fn(usize, usize, &u32)>(0xc62780)(
                made + numbers,
                faces,
                &0,
            );
        }
        told
    }
}

/// The meshes that jobs of GeometryService were given, by the job and the EditableMesh, until they are
/// read. Studio reads an EditableMesh on the job's own thread, and scripts that change it meanwhile end
/// the program there. So a job has it as it was when a script asked for the solid.
static TAKEN: Mutex<Vec<(usize, usize, Box<Mesh>)>> = Mutex::new(Vec::new());

/// Studio's mesh of a solid: ten vectors.
struct Mesh([usize; 30]);

impl Drop for Mesh {
    fn drop(&mut self) {
        // SAFETY: made by Studio, which has its own destructor for it.
        unsafe { studio::<unsafe extern "C-unwind" fn(*mut usize)>(0xbb0280)(self.0.as_mut_ptr()) }
    }
}

thread_local! {
    /// The job that reads an operand.
    static JOB: Cell<usize> = const { Cell::new(0) };
}

type MeshOf = unsafe extern "C-unwind" fn(usize) -> usize;
type AsSolid = unsafe extern "C-unwind" fn(*mut usize, usize) -> usize;

unsafe extern "C-unwind" fn solids_asked(job: usize, parts: usize, place: usize) -> usize {
    // SAFETY: Studio's own functions and arguments. A job begins with the parts it is given, each with
    // its counts, and a class has its own number and how many are made of it.
    unsafe {
        let made =
            own::<unsafe extern "C-unwind" fn(usize, usize, usize) -> usize>(57)(job, parts, place);
        let mesh_part = studio::<unsafe extern "C-unwind" fn() -> usize>(0xbc0640)();
        let number = |class: usize, at: usize| *((class + at) as *const u16);
        let mut at = *((job + 8) as *const *const usize);
        while at != *((job + 0x10) as *const *const usize) {
            let part = *at;
            at = at.add(2);
            let class = *((part + 0x18) as *const usize);
            if number(class, 0x1c0).wrapping_sub(number(mesh_part, 0x1c0))
                > number(mesh_part, 0x1c2)
            {
                continue;
            }
            let mesh = studio::<MeshOf>(0xc87e70)(part);
            if mesh != 0 {
                let mut taken = Box::new(Mesh([0; 30]));
                studio::<AsSolid>(0x417bcd0)(
                    taken.0.as_mut_ptr(),
                    studio::<MeshOf>(0x59747c0)(mesh),
                );
                TAKEN.lock().unwrap().push((job, mesh, taken));
            }
        }
        made
    }
}

unsafe extern "C-unwind" fn solids_done(job: usize) {
    TAKEN.lock().unwrap().retain(|taken| taken.0 != job);
    // SAFETY: Studio's own destructor.
    unsafe { own::<unsafe extern "C-unwind" fn(usize)>(58)(job) }
}

unsafe extern "C-unwind" fn operand_read(
    job: usize,
    out: usize,
    part: usize,
    sized: bool,
) -> usize {
    JOB.set(job);
    // SAFETY: Studio's own function and arguments.
    unsafe {
        own::<unsafe extern "C-unwind" fn(usize, usize, usize, bool) -> usize>(56)(
            job, out, part, sized,
        )
    }
}

unsafe extern "C-unwind" fn mesh_itself(mesh: usize) -> usize {
    mesh
}

unsafe extern "C-unwind" fn operand_taken(out: *mut usize, mesh: usize) -> usize {
    let mut taken = TAKEN.lock().unwrap();
    let ours = taken
        .iter()
        .position(|taken| (taken.0, taken.1) == (JOB.get(), mesh));
    let ours = ours.map(|at| std::mem::take(&mut taken.swap_remove(at).2.0));
    drop(taken);
    // SAFETY: Studio's own functions, and room for one mesh, which is `out`'s from here on.
    unsafe {
        let Some(ours) = ours else {
            return studio::<AsSolid>(0x417bcd0)(out, studio::<MeshOf>(0x59747c0)(mesh));
        };
        out.cast::<[usize; 30]>().write(ours);
        out as usize
    }
}

/// What moves the object of a UIDragDetector, by offset or by scale. It moves it, then turns it. A
/// script that hears of the first can set `DragUDim2` or end the drag, and then this is gone. One that
/// takes the detector out of its element leaves nothing to move.
unsafe extern "C-unwind" fn ui_drag_moves<const WHICH: usize>(mover: usize, by: usize) {
    // SAFETY: Studio's own function and arguments. The object's counts stand in front of it.
    unsafe {
        let _held = lock_weak(mover - 0x10);
        let drag = *((mover + 8) as *const usize);
        if *((drag + 0x10) as *const usize) != 0 {
            own::<unsafe extern "C-unwind" fn(usize, usize)>(WHICH)(mover, by)
        }
    }
}

/// How far the ReferenceUIInstance of a UIDragDetector is turned. Studio asks without looking if there
/// is one, and nothing is not turned.
unsafe extern "C-unwind" fn drag_turn(reference: usize) -> *const f32 {
    static NOT: f32 = 0.;
    if reference == 0 {
        return &NOT;
    }
    // SAFETY: Studio's own function for an object of its own.
    unsafe {
        let turn: unsafe extern "C-unwind" fn(usize) -> *const f32 =
            std::mem::transmute(DRAG_TURN.load(Relaxed));
        turn(reference)
    }
}

type Tell = unsafe extern "C-unwind" fn(usize, *const [usize; 2]);
type List = unsafe extern "C-unwind" fn() -> *mut [usize; 3];
type More = unsafe extern "C-unwind" fn(*mut [usize; 3], usize, *mut [usize; 4]);
type Room = unsafe extern "C-unwind" fn(usize, usize) -> usize;
struct Changes {
    table: usize,
    tell: Tell,
    list: List,
    more: More,
    room: Room,
}
static CHANGES: OnceLock<Changes> = OnceLock::new();
static CHILD: AtomicUsize = AtomicUsize::new(0);

pub fn install_changes(base: usize, calls: [u32; 6], child: u32) {
    let [at, table, tell, list, more, room] = if crate::fixed::known() {
        // install already replaces the whole wrapper on these images.
        let [table, tell, list, more, room] =
            [0x9e7b810, 0x3421da0, 0x42c2290, 0x8277d0, 0x42b4660].map(crate::fixed::at);
        [0, table, tell, list, more, room]
    } else if calls[0] != 0 {
        calls.map(|at| base + at as usize)
    } else {
        return;
    };
    // SAFETY: the preparer followed this signal into both listeners, checking their shared queue.
    unsafe {
        use std::mem::transmute;
        let _ = CHANGES.set(Changes {
            table,
            tell: transmute::<usize, Tell>(tell),
            list: transmute::<usize, List>(list),
            more: transmute::<usize, More>(more),
            room: transmute::<usize, Room>(room),
        });
        if at != 0 {
            static UNUSED: AtomicUsize = AtomicUsize::new(0);
            crate::frame::redirect_call(base, at, changed_signal as *const () as usize, &UNUSED);
        }
        let at = if crate::fixed::known() {
            crate::fixed::at(0x3494f7f)
        } else if child != 0 {
            base + child as usize
        } else {
            return;
        };
        crate::frame::redirect_call(base, at, child_comes as *const () as usize, &CHILD);
    }
}

unsafe extern "C-unwind" fn changed_signal(object: usize, signal: *const [usize; 2]) {
    // SAFETY: a property signal is its vtable and property.
    unsafe { property_changed(object, (*signal)[1]) }
}

/// What Studio's own function does, all of it. Scripts that work in parallel only read, but some of what
/// they read is worked out by that, and changes. Studio has a list for the events of that time, which
/// it goes through when they are done, but ends itself if somebody listens to all of an object's
/// properties. So all of it goes on the list then.
unsafe fn tell(object: usize, property: usize) {
    static TOLD: Call = {
        unsafe extern "C-unwind" fn run(held: usize) {
            // SAFETY: as below.
            unsafe {
                let [object, _, property] = *(held as *const [usize; 3]);
                tell(object, property)
            }
        }
        unsafe extern "C-unwind" fn copy(to: usize, from: usize) {
            // SAFETY: as below. `from` holds the object.
            unsafe {
                let what = *(from as *const [usize; 3]);
                std::mem::forget(lock_weak(what[1]));
                *(to as *mut [usize; 3]) = what;
            }
        }
        unsafe extern "C-unwind" fn end(held: usize) {
            // SAFETY: what `later` or `copy` put there, once.
            unsafe { crate::release_shared((*(held as *const [usize; 3]))[1]) };
        }
        Call {
            run,
            copy,
            none: 0,
            end,
        }
    };
    let changes = CHANGES.get().unwrap();
    // SAFETY: as above.
    unsafe {
        if !later(object, &TOLD, |count| [object, count, property]) {
            (changes.tell)(object, &[changes.table, property])
        }
    }
}

type Comes = unsafe extern "C-unwind" fn(usize, u32, *const [usize; 4]);

/// Tells who listens to all of an object of a child that comes. A parallel read can bring one, too:
/// the first of GuiService.AutoSelectGuiEnabled makes a service. That ended Studio like the above.
unsafe extern "C-unwind" fn child_comes(object: usize, kind: u32, signal: *const [usize; 4]) {
    static COMES: Call = {
        unsafe extern "C-unwind" fn run(held: usize) {
            // SAFETY: as below.
            unsafe {
                let [object, _, table, child, counts, new] = *(held as *const [usize; 6]);
                child_comes(object, 0, &[table, child, counts, new])
            }
        }
        unsafe extern "C-unwind" fn copy(to: usize, from: usize) {
            // SAFETY: as below. `from` holds the object and the child.
            unsafe {
                let what = *(from as *const [usize; 6]);
                std::mem::forget([what[1], what[4]].map(|count| lock_weak(count)));
                *(to as *mut [usize; 6]) = what;
            }
        }
        unsafe extern "C-unwind" fn end(held: usize) {
            // SAFETY: what `later` or `copy` put there, once.
            unsafe {
                let what = *(held as *const [usize; 6]);
                for count in [what[1], what[4]] {
                    crate::release_shared(count);
                }
            }
        }
        Call {
            run,
            copy,
            none: 0,
            end,
        }
    };
    // SAFETY: Studio's own function and arguments. The signal has its table, a shared pointer to the
    // child and whether that had no parent before.
    unsafe {
        let [table, child, counts, new] = *signal;
        if !later(object, &COMES, |count| {
            std::mem::forget(lock_weak(counts));
            [object, count, table, child, counts, new]
        }) {
            std::mem::transmute::<usize, Comes>(CHILD.load(Acquire))(object, kind, signal)
        }
    }
}

/// Puts a call on that list, which there is only while scripts work in parallel, if somebody listens
/// to all of the object. `what` gets the object's counts, one of which is the call's.
unsafe fn later<const N: usize>(
    object: usize,
    does: &'static Call,
    what: impl FnOnce(usize) -> [usize; N],
) -> bool {
    // SAFETY: as above. The list is this thread's own: where it begins, ends and has room to. What a
    // call holds is Studio's to free: its own room for it, with the mark that says so.
    unsafe {
        let all = *((object + 0x48) as *const usize);
        if all == 0 || *((all + 8) as *const usize) == 0 {
            return false;
        }
        let changes = CHANGES.get().unwrap();
        let list = (changes.list)();
        if list.is_null() {
            return false;
        }
        let count = *((object + 0x10) as *const usize);
        let Some(held) = lock_weak(count) else {
            return false;
        };
        std::mem::forget(held);
        let held = (changes.room)(N * 8, 8);
        *(held as *mut [usize; N]) = what(count);
        let mut call = [held, N * 8, 8, &raw const *does as usize | 4];
        let [_, end, room] = &mut *list;
        if end == room {
            (changes.more)(list, *end, &mut call)
        } else {
            *(*end as *mut [usize; 4]) = call;
            *end += 0x20;
        }
        true
    }
}

unsafe extern "C-unwind" fn property_changed(object: usize, property: usize) {
    // SAFETY: as above. The field counts the references to any object.
    unsafe {
        let later = layouts(|l| {
            let held = lock_weak(*((object + 0x10) as *const usize))?;
            l.news.push((News::Changed(object, property), held));
            Some(())
        });
        if later.flatten().is_none() {
            tell(object, property)
        }
    }
}

type Turns = unsafe extern "C-unwind" fn(usize, *const [usize; 2]);

/// A UIPageLayout tells of the page that comes and of the one that goes while it goes through all
/// of them. The page is a shared pointer that this function lets go of.
unsafe extern "C-unwind" fn page_turns<const N: usize>(pages: usize, page: *const [usize; 2]) {
    // SAFETY: as above. The field counts the references to the UIPageLayout, which has `pages`.
    unsafe {
        let later = layouts(|l| {
            let held = lock_weak(*((pages + 0x10) as *const usize))?;
            l.news.push((News::Turned(N, pages, *page), held));
            Some(())
        });
        if later.flatten().is_none() {
            own::<Turns>(N)(pages, page)
        }
    }
}

/// A row of a UITableLayout asks the table for the size it needs, and it can have left the table
/// already. It then needs what any other object needs.
unsafe extern "C-unwind" fn row_measured(row: usize, size: usize) -> usize {
    type Measures = unsafe extern "C-unwind" fn(usize, usize) -> usize;
    // SAFETY: as above. The field is the table.
    unsafe {
        if *((row + 0x78) as *const usize) == 0 {
            std::mem::transmute::<usize, Measures>(MEASURE.load(Relaxed))(row, size)
        } else {
            own::<Measures>(12)(row, size)
        }
    }
}

/// While an object moves, the scripts can move others that Studio has not told of it yet, and an
/// object can so come into one whose node is still inside its own. Studio throws an error then that
/// nobody catches, or makes a ring of them, through which it walks up for good. What is not in its
/// place any more is taken out first, as it will be when it hears of the move. `above` is a shared
/// pointer that this function lets go of.
unsafe extern "C-unwind" fn node_placed(node: usize, above: *const [usize; 2]) {
    type Places = unsafe extern "C-unwind" fn(usize, *const [usize; 2]);
    // SAFETY: as above. A node knows the one above it weakly, and its object.
    unsafe {
        let place = own::<Places>(13);
        let up = |node: usize| {
            let held = lock_weak(*((node + 0x60) as *const usize));
            held.map_or(0, |_| *((node + 0x58) as *const usize))
        };
        let first = (*above)[0];
        // Descendants revisit the same ancestors. For an unchanged link
        // Studio just locks and drops the weak parent, then drops the argument.
        // The argument itself already keeps that same parent alive.
        if first != 0
            && first != node
            && (*above)[1] != 0
            && *((node + 0x58) as *const [usize; 2]) == *above
            && crate::headless::no_shell()
            && crate::speed::Speed::LayoutParent.on()
        {
            crate::release_shared((*above)[1]);
            return;
        }
        // The way up can also end in a ring that this node is not in, so it is held against a
        // node further down, which is another one each time the way has doubled.
        let (mut at, mut mark, mut left, mut way) = (first, 0, 1, 1);
        while at != 0 && at != node && at != mark {
            left -= 1;
            if left == 0 {
                (mark, way) = (at, way * 2);
                left = way;
            }
            at = up(at);
        }
        if at != 0 && first != node {
            let mut ring = vec![if at == node { first } else { at }];
            loop {
                match up(ring[ring.len() - 1]) {
                    next if next == at => break,
                    next => ring.push(next),
                }
            }
            let object = |node: usize| *((node + 0x80) as *const usize);
            let astray = |&of: &usize| {
                let (of, up) = (object(of), object(up(of)));
                of == 0 || of == up || !within(of, up)
            };
            ring.retain(astray);
            if ring.is_empty() {
                crate::release_shared((*above)[1]);
                return;
            }
            for node in ring {
                place(node, &[0, 0]);
            }
        }
        place(node, above)
    }
}

/// Studio steps every WorldModel that its Workspace knows of, and ends when one is in no place.
unsafe extern "C-unwind" fn world_steps(world: usize, by: f64, steps: usize) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: as above.
    unsafe {
        if place_of(world) == 0 {
            ONCE.call_once(|| {
                crate::trace::line(format_args!(
                    "spare: a WorldModel in no place was to be stepped"
                ))
            });
            return;
        }
        own::<unsafe extern "C-unwind" fn(usize, f64, usize)>(17)(world, by, steps)
    }
}

/// A mesh can have points that are no numbers, or without end. Studio's ways to a convex hull, for
/// its collision shape and its mass, take for granted that each has a place, and walk around the
/// hull for good or out of it. Another point stands in for such a one.
unsafe fn in_place(points: *const [f32; 3], count: usize) -> Option<Vec<[f32; 3]>> {
    // SAFETY: as many points as the caller says, which Studio made.
    let points = match count {
        0 => return None,
        _ => unsafe { std::slice::from_raw_parts(points, count) },
    };
    let good = |point: &&[f32; 3]| point.iter().all(|at| at.is_finite());
    if points.iter().all(|point| good(&point)) {
        return None;
    }
    let other = points.iter().find(good).unwrap_or(&[0.; 3]);
    Some(
        points
            .iter()
            .map(|point| if good(&point) { *point } else { *other })
            .collect(),
    )
}

static POINTS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

pub fn install_hulls(base: usize, sites: &[u32]) {
    let calls = if crate::fixed::known() {
        // Also works with a manifest from before the hull rule. install takes care of hull_of.
        [
            0x4137646, 0x415941f, 0x4137755, 0xc2693d, 0x4137625, 0x41593fe, 0xc26973, 0x413774e,
        ]
        .map(crate::fixed::at)
        .to_vec()
    } else {
        let &[compute, n, ref calls @ ..] = sites else {
            return;
        };
        if !matches!(calls.len(), 3 | 8) || sites.contains(&0) {
            return;
        }
        // SAFETY: the preparer checked the entry, prologue and arguments together.
        unsafe {
            crate::frame::detour(
                base + compute as usize,
                n as usize,
                hull_of as *const () as usize,
                &OWN[18],
            );
        }
        calls.iter().map(|&at| base + at as usize).collect()
    };
    let hooks = [
        of_points::<0, 1> as *const () as usize,
        of_points::<1, 0> as *const () as usize,
        of_points::<2, 0> as *const () as usize,
        of_points::<3, 0> as *const () as usize,
    ];
    for (at, group) in calls.into_iter().zip([0, 0, 1, 2, 2, 2, 3, 3]) {
        // SAFETY: all the calls in a group go to the same function, before the engine runs.
        unsafe { crate::frame::redirect_call(base, at, hooks[group], &POINTS[group]) }
    }
}

/// Studio's function in slot `OF`, whose argument `AT` is points and the one after it how many.
unsafe extern "C-unwind" fn of_points<const OF: usize, const AT: usize>(
    a: usize,
    b: usize,
    c: usize,
    d: usize,
) -> usize {
    // SAFETY: as above.
    unsafe {
        let mut all = [a, b, c, d];
        let points = in_place(all[AT] as *const [f32; 3], all[AT + 1]);
        if let Some(points) = &points {
            all[AT] = points.as_ptr() as usize;
        }
        let [a, b, c, d] = all;
        let run: unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize =
            std::mem::transmute(POINTS[OF].load(Acquire));
        run(a, b, c, d)
    }
}

/// The third way. All its callers have points of three floats.
unsafe extern "C-unwind" fn hull_of(
    hull: usize,
    points: *const [f32; 3],
    doubles: u8,
    stride: i32,
    count: i32,
    shrink: f32,
    most: f32,
) -> f32 {
    type Hulls = unsafe extern "C-unwind" fn(usize, *const [f32; 3], u8, i32, i32, f32, f32) -> f32;
    // SAFETY: as above.
    unsafe {
        let other = if doubles == 0 && stride == 12 {
            in_place(points, count.max(0) as usize)
        } else {
            None
        };
        let points = other.as_ref().map_or(points, |points| points.as_ptr());
        own::<Hulls>(18)(hull, points, doubles, stride, count, shrink, most)
    }
}

/// `StepPhysics` with parts steps later, one step a frame, and until then it knows only the bodies
/// of the parts. A part that a script destroys takes its body along. This keeps the parts beside
/// the bodies, as the control block of Studio's own shared pointer to those.
#[repr(C)]
#[allow(dead_code)] // Studio reads and counts in the first three
struct Kept {
    calls: &'static [unsafe extern "C-unwind" fn(usize) -> usize; 4],
    uses: AtomicU32,
    weaks: AtomicU32,
    bodies: usize,
    parts: [usize; 2],
}

static KEPT: [unsafe extern "C-unwind" fn(usize) -> usize; 4] =
    [kept_over, kept_freed, kept_freed, kept_deleter];

unsafe extern "C-unwind" fn kept_over(kept: usize) -> usize {
    // SAFETY: the last one that used it calls this once.
    unsafe {
        let kept = &*(kept as *const Kept);
        crate::release_shared(kept.bodies);
        crate::release_shared(kept.parts[1]);
    }
    0
}

unsafe extern "C-unwind" fn kept_freed(kept: usize) -> usize {
    // SAFETY: made by `bodies_of`, and nobody knows it any more.
    drop(unsafe { Box::from_raw(kept as *mut Kept) });
    0
}

unsafe extern "C-unwind" fn kept_deleter(_: usize) -> usize {
    0
}

type Bodies =
    unsafe extern "C-unwind" fn(usize, *mut [usize; 2], usize, *mut [usize; 2], u8) -> usize;

/// Collects the bodies of the parts that are in this world. It lets go of `parts`.
unsafe extern "C-unwind" fn bodies_of(
    world: usize,
    bodies: *mut [usize; 2],
    of: usize,
    parts: *mut [usize; 2],
    warns: u8,
) -> usize {
    // SAFETY: Studio's own function and arguments.
    unsafe {
        let parts_too = *parts;
        let held = lock_weak(parts_too[1]);
        let done = own::<Bodies>(14)(world, bodies, of, parts, warns);
        if (*bodies)[1] != 0 && held.is_some() {
            std::mem::forget(held);
            (*bodies)[1] = Box::into_raw(Box::new(Kept {
                calls: &KEPT,
                uses: AtomicU32::new(1),
                weaks: AtomicU32::new(1),
                bodies: (*bodies)[1],
                parts: parts_too,
            })) as usize;
        }
        done
    }
}

/// The step itself, of the Workspace and of a WorldModel. What has left the world since is not in
/// it: that would be a body without a world.
unsafe extern "C-unwind" fn steps_bodies<const N: usize>(
    world: usize,
    seconds: f32,
    bodies: *mut [usize; 2],
    all: u8,
) {
    type Step = unsafe extern "C-unwind" fn(usize, f32, *mut [usize; 2], u8);
    // SAFETY: as above. It lets go of `bodies`.
    unsafe {
        let control = (*bodies)[1];
        if control != 0 && *(control as *const usize) == KEPT.as_ptr() as usize {
            let mut parts = (*(control as *const Kept)).parts;
            if let Some(held) = lock_weak(parts[1]) {
                std::mem::forget(held);
                let mut now = [0; 2];
                own::<Bodies>(14)(world, &mut now, world, &mut parts, 0);
                *bodies = now;
                crate::release_shared(control);
            }
        }
        own::<Step>(N)(world, seconds, bodies, all)
    }
}

/// The test that this program is only for ends.
static TEST_ENDS: AtomicBool = AtomicBool::new(false);

pub(crate) fn test_ends() {
    TEST_ENDS.store(true, Relaxed);
}

/// `StepPhysics` steps for as long as its script says, which can be days, and Studio does nothing else
/// meanwhile. Nobody waits for the rest once the place closes or the test with this world ends.
/// A step can move between workers. A worker that skipped one part can next run a different test.
unsafe extern "C-unwind" fn scripted_steps(world: usize, by: f32, steps: u32, with: usize) {
    // SAFETY: Studio's own function and arguments. It has a way for no steps.
    unsafe {
        let cut = crate::plugins::shutting_down()
            || TEST_ENDS.load(Relaxed)
            || crate::luau::play_state() == renium_ipc::PlayState::Stopping
                && place_of(world) != crate::luau::edit_data_model();
        own::<unsafe extern "C-unwind" fn(usize, f32, u32, usize)>(44)(
            world,
            by,
            if cut { 0 } else { steps },
            with,
        )
    }
}

static VIEW_TOLD: [AtomicUsize; 1] = [AtomicUsize::new(0)];

/// Studio sets each view up in a task that has the view's place locked, and at its end the place on view
/// builds its panels anew. Once a test has just stopped that is another place, which has a task of its
/// own: both filled the same list, and the program ended. A place that this task has no lock of is left
/// to its own.
unsafe extern "C-unwind" fn view_told(views: usize, inside: u8) {
    // SAFETY: Studio's own function and arguments. The view of a place goes only with that place locked.
    unsafe {
        let views_of = *((views + 0x38) as *const usize);
        let place = *((views_of + 0x40) as *const usize);
        if place == 0 || !crate::headless::can_write(place) {
            return;
        }
        let view = *((views_of + 0x80) as *const usize);
        if view != 0 && *((view + 0x30) as *const usize) == place {
            type Told = unsafe extern "C-unwind" fn(usize, u8);
            std::mem::transmute::<usize, Told>(VIEW_TOLD[0].load(Relaxed))(views, inside);
        }
    }
}

static BODY_HEARD: [AtomicUsize; 1] = [AtomicUsize::new(0)];

/// What `StepPhysics` moved is told to the scripts a little later, from a list of bodies. The list
/// hears of each body that comes into the world or leaves it, and Studio does nothing with that.
unsafe extern "C-unwind" fn body_heard(list: usize, body: usize, at: usize, comes: u8) {
    type Heard = unsafe extern "C-unwind" fn(usize, usize, usize, u8);
    // SAFETY: as above. The list is a set of LLVM's kind behind its lock.
    unsafe {
        std::mem::transmute::<usize, Heard>(BODY_HEARD[0].load(Relaxed))(list, body, at, comes);
        if comes != 0 {
            return;
        }
        crate::unknown::with_lock_at(list + 0x28, || {
            let counts = (list + 0x38) as *mut [u32; 3];
            let [_, _, size] = *counts;
            if size != 0 {
                let places = *((list + 0x30) as *const *mut usize);
                let key = body as u32;
                let mut place = (((key >> 5) ^ key) >> 4) & (size - 1);
                for step in 1..=size {
                    let there = places.add(place as usize);
                    if *there == body {
                        *there = -0x2000isize as usize;
                        (*counts)[0] -= 1;
                        (*counts)[1] += 1;
                        break;
                    }
                    if *there == -0x1000isize as usize {
                        break;
                    }
                    place = (place + step) & (size - 1);
                }
            }
        });
    }
}

/// Who listens to what the Studios tell each other: the service, the number it gave them, the news it
/// is about, and the function to call, which is an object and what to call with it. Beside them the
/// last ones that left.
static LISTENERS: Mutex<[Vec<Listener>; 2]> = Mutex::new([const { Vec::new() }; 2]);
type Listener = ((usize, u32, String), [usize; 2]);

/// What ends a listener begins with service, number and news. Each news has numbers of its own.
unsafe fn listener(ends: *const usize) -> (usize, u32, String) {
    // SAFETY: as above.
    unsafe {
        let news = crate::signin::string_at(ends.add(2).cast());
        (*ends, *ends.add(1).cast(), news)
    }
}

/// Of a function that holds more than fits into it each copy is another one.
unsafe fn called(function: *const [usize; 4]) -> Option<[usize; 2]> {
    // SAFETY: as above. Behind three words is what to call, and two bits about them.
    let [object, _, _, calls] = unsafe { *function };
    (calls & 2 != 0).then_some([object, calls])
}

unsafe extern "C-unwind" fn listens(
    service: usize,
    ends: *const *const usize,
    to: usize,
    function: *const [usize; 4],
    later: u8,
) -> usize {
    type Listens = unsafe extern "C-unwind" fn(
        usize,
        *const *const usize,
        usize,
        *const [usize; 4],
        u8,
    ) -> usize;
    // SAFETY: as above. It lets go of the function.
    unsafe {
        let function_is = called(function);
        let done = own::<Listens>(22)(service, ends, to, function, later);
        if let Some(function) = function_is {
            LISTENERS.lock().unwrap()[0].push((listener(*ends), function));
        }
        done
    }
}

unsafe extern "C-unwind" fn listens_no_more(what: *const usize) {
    // SAFETY: as above.
    unsafe {
        let is = listener(what);
        {
            let [here, left] = &mut *LISTENERS.lock().unwrap();
            if let Some(at) = here.iter().position(|listener| listener.0 == is) {
                left.push(here.swap_remove(at));
                if left.len() > 64 {
                    left.remove(0);
                }
            }
        }
        own::<unsafe extern "C-unwind" fn(*const usize)>(23)(what)
    }
}

/// Studio calls a listener in a task of its own, soon after the news came. The object it is about can
/// have left and be gone by then: a server that is asked to end twice deletes in between what the
/// second time is told to.
unsafe extern "C-unwind" fn hears(task: *const [usize; 4]) -> usize {
    // SAFETY: as above. The task begins with a copy of the function.
    unsafe {
        let gone = called(task).is_some_and(|function| {
            let [here, left] = &*LISTENERS.lock().unwrap();
            let among = |all: &[Listener]| all.iter().any(|listener| listener.1 == function);
            among(left) && !among(here)
        });
        if gone {
            return 0;
        }
        own::<unsafe extern "C-unwind" fn(*const [usize; 4]) -> usize>(24)(task)
    }
}

type Joint = unsafe extern "C-unwind" fn(usize, usize);

/// Has the bodies on both sides of a joint list their joints anew.
unsafe fn list_joints(joint: usize) {
    // SAFETY: as above.
    unsafe { studio::<unsafe extern "C-unwind" fn(usize)>(0xb15130)(joint) }
}

/// A joint in the world gets another part, as the one inside a Humanoid does with each new root part.
/// Studio takes it out and puts it in again without a word to the bodies, whose lists the threads of
/// the physics go by. The old one still has the joint there when the Humanoid is freed.
unsafe extern "C-unwind" fn joint_leaves(world: usize, joint: usize) {
    // SAFETY: as above.
    unsafe {
        list_joints(joint);
        studio::<Joint>(0xa7c410)(world, joint)
    }
}

unsafe extern "C-unwind" fn joint_enters(world: usize, joint: usize) {
    // SAFETY: as above.
    unsafe {
        studio::<Joint>(0xa7c420)(world, joint);
        list_joints(joint)
    }
}

/// The handlers whose list is being gone through, and whether somebody asked for that meanwhile.
static AIR: Mutex<Vec<(usize, bool)>> = Mutex::new(Vec::new());

/// `AudioPlayer:Cancel` looks the number of a planned start or stop up in a table that marks its own
/// empty places with -1 and -2, and takes those for one that is planned. Studio's numbers start at 0.
unsafe extern "C-unwind" fn plan_cancelled(player: usize, number: *const (i64, bool)) -> bool {
    // SAFETY: as above. The number is there if the flag behind it is set.
    unsafe {
        !((*number).1 && (*number).0 < 0)
            && own::<unsafe extern "C-unwind" fn(usize, *const (i64, bool)) -> bool>(25)(
                player, number,
            )
    }
}

/// How many cells a box has, from its lowest and highest corner. `Terrain:ReplaceMaterial` refuses too
/// many. A box without width has none, but Studio still goes through its height and depth, which takes
/// years if a script's region reaches from something that is no number across the whole space.
unsafe extern "C-unwind" fn cells_of(cells: *const [i32; 6]) -> u64 {
    // SAFETY: Studio's own function and its own box.
    let (own, cells) = unsafe {
        let own: unsafe extern "C-unwind" fn(*const [i32; 6]) -> u64 =
            std::mem::transmute(CELLS.load(Acquire));
        (own(cells), *cells)
    };
    own.max(lines_of(cells))
}

fn lines_of(cells: [i32; 6]) -> u64 {
    let side = |k: usize| (i64::from(cells[k + 3]) - i64::from(cells[k])).max(1) as u64;
    side(0).saturating_mul(side(1)).saturating_mul(side(2))
}

static MATERIALS: OnceLock<(usize, usize, [usize; 12])> = OnceLock::new();

fn install_materials(
    base: usize,
    [at, n, first, second, images, calls @ ..]: [u32; 17],
    shift: usize,
) {
    if crate::fixed::known() {
        let _ = MATERIALS.set((
            0x2d8,
            0,
            [
                0x856410, 0x5676070, 0x812700, 0x2102d20, 0x33e5b70, 0x33e5c10, 0xa63d498,
                0xa61c4c8, 0x54c8970, 0x567bc10, 0x54bf720, 0x5676190,
            ]
            .map(crate::fixed::at),
        ));
        return; // install handles the entry and both calls.
    }
    if at == 0 {
        return;
    }
    let address = |rva: u32| base + rva as usize;
    let _ = MATERIALS.set((images as usize, shift, calls.map(address)));
    static RENEW: AtomicUsize = AtomicUsize::new(0);
    let show = place_shown as *const () as usize;
    let renew = asked_again as *const () as usize;
    // SAFETY: the preparer checked the change of place and both calls to the renewal marker.
    unsafe {
        crate::frame::detour(address(at), n as usize, show, &OWN[33]);
        for site in [first, second] {
            crate::frame::redirect_call(base, address(site), renew, &RENEW);
        }
    }
}

/// A view goes over to another place. Studio then cancels the textures that are still loading and
/// drops the packs of them that make up one material. The materials outlive the place, so after a test
/// that was stopped early the next ones never got these images, and a picture waited for the packs
/// for ever. Here the new place goes on with them.
unsafe extern "C-unwind" fn place_shown(textures: usize, place: *const [usize; 2]) -> usize {
    // SAFETY: Studio's own function and its own list, which it only empties here.
    unsafe {
        if (*place)[0] == 0 {
            keep_asked(textures);
        }
        let from = *((textures + 0x1620) as *const usize);
        let packs = (textures + 0x19d0) as *mut [usize; 3];
        let loading = std::mem::take(&mut *packs);
        let shown = own::<unsafe extern "C-unwind" fn(usize, *const [usize; 2]) -> usize>(33)(
            textures, place,
        );
        *packs = loading;
        if (*place)[0] != 0 {
            load_on(textures, from);
        }
        shown
    }
}

const LOADING: u8 = 1;
const RENEWED: u8 = 2;
const CANCELLED: u8 = 4;
/// The kind of an address that begins with rbxruntime.
const MADE: u16 = 14;

/// The number of each texture that was still loading, and the place it was for.
type Asked = HashMap<usize, (u32, usize)>;
/// One for each view's textures.
static ASKED: Mutex<BTreeMap<usize, Asked>> = Mutex::new(BTreeMap::new());

/// What has arrived waits in a queue until the texture with its number takes it in. A view that leaves
/// its place takes the numbers away right after this.
unsafe fn keep_asked(textures: usize) {
    let mut asked = ASKED.lock().unwrap();
    let before = asked.remove(&textures).unwrap_or_default();
    let now = asked.entry(textures).or_default();
    // SAFETY: Studio's own list, on the thread that has it.
    unsafe {
        let place = *((textures + 0x1620) as *const usize);
        each_texture(textures, |_, texture| {
            match *((texture + 0xa0) as *const u8) {
                LOADING | RENEWED => {
                    now.insert(texture, (*((texture + 0x1e0) as *const u32), place));
                }
                // by the place before
                CANCELLED => _ = before.get(&texture).map(|kept| now.insert(texture, *kept)),
                _ => {}
            }
        });
    }
}

/// The numbers of what has arrived and waits to be taken in.
unsafe fn arrived(textures: usize) -> HashSet<u32> {
    // SAFETY: Studio's own ring and its own lock, held for a moment as when it takes one out.
    unsafe {
        let of = |at: usize| *(at as *const usize);
        let ring = of(textures + 0x1670);
        let lock = &*((ring + 0x48) as *const AtomicU32);
        while lock.swap(1, Acquire) != 0 {
            std::thread::yield_now();
        }
        let [items, room, first, count] = [0x28, 0x30, 0x38, 0x40].map(|at| of(ring + at));
        let number = |n| *((items + (first + n) % room * 0x148 + 0xdc) as *const u32);
        let numbers = (0..count).map(number).filter(|&n| n != 0).collect();
        lock.store(0, Release);
        numbers
    }
}

/// Goes through a view's textures, each with the place in the list that holds it.
unsafe fn each_texture(textures: usize, mut see: impl FnMut(usize, usize)) {
    // SAFETY: Studio's own list, on the thread that has it.
    let of = |at: usize| unsafe { *(at as *const usize) };
    let end = of(textures + 0x248);
    let mut node = of(end);
    while node != end {
        see(node, of(node + 0x38));
        node = of(node);
    }
}

/// Whether materials are still loading. Studio's own count leaves those of the ground out.
pub unsafe fn materials_load(textures: usize) -> bool {
    // SAFETY: Studio's own list, on the thread that draws.
    let of = |at: usize| unsafe { *(at as *const usize) };
    MATERIALS.get().is_some_and(|(_, shift, _)| {
        (of(textures + 0x19d0)..of(textures + 0x19d8))
            .step_by(16)
            // SAFETY: the state of one of them.
            .any(|pack| {
                matches!(
                    unsafe { *(of(of(pack) + shift + 0x368) as *const u8) },
                    2 | 3
                )
            })
    })
}

/// Whether an image is still to get finer. Studio's packed materials come coarse first, and the update
/// after a frame asks for more of those that were large in it.
pub unsafe fn images_sharpen(textures: usize) -> bool {
    const LOADED: u8 = 5;
    let Some(&(_, _, [.., finer])) = MATERIALS.get() else {
        return false;
    };
    let mut found = false;
    // SAFETY: Studio's own list and question, on the thread that draws.
    unsafe {
        let finer: unsafe extern "C-unwind" fn(usize) -> bool = std::mem::transmute(finer);
        each_texture(textures, |_, texture| {
            found |= *((texture + 0xa0) as *const u8) == LOADED && finer(texture);
        });
    }
    found
}

/// Whether the ground has yet to take in images it asked for. They wait for its next step in a queue,
/// also when their material is already loaded.
pub unsafe fn ground_waits(terrain: usize) -> bool {
    // SAFETY: Studio's own object, on the thread that has it.
    MATERIALS.get().is_some_and(|(offset, ..)| unsafe {
        let images = *((terrain + offset) as *const usize);
        images != 0 && *((images + 0x88) as *const u32) != 0
    })
}

/// Loads what was cancelled or dropped, the way Studio starts a pack and asks for a texture again.
unsafe fn load_on(textures: usize, from: usize) {
    type Asks = unsafe extern "C-unwind" fn(usize, *mut [usize; 12]);
    type Loads = unsafe extern "C-unwind" fn(usize, *const usize, *const [usize; 12], *const f64);
    let &(_, shift, [reset, query, free, jobs, lock, unlock, pack @ ..]) = MATERIALS.get().unwrap();
    let [ground_kind, map_kind, request, retry, load, _] = pack;
    // SAFETY: Studio's own functions on its own textures, packs and lists, on the thread that has them.
    unsafe {
        let of = |at: usize| *(at as *const usize);
        let state = |texture: usize| (texture + 0xa0) as *mut u8;
        let let_go = |held: *mut [usize; 2]| {
            let reset: unsafe extern "C-unwind" fn(*mut [usize; 2], *mut [usize; 2]) =
                std::mem::transmute(reset);
            reset(held, &mut [0; 2])
        };
        let ask = |texture: usize, how: &dyn Fn(*const [usize; 12])| {
            let mut asked = [0; 12];
            std::mem::transmute::<usize, Asks>(query)(texture, &mut asked);
            how(&asked);
            let free: unsafe extern "C-unwind" fn(*mut [usize; 12]) = std::mem::transmute(free);
            free(&mut asked);
        };
        // A map that is on its way finds its texture by the number, which a cancelled one has lost.
        let wait = |texture: usize, number: u32| {
            *((texture + 0x1e0) as *mut u32) = number;
            asked_again(texture + 0x10);
            ask(texture, &|asked| {
                let request: unsafe extern "C-unwind" fn(usize, usize, *const [usize; 12]) =
                    std::mem::transmute(request);
                request(textures, texture, asked)
            });
        };
        // Whoever asks for the same maps shares one job of putting them together, also one that waits for
        // the images of a closed place for ever. The list is only for that: a job ends without it.
        let jobs: unsafe extern "C-unwind" fn() -> usize = std::mem::transmute(jobs);
        let shared = of(jobs());
        if shared != 0 {
            let call = |at| {
                std::mem::transmute::<usize, unsafe extern "C-unwind" fn(usize)>(at)(shared + 0x28)
            };
            call(lock);
            let [from, to] = [0x10, 0x18].map(|at| of(shared + at));
            let jobs = (from..to).step_by(16);
            let jobs: Vec<_> = jobs.map(|at| *(at as *const [usize; 2])).collect();
            *((shared + 0x18) as *mut usize) = from;
            call(unlock);
            jobs.into_iter().for_each(|mut job| let_go(&mut job));
        }
        let place = of(textures + 0x1620);
        // An image that a script made is in one place only. Any other waits for it for ever.
        let elsewhere = |name: usize, of: usize| *(name as *const u16) & 0xf == MADE && of != place;
        for at in (of(textures + 0x19d0)..of(textures + 0x19d8)).step_by(16) {
            let pack = of(at);
            let fields = pack + shift;
            let step = of(fields + 0x368) as *mut [u8; 9];
            if matches!((*step)[0], 1 | 6) {
                continue; // over
            }
            if elsewhere(pack + 0x10, from) {
                (*step)[0] = 6;
                continue;
            }
            let gets = of(fields + 0x310);
            let kind = of(fields + 0x328) & !7;
            if kind == ground_kind {
                // The ground of a place, which asks again when it is shown again, or is gone.
                let ground = of(of(gets + 8) + 8);
                if ground == 0 || (*((ground + 8) as *const AtomicU32)).load(Acquire) == 0 {
                    (*step)[0] = 6;
                    continue;
                }
            }
            // What gets a material's maps has the numbers too.
            let maps = *((fields + 0x1f4) as *const u32);
            for map in (0..4).filter(|map| kind == map_kind && maps >> map & 1 != 0) {
                let texture = of(gets + 0x180 + map * 16).wrapping_sub(0x10);
                if texture != 0usize.wrapping_sub(0x10) && *state(texture) == CANCELLED {
                    wait(texture, *((gets + 0x1c0 + map * 4) as *const u32));
                }
            }
            for made in [0x330, 0x340] {
                let_go((fields + made) as *mut [usize; 2]);
            }
            *((fields + 0x1fc) as *mut u32) = 0; // tries
            *((fields + 0x360) as *mut f64) = 0.; // when to try again
            (*step)[0] = 2;
            (*step)[8] = 0;
            let retry: unsafe extern "C-unwind" fn(usize, usize, f32) = std::mem::transmute(retry);
            retry(
                pack,
                of(textures + 0x1618),
                63., // as Studio's own second try
            );
        }
        let arrived = arrived(textures);
        let all = ASKED.lock().unwrap();
        each_texture(textures, |node, texture| {
            if *state(texture) != CANCELLED {
                return;
            }
            *((texture + 0x185) as *mut u8) &= 0xf; // tries, also for who asks for it later
            if let Some(&(number, of)) = all.get(&textures).and_then(|asked| asked.get(&texture)) {
                if arrived.contains(&number) {
                    return wait(texture, number);
                }
                if elsewhere(texture + 0xa8, of) {
                    return;
                }
            }
            if (*((of(node + 0x40) + 8) as *const AtomicU32)).load(Acquire) > 1 {
                ask(texture, &|asked| {
                    std::mem::transmute::<usize, Loads>(load)(
                        textures,
                        (node + 0x38) as _,
                        asked,
                        &0.,
                    );
                    asked_again(texture + 0x10);
                });
            }
        });
    }
}

/// Studio takes an image that is asked for again as one that is only renewed. A label then shows what
/// there is and never looks again, and for one that was cancelled before it came that is nothing.
unsafe extern "C-unwind" fn asked_again(shown: usize) {
    const NOTHING_THERE: u8 = 0xf;
    // SAFETY: a texture of Studio's, on the thread that has them.
    unsafe {
        let nothing = *((shown + 0x173) as *const u8) >> 4 == NOTHING_THERE;
        *((shown + 0x90) as *mut u8) = if nothing { 1 } else { 2 };
    }
}

/// `ScriptDebuggerService:Pause` in a plugin's first step comes before the place has a debugger. The
/// functions beside it look for that and say so.
unsafe extern "C-unwind" fn debugger_pauses(
    debugger: usize,
    done: usize,
    what: usize,
    kind: usize,
) -> usize {
    type Pauses = unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize;
    // SAFETY: Studio's own function and arguments, while a script runs.
    unsafe {
        if debugger == 0 {
            fail(c"ScriptDebuggerService was never initialized");
        }
        studio::<Pauses>(0x46ff630)(debugger, done, what, kind)
    }
}

/// A place that closes takes its debugger's connection away while another thread may still be about to
/// send something on it. One that closed as soon as it was open, such as an empty file, ended Studio.
/// Nobody hears it any more by then.
unsafe extern "C-unwind" fn debugger_told(connection: usize, what: usize, to: usize) {
    if connection != 0 {
        // SAFETY: Studio's own function and arguments.
        unsafe {
            studio::<unsafe extern "C-unwind" fn(usize, usize, usize)>(0x942bcd0)(
                connection, what, to,
            )
        }
    }
}

/// What a method under way will tell its end, held weakly, until its script sleeps.
struct Awaited {
    /// The method can go on on another thread. The one it began on runs other scripts by then, and an
    /// error of theirs is none of the method's.
    fiber: usize,
    /// Where on the stack the method has it.
    at: usize,
    answer: [usize; 2],
}

static ANSWERS: Mutex<Vec<Awaited>> = Mutex::new(Vec::new());

/// Before each method that a script waits for Studio makes what is told of its end.
unsafe extern "C-unwind" fn answer_made(
    answer: *mut [usize; 2],
    thread: usize,
    scripts: usize,
    place: usize,
    spare: usize,
) -> usize {
    type Makes = unsafe extern "C-unwind" fn(*mut [usize; 2], usize, usize, usize, usize) -> usize;
    // SAFETY: Studio's own function and arguments. What it made is there.
    unsafe {
        let made = own::<Makes>(59)(answer, thread, scripts, place, spare);
        hold_weak((*answer)[1]);
        ANSWERS.lock().unwrap().push(Awaited {
            fiber: fiber(),
            at: answer as usize,
            answer: *answer,
        });
        made
    }
}

/// The method did not fail: its script sleeps, or it goes on with what is there already.
unsafe extern "C-unwind" fn script_sleeps(
    thread: usize,
    answer: *mut [usize; 2],
    scripts: usize,
    place: usize,
    spare: usize,
) -> i32 {
    type Sleeps = unsafe extern "C-unwind" fn(usize, *mut [usize; 2], usize, usize, usize) -> i32;
    // SAFETY: as above.
    unsafe {
        let asked = *answer;
        let given = own::<Sleeps>(60)(thread, answer, scripts, place, spare);
        if let Some([_, count]) = awaited_last(|a| a.answer == asked) {
            release_weak(count);
        }
        given
    }
}

/// Takes the last of this fiber's methods under way that is one of these out of the list.
fn awaited_last(which: impl Fn(&Awaited) -> bool) -> Option<[usize; 2]> {
    let fiber = fiber();
    let mut all = ANSWERS.lock().unwrap();
    let at = all.iter().rposition(|a| a.fiber == fiber && which(a))?;
    Some(all.remove(at).answer)
}

/// Studio times how long the textures of a player's character take. It counts a beginning and an end
/// only while the player has that character. One that got it in between has an end without a beginning,
/// whose time Studio would read from an empty list for its report.
unsafe extern "C-unwind" fn look_done(
    times: usize,
    humanoid: usize,
    at: f64,
    files: usize,
) -> bool {
    type Done = unsafe extern "C-unwind" fn(usize, usize, f64, usize) -> bool;
    // SAFETY: Studio's own function and arguments, and the two lists in the Humanoid.
    unsafe {
        let count = |list: usize| {
            let [from, to] = *((humanoid + list) as *const [usize; 2]);
            to - from
        };
        let start = fixed::field(0x5fdad90, 0xcc8) + 8;
        count(start) > count(start + 24) && own::<Done>(62)(times, humanoid, at, files)
    }
}

/// Studio's list of copied scripts, one for each open place, has itself told of each new DataModel and
/// of the copies in it, and nobody takes that back when the place closes. Studio then took the lock of a
/// deleted list: whatever is in that memory by then, and perhaps for good. Now what is left of it stays,
/// marked with a zero, and nothing is written into one with that mark.
unsafe extern "C-unwind" fn copies_end(list: usize, flags: usize) -> usize {
    type End = unsafe extern "C-unwind" fn(usize, usize) -> usize;
    // SAFETY: Studio's own destructor, which has no use for the virtual table in the first word. Without
    // the lowest bit it doesn't free the object itself.
    unsafe {
        (*(list as *const AtomicUsize)).store(0, Release);
        own::<End>(64)(list, flags & !1)
    }
}

/// Does the place of this list of copied scripts still exist?
unsafe fn copies_kept(list: usize) -> bool {
    // SAFETY: the first word of the list, which is never freed.
    unsafe { (*(list as *const AtomicUsize)).load(Acquire) != 0 }
}

unsafe extern "C-unwind" fn copies_in(list: usize, model: u32, scripts: usize) -> usize {
    type In = unsafe extern "C-unwind" fn(usize, u32, usize) -> usize;
    // SAFETY: Studio's own function and arguments. Nobody uses its result.
    unsafe {
        if copies_kept(list) {
            own::<In>(65)(list, model, scripts)
        } else {
            0
        }
    }
}

unsafe extern "C-unwind" fn script_copied(to: *const usize, from: usize, copy: usize) {
    // SAFETY: Studio's own function and arguments, the first a list and the number of its DataModel.
    unsafe {
        if copies_kept(*to) {
            own::<unsafe extern "C-unwind" fn(*const usize, usize, usize)>(66)(to, from, copy);
        }
    }
}

unsafe extern "C-unwind" fn copy_gone(to: *const usize, script: usize) {
    // SAFETY: as above.
    unsafe {
        if copies_kept(*to) {
            own::<unsafe extern "C-unwind" fn(*const usize, usize)>(67)(to, script);
        }
    }
}

/// The open place went to another one on Roblox. With Team Create on there, or when Roblox doesn't say
/// whether it is, Studio closes what is open and opens that place, and all later edits go there. An
/// agent goes on with what it opened, so that stays, as Studio lets it without Team Create.
unsafe extern "C-unwind" fn sent_elsewhere(place: usize, team: u8) -> usize {
    let team = if crate::luau::stays() { 0 } else { team };
    // SAFETY: Studio's own function and arguments.
    unsafe { own::<unsafe extern "C-unwind" fn(usize, u8) -> usize>(68)(place, team) }
}

/// Roblox keeps the mesh of a published union, and what fetches it belongs to the place. A union that an
/// undo has just taken out has none. Studio asks all the same unless its flag
/// `PartOperationGetMeshUsingDatamodelParameter` is on, and closed. Now there is no mesh, as with the flag.
unsafe extern "C-unwind" fn union_mesh(
    fetcher: usize,
    mesh: *mut [usize; 2],
    asset: usize,
    kind: usize,
    wait: u8,
) -> *mut [usize; 2] {
    type Fetch =
        unsafe extern "C-unwind" fn(usize, *mut [usize; 2], usize, usize, u8) -> *mut [usize; 2];
    // SAFETY: Studio's own function and arguments. It writes a shared pointer, which may be empty.
    unsafe {
        if fetcher == 0 {
            mesh.write([0; 2]);
            return mesh;
        }
        own::<Fetch>(63)(fetcher, mesh, asset, kind, wait)
    }
}

/// All errors in scripts end here. A method that a script waits for can fail when it has already put
/// away whom to tell of its end, as `RunAsync` of a copy of the TestService does. Who tells it is held
/// back until the script sleeps, which it never does then, and Studio stood still for good.
unsafe extern "C-unwind" fn errors_end(thread: usize, run: usize, with: usize) -> i32 {
    type Runs = unsafe extern "C-unwind" fn(usize, usize, usize) -> i32;
    // SAFETY: Studio's own function and arguments.
    let status = unsafe { own::<Runs>(61)(thread, run, with) };
    if status == 0 {
        return status;
    }
    // The methods that were called from here have ended. Those further up the stack have not.
    let here = &raw const status as usize;
    while let Some([answer, count]) = awaited_last(|a| a.at < here) {
        // SAFETY: a weak reference that `answer_made` took.
        unsafe {
            if let Some(_there) = lock_weak(count) {
                nobody_waits(answer);
            }
            release_weak(count);
        }
    }
    status
}

/// Let through who tells the end, as when the script is gone by then.
///
/// # Safety
/// `answer` is what a method that failed on this fiber was given.
unsafe fn nobody_waits(answer: usize) {
    /// What Studio has for a sleeping script that is gone. Its uses never come down to none.
    static GONE: [AtomicUsize; 4] = [
        AtomicUsize::new(0),
        AtomicUsize::new(1 << 30),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
    ];
    // SAFETY: nobody else reads these before the last line.
    unsafe {
        let sleeps = &*((answer + 0x40) as *const AtomicU8);
        if sleeps.load(Acquire) != 0 {
            return;
        }
        let at = |field: usize| (answer + field) as *mut usize;
        if *at(0) == 0 {
            GONE[1].fetch_add(1, Relaxed);
            *at(0) = GONE.as_ptr() as usize;
        }
        *at(8) = 0;
        let scripts = at(0x10).replace(0);
        if scripts != 0 {
            release_weak(scripts);
        }
        *at(0x28) = 0;
        sleeps.store(1, Release);
    }
}

thread_local! {
    /// While a place goes into a file: whether one of its uploads is still on its way.
    static TO_FILE: Cell<Option<bool>> = const { Cell::new(None) };
}
/// An MSVC `std::string`.
type Text = [usize; 4];
type ReadText = unsafe extern "C-unwind" fn(usize) -> *const Text;
type AddKey = unsafe extern "C-unwind" fn(usize, *const [Text; 2], *const [Text; 2]);
static KEY_DATA: OnceLock<(ReadText, AddKey)> = OnceLock::new();
static END_UPLOAD: AtomicUsize = AtomicUsize::new(0);
static FORGET_UPLOADS: AtomicUsize = AtomicUsize::new(0);

/// Before a place that Roblox knows goes into a file, recovery copies too, Studio uploads its new
/// unions, and the place stood still until Roblox had taken or refused each. Now the uploads go on
/// beside it: the file has the union itself, as after a refusal, and the next save the link.
unsafe extern "C-unwind" fn uploads_before_file(task: usize, place: usize) {
    struct Ended;
    impl Drop for Ended {
        fn drop(&mut self) {
            TO_FILE.set(None);
        }
    }
    TO_FILE.set(Some(false));
    let _ended = Ended;
    // SAFETY: Studio's own function and arguments.
    unsafe { own::<unsafe extern "C-unwind" fn(usize, usize)>(38)(task, place) }
}

/// Waits for an object's uploads and gives it their links. False: there are none.
unsafe extern "C-unwind" fn upload_ends(publisher: usize, one: usize) -> bool {
    // SAFETY: Studio's own function. Its object has a list of what each upload is of and its result.
    unsafe {
        if TO_FILE.get().is_some() {
            let end = *((one + 8) as *const usize);
            let mut at = *(end as *const usize);
            while at != end {
                let result = *((at + 0x30) as *const usize);
                if result != 0 && (*((result + 0x80) as *const AtomicU8)).load(Acquire) == 0 {
                    TO_FILE.set(Some(true));
                    return false;
                }
                at = *(at as *const usize);
            }
        }
        type End = unsafe extern "C-unwind" fn(usize, usize) -> bool;
        std::mem::transmute::<usize, End>(END_UPLOAD.load(Acquire))(publisher, one)
    }
}

/// The next save finds the upload of a union by a key from its two pieces of data. Studio gives none
/// to a union without one of them, whose upload each save would then start again.
unsafe extern "C-unwind" fn upload_key(union: usize, keys: usize) -> usize {
    // SAFETY: Studio's own functions, and a list of pairs of strings that it copies. Both of ours
    // are short enough to stand in place.
    unsafe {
        let given = own::<unsafe extern "C-unwind" fn(usize, usize) -> usize>(39)(union, keys);
        if TO_FILE.get().is_some() && *((keys + 0x10) as *const usize) == 0 {
            let &(read, add) = KEY_DATA.get().unwrap();
            let mut hash = DefaultHasher::new();
            for data in [0x30, 0x20] {
                let text = read(union - data);
                let [at, _, len, room] = *text;
                let at = if room > 15 { at } else { text as usize };
                std::slice::from_raw_parts(at as *const u8, len).hash(&mut hash);
            }
            let short = |text: &str| {
                let mut whole = [0, 0, text.len(), 15];
                text.as_ptr()
                    .copy_to_nonoverlapping(whole.as_mut_ptr().cast(), text.len());
                whole
            };
            let key = format!("{:015x}", hash.finish() >> 4);
            let pair: *const [Text; 2] = &[short("csgPublish"), short(&key)];
            add(keys, pair, pair.add(1));
        }
        given
    }
}

/// After an upload without a link Studio forgets all of the place's, and starts each anew at the
/// next save. Those on their way it finds again then.
unsafe extern "C-unwind" fn uploads_forgotten(publisher: usize, whose: usize, how: u32) {
    if TO_FILE.get() != Some(true) {
        // SAFETY: Studio's own function and arguments.
        unsafe {
            type Forget = unsafe extern "C-unwind" fn(usize, usize, u32);
            std::mem::transmute::<usize, Forget>(FORGET_UPLOADS.load(Acquire))(
                publisher, whose, how,
            )
        }
    }
}

/// A script asks for a way between two points. Studio refuses more than 3000 studs, but not a distance
/// that is no number, as when one height isn't, and then builds its map of every square between the two,
/// with the place locked and until the memory is full. Where they are few enough it finds no way in the
/// end, without an error, and so it does at once from a point at no place to itself.
unsafe extern "C-unwind" fn way_asked(
    finder: usize,
    mut from: *const [f32; 3],
    mut to: *const [f32; 3],
    found: usize,
    failed: usize,
) {
    type Ask = unsafe extern "C-unwind" fn(usize, *const [f32; 3], *const [f32; 3], usize, usize);
    // SAFETY: Studio's own function, points and callbacks.
    unsafe {
        let far = (0..3).map(|k| ((*to)[k] - (*from)[k]).powi(2)).sum::<f32>();
        let near = far.is_nan() || far.sqrt() <= 3000.;
        if near && squares_apart(&*from, &*to) > 3000 / 64 + 2 {
            (from, to) = (&[f32::INFINITY; 3], &[f32::INFINITY; 3]);
        }
        std::mem::transmute::<usize, Ask>(ASK_WAY.load(Acquire))(finder, from, to, found, failed)
    }
}

/// A script gives a `PathfindingLink` another label or direction, and Studio changes the link in its map
/// of ways. A link that has only just come into the place isn't in that map yet when `DescendantAdded`
/// tells of it, and Studio ended over that. It is put there right afterwards, as it is then.
unsafe extern "C-unwind" fn link_changes(link: usize) {
    // SAFETY: Studio's own function and link, whose place in the map is empty until it is put there.
    unsafe {
        if *((link + fixed::field(0x170fa90, 0xf0)) as *const usize) != 0 {
            own::<unsafe extern "C-unwind" fn(usize)>(69)(link)
        }
    }
}

/// How far apart the squares of two points are along the longer side. Studio counts them in 16 bits,
/// and gives one without a number the first.
fn squares_apart(from: &[f32; 3], to: &[f32; 3]) -> u16 {
    let square = |at: f32| {
        let at = (at / 64.).floor();
        if at.abs() < 2f32.powi(31) {
            at as i32 as i16
        } else {
            0
        }
    };
    let along = |axis: usize| square(from[axis]).abs_diff(square(to[axis]));
    along(0).max(along(2))
}

/// Reads the names of a `MarkerCurve` from its data. In the older of its two forms they stand one behind
/// the other up to a line's end. Without one, Studio reads its last byte for ever, and if that is 0, each
/// time is one more name, until the memory is full. Cut short, the same data is damaged to Studio too.
unsafe extern "C-unwind" fn marker_names(
    names: usize,
    data: *const [usize; 4],
    from: usize,
) -> usize {
    // SAFETY: Studio's own function and its own `std::string`, whose text is in place up to 15 bytes.
    // It is only read, so the copy may name the same bytes.
    unsafe {
        let mut text = *data;
        let [at, _, len, room] = text;
        let at = if room > 15 {
            at as _
        } else {
            data.cast::<u8>()
        };
        if !names_end(std::slice::from_raw_parts(at, len)) {
            text[2] = 4;
        }
        let read: unsafe extern "C-unwind" fn(usize, *const [usize; 4], usize) -> usize =
            std::mem::transmute(READ_NAMES.load(Acquire));
        read(names, &text, from)
    }
}

/// Whether Studio comes to an end with these names: a form, their length together, then the names, each
/// up to a 0 or, for the last one, a line's end. After 65 bytes without either it stops as well.
fn names_end(data: &[u8]) -> bool {
    let word = |at: usize| Some(u32::from_le_bytes(*data.get(at..)?.first_chunk()?));
    if word(0) != Some(0) || word(4).is_none_or(|len| len < 2) {
        return true;
    }
    let mut rest = &data[8..];
    while let Some(end) = rest.iter().take(65).position(|b| matches!(b, 0 | b'\n')) {
        if rest[end] != 0 {
            return true;
        }
        rest = &rest[end + 1..];
    }
    !rest.is_empty()
}

#[test]
fn a_marker_curves_names_need_an_end() {
    let old = |names: &[u8]| [&[0; 4], &[9, 0, 0, 0], names].concat();
    assert!(names_end(&old(b"one\0two\n")));
    assert!(names_end(&old(b"one\0\0\n")));
    assert!(names_end(&old(b"one\0two")));
    assert!(names_end(&old(&[b'a'; 80])));
    assert!(!names_end(&old(b"one\0two\0")));
    assert!(!names_end(&old(b"")));
    // The newer form counts its names, and no names or none but an empty one have no end to look for.
    assert!(names_end(b"\x01\0\0\0\x02\0\0\0one\0two\0"));
    assert!(names_end(&[0; 8]) && names_end(&[0; 7]) && names_end(&[]));
}

#[test]
fn a_box_without_width_still_has_its_height_and_depth() {
    assert_eq!(lines_of([0, 0, 0, 2, 3, 4]), 24);
    assert_eq!(lines_of([5, 5, 5, 5, 5, 5]), 1);
    assert_eq!(lines_of([5, 0, 0, 5, 10, 20]), 200);
    assert_eq!(lines_of([i32::MIN; 6]), 1);
    let all = [i32::MIN, i32::MIN, i32::MIN, i32::MIN, i32::MAX, i32::MAX];
    assert_eq!(lines_of(all), u64::from(u32::MAX).pow(2));
}

#[test]
fn squares_of_points_are_counted_like_studio() {
    let none = f32::NAN;
    assert_eq!(squares_apart(&[63.9, 0., 0.], &[3063.9, 0., 0.]), 47);
    assert_eq!(squares_apart(&[0., 5., -1.], &[40., none, 1.]), 1);
    assert_eq!(squares_apart(&[none; 3], &[70., 0., 0.]), 1);
    assert_eq!(squares_apart(&[0.; 3], &[1e6, none, 0.]), 15625);
    assert_eq!(squares_apart(&[0., 0., none], &[0., 0., -2e4]), 313);
    assert_eq!(
        squares_apart(&[2097151., 0., 0.], &[2097153., 0., 0.]),
        65535
    );
    assert_eq!(squares_apart(&[f32::INFINITY; 3], &[-1e30; 3]), 0);
}

/// Studio works out how air flows around the parts on a list, and asks for that whenever a part
/// becomes the only one there. The last run can still be at work then, or wait for the list, and each
/// takes a part without a look whether the other left one. So only one goes through a list at a time.
/// The field is how many are on the list.
unsafe extern "C-unwind" fn air_worked_out(handler: usize) {
    in_turn(handler, || {
        // SAFETY: as above.
        unsafe {
            if (*((handler + fixed::field(0x2216d70, 0x3d0)) as *const AtomicUsize)).load(Acquire)
                != 0
            {
                own::<unsafe extern "C-unwind" fn(usize)>(20)(handler)
            }
        }
    });
}

/// The bodies of the parts that a game bound with `BindToCollisionSummaries`, and by body the parts that
/// touch one of these.
#[derive(Default)]
struct Touching {
    bound: HashSet<usize>,
    held: HashMap<usize, Option<Strong>>,
}

/// These of each world, from [`parts_fall`] to [`touches_told`].
static TOUCHING: Mutex<Vec<(usize, Touching)>> = Mutex::new(Vec::new());

/// At the end of a step Studio tells what touches a bound part, from the solver's notes, which have
/// only addresses of bodies. This comes before: it destroys what fell into the void, with whatever the
/// game does at that. A part that fell off a bound one was freed when Studio told of it.
unsafe extern "C-unwind" fn parts_fall(world: usize) {
    type Walk = unsafe extern "C-unwind" fn(usize, *const (usize, *mut Touching));
    // SAFETY: Studio's own functions and arguments. Its bindings are 0x58 bytes and begin with the body.
    unsafe {
        let bindings = *((world + fixed::field(0x516fa10, 0x1490)) as *const usize);
        if bindings != 0 {
            let [first, end] = *((bindings + 8) as *const [usize; 2]);
            if first != end {
                let bodies = (first..end).step_by(0x58).map(|at| *(at as *const usize));
                let mut touching = Touching {
                    bound: bodies.collect(),
                    ..Default::default()
                };
                let space = *((world + fixed::field(0x516fa10, 0x450)) as *const usize);
                studio::<Walk>(0xa77930)(space, &(touches as *const () as usize, &mut touching));
                TOUCHING.lock().unwrap().push((world, touching));
            }
        }
        own::<unsafe extern "C-unwind" fn(usize)>(36)(world)
    }
}

/// One note of the solver's: the second and the third word are the bodies.
unsafe extern "C-unwind" fn touches(touching: &mut Touching, note: &[usize; 8]) {
    let bodies = [note[1], note[2]];
    if bodies.iter().any(|body| touching.bound.contains(body)) {
        for body in bodies {
            // SAFETY: the solver just had it. It has the address of its part, which is an Instance.
            touching.held.entry(body).or_insert_with(|| unsafe {
                let part = *((body + 0x220) as *const usize);
                (part != 0).then(|| lock_weak(count_of(part))).flatten()
            });
        }
    }
}

unsafe extern "C-unwind" fn touches_told(world: usize) {
    // SAFETY: Studio's own function and arguments.
    unsafe { own::<unsafe extern "C-unwind" fn(usize)>(37)(world) }
    let mut touching = TOUCHING.lock().unwrap();
    let over: Vec<_> = touching.extract_if(.., |of| of.0 == world).collect();
    // A part that goes now can be the last of a model with bound ones.
    drop(touching);
    drop(over);
}

#[test]
fn only_what_touches_a_bound_part_is_held() {
    // What counts the holders of a part, the parts, and their bodies.
    let counts = [const { [AtomicUsize::new(0), AtomicUsize::new(1)] }; 3];
    let parts = (counts.each_ref()).map(|count| [0, 0, count.as_ptr() as usize]);
    let bodies = parts.each_ref().map(|part| {
        let mut body = [0; 0x45];
        body[0x44] = part.as_ptr() as usize;
        body
    });
    let [bound, on_it, apart] = bodies.each_ref().map(|body| body.as_ptr() as usize);
    let mut touching = Touching {
        bound: [bound].into(),
        ..Default::default()
    };
    for [a, b] in [[apart, on_it], [on_it, bound], [bound, on_it]] {
        // SAFETY: as Studio calls it.
        unsafe { touches(&mut touching, &[0, a, b, 0, 0, 0, 0, 0]) }
    }
    let holders = || counts.each_ref().map(|count| count[1].load(Relaxed));
    assert_eq!(holders(), [2, 2, 1]);
    drop(touching);
    assert_eq!(holders(), [1; 3]);
}

/// The job of a `SweepPartAsync`. It joins each position with the next up to "their number less one",
/// which has no end for an empty list, and reads on outside it.
unsafe extern "C-unwind" fn part_swept(job: usize) {
    /// "CSG: Result is empty"
    const EMPTY: i32 = -3;
    // SAFETY: Studio's own functions and arguments. The job has its positions, and who waits for it.
    unsafe {
        let [first, end] = *((job + 0x60) as *const [usize; 2]);
        if first == end {
            let error: unsafe extern "C-unwind" fn(usize, i32) =
                std::mem::transmute(SWEEP_ERROR.load(Relaxed));
            error(job + 0x90, EMPTY)
        } else {
            own::<unsafe extern "C-unwind" fn(usize)>(40)(job)
        }
    }
}

/// For a precise collision shape Studio lays a grid over a mesh, which it first brings to one size. A
/// mesh that has no size at all, or an endless one, ends Studio there. It has an error for a shape
/// that did not come about.
unsafe extern "C-unwind" fn shape_worked_out(done: *mut bool, mesh: *const usize, shape: usize) {
    // SAFETY: Studio's own function and arguments. The mesh begins with its corners, their triangles
    // and the number of each.
    unsafe {
        let corners = *mesh.add(2);
        if corners != 0 && has_size(std::slice::from_raw_parts(*mesh as *const _, corners)) {
            own::<unsafe extern "C-unwind" fn(*mut bool, *const usize, usize)>(42)(
                done, mesh, shape,
            );
        } else {
            done.write(false);
        }
    }
}

fn has_size(corners: &[[f32; 3]]) -> bool {
    let sides = [0, 1, 2].map(|side| {
        let along = corners.iter().map(|corner| corner[side]);
        let low = along.clone().fold(f32::INFINITY, f32::min);
        let high = along.fold(f32::NEG_INFINITY, f32::max);
        ((low + high).is_finite(), high - low)
    });
    // Studio divides by the longest.
    sides.iter().all(|&(there, long)| there && long < 1e30) && sides.iter().any(|s| s.1 > 1e-30)
}

#[test]
fn a_shape_needs_a_mesh_with_a_size() {
    let flat = |side: f32| [[0.; 3], [side, 0., 0.], [side, side, 0.]];
    assert!([1e-6, 1., -9e9].iter().all(|&side| has_size(&flat(side))));
    for side in [0., 1e-42, f32::MAX, f32::INFINITY, f32::NAN] {
        assert!(!has_size(&flat(side)), "{side}");
    }
    assert!(!has_size(&[[5.; 3]; 4]));
}

thread_local! {
    /// The objects of the [`pose_of`] under way.
    static POSES: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// Where a part or a bone is by the joints that move it. Studio asks the same of what each joint hangs
/// from, so joints in a ring under an `IKControl` have no end. An object that is asked about while its
/// own answer is on its way gets the one of an object that is gone, and so does one at the end of a
/// chain that the stack is too small for.
unsafe extern "C-unwind" fn pose_of(asked: usize, pose: *mut [f32; 12]) -> *mut [f32; 12] {
    struct Under;
    impl Drop for Under {
        fn drop(&mut self) {
            POSES.with_borrow_mut(Vec::pop);
        }
    }
    // SAFETY: Studio's own function and arguments. The object, which the question holds weakly, is only
    // compared. The pose is a `CFrame` to be filled in.
    unsafe {
        let object = *((asked + 0x38) as *const usize);
        let ring = POSES.with_borrow_mut(|under| {
            let ring = under.contains(&object) || !under.is_empty() && stack_left() < 0x10000;
            under.push(object);
            ring
        });
        let _under = Under;
        if ring {
            pose.write([1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.]);
            pose
        } else {
            own::<unsafe extern "C-unwind" fn(usize, *mut [f32; 12]) -> *mut [f32; 12]>(41)(
                asked, pose,
            )
        }
    }
}

/// The part that an attachment of an `AnimationConstraint` belongs to. An `IKControl` looks for the
/// limits of such a joint and has a way for one without a part, but not for one without an attachment.
unsafe extern "C-unwind" fn part_of(attachment: usize) -> usize {
    if attachment == 0 {
        return 0;
    }
    // SAFETY: Studio's own function and argument.
    unsafe {
        let part: unsafe extern "C-unwind" fn(usize) -> usize =
            std::mem::transmute(ATTACHMENT_PART.load(Relaxed));
        part(attachment)
    }
}

// Only attaching the service to the place takes a snapshot and keeps all edits.
// Its empty list and enabled flag are enough for recording ids and events.
// A plugin may cancel its edit before Luau ever receives OnRecordingStarted in a place with deferred
// events, so the snapshot is there when a recording starts. For 200,000 objects that takes half a second
// and 300 to 400 MB. It serves the recordings that follow at once, too, until none has come for `KEEP_SNAPSHOT`.
const KEEP_SNAPSHOT: u64 = 2_000;
/// When a plugin's recording last began or ended with a snapshot of ours, or 0 without one.
static SNAPSHOT: AtomicU64 = AtomicU64::new(0);
static HISTORY_SWITCHED: AtomicUsize = AtomicUsize::new(0);
static CLEAR_HISTORY: AtomicUsize = AtomicUsize::new(0);
static EDIT_HISTORY: AtomicUsize = AtomicUsize::new(0);
static SET_HISTORY: AtomicUsize = AtomicUsize::new(0);
static BEGIN_RECORDING: AtomicUsize = AtomicUsize::new(0);
static END_RECORDING: AtomicUsize = AtomicUsize::new(0);
static RECORDINGS: AtomicUsize = AtomicUsize::new(0);
static NOTE_PARTS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C-unwind" fn empty_history(history: usize, _enable: bool) {
    // SAFETY: prep checked the enabled byte, the calls and the service's own Clear.
    unsafe {
        // Studio enables it again after a test.
        if SNAPSHOT.load(Relaxed) != 0 && EDIT_HISTORY.load(Relaxed) == history {
            enable_history(history, false);
        }
        EDIT_HISTORY.store(history, Relaxed);
        forget_snapshot();
        *((history + 0x169) as *mut bool) = true;
        clear_history(history);
    }
}

/// # Safety
/// `history` is Edit's live ChangeHistoryService, and Studio plays no step of it.
unsafe fn clear_history(history: usize) {
    type Clear = unsafe extern "C-unwind" fn(usize);
    // SAFETY: the service's own Clear, as prep checked.
    unsafe { std::mem::transmute::<usize, Clear>(CLEAR_HISTORY.load(Relaxed))(history) }
}

/// Only the state as it is now stays, and the snapshot with it, which `Clear` takes away.
///
/// # Safety
/// As for `clear_history`.
unsafe fn reset_history(history: usize) {
    // SAFETY: Studio's own ResetWaypoints, whose hook goes in with those of the recordings.
    unsafe { own::<unsafe extern "C-unwind" fn(usize)>(45)(history) }
}

/// # Safety
/// As for `clear_history`.
unsafe fn enable_history(history: usize, on: bool) {
    type Set = unsafe extern "C-unwind" fn(usize, bool);
    // SAFETY: the service's own SetEnabled, as prep checked.
    unsafe { std::mem::transmute::<usize, Set>(SET_HISTORY.load(Relaxed))(history, on) }
}

/// When a script runs the edited place itself (`RunService:Run`), and at each waypoint meanwhile, Studio
/// notes which parts are elsewhere by now. It looks for each from the current waypoint on, and crashed in a
/// history that has none.
unsafe extern "C-unwind" fn parts_noted(history: usize, object: *const [usize; 2]) {
    type Note = unsafe extern "C-unwind" fn(usize, *const [usize; 2]);
    // SAFETY: Studio's own function and arguments. Prep checked where the service counts its waypoints,
    // and the function called has to give back the reference to the object.
    unsafe {
        if *((history + 0x148) as *const usize) == 0 {
            crate::release_shared((*object)[1]);
        } else {
            std::mem::transmute::<usize, Note>(NOTE_PARTS.load(Relaxed))(history, object);
        }
    }
}

/// Another place is open, or somebody switched the history.
pub fn forget_snapshot() {
    RECORDINGS.store(0, Relaxed);
    SNAPSHOT.store(0, Relaxed);
}

/// SetEnabled tells that `Enabled` has changed. The history that a script switched on is its own.
unsafe extern "C-unwind" fn history_switched(signal: usize, enabled: usize) {
    if signal == EDIT_HISTORY.load(Relaxed) + 0x210 {
        forget_snapshot();
    }
    // SAFETY: Studio's own function and arguments.
    unsafe {
        type Tell = unsafe extern "C-unwind" fn(usize, usize);
        std::mem::transmute::<usize, Tell>(HISTORY_SWITCHED.load(Relaxed))(signal, enabled);
    }
}

/// In each step of Edit: no edit stays in a history that is there for plugins' recordings alone, and the
/// snapshot goes once they are over.
pub fn tidy_history() {
    let at = SNAPSHOT.load(Relaxed);
    if at == 0 || RECORDINGS.load(Relaxed) != 0 {
        return;
    }
    let history = EDIT_HISTORY.load(Relaxed);
    // SAFETY: Edit's own service, in a step of the place that has it. Prep checked where it counts its waypoints.
    unsafe {
        if now() - at > KEEP_SNAPSHOT {
            enable_history(history, false);
            empty_history(history, true);
        } else if *((history + 0x148) as *const usize) > 1 {
            reset_history(history);
        }
    }
}

fn now() -> u64 {
    // SAFETY: a plain question.
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }
}

// Leave an explicitly enabled history alone. A command bar run always commits.
unsafe extern "C-unwind" fn begin_recording(signal: usize, name: usize, display: usize) {
    type Begin = unsafe extern "C-unwind" fn(usize, usize, usize);
    let history = EDIT_HISTORY.load(Relaxed);
    // SAFETY: the two signals are members of ChangeHistoryService. Both take
    // a reference to the name. SetEnabled owns the current waypoint at 0xf0.
    unsafe {
        if signal == history + 0x1e0
            && crate::luau::members::string_bytes(name) != b"Command Bar Run"
        {
            let empty = *((history + 0xf0) as *const usize) == 0;
            if empty {
                enable_history(history, false);
                enable_history(history, true);
            }
            if empty || SNAPSHOT.load(Relaxed) != 0 {
                RECORDINGS.fetch_add(1, Relaxed);
                SNAPSHOT.store(now(), Relaxed);
            }
        }
        std::mem::transmute::<usize, Begin>(BEGIN_RECORDING.load(Relaxed))(signal, name, display);
    }
}

unsafe extern "C-unwind" fn end_recording(
    signal: usize,
    name: usize,
    display: usize,
    id: usize,
    how: usize,
    more: usize,
) {
    type End = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize);
    let history = EDIT_HISTORY.load(Relaxed);
    // SAFETY: as for begin_recording. Commit and Cancel have finished playing the edit here.
    unsafe {
        if signal == history + 0x1e8
            && RECORDINGS.load(Relaxed) != 0
            && crate::luau::members::string_bytes(name) != b"Command Bar Run"
            && RECORDINGS.fetch_sub(1, Relaxed) == 1
        {
            SNAPSHOT.store(now(), Relaxed);
            reset_history(history);
        }
        std::mem::transmute::<usize, End>(END_RECORDING.load(Relaxed))(
            signal, name, display, id, how, more,
        );
    }
}

static PLAY_STEP: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

fn install_history(base: usize, calls: [usize; 7]) {
    let back = step_played::<0> as *const () as usize;
    let forward = step_played::<1> as *const () as usize;
    let tell = history_moved as *const () as usize;
    for (at, (hook, i)) in calls.into_iter().zip([
        (back, 0),
        (back, 0),
        (forward, 1),
        (back, 0),
        (tell, 2),
        (tell, 2),
        (tell, 2),
    ]) {
        // SAFETY: the calls to the same hook share a target. All seven were checked together.
        unsafe { crate::frame::redirect_call(base, at, hook, &PLAY_STEP[i]) }
    }
}

thread_local! {
    /// Whether a step of the history is being played, and whether a script gave the history up meanwhile.
    static PLAYED: Cell<(bool, bool)> = const { Cell::new((false, false)) };
}

/// Studio refuses all else that changes the history while it plays a step of it, but not
/// `ResetWaypoints`, which then takes away the step under way. It waits for the end of that step.
unsafe extern "C-unwind" fn history_forgotten(history: usize) {
    // SAFETY: Studio's own function and argument, with the byte that says whether it plays.
    unsafe {
        if *((history + 0x168) as *const bool) && PLAYED.get().0 {
            PLAYED.set((true, true));
        } else if EDIT_HISTORY.load(Relaxed) == history && !*((history + 0x169) as *const bool) {
            // Reset after disabling a temporary history restores the initial state.
            empty_history(history, true);
        } else {
            own::<unsafe extern "C-unwind" fn(usize)>(45)(history);
        }
    }
}

unsafe extern "C-unwind" fn step_played<const I: usize>(step: usize, again: usize) {
    PLAYED.set((true, PLAYED.get().1));
    // SAFETY: Studio's own function and arguments.
    unsafe {
        let play: unsafe extern "C-unwind" fn(usize, usize) =
            std::mem::transmute(PLAY_STEP[I].load(Relaxed));
        play(step, again)
    }
}

/// Studio tells of a history that has moved on, and no longer needs the step it played.
unsafe extern "C-unwind" fn history_moved(signal: usize) {
    // SAFETY: Studio's own functions. The signal is a field of the history.
    unsafe {
        if PLAYED.replace((false, false)).1 {
            own::<unsafe extern "C-unwind" fn(usize)>(45)(signal - 0x1f0);
        }
        let tell: unsafe extern "C-unwind" fn(usize) =
            std::mem::transmute(PLAY_STEP[2].load(Relaxed));
        tell(signal);
    }
}

fn stack_left() -> usize {
    let (mut low, mut high) = (0, 0);
    // SAFETY: two places to write to.
    unsafe {
        windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits(&mut low, &mut high)
    };
    &raw const low as usize - low
}

/// The head of a binary model says how many classes and objects follow, and Studio makes room for all
/// of them before it reads one. It has a check for more than a file of that size can hold, but it does
/// not know the size of what a script gives it, and one wrong byte there took 14 GB. The smallest
/// objects come to four in a byte.
///
/// # Safety
/// `from` is an `istream` of the C++ library, and `head` was just read from it.
pub(crate) unsafe fn head_fits(from: usize, head: *mut [u32; 8]) {
    const IN_A_BYTE: usize = 64;
    let table = GIVEN_BYTES.load(Relaxed);
    if table == 0 {
        return;
    }
    // SAFETY: caller contract. The stream's table tells where its `ios` begins. Only Studio's own
    // buffer over given bytes is looked into.
    unsafe {
        let ios = from.wrapping_add_signed(*((*(from as *const usize) + 4) as *const i32) as isize);
        let given = *((ios + 0x48) as *const *const usize);
        if *given == table {
            let most = (*given.add(14)).saturating_mul(IN_A_BYTE);
            for count in &mut (&mut (*head))[4..6] {
                if *count as usize > most {
                    *count = u32::MAX; // which that check refuses in any case
                }
            }
        }
    }
}

/// Studio takes any text for a `DockWidgetPluginGuiInfo` and leaves the info as the memory was. When
/// the panel then opens, the docking of Qt ends Studio over a side it does not know.
unsafe extern "C-unwind" fn panel_told(panel: usize, info: *const [u32; 6]) -> usize {
    const SIDES: u32 = 5;
    // SAFETY: as above. The info begins with its `InitialDockState`.
    unsafe {
        let info = if (*info)[0] < SIDES { info } else { &[0; 6] };
        own::<unsafe extern "C-unwind" fn(usize, *const [u32; 6]) -> usize>(43)(panel, info)
    }
}

static VOICE_SPEEDS: [AtomicUsize; 1] = [AtomicUsize::new(0)];

/// How much faster a sound plays because it comes closer is 1 - speed / speed of sound, and that is
/// no number once `SoundService.DistanceFactor` is so large that the speed of sound overflows. Studio
/// keeps the speed of a voice within limits, but what is no number passes them, and the mixer then
/// reads far outside the sound.
unsafe extern "C-unwind" fn voice_speeds(voice: usize, hertz: f32) -> usize {
    // SAFETY: Studio's own function and arguments. A voice has a live channel while it plays.
    unsafe {
        let factor = (*((voice + 0x18) as *const usize) + 0x7c) as *mut f32;
        *factor = pitch(*factor);
        std::mem::transmute::<usize, unsafe extern "C-unwind" fn(usize, f32) -> usize>(
            VOICE_SPEEDS[0].load(Relaxed),
        )(voice, hertz)
    }
}

/// Nothing changes the pitch where the speed of sound has no end.
fn pitch(factor: f32) -> f32 {
    if factor.is_nan() {
        1.0
    } else {
        factor.min(f32::MAX)
    }
}

#[test]
fn a_moving_sound_always_has_a_pitch() {
    assert_eq!(pitch(f32::INFINITY / f32::INFINITY), 1.0);
    assert_eq!(pitch(f32::INFINITY) * 0.0, 0.0);
    assert_eq!(pitch(0.5), 0.5);
}

/// Does `run` for `handler` unless somebody is at it, who then does it once more. That a list is not
/// empty is no reason for another run: Studio can cancel one, which then ends at once every time.
fn in_turn(handler: usize, mut run: impl FnMut()) {
    /// When an exception of Studio's ends the run.
    struct Ended(usize);
    impl Drop for Ended {
        fn drop(&mut self) {
            AIR.lock().unwrap().retain(|of| of.0 != self.0);
        }
    }
    {
        let mut runs = AIR.lock().unwrap();
        if let Some(at_it) = runs.iter_mut().find(|of| of.0 == handler) {
            at_it.1 = true;
            return;
        }
        runs.push((handler, false));
    }
    let ended = Ended(handler);
    loop {
        run();
        let mut runs = AIR.lock().unwrap();
        let at = runs.iter().position(|of| of.0 == handler).unwrap();
        if !std::mem::take(&mut runs[at].1) {
            runs.swap_remove(at);
            break;
        }
    }
    // Its place on the list may be another run's by now.
    std::mem::forget(ended);
}

#[test]
fn one_run_at_a_time_and_again_only_if_somebody_asks() {
    let mut runs = 0;
    in_turn(1, || {
        runs += 1;
        if runs == 1 {
            in_turn(1, || panic!("two at once"));
        }
    });
    assert_eq!(runs, 2);
    in_turn(1, || runs += 1);
    assert_eq!(runs, 3);
}
