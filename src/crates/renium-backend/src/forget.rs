//! What the engine keeps of a test that is over, although nobody asks for it again.
//!
//! Studio's part of the debugger is connected to every copy of the place that a test runs. Three of
//! its lists take a connection in when it begins and keep it when it ends: one of the breakpoints,
//! what shows them, and what follows copies of scripts, which only empties its entry. The connection
//! has the streams to the copy and what the debugger knows of its scripts. `ContextActionService` has
//! the actions bound in a copy, which have the service. The streams of the debugger and of its server
//! to each other keep both their sides, and each side keeps the streams. And what tells Studio's
//! windows of the objects in a place has a record of each that was taken out without `Destroy`. It
//! also makes one, about 18 KB, of every object that comes under another with a record.
//! A stream tells its peer each time it is closed, which is three times, with a note in the peer's queue that
//! holds the peer: after the first the peer reads no more, and keeps itself.
//! A `SurfaceGui` holds the part that it is shown on, and a `UIDragDetector` what it is dragged in.
//! Each is most often below what it holds. `Destroy` parts them. But what a game only takes out of the
//! world, or never puts there, stayed after the test with all that is in it, for as long as Studio ran.
//! And once a detector was used, it has a state that holds the detector.
//!
//! A few hundred small things of every test stayed, spread over the pages of the allocator, and each
//! page with one of them could not be used for much else.
use crate::frame;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};

/// `(service, old provider, new provider)`: it comes to a DataModel or leaves it.
type Provide = unsafe extern "C-unwind" fn(usize, usize, usize);
type Call = unsafe extern "C-unwind" fn(usize);
type TryLock = unsafe extern "C" fn(usize) -> bool;
type Two = unsafe extern "C-unwind" fn(usize, usize);
type Side = unsafe extern "C-unwind" fn(usize) -> usize;
/// `(list, shared connection)` and the like.
type Pair = unsafe extern "C-unwind" fn(usize, usize) -> usize;
/// Destroys a part of a tree: `(tree, tree, its first node)`.
type Fell = unsafe extern "C-unwind" fn(usize, usize, *mut Node);
/// Left, above, right, whether it is the head in the second byte, and the key.
type Node = [usize; 5];

static ENDED: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static SUBSCRIBE: AtomicUsize = AtomicUsize::new(0);
static SUBSCRIPTIONS: OnceLock<(usize, Call)> = OnceLock::new();
static VR_LISTENER: AtomicUsize = AtomicUsize::new(0);
static VR_LOOKUP: AtomicUsize = AtomicUsize::new(0);
static VR_LIVE: Mutex<Vec<[usize; 3]>> = Mutex::new(Vec::new());
/// Where the list lies, in the order of `Rules::ended`.
static LIST: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static ERASE: AtomicUsize = AtomicUsize::new(0);
/// Takes a node out of a tree, and destroys the rest of one.
static TREE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static ACTIONS: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
static UNBIND: AtomicUsize = AtomicUsize::new(0);
static CORE_ACTIONS: OnceLock<(usize, usize, Pair, Two)> = OnceLock::new();
static MOVED: [[AtomicUsize; 1]; 3] = [const { [const { AtomicUsize::new(0) }; 1] }; 3];
/// Where each of the three holds others, or 0.
static PINS: [[AtomicUsize; 2]; 3] = [const { [const { AtomicUsize::new(0) }; 2] }; 3];
/// Where a drag detector has its state, or 0, and where what counts the state is followed by what that holds.
static STATE: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
/// All of these, by what counts them, which has a weak pointer here: which of the three, and the object.
static PINNED: Mutex<BTreeMap<usize, (usize, usize)>> = Mutex::new(BTreeMap::new());
/// How many there can be before those that are gone are looked for.
static MOST: AtomicUsize = AtomicUsize::new(0);
static DESTROY: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
static TIMER: AtomicUsize = AtomicUsize::new(0);
static CANCEL: AtomicUsize = AtomicUsize::new(0);
static WRITER: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
type NewWriter = unsafe extern "C-unwind" fn(usize, usize, u32) -> *mut *mut usize;
static NEW_WRITER: AtomicUsize = AtomicUsize::new(0);
static DELETE: AtomicUsize = AtomicUsize::new(0);
static ADD_TASK: AtomicUsize = AtomicUsize::new(0);
static REGISTER_TASK: [AtomicUsize; 1] = [AtomicUsize::new(0)];
static TASK_VECTOR: OnceLock<(usize, Call)> = OnceLock::new();
static REMOVED: AtomicUsize = AtomicUsize::new(0);
static FORGET: AtomicUsize = AtomicUsize::new(0);
static RECORD: AtomicUsize = AtomicUsize::new(0);
static ASKED: AtomicUsize = AtomicUsize::new(0);
/// What gives one of the two sides of the debugger's streams, and where these have it.
static SIDE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static SIDES: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// The streams that have sides, and what counts them. Each has a weak pointer here.
static STREAMS: Mutex<Vec<[usize; 2]>> = Mutex::new(Vec::new());
static CLOSE: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
/// What a stream does as it closes, before it tells its peer.
static STOP: AtomicUsize = AtomicUsize::new(0);
/// The streams that have closed, and what counts them. Each has a weak pointer here.
static CLOSED: Mutex<Vec<[usize; 2]>> = Mutex::new(Vec::new());
/// Objects taken out without `Destroy`: what has the record, and the weak pointer to the object.
static LEFT: Mutex<Vec<[usize; 3]>> = Mutex::new(Vec::new());
static REGISTER_MODEL: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
static RETIRE_MODEL: AtomicUsize = AtomicUsize::new(0);
static RIBBON_BY_ID: AtomicUsize = AtomicUsize::new(0);
static INSERT: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static REHASH: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static ASSIGN: AtomicUsize = AtomicUsize::new(0);
/// Each relay can reuse the same ID. Forget older IDs even if a relay has gone dormant.
static RETIRED: Mutex<VecDeque<u32>> = Mutex::new(VecDeque::new());
static MEM_SIGNALS: OnceLock<[usize; 4]> = OnceLock::new();
static MEM_HEADERS: OnceLock<[usize; 2]> = OnceLock::new();
static INTERN_TABLES: OnceLock<[usize; 5]> = OnceLock::new();
type SetProduct = unsafe extern "C-unwind" fn(&[usize; 2], &[usize; 8]);
static PRODUCT_CALL: AtomicUsize = AtomicUsize::new(0);
static PRODUCT_SET: OnceLock<SetProduct> = OnceLock::new();
static PRODUCT_WAITS: Mutex<BTreeSet<usize>> = Mutex::new(BTreeSet::new());

pub fn install(base: usize, rules: &frame::Rules) {
    let at = |rva: u32| base + rva as usize;
    if crate::headless::no_shell() && !rules.product_answer.contains(&0) {
        let [call, set] = rules.product_answer.map(at);
        // SAFETY: preparation matched GetProductInfo and its promise type.
        unsafe {
            let _ = PRODUCT_SET.set(std::mem::transmute::<usize, SetProduct>(set));
            frame::redirect_call(base, call, product_wait as Call as usize, &PRODUCT_CALL);
        }
    }
    if crate::headless::no_shell() && !rules.mem_signals.contains(&0) {
        let _ = MEM_SIGNALS.set(rules.mem_signals.map(at));
        if !rules.texture_packs.contains(&0)
            && rules.closing[0] != 0
            && crate::speed::Speed::EditAfterStop.on()
        {
            let [call, erase] = rules.texture_packs.map(at);
            // SAFETY: preparation matched insertion and removal on the same map.
            unsafe {
                let _ = PACK_ERASE.set(std::mem::transmute::<usize, Pair>(erase));
                frame::redirect_call(base, call, insert_pack as InsertPack as usize, &PACK_INSERT);
                let hooks: [MakeReply; 4] = [
                    pack_reply::<0>,
                    pack_reply::<1>,
                    pack_reply::<2>,
                    pack_reply::<3>,
                ];
                for (site, hook) in rules.pack_replies.into_iter().zip(hooks) {
                    if site != 0 {
                        frame::redirect_call(base, at(site), hook as usize, &MAKE_REPLY);
                    }
                }
            }
        }
        if !rules.mem_headers.contains(&0) {
            let _ = MEM_HEADERS.set(rules.mem_headers.map(at));
        }
        if !rules.intern_tables.contains(&0) {
            let _ = INTERN_TABLES.set(rules.intern_tables.map(at));
        }
    }
    let [connect, prologue, list, free] = rules.debugger_signals;
    if crate::headless::no_shell() && connect != 0 {
        // SAFETY: prep identifies the connection handler, its vector and its slot allocator.
        unsafe {
            let _ =
                SUBSCRIPTIONS.set((list as usize, std::mem::transmute::<usize, Call>(at(free))));
            frame::detour(
                at(connect),
                prologue as usize,
                subscribe as Two as usize,
                &SUBSCRIBE,
            );
            let [lookup, connect] = rules.vr_inline;
            let listen = listen_vr as Listen as usize;
            if lookup != 0 && connect != 0 {
                let check = vr_bridge as *const () as usize;
                frame::redirect_call(base, at(lookup), check, &VR_LOOKUP);
                if VR_LOOKUP.load(Acquire) != 0 {
                    frame::redirect_call(base, at(connect), listen, &VR_LISTENER);
                }
            } else if rules.vr_listener != 0 {
                frame::redirect_call(base, at(rules.vr_listener), listen, &VR_LISTENER);
            }
        }
    }
    let ours = [
        ended::<0> as Pair as usize,
        ended::<1> as Pair as usize,
        ended::<2> as Pair as usize,
    ];
    ERASE.store(at(rules.ended_erase), Relaxed);
    for (to, rva) in TREE.iter().zip(rules.ended_tree) {
        to.store(at(rva), Relaxed);
    }
    for (i, [ends, prologue, list]) in rules.ended.into_iter().enumerate() {
        if ends != 0 {
            LIST[i].store(list as usize, Relaxed);
            // SAFETY: a function of the mapped host image and its prologue, per the manifest.
            unsafe { frame::detour(at(ends), prologue as usize, ours[i], &ENDED[i]) };
        }
    }
    let [slot, unbind] = rules.actions_end;
    if slot != 0 {
        UNBIND.store(at(unbind), Relaxed);
        let [offset, core, copy, remove] = rules.core_actions;
        if remove != 0 {
            // SAFETY: prep identifies the two calls made by UnbindCoreAction.
            unsafe {
                let copy = std::mem::transmute::<usize, Pair>(at(copy));
                let remove = std::mem::transmute::<usize, Two>(at(remove));
                let _ = CORE_ACTIONS.set((offset as usize, core as usize, copy, remove));
            }
        }
        // SAFETY: a slot of a vtable of the mapped host image, per the manifest.
        unsafe { frame::replace_slots(at(slot), [actions as Provide as usize], &ACTIONS) };
    }
    let ours = [
        moved::<0> as Two as usize,
        moved::<1> as Two as usize,
        moved::<2> as Two as usize,
    ];
    for (i, (of, ours)) in rules.pins.iter().zip(ours).enumerate() {
        if let [slot, pins @ ..] = &of[..]
            && crate::headless::no_shell()
        {
            for (to, pin) in PINS[i].iter().zip(pins) {
                to.store(*pin as usize, Relaxed);
            }
            // SAFETY: a slot of a vtable of the mapped host image, per the manifest.
            unsafe { frame::replace_slots(at(*slot), [ours], &MOVED[i]) };
        }
    }
    for (to, at) in STATE.iter().zip(rules.pins.get(3).into_iter().flatten()) {
        to.store(*at as usize, Relaxed);
    }
    let ours = [side::<0> as Side as usize, side::<1> as Side as usize];
    for (i, [gives, prologue, side]) in rules.sides.into_iter().enumerate() {
        if gives != 0 {
            SIDES[i].store(side as usize, Relaxed);
            // SAFETY: a function of the mapped host image and its prologue, per the manifest.
            unsafe { frame::detour(at(gives), prologue as usize, ours[i], &SIDE[i]) };
        }
    }
    let [slot, stop] = rules.stream_close;
    if slot != 0 {
        STOP.store(at(stop), Relaxed);
        // SAFETY: a slot of a vtable of the mapped host image, per the manifest.
        unsafe { frame::replace_slots(at(slot), [close as Two as usize], &CLOSE) };
    }
    let [slot, retire] = rules.ribbon_models;
    if slot != 0 && crate::headless::no_shell() {
        RETIRE_MODEL.store(at(retire), Relaxed);
        if rules.ribbon_by_id != 0 {
            RIBBON_BY_ID.store(at(rules.ribbon_by_id), Relaxed);
        }
        // SAFETY: the plugin ribbon's registration slot, checked with its removal method.
        unsafe {
            frame::replace_slots(
                at(slot),
                [register_model as Register as usize],
                &REGISTER_MODEL,
            )
        };
    }
    let [insert, prologue, rehash, assign] = rules.button_states;
    if slot != 0 && insert != 0 && crate::headless::no_shell() {
        ASSIGN.store(at(assign), Relaxed);
        let relays = [
            ([insert, prologue, rehash], relay_state::<2, 0> as Insert),
            (rules.action_states, relay_state::<3, 1> as Insert),
        ];
        for (i, ([insert, prologue, rehash], hook)) in relays.into_iter().enumerate() {
            if insert != 0 {
                REHASH[i].store(at(rehash), Relaxed);
                // SAFETY: prep checked each map's insertion and prologue.
                unsafe { frame::detour(at(insert), prologue as usize, hook as usize, &INSERT[i]) };
            }
        }
    }
    let [slot, field, cancel] = rules.expired_timer;
    if slot != 0 && crate::headless::no_shell() {
        TIMER.store(field as usize, Relaxed);
        CANCEL.store(at(cancel), Relaxed);
        // SAFETY: the deleting destructor in the service's own vtable.
        unsafe { frame::replace_slots(at(slot), [destroy as Pair as usize], &DESTROY) };
    }
    let [pretty, plain, delete] = rules.arena_writers;
    if delete != 0 && crate::headless::no_shell() {
        DELETE.store(at(delete), Relaxed);
        for slot in [pretty, plain] {
            // SAFETY: both vtables have the same deleting destructor.
            unsafe { frame::replace_slots(at(slot), [writer as Pair as usize], &WRITER) };
        }
        if rules.storage_writer != 0 {
            let call = at(rules.storage_writer);
            // SAFETY: prep matched LocalStorage's constructor call and the output stack.
            unsafe {
                frame::redirect_call(base, call, new_writer as NewWriter as usize, &NEW_WRITER);
            }
        }
    }
    if crate::headless::no_shell() {
        // SAFETY: prep identifies the append or the enclosing virtual method
        // and the destructor it calls on its incoming task.
        unsafe {
            match rules.add_task[..] {
                [push, n] if push != 0 => {
                    frame::detour(at(push), n as usize, add_task as Pair as usize, &ADD_TASK)
                }
                [slot, field, drop] => {
                    let drop = std::mem::transmute::<usize, Call>(at(drop));
                    let _ = TASK_VECTOR.set((field as usize, drop));
                    frame::replace_slots(at(slot), [register_task as Two as usize], &REGISTER_TASK);
                }
                _ => {}
            }
        }
    }
    let [takes, prologue, forget] = rules.removed;
    if takes != 0 {
        FORGET.store(at(forget), Relaxed);
        let ours = removed as Pair as usize;
        // SAFETY: a function of the mapped host image and its prologue, per the manifest.
        unsafe { frame::detour(at(takes), prologue as usize, ours, &REMOVED) };
    }
    let [call, asked] = rules.child_added;
    if call != 0 && MEM_SIGNALS.get().is_some() {
        ASKED.store(asked as usize, Relaxed);
        let ours = record as Record as usize;
        // SAFETY: a call in the mapped host image, per the manifest.
        unsafe { frame::redirect_call(base, at(call), ours, &RECORD) };
    }
}

/// A slot with no strong reference cannot be locked again, even by disconnect.
/// Drop that weak reference as the connection destructor does.
unsafe fn connected(slot: usize, free: Call) -> bool {
    let slot = slot as *const AtomicU32;
    // SAFETY: the caller holds a weak reference to the slot until we release it.
    unsafe {
        if (*slot).load(Acquire) != 0 {
            return true;
        }
        if (*slot.add(1)).fetch_sub(1, AcqRel) == 1 {
            free(slot as usize);
        }
        false
    }
}

type Listen = unsafe extern "C-unwind" fn(usize, *mut usize, *const usize) -> *mut usize;

fn listening(signal: usize, bridge: usize) -> bool {
    let &(_, free) = SUBSCRIPTIONS.get().unwrap();
    let mut live = VR_LIVE.lock().unwrap();
    // SAFETY: each entry owns the weak connection returned by Studio.
    live.retain(|s| unsafe { connected(s[2], free) });
    live.iter().any(|s| s[0] == signal && s[1] == bridge)
}

// The inlined path has already allocated the slot by the time it calls
// connect. Decide at the lookup instead, while Studio can skip the whole block.
#[unsafe(naked)]
unsafe extern "C-unwind" fn vr_bridge() {
    std::arch::naked_asm!("mov rdx, r14", "jmp {lookup}", lookup = sym vr_lookup)
}

unsafe extern "C-unwind" fn vr_lookup(model: usize, bridge: usize) -> usize {
    type Lookup = unsafe extern "C-unwind" fn(usize) -> usize;
    // SAFETY: prep checked the lookup, the signal field and the register
    // stored in the slot. The result is used only for this subscription.
    unsafe {
        let service = std::mem::transmute::<usize, Lookup>(VR_LOOKUP.load(Acquire))(model);
        if service != 0 && listening(*((service + 0x40) as *const usize), bridge) {
            return 0;
        }
        service
    }
}

/// Returning to Edit connects the same bridge to the same VRService again. Keep its weak
/// connection until the signal goes away. A new service or bridge still gets its own listener.
unsafe extern "C-unwind" fn listen_vr(
    signal: usize,
    out: *mut usize,
    argument: *const usize,
) -> *mut usize {
    // SAFETY: the third argument points to the bridge, or to the inlined
    // subscriber's slot with that bridge at +40. Studio drops the returned
    // weak connection immediately, so take it in its place.
    unsafe {
        let inline = VR_LOOKUP.load(Acquire) != 0;
        if !inline && listening(signal, *argument) {
            *out = 0;
            return out;
        }
        let listen: Listen = std::mem::transmute(VR_LISTENER.load(Acquire));
        listen(signal, out, argument);
        if *out != 0 {
            let bridge = if inline { *argument.add(5) } else { *argument };
            VR_LIVE
                .lock()
                .unwrap()
                .push([signal, bridge, std::mem::take(&mut *out)]);
        }
        out
    }
}

/// The debugger keeps two weak signal slots per connection to disconnect on shutdown.
unsafe extern "C-unwind" fn subscribe(manager: usize, id: usize) {
    let &(offset, free) = SUBSCRIPTIONS.get().unwrap();
    // SAFETY: the manager has exclusive access to the vector here, where it appends.
    // Move live slots in order. Release expired ones as the connection destructor does.
    unsafe {
        let list = (manager + offset) as *mut *mut usize;
        let mut read = *list;
        let mut write = read;
        let end = *list.add(1);
        while read != end {
            if *read != 0 && connected(*read, free) {
                *write = *read;
                write = write.add(1);
            }
            read = read.add(1);
        }
        *list.add(1) = write;
        std::mem::transmute::<usize, Two>(SUBSCRIBE.load(Relaxed))(manager, id);
    }
}

unsafe fn pair(of: &AtomicUsize) -> Pair {
    // SAFETY: one of the engine's functions above.
    unsafe { std::mem::transmute(of.load(Relaxed)) }
}

/// A connection ended, says the engine to what has the list, or to a weak pointer to that.
unsafe extern "C-unwind" fn ended<const N: usize>(of: usize, connection: usize) -> usize {
    // SAFETY: the listener consumes its connection argument and drops its own strong
    // reference to the owner before returning. Save the key and hold the owner across both calls.
    unsafe {
        let key = *(connection as *const usize);
        let [owner, uses] = if N == 0 {
            [of, 0]
        } else {
            *(of as *const [usize; 2])
        };
        let held = lock_weak(uses);
        let done = pair(&ENDED[N])(of, connection);
        let list = LIST[N].load(Relaxed);
        if N == 0 {
            pair(&ERASE)(of + list, &raw const key as usize);
        } else if held.is_some() {
            if N == 1 {
                pair(&ERASE)(*((owner + list) as *const usize), &raw const key as usize);
            } else {
                take_out(owner + list, key);
            }
        }
        done
    }
}

unsafe fn take_out(tree: usize, key: usize) {
    // SAFETY: a `std::map` of the engine, and its own functions for one.
    unsafe {
        let head = *(tree as *const *mut Node);
        let mut node = (*head)[1] as *mut Node;
        while (*node)[3] >> 8 & 1 == 0 && (*node)[4] != key {
            node = (*node)[if (*node)[4] < key { 2 } else { 0 }] as *mut Node;
        }
        if (*node)[3] >> 8 & 1 == 0 {
            pair(&TREE[0])(tree, node as usize);
            ((*node)[0], (*node)[2]) = (head as usize, head as usize);
            std::mem::transmute::<usize, Fell>(TREE[1].load(Relaxed))(tree, tree, node);
        }
    }
}

/// How often something is held, and that it is held weakly.
unsafe fn counts(count: usize) -> [&'static AtomicU32; 2] {
    // SAFETY: what counts a `std::shared_ptr`, which somebody holds.
    unsafe { [8, 12].map(|at| &*((count + at) as *const AtomicU32)) }
}

pub(crate) struct Strong(pub(crate) usize);

impl Drop for Strong {
    fn drop(&mut self) {
        // SAFETY: each Strong owns one reference acquired from Studio.
        unsafe { release::<0>(self.0) };
    }
}

// The first pack for a model gives the generator a strong reference. A
// pending retry can die with the model's TimerService, leaving the entry
// forever. Keep weak references so neither object lives longer for us.
struct PackQueue {
    id: usize,
    generator: [usize; 2],
    model: [usize; 2],
    closed: bool,
}

static PACK_QUEUES: Mutex<Vec<PackQueue>> = Mutex::new(Vec::new());
static PACK_INSERT: AtomicUsize = AtomicUsize::new(0);
static PACK_ERASE: OnceLock<Pair> = OnceLock::new();
type InsertPack = unsafe extern "C-unwind" fn(usize, usize, *const usize) -> usize;

#[repr(C)]
struct PackCapture {
    generator: [usize; 2],
    model: [usize; 2],
}

#[repr(C)]
struct Reply {
    invoke: Two,
    ownership: [usize; 3], // copy, move, destroy
}

type MakeReply = unsafe extern "C-unwind" fn(usize, usize, usize, *mut PackCapture, &Reply, usize);
static MAKE_REPLY: AtomicUsize = AtomicUsize::new(0);
static REPLIES: [OnceLock<(Reply, Two)>; 4] = [const { OnceLock::new() }; 4];

// Each upload captures its place twice, for success and failure. Leave the
// queue's identity in those shared_ptrs instead. Its weak pointer can pin the
// place again when an answer actually arrives, unless Studio closed it.
unsafe extern "C-unwind" fn pack_reply<const N: usize>(
    out: usize,
    size: usize,
    align: usize,
    input: *mut PackCapture,
    ops: &Reply,
    make: usize,
) {
    // SAFETY: check the first two captures against the generator's own map.
    // Studio moves this temporary into its callback with the given operations.
    unsafe {
        let capture = &mut *input;
        let id = PACK_QUEUES
            .lock()
            .unwrap()
            .iter()
            .find(|q| q.model == capture.model && q.generator == capture.generator)
            .filter(|q| q.model[0] != crate::luau::edit_data_model())
            .map(|q| q.id);
        let ops = if let Some(id) = id {
            let [_, count] = std::mem::replace(&mut capture.model, [id, 0]);
            release::<0>(count);
            let wrapped = Reply {
                invoke: answer_pack::<N>,
                ownership: ops.ownership,
            };
            &REPLIES[N].get_or_init(|| (wrapped, ops.invoke)).0
        } else {
            ops
        };
        std::mem::transmute::<usize, MakeReply>(MAKE_REPLY.load(Acquire))(
            out, size, align, input, ops, make,
        );
    }
}

unsafe extern "C-unwind" fn answer_pack<const N: usize>(data: usize, answer: usize) {
    // SAFETY: this is the upload's own one-shot callback. Give the strong
    // pointer back to Studio, whose callback destructor releases it.
    unsafe {
        let slot = &mut (*(data as *mut PackCapture)).model;
        let queues = PACK_QUEUES.lock().unwrap();
        let Some(q) = queues.iter().find(|q| q.id == slot[0] && !q.closed) else {
            return;
        };
        let Some(pin) = lock_weak(q.model[1]) else {
            return;
        };
        *slot = q.model;
        std::mem::forget(pin);
        drop(queues);
        (REPLIES[N].get().unwrap().1)(data, answer);
    }
}

unsafe extern "C-unwind" fn insert_pack(map: usize, out: usize, key: *const usize) -> usize {
    // SAFETY: this is the locked insertion. The caller takes the same
    // DataModel's shared self immediately after the lookup.
    unsafe {
        let generator = *((map - 0xc8) as *const [usize; 2]);
        let model = *key;
        if model != 0 && generator[0] == map - 0xc8 && generator[1] != 0 {
            let model = [model, *((model + 0x200) as *const usize)];
            let mut queues = PACK_QUEUES.lock().unwrap();
            if model[1] != 0
                && !queues
                    .iter()
                    .any(|q| q.model == model && q.generator == generator)
            {
                counts(generator[1])[1].fetch_add(1, Relaxed);
                counts(model[1])[1].fetch_add(1, Relaxed);
                static NEXT: AtomicUsize = AtomicUsize::new(1);
                queues.push(PackQueue {
                    id: NEXT.fetch_add(1, Relaxed),
                    generator,
                    model,
                    closed: false,
                });
            }
        }
        std::mem::transmute::<usize, InsertPack>(PACK_INSERT.load(Acquire))(map, out, key)
    }
}

/// EngineContext finished destroying this particular model.
pub fn closed(model: usize) {
    if PACK_ERASE.get().is_some() {
        for q in &mut *PACK_QUEUES.lock().unwrap() {
            if q.model[0] == model {
                q.closed = true;
                frame::check_packs_later();
            }
        }
    }
}

/// Wait off the main thread while other work still holds the model. Only the
/// map and scheduler should remain. Check again under the engine lock.
pub fn retry_packs() {
    let queues = PACK_QUEUES.lock().unwrap();
    if !queues.iter().any(|q| q.closed) {
        return;
    }
    // SAFETY: the queue owns a weak reference until removed under this lock.
    let ready = queues
        .iter()
        .any(|q| q.closed && unsafe { counts(q.model[1])[0].load(Acquire) <= 2 });
    drop(queues);
    if !ready || crate::qt::on_main(end_packs).is_err() {
        frame::check_packs_later();
    }
}

pub fn end_packs() {
    let (Some(&erase), Some(&[_, take, give, _])) = (PACK_ERASE.get(), MEM_SIGNALS.get()) else {
        return;
    };
    // SAFETY: both counts have our weak reference until the watch is
    // removed. Never hold our queue lock when calling into the engine.
    unsafe {
        let done: Vec<_> = PACK_QUEUES
            .lock()
            .unwrap()
            .extract_if(.., |q| q.closed || counts(q.model[1])[0].load(Acquire) == 0)
            .collect();
        for q in done {
            if q.closed && q.waiting(take, give, erase) {
                PACK_QUEUES.lock().unwrap().push(q);
                frame::check_packs_later();
            } else {
                release::<1>(q.model[1]);
                release::<1>(q.generator[1]);
            }
        }
    }
}

impl PackQueue {
    unsafe fn waiting(&self, take: usize, give: usize, erase: Pair) -> bool {
        // SAFETY: pin both owners past the unlock. All queue reads and the
        // engine's erase by model key are under the generator's own lock.
        unsafe {
            let [owner, weak] = self.generator;
            let [model, count] = self.model;
            let (Some(_generator), Some(_model)) = (lock_weak(weak), lock_weak(count)) else {
                return false;
            };
            let guard = owner + 0x58;
            if !std::mem::transmute::<usize, TryLock>(take)(guard) {
                return true;
            }
            let _unlock = crate::luau::Defer(|| std::mem::transmute::<usize, Call>(give)(guard));
            let map = owner + 0xc8;
            let head = *((map + 8) as *const usize);
            let mut node = *(head as *const usize);
            while node != head {
                if *((node + 0x10) as *const usize) == model
                    && *((node + 0x18) as *const [usize; 2]) == self.model
                {
                    let [first, last] = *((node + 0x28) as *const [usize; 2]);
                    // Only the scheduler's arbiter node, the map and our
                    // pin may remain. A callback already running holds another.
                    let registered = &*((model + 8 + 0x170) as *const AtomicU8);
                    if first != last
                        || registered.load(Acquire) != 1
                        || counts(count)[0].load(Acquire) != 3
                    {
                        return true;
                    }
                    if *((node + 0x50) as *const usize) != 0 {
                        erase(map, self.model.as_ptr() as usize);
                    }
                    return false;
                }
                node = *(node as *const usize);
            }
            false
        }
    }
}

// The task owns a shared answer and a weak DataModel until the caller
// destroys its closure. Remove the entry before returning, even on unwind.
unsafe extern "C-unwind" fn product_wait(task: usize) {
    PRODUCT_WAITS.lock().unwrap().insert(task);
    let _guard = crate::luau::Defer(|| {
        PRODUCT_WAITS.lock().unwrap().remove(&task);
    });
    // SAFETY: the original call on the same closure.
    unsafe { std::mem::transmute::<usize, Call>(PRODUCT_CALL.load(Acquire))(task) }
}

/// Stop can drop the producer of a shared GetProductInfo answer. Leave a
/// request alone if any caller's game is alive or anyone else can answer it.
pub fn end_products() {
    let Some(set) = PRODUCT_SET.get() else { return };
    let tasks = PRODUCT_WAITS.lock().unwrap();
    if tasks.is_empty() {
        return;
    }
    let mut listeners = HashMap::new();
    let mut ready = Vec::new();
    // SAFETY: the lock keeps each closure and both its references alive.
    unsafe {
        for &task in &*tasks {
            let model = *((task + 0x58) as *const usize);
            if model != 0 && counts(model)[0].load(Acquire) == 0 {
                let pair = *(task as *const [usize; 2]);
                *listeners.entry(pair).or_insert(0u32) += 1;
            }
        }
        for (pair @ [answer, count], n) in listeners {
            if count == 0 || answer == 0 {
                continue;
            }
            let [held, weak] = counts(count);
            // Pin only if all owners are accounted for. The one implicit
            // weak reference belongs to the strong owners themselves.
            if held.compare_exchange(n, n + 1, AcqRel, Acquire).is_ok() {
                let keep = Strong(count);
                if weak.load(Acquire) == 1 && *((answer + 0x58) as *const u8) == 0 {
                    ready.push((pair, keep));
                }
            }
        }
    }
    drop(tasks);
    for (answer, _keep) in ready {
        // SAFETY: Studio's setValue constructs both empty optionals under
        // its lock and notifies the waiting fibers. No callback can run.
        unsafe { set(&answer, &[0; 8]) };
    }
}

/// Loading a test interns thousands of temporary values. Stop releases them
/// but leaves four indexes sized for the peak. Keep all live entries and IDs.
pub fn shrink_interned() {
    let (Some(&[_, try_lock, unlock, _]), Some(&[strings, values, by_string, by_value, by_id])) =
        (MEM_SIGNALS.get(), INTERN_TABLES.get())
    else {
        return;
    };
    type Rehash = unsafe extern "C" fn(usize, u32);
    // SAFETY: prep verifies both static pools, their insertions and rehashes.
    // Hold Studio's lock while it moves the indexes. Values live separately.
    unsafe {
        for (slot, by_key) in [(strings, by_string), (values, by_value)] {
            let pool = *(slot as *const usize);
            if pool == 0 || !std::mem::transmute::<usize, TryLock>(try_lock)(pool) {
                continue;
            }
            for (table, rehash) in [(pool + 8, by_key), (pool + 0x20, by_id)] {
                let [used, _, slots] = *((table + 8) as *const [u32; 3]);
                if slots >= 8192 && used < slots / 4 {
                    // Rehash rounds up to a power of two. Studio grows at 75%.
                    std::mem::transmute::<usize, Rehash>(rehash)(table, used * 4 / 3 + 1);
                }
            }
            std::mem::transmute::<usize, Call>(unlock)(pool);
        }
    }
}

/// MessageBus binds fresh names for each test. MemStorage keeps even a signal whose
/// last connection has gone. Fire ignores such a signal and Bind recreates a missing one.
pub fn empty_signals() {
    let Some(&[get, try_lock, unlock, erase]) = MEM_SIGNALS.get() else {
        return;
    };
    type Get = unsafe extern "C" fn(*mut [usize; 2], *const [usize; 4]) -> *mut [usize; 2];
    type Contains = unsafe extern "C" fn(usize, usize) -> bool;

    // SAFETY: prep verifies the storage, map and slot layouts and the native functions.
    // Take the same shared storage as MessageBus, named by an empty MSVC string.
    unsafe {
        let mut storage = [0; 2];
        std::mem::transmute::<usize, Get>(get)(&mut storage, &[0, 0, 0, 15]);
        let [mem, owner] = storage;
        if owner == 0 {
            return;
        }
        let _held = Strong(owner);
        if mem == 0 || !std::mem::transmute::<usize, TryLock>(try_lock)(mem) {
            return;
        }
        // Bind takes this lock for the entire insertion. Fire holds a shared
        // pointer from before unlocking until it finishes calling listeners.
        let map = mem + 0xb0;
        let head = *((map + 8) as *const usize);
        let mut node = *(head as *const usize);
        while node != head {
            let next = *(node as *const usize);
            let [signal, count] = *((node + 0x30) as *const [usize; 2]);
            if signal != 0 && count != 0 && counts(count).iter().all(|n| n.load(Acquire) == 1) {
                let slot = *(signal as *const usize);
                // Each listener retains a weak slot reference and a delivery
                // retains a strong one. Only the signal itself may remain.
                if slot != 0
                    && (*((slot + 4) as *const AtomicU32)).load(Acquire) == 1
                    && (*(slot as *const AtomicU32)).load(Acquire) == 1
                    && (*((slot + 8) as *const AtomicUsize)).load(Acquire) == 0
                {
                    // RemoveItem leaves the header. A new subscription reads it
                    // only if the value exists, and Set writes both together.
                    let name = node + 0x10;
                    if let Some(&[contains, forget]) = MEM_HEADERS.get()
                        && !std::mem::transmute::<usize, Contains>(contains)(mem + 8, name)
                    {
                        std::mem::transmute::<usize, Pair>(forget)(mem + 0x48, name);
                    }
                    std::mem::transmute::<usize, Pair>(erase)(map, name);
                }
            }
            node = next;
        }
        std::mem::transmute::<usize, Call>(unlock)(mem);
    }
}

/// For somebody who keeps the address of something as long as it is there.
pub(crate) unsafe fn hold_weak(count: usize) {
    // SAFETY: the caller has what this counts.
    let [_, weak] = unsafe { counts(count) };
    weak.fetch_add(1, Relaxed);
}

pub(crate) unsafe fn expired(count: usize) -> bool {
    // SAFETY: the caller has a weak reference.
    let [held, _] = unsafe { counts(count) };
    held.load(Acquire) == 0
}

pub(crate) unsafe fn release_weak(count: usize) {
    // SAFETY: the caller gives up its weak reference.
    unsafe { release::<1>(count) };
}

/// Like Studio's weak_ptr::lock, never resurrect an expired owner.
pub(crate) unsafe fn lock_weak(count: usize) -> Option<Strong> {
    if count == 0 {
        return None;
    }
    // SAFETY: the caller holds a weak reference throughout the atomic increment.
    (unsafe { counts(count) })[0]
        .try_update(AcqRel, Acquire, |n| (n != 0).then(|| n + 1))
        .ok()
        .map(|_| Strong(count))
}

type Register = unsafe extern "C-unwind" fn(usize, u32, u32, *mut [usize; 2]);
type Retire = unsafe extern "C-unwind" fn(usize, u32);

/// Studio registers a DataModel with its plugin ribbon, but leaves the managers' tables behind
/// when the test ends. On the next registration retire only IDs whose DataModel has expired.
unsafe extern "C-unwind" fn register_model(
    host: usize,
    kind: u32,
    id: u32,
    model: *mut [usize; 2],
) {
    /// The host, the ID, the weak pointer and the kind.
    type Model = (usize, u32, [usize; 2], u32);
    static MODELS: Mutex<Vec<Model>> = Mutex::new(Vec::new());
    // SAFETY: registration consumes the weak pointer. Keep our own weak reference until the
    // next registration for this ID or until its strong count reaches zero.
    unsafe {
        let count = (*model)[1];
        let mut models = MODELS.lock().unwrap();
        let gone: Vec<_> = models
            .extract_if(.., |(owner, key, weak, _)| {
                (*owner == host && *key == id) || counts(weak[1])[0].load(Acquire) == 0
            })
            .collect();
        if count != 0 && id != 0 {
            counts(count)[1].fetch_add(1, Relaxed);
            models.push((host, id, *model, kind));
        }
        if INSERT[0].load(Relaxed) != 0 {
            let mut retired = RETIRED.lock().unwrap();
            for &(owner, key, ..) in &gone {
                if owner == host && key != id {
                    retired.push_front(key);
                }
            }
            retired.retain(|key| *key != id && !models.iter().any(|&(_, live, ..)| live == *key));
            retired.truncate(32);
        }
        drop(models);
        let register: Register = std::mem::transmute(REGISTER_MODEL[0].load(Relaxed));
        // The setter owns a separate weak reference. Replace it with an empty one. The array
        // by game type can still be live. The setter can wait for a lock of Studio's while its
        // thread goes on with another registration, so `MODELS` is free here.
        let by_id = RIBBON_BY_ID.load(Relaxed) as *const u8;
        if !by_id.is_null() && by_id.read_volatile() != 0 {
            for &(owner, key, ..) in &gone {
                if owner != host || key == id {
                    continue;
                }
                register(host, kind, key, &mut [0; 2]);
                // A new model can have come with this ID meanwhile.
                let models = MODELS.lock().unwrap();
                let new = models.iter().find(|m| (m.0, m.1) == (host, key)).copied();
                if let Some((.., weak, _)) = new {
                    counts(weak[1])[1].fetch_add(1, Relaxed);
                }
                drop(models);
                if let Some((.., mut weak, kind)) = new {
                    register(host, kind, key, &mut weak);
                }
            }
        }
        register(host, kind, id, model);
        let retire: Retire = std::mem::transmute(RETIRE_MODEL.load(Relaxed));
        for (owner, key, weak, _) in gone {
            release::<1>(weak[1]);
            if owner == host && key != id {
                // Registration can run on a worker. The managers live on the Qt thread. The
                // interface is 16 bytes into the ribbon QObject, which owns the queued call.
                let remove = move || {
                    if !MODELS
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|&(h, k, ..)| (h, k) == (host, key))
                    {
                        retire(host, key);
                    }
                };
                let _ = crate::qt::invoke_for(host - 16, remove, 2);
            }
        }
    }
}

type Insert = unsafe extern "C-unwind" fn(usize, usize, *const u32) -> usize;

#[repr(C)]
struct RelayState<const LABELS: usize, const EXTRA: usize> {
    id: u32,
    _padding: MaybeUninit<u32>,
    flags: [u8; 3],
    labels: [MaybeUninit<[usize; 4]>; LABELS],
    shortcut_set: [u8; EXTRA],
}

/// The relay holds its lock. Reuse an expired model's record under a new ID.
/// Actions add a default shortcut and a flag to the two button strings.
unsafe extern "C-unwind" fn relay_state<const LABELS: usize, const EXTRA: usize>(
    map: usize,
    out: usize,
    key: *const u32,
) -> usize {
    // SAFETY: prep checked the records and their defaults. Studio moves the strings
    // and rebuilds the index using the same record size.
    unsafe {
        let insert: Insert = std::mem::transmute(INSERT[EXTRA].load(Relaxed));
        let count = *(map as *const u32) as usize;
        if count > 0 {
            let data = *((map + 32) as *const *mut RelayState<LABELS, EXTRA>);
            let rows = std::slice::from_raw_parts_mut(data, count);
            let retired = RETIRED.lock().unwrap();
            if !retired.is_empty()
                && !rows.iter().any(|r| r.id == *key)
                && let Some(row) = rows.iter_mut().find(|r| retired.contains(&r.id))
            {
                row.id = *key;
                row.flags = [1, 0, 1];
                row.shortcut_set = [0; EXTRA];
                let mut empty = [0usize, 0, 0, 15];
                for label in &mut row.labels {
                    pair(&ASSIGN)(label.as_mut_ptr() as usize, empty.as_mut_ptr() as usize);
                }
                std::mem::transmute::<usize, Call>(REHASH[EXTRA].load(Relaxed))(map);
            }
        }
        insert(map, out, key)
    }
}

/// Let go of a weak pointer, `N` = 1, or of a strong one.
unsafe fn release<const N: usize>(count: usize) {
    // SAFETY: as above. Its first two methods destroy the object and the count.
    unsafe {
        if counts(count)[N].fetch_sub(1, AcqRel) == 1 {
            let methods = *(count as *const *const usize);
            std::mem::transmute::<usize, Call>(*methods.add(N))(count);
            if N == 0 {
                release::<1>(count);
            }
        }
    }
}

/// `(streams)`: one of their sides, made when it is asked for first. That is the time to let go of
/// streams that nobody has any more but their own sides.
unsafe extern "C-unwind" fn side<const N: usize>(streams: usize) -> usize {
    // SAFETY: the engine's own function, argument and fields: two shared pointers, and a weak one to
    // the streams themselves.
    unsafe {
        let sides =
            |of: usize| (SIDES.each_ref()).map(|at| (of + at.load(Relaxed)) as *mut [usize; 2]);
        let new = (*sides(streams)[N])[1] == 0;
        let result = std::mem::transmute::<usize, Side>(SIDE[N].load(Relaxed))(streams);
        // Publish only complete cycles. A concurrent scan must not see a half-built pair.
        if new && sides(streams).iter().all(|s| (**s)[1] != 0) {
            let mut retired = Vec::new();
            let mut all = STREAMS.lock().unwrap();
            let gone: Vec<_> = all
                .extract_if(.., |[streams, count]| {
                    let Some(_held) = lock_weak(*count) else {
                        return true;
                    };
                    // Weak counts include the control block and weak_from_this. The stream
                    // also has our weak reference and the temporary strong reference above.
                    let refs = |c| counts(c).map(|n| n.load(Acquire));
                    if refs(*count) != [3, 3] {
                        return false;
                    }
                    let pair = sides(*streams);
                    if !pair
                        .iter()
                        .all(|s| (**s)[1] != 0 && refs((**s)[1]) == [1, 2])
                    {
                        return false;
                    }
                    retired.push(pair.map(|s| s.replace([0; 2])[1]));
                    true
                })
                .collect();
            let count = *((streams + 0x10) as *const usize);
            counts(count)[1].fetch_add(1, Relaxed);
            all.push([streams, count]);
            drop(all);
            for side in retired.into_iter().flatten() {
                release::<0>(side);
            }
            for [_, count] in gone {
                release::<1>(count);
            }
        }
        result
    }
}

/// `(stream, what)` closes when it is asked for all of it. It has a weak pointer to itself.
unsafe extern "C-unwind" fn close(stream: usize, what: usize) {
    // SAFETY: the engine's own functions, argument and field.
    unsafe {
        let closes = std::mem::transmute::<usize, Two>(CLOSE[0].load(Relaxed));
        if what != usize::MAX - 1 {
            return closes(stream, what);
        }
        let mut closed = CLOSED.lock().unwrap();
        let gone: Vec<_> = closed
            .extract_if(.., |c| counts(c[1])[0].load(Acquire) == 0)
            .collect();
        let again = closed.iter().any(|c| c[0] == stream);
        if !again {
            let count = *((stream + 0x10) as *const usize);
            counts(count)[1].fetch_add(1, Relaxed);
            closed.push([stream, count]);
        }
        drop(closed);
        for [_, count] in gone {
            release::<1>(count);
        }
        if again {
            std::mem::transmute::<usize, Call>(STOP.load(Relaxed))(stream);
        } else {
            closes(stream, what);
        }
    }
}

/// The periodic timer holds a weak pointer to ModerationService. Once the
/// service dies, every subsequent tick fails to lock it and does nothing.
unsafe extern "C-unwind" fn destroy(service: usize, flags: usize) -> usize {
    // SAFETY: the service still holds the timer until its original destructor
    // runs. The timer's closure starts with the weak pointer to the service.
    unsafe {
        let timer = service + TIMER.load(Relaxed);
        let data = *(timer as *const usize);
        if data != 0 {
            let [owner, count] = *((data + 8) as *const [usize; 2]);
            if owner == service && count != 0 && counts(count)[0].load(Acquire) == 0 {
                let cancel: unsafe extern "C-unwind" fn(usize) -> bool =
                    std::mem::transmute(CANCEL.load(Relaxed));
                cancel(timer);
            }
        }
        pair(&DESTROY[0])(service, flags)
    }
}

/// When the JSON outgrows LocalStorage's 512 KiB arena, every further growth
/// abandons a heap buffer. Start just the output stack with RapidJSON's own
/// allocator so it uses realloc throughout, as the nesting stack already does.
unsafe extern "C-unwind" fn new_writer(this: usize, arena: usize, kind: u32) -> *mut *mut usize {
    // SAFETY: the constructor returns this with the output stack still empty.
    unsafe {
        let init: NewWriter = std::mem::transmute(NEW_WRITER.load(Acquire));
        let output = init(this, arena, kind);
        **output = 0;
        output
    }
}

unsafe fn release_stack(stack: usize) {
    // SAFETY: only a stack with its own arena-less allocator used heap realloc.
    unsafe {
        let [allocator, own, buffer] = *(stack as *const [usize; 3]);
        if own != 0 && allocator == own && *(own as *const usize) == 0 && buffer != 0 {
            std::mem::transmute::<usize, Call>(DELETE.load(Relaxed))(buffer);
        }
    }
}

unsafe extern "C-unwind" fn writer(this: usize, flags: usize) -> usize {
    // SAFETY: both stacks are live. Studio deletes their allocators after this call.
    unsafe {
        release_stack(this + 0x18);
        if NEW_WRITER.load(Acquire) != 0 {
            release_stack(*((this + 0x10) as *const usize));
        }
        pair(&WRITER[0])(this, flags)
    }
}

/// Every copy adds the same save of GridSize. Neither callback captures anything
/// from the copy: both take the DataModel they are called with.
unsafe fn duplicate_grid(tasks: usize, task: usize) -> Option<usize> {
    const GRID: &str = "GridSizeContextProvider-SaveGridSize";
    // SAFETY: vector of 0x70-byte DataModelTasks, each beginning with a std::string.
    unsafe {
        let grid = |at| {
            *((at + 0x10) as *const usize) == GRID.len() && crate::beta_features::string(at) == GRID
        };
        if grid(task) {
            let [first, end] = *(tasks as *const [usize; 2]);
            // Same two functions and the same four settings between them.
            let state = |at: usize| [0x38, 0x40, 0x48, 0x68].map(|o| *((at + o) as *const usize));
            return (first..end)
                .step_by(0x70)
                .find(|&at| grid(at) && state(at) == state(task));
        }
        None
    }
}

unsafe extern "C-unwind" fn add_task(tasks: usize, task: usize) -> usize {
    // SAFETY: the manager destroys the argument even when it was not moved.
    unsafe { duplicate_grid(tasks, task).unwrap_or_else(|| pair(&ADD_TASK)(tasks, task)) }
}

unsafe extern "C-unwind" fn register_task(manager: usize, task: usize) {
    let &(field, drop) = TASK_VECTOR.get().unwrap();
    // SAFETY: this method owns the argument. Either Studio consumes it or
    // we call its destructor exactly once when skipping the inline append.
    unsafe {
        if duplicate_grid(*((manager + field) as *const usize), task).is_some() {
            drop(task);
        } else {
            std::mem::transmute::<usize, Two>(REGISTER_TASK[0].load(Relaxed))(manager, task);
        }
    }
}

unsafe extern "C-unwind" fn actions(service: usize, old: usize, new: usize) {
    // SAFETY: the engine's own functions and arguments.
    unsafe {
        std::mem::transmute::<usize, Provide>(ACTIONS[0].load(Relaxed))(service, old, new);
        if new != 0 {
            return;
        }
        std::mem::transmute::<usize, Call>(UNBIND.load(Relaxed))(service);
        // On a short test, core actions can survive Close. UnbindAllActions skips them.
        // Each entry starts with its name, which Studio takes by value (an MSVC string).
        let Some(&(offset, core, copy, remove)) = CORE_ACTIONS.get() else {
            return;
        };
        let bindings = service + offset;
        let list = (bindings + core) as *const [usize; 2];
        loop {
            let [first, end] = *list;
            if first == end {
                break;
            }
            let mut name = [0usize; 4];
            remove(bindings, copy(name.as_mut_ptr() as usize, first));
            if (*list)[1] == end {
                break;
            }
        }
    }
}

/// What counts an object of the place, which has a weak pointer to itself, and what is above it.
pub(crate) unsafe fn count_of(object: usize) -> usize {
    // SAFETY: the caller knows that the object is there.
    unsafe { *((object + 0x10) as *const usize) }
}

/// Where an object has the one it is in; 0 when `renium-prep` did not find it.
pub(crate) static PARENT: AtomicUsize = AtomicUsize::new(0);

pub(crate) unsafe fn above(object: usize) -> usize {
    // SAFETY: as above.
    unsafe { *((object + PARENT.load(Relaxed)) as *const usize) }
}

/// The last one above it, of a place its DataModel.
pub(crate) unsafe fn root(mut object: usize) -> usize {
    if PARENT.load(Relaxed) != 0 {
        // SAFETY: as above, and nobody moves it meanwhile.
        while let up @ 1.. = unsafe { above(object) } {
            object = up;
        }
    }
    object
}

/// If one of `holders` has `object` somewhere in it.
///
/// # Safety
/// The place of `object` is locked.
pub(crate) unsafe fn within(mut object: usize, holders: &[usize]) -> bool {
    // SAFETY: as in `root`.
    while let up @ 1.. = unsafe { above(object) } {
        if holders.contains(&up) {
            return true;
        }
        object = up;
    }
    false
}

/// What an object of the `kind` holds, itself or by its state: shared pointers.
unsafe fn pins(kind: usize, object: usize) -> Vec<*mut [usize; 2]> {
    let mut pins = Vec::new();
    let own = PINS[kind].iter().map(|at| at.load(Relaxed));
    pins.extend(own.filter(|at| *at != 0).map(|at| (object + at) as *mut _));
    let [state, inside @ ..] = STATE.each_ref().map(|at| at.load(Relaxed));
    // SAFETY: the caller knows that the object is there, and it alone holds this state.
    unsafe {
        if kind == 2 && state != 0 {
            let [_, count] = *((object + state) as *const [usize; 2]);
            if count != 0 && counts(count)[0].load(Acquire) == 1 {
                pins.extend(inside.map(|at| (count + at) as *mut _));
            }
        }
        pins.retain(|pin: &*mut [usize; 2]| (**pin)[1] != 0);
    }
    pins
}

/// `(sign or drag detector, what happened)`: it, or something above it, came under another object.
unsafe extern "C-unwind" fn moved<const N: usize>(object: usize, what: usize) {
    // SAFETY: the engine's own function, arguments and fields. Each count has a weak pointer here.
    unsafe {
        std::mem::transmute::<usize, Two>(MOVED[N][0].load(Relaxed))(object, what);
        let count = count_of(object);
        if count != 0 && counts(count)[0].load(Acquire) != 0 {
            let mut pinned = PINNED.lock().unwrap();
            if pinned.insert(count, (N, object)).is_none() {
                counts(count)[1].fetch_add(1, Relaxed);
            }
            if pinned.len() > MOST.load(Relaxed) {
                pinned.retain(|count, _| {
                    let there = counts(*count)[0].load(Acquire) != 0;
                    if !there {
                        release::<1>(*count);
                    }
                    there
                });
                MOST.store(2 * pinned.len().max(512), Relaxed);
            }
        }
    }
}

/// Parts signs and drag detectors from what they hold, if only they keep it: nobody else holds them or
/// anything that is above them, so nobody can come to it any more. For the main thread while the engine
/// rests and no copy of the place is left, with the open place locked: others move what is in that.
pub fn let_go() {
    if PARENT.load(Relaxed) == 0 {
        return;
    }
    // SAFETY: what is held here is there, and so is what is above it. Nobody moves objects meanwhile.
    unsafe {
        let mut held = Vec::new();
        PINNED.lock().unwrap().retain(|count, (kind, object)| {
            let strong = lock_weak(*count);
            if strong.is_none() {
                release::<1>(*count);
            }
            strong.map(|s| held.push((*kind, *object, s))).is_some()
        });
        // Who holds an object, as the place in `held`.
        let mut holders: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, (kind, object, _)) in held.iter().enumerate() {
            for pin in pins(*kind, *object) {
                holders.entry((*pin)[0]).or_default().push(i);
            }
        }
        let ours: HashSet<usize> = held.iter().map(|h| h.1).collect();
        // By the top of what they are in: whether others hold something between, and which of these do.
        let mut groups: HashMap<usize, (bool, Vec<usize>)> = HashMap::new();
        let mut tops = Vec::new();
        for (_, object, _) in &held {
            let (mut at, mut others, mut by) = (*object, false, Vec::<usize>::new());
            loop {
                let (up, count) = (above(at), count_of(at));
                let known = holders.get(&at).map_or(&[][..], |h| h);
                let all = known.len() + usize::from(up != 0) + usize::from(ours.contains(&at));
                others |= count == 0 || counts(count)[0].load(Acquire) as usize != all;
                by.extend(known);
                if up == 0 {
                    break;
                }
                at = up;
            }
            let group = groups.entry(at).or_default();
            group.0 |= others;
            group.1.extend(by);
            tops.push(at);
        }
        // What is held by something that stays, stays as well.
        while let Some(top) = (groups.iter())
            .find(|(_, (others, by))| !others && by.iter().any(|i| groups[&tops[*i]].0))
            .map(|(top, _)| *top)
        {
            groups.entry(top).or_default().0 = true;
        }
        for ((kind, object, _), top) in held.iter().zip(&tops) {
            if !groups[top].0 {
                for pin in pins(*kind, *object) {
                    release::<0>(pin.replace([0; 2])[1]);
                }
            }
        }
    }
}

/// `(records, shared record, weak object, lock)`: the record of an object, if it has one.
type Record = unsafe extern "C-unwind" fn(usize, *mut [usize; 2], usize, usize) -> usize;

/// Studio asks for the record of a parent, to give the child one too and note it there. What it
/// notes counts only once somebody has asked for the children, which reads them all from the
/// place first. Until then headless has no use for either, so the parent has no record.
unsafe extern "C-unwind" fn record(
    records: usize,
    out: *mut [usize; 2],
    message: usize,
    lock: usize,
) -> usize {
    // SAFETY: the engine's own function and fields. Its caller holds the lock of the records.
    unsafe {
        let find = std::mem::transmute::<usize, Record>(RECORD.load(Acquire));
        let found = find(records, out, message, lock);
        let [parent, uses] = *out;
        if parent != 0
            && *((parent + ASKED.load(Relaxed)) as *const u32) != 1
            && !children_heard(parent)
        {
            // The message has the child after the parent. A record it has already must learn of
            // its new parent.
            let mut child = [0; 2];
            find(records, &mut child, message + 0x10, lock);
            if child[1] == 0 {
                *out = [0; 2];
                release::<0>(uses);
            } else {
                release::<0>(child[1]);
            }
        }
        found
    }
}

/// Does anybody listen to the children of the object with this record?
unsafe fn children_heard(record: usize) -> bool {
    let Some(&[_, try_lock, unlock, _]) = MEM_SIGNALS.get() else {
        return true;
    };
    // SAFETY: Studio's list of what is listened to, 2 for children, each with a tree of objects
    // behind a lock; `renium-prep` checks where they lie. The caller is what adds to the list.
    unsafe {
        let ends = *((*((record + 0x20) as *const usize) + 0x48) as *const usize);
        let mut kind = *(ends as *const usize);
        while kind != ends && *((kind + 0x10) as *const u32) != 2 {
            kind = *(kind as *const usize);
        }
        if kind == ends {
            return false;
        }
        let tree = *((kind + 0x18) as *const usize);
        if !std::mem::transmute::<usize, TryLock>(try_lock)(tree + 0x10) {
            return true;
        }
        let object = *((record + 0x18) as *const usize);
        // A `Node` with the second half of its key, and the listeners' number at the end.
        let head = *((tree + 0x28) as *const *const [usize; 9]);
        let mut node = (*head)[1] as *const [usize; 9];
        while (*node)[3] >> 8 & 1 == 0 && (*node)[5] != object {
            node = (*node)[if (*node)[5] < object { 2 } else { 0 }] as _;
        }
        let heard = (*node)[3] >> 8 & 1 == 0 && (*node)[8] != 0;
        std::mem::transmute::<usize, Call>(unlock)(tree + 0x10);
        heard
    }
}

/// `(.., records)` hears of an object that was taken out: `(.., parent, .., weak object, destroyed)`. The
/// record of one that wasn't destroyed goes once the object is gone.
unsafe extern "C-unwind" fn removed(hears: usize, message: usize) -> usize {
    // SAFETY: the engine's own function, arguments and fields. Each weak pointer here counts.
    unsafe {
        let message_of = *(message as *const usize);
        if *((message_of + 0x30) as *const u8) == 0 {
            return pair(&REMOVED)(hears, message);
        }
        let records = *((hears + 8) as *const usize);
        let [object, uses] = *((message_of + 0x18) as *const [usize; 2]);
        let destroyed = *((message_of + 0x28) as *const bool);
        let mut track = uses != 0 && !destroyed;
        let mut pending = LEFT.lock().unwrap();
        let gone: Vec<_> = pending
            .extract_if(.., |l| {
                // One watch per proxy and object. After the proxy dies, duplicate
                // watches would each keep the other's weak count above one.
                if l[0] == records && l[2] == uses {
                    track = false;
                    return destroyed;
                }
                let [strong, weak] = counts(l[2]);
                // A test's proxy can disappear before its next notification. Once our
                // weak pointer is the only one left, its record is gone too.
                strong.load(Acquire) == 0 && (l[0] == records || weak.load(Acquire) == 1)
            })
            .collect();
        if track {
            counts(uses)[1].fetch_add(1, Relaxed);
            pending.push([records, object, uses]);
        }
        drop(pending);
        for left in gone {
            // Studio handles Destroy for the current object itself.
            if left[0] == records && left[2] != uses {
                pair(&FORGET)(records, left[1..].as_ptr() as usize);
            }
            release::<1>(left[2]);
        }
        pair(&REMOVED)(hears, message)
    }
}
