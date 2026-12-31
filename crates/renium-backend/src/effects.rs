//! Particles in headless. The engine moves them with the frames it draws: what was emitted while nobody
//! looked would be as old as the whole time without a picture, and a fountain that has run for minutes
//! would begin with the first one. Here all of that keeps its time, and the first frame after such a
//! pause gives each emitter what it did meanwhile. A trail goes through the places its ends had in each
//! frame, so those are noted in every frame.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Rules {
    made: [u32; 2],
    made_prologue: [u8; 2],
    update: [u32; 2],
    update_prologue: [u8; 2],
    emit: u32,
    clear: u32,
    enable: u32,
    enable_prologue: u8,
    step: u32,
    step_prologue: u8,
    forward: u32,
    receiver: u32,
    count: u32,
    settings: u32,
    enabled: u32,
    of: [u32; 2],
    emitter: u32,
    emitters: Vec<u32>,
    frames: u32,
    life: u32,
    speed: u32,
    flat: Flat,
    names: Names,
    trails: Trails,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Names {
    draw: u32,
    of: u32,
    forget: u32,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Flat {
    hooks: [u32; 5],
    prologues: [u8; 5],
    set_rate: u32,
    state_of: u32,
    enabled: u32,
    state: u32,
    rate: u32,
    forward: u32,
    emits: u32,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Trails {
    provide: u32,
    cleared: u32,
    cleared_prologue: u8,
    clears: u32,
    place: u32,
    step: u32,
    push: u32,
    ends: u32,
    lasts: u32,
    least: u32,
    enabled: u32,
    parent: u32,
    view: u32,
    stepped: u32,
    of: u32,
    points: u32,
    strand: u32,
    moves: u32,
    on: u32,
    held: u32,
    places: u32,
    shortest: u32,
    life: u32,
}

/// The longest a particle lives.
const LIFE: Duration = Duration::from_secs(20);
/// The longest time the engine's own steps take a frame for.
const PAUSE: Duration = Duration::from_millis(66);
/// The engine's step, `1 / FRAMES`.
const FRAMES: f32 = 60.;

#[derive(Clone, Copy)]
enum News {
    /// Made, or cleared.
    New,
    Emit(i32),
    Enabled(bool),
}

/// What happened to which emitter or explosion, for as long as a particle can be left of it.
static NEWS: Mutex<VecDeque<(Instant, usize, News)>> = Mutex::new(VecDeque::new());
/// When each view drew last.
static DRAWN: Mutex<Vec<(usize, Instant)>> = Mutex::new(Vec::new());
/// The view that draws, and what each has of the emitters in the interface and of the figures.
static VIEW: AtomicUsize = AtomicUsize::new(0);
static KNOWN: Mutex<Option<HashSet<(usize, usize)>>> = Mutex::new(None);

/// The last pause.
struct CatchUp {
    since: Instant,
    now: Instant,
    /// The last time that nobody had looked for a while. What a new view shows arrives over some frames.
    looked: Instant,
    /// The emitters and trails that are up to date.
    done: HashSet<usize>,
}
static CATCH_UP: Mutex<Option<CatchUp>> = Mutex::new(None);
/// The first frame after it is under way.
static CATCHING: AtomicBool = AtomicBool::new(false);
const ARRIVES: Duration = Duration::from_secs(5);

/// Both ends of a trail in one frame, the `first` since it was turned on.
#[derive(Clone, Copy)]
struct Ends {
    time: Instant,
    places: [[f32; 3]; 2],
    first: bool,
}

/// A trail in a DataModel, and where it was for as long as that shows.
#[derive(Default)]
struct Trail {
    provider: usize,
    on: bool,
    ends: VecDeque<Ends>,
}
static TRAILS: Mutex<Option<HashMap<usize, Trail>>> = Mutex::new(None);

/// One end of a trail as the engine draws it.
#[repr(C)]
struct Point {
    place: [f32; 3],
    left: f32,
    long: f32,
    along: f32,
    strand: u32,
}

static RULES: OnceLock<(usize, Rules)> = OnceLock::new();
static MADE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static UPDATE: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static ENABLE: AtomicUsize = AtomicUsize::new(0);
static STEP: AtomicUsize = AtomicUsize::new(0);
static FLAT: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];
static FIGURE: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
static PROVIDE: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
static FREED: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
static CLEARED: AtomicUsize = AtomicUsize::new(0);
static CLEARS: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];
static TRAIL: [AtomicUsize; 1] = [const { AtomicUsize::new(0) }; 1];

thread_local! {
    /// The steps under way here are those of a replay.
    static REPLAY: Cell<bool> = const { Cell::new(false) };
}

fn life_ago(now: Instant) -> Instant {
    now.checked_sub(LIFE).unwrap_or(now)
}

fn note(of: usize, what: News) {
    let now = Instant::now();
    let mut news = NEWS.lock().unwrap();
    while news.front().is_some_and(|n| now - n.0 > LIFE) {
        news.pop_front();
    }
    news.push_back((now, of, what));
}

pub fn before_frame(view: usize) {
    let now = Instant::now();
    let drawn = DRAWN.lock().unwrap();
    let last = drawn.iter().find(|d| d.0 == view).map(|d| d.1);
    VIEW.store(view, Relaxed);
    if last.is_none_or(|last| now - last > PAUSE) {
        let mut catch_up = CATCH_UP.lock().unwrap();
        let looked = (catch_up.as_ref())
            .filter(|_| last.is_some_and(|last| now - last < PAUSE * 4))
            .map_or(now, |c| c.looked);
        *catch_up = Some(CatchUp {
            since: last.unwrap_or(life_ago(now)),
            now,
            looked,
            done: HashSet::new(),
        });
        CATCHING.store(true, Relaxed);
    }
}

/// Whether the view that draws has `what` for the first time.
fn first(what: usize) -> bool {
    let mut known = KNOWN.lock().unwrap();
    (known.get_or_insert_default()).insert((VIEW.load(Relaxed), what))
}

/// The view was destroyed. Another one can get its address.
pub fn gone(view: usize) {
    if let Some(known) = KNOWN.lock().unwrap().as_mut() {
        known.retain(|k| k.0 != view);
    }
}

/// The window's view goes on with another renderer.
pub fn renewed() {
    gone(VIEW.load(Relaxed));
    if let Some((base, rules)) = RULES.get()
        && FIGURE[0].load(Relaxed) == 0
    {
        let ours = [figure as *const () as usize];
        // SAFETY: a slot of the mapped host image, per the manifest.
        unsafe { crate::frame::replace_slots(base + rules.names.draw as usize, ours, &FIGURE) };
    }
}

pub fn after_frame(view: usize) {
    let now = Instant::now();
    let mut drawn = DRAWN.lock().unwrap();
    drawn.retain(|d| d.0 != view && now - d.1 < LIFE);
    drawn.push((view, now));
    CATCHING.store(false, Relaxed);
}

unsafe fn at<T: Copy>(of: usize, by: u32) -> T {
    unsafe { *((of + by as usize) as *const T) }
}

/// The steps an emitter makes in `time`.
unsafe fn steps(emitter: usize, time: Duration) -> u32 {
    let speed: f32 = unsafe { at(emitter, RULES.get().unwrap().1.speed) };
    (time.as_secs_f32() * speed * FRAMES) as u32
}

/// The steps after which nothing is left of what an emitter had.
unsafe fn whole_life(emitter: usize) -> u32 {
    let life: f32 = unsafe { at(emitter, RULES.get().unwrap().1.life) };
    (life * FRAMES) as u32 + 1
}

fn done(emitter: usize) {
    if let Some(c) = &mut *CATCH_UP.lock().unwrap() {
        c.done.insert(emitter);
    }
}

unsafe extern "C-unwind" fn made<const N: usize>(this: usize, of: usize) -> usize {
    type Make = extern "C-unwind" fn(usize, usize) -> usize;
    let make = unsafe { std::mem::transmute::<usize, Make>(MADE[N].load(Relaxed)) };
    note(this, News::New);
    make(this, of)
}

/// In place of the receivers of `Emit` and `Clear`, which do nothing but this to the count.
unsafe extern "C-unwind" fn emit<const CLEAR: bool>(receiver: usize, more: i32) {
    let rules = &RULES.get().unwrap().1;
    unsafe {
        let of: usize = at(receiver, rules.receiver);
        let count = (of + rules.count as usize) as *mut i32;
        *count = if CLEAR {
            0
        } else {
            (*count).wrapping_add(more)
        };
        note(of, if CLEAR { News::New } else { News::Emit(more) });
    }
}

unsafe extern "C-unwind" fn enable(settings: usize, on: bool) {
    let rules = &RULES.get().unwrap().1;
    let of = settings - rules.settings as usize;
    unsafe {
        if at::<bool>(of, rules.enabled) != on {
            note(of, News::Enabled(on));
        }
        std::mem::transmute::<usize, extern "C-unwind" fn(usize, bool)>(ENABLE.load(Relaxed))(
            settings, on,
        );
    }
}

/// What brings the emitter `object` draws up to date: its settings first, then it emits what is counted
/// and goes the asked number of steps on. With both given for each of the news, that replays the pause.
unsafe extern "C-unwind" fn update(object: usize) {
    // SAFETY: the engine's own function and objects, while it does the same.
    let own: extern "C-unwind" fn(usize) = unsafe { std::mem::transmute(UPDATE[0].load(Relaxed)) };
    let rules = &RULES.get().unwrap().1;
    let of: usize = unsafe { at(object, rules.of[0]) };
    let emitter = || unsafe { at::<usize>(object, rules.emitter) };
    let Some(missed) = missed(of, emitter() == 0) else {
        return own(object);
    };
    unsafe {
        let count = (of + rules.count as usize) as *mut i32;
        let enabled = (of + rules.enabled as usize) as *mut bool;
        let forward = (object + rules.frames as usize) as *mut u32;
        let all = count.replace(0);
        own(object);
        let emitter = emitter();
        if emitter == 0 {
            *count = all;
            return own(object);
        }
        *enabled = missed.on().unwrap_or(*enabled);
        missed.replay(emitter, |steps, next| {
            *forward = steps;
            own(object);
            match next {
                News::New => {}
                News::Emit(n) => *count = n,
                News::Enabled(on) => *enabled = on,
            }
        });
    }
}

/// What an emitter did while nothing was drawn.
struct Missed {
    start: Instant,
    now: Instant,
    news: Vec<(Instant, News)>,
}

/// Nothing, as a rule. One that is `new` on the side that draws missed all it ever did.
fn missed(of: usize, new: bool) -> Option<Missed> {
    let now = Instant::now();
    let since = (CATCH_UP.lock().unwrap().as_ref())
        .filter(|c| of != 0 && (CATCHING.load(Relaxed) || new && now - c.looked < ARRIVES))
        .map(|c| c.since)?;
    let mut news: Vec<_> = {
        let news = NEWS.lock().unwrap();
        let news = news.iter().filter(|n| n.1 == of && (new || n.0 > since));
        news.map(|n| (n.0, n.2)).collect()
    };
    if !new && news.is_empty() {
        return None;
    }
    let start = match news.iter().rposition(|n| matches!(n.1, News::New)) {
        Some(n) => news.drain(..=n).next_back().unwrap().0,
        None if new => life_ago(now),
        None => since,
    };
    Some(Missed { start, now, news })
}

impl Missed {
    /// Whether it was on at the start, if that changed since.
    fn on(&self) -> Option<bool> {
        self.news.iter().find_map(|n| match n.1 {
            News::Enabled(on) => Some(!on),
            _ => None,
        })
    }

    /// Has `go` take the `emitter` some steps on and then do what came next, until now.
    unsafe fn replay(self, emitter: usize, mut go: impl FnMut(u32, News)) {
        let mut gone = 0;
        REPLAY.set(true);
        for (time, next) in self.news.into_iter().chain([(self.now, News::New)]) {
            let to = unsafe { steps(emitter, time.saturating_duration_since(self.start)) };
            go(
                to.saturating_sub(gone).min(unsafe { whole_life(emitter) }),
                next,
            );
            gone = to;
        }
        REPLAY.set(false);
        done(emitter);
    }
}

/// An emitter of the interface has a state that both sides share.
unsafe extern "C-unwind" fn made_flat(this: usize, of: usize) -> usize {
    type Make = extern "C-unwind" fn(usize, usize) -> usize;
    let state_of = RULES.get().unwrap().1.flat.state_of;
    unsafe {
        let made = std::mem::transmute::<usize, Make>(FLAT[0].load(Relaxed))(this, of);
        note(at(this, state_of), News::New);
        made
    }
}

unsafe extern "C-unwind" fn emit_flat<const CLEAR: bool>(receiver: usize, more: i32) {
    let rules = &RULES.get().unwrap().1;
    let own = FLAT[1 + usize::from(CLEAR)].load(Relaxed);
    unsafe {
        let state = at(at(receiver, rules.receiver), rules.flat.state_of);
        note(state, if CLEAR { News::New } else { News::Emit(more) });
        std::mem::transmute::<usize, extern "C-unwind" fn(usize, i32)>(own)(receiver, more);
    }
}

/// Some of its properties go into the state.
unsafe extern "C-unwind" fn publish(this: usize, part: u32) {
    let r = &RULES.get().unwrap().1.flat;
    unsafe {
        let state: usize = at(this, r.state_of);
        let was: bool = at(state, r.enabled);
        std::mem::transmute::<usize, extern "C-unwind" fn(usize, u32)>(FLAT[3].load(Relaxed))(
            this, part,
        );
        let on: bool = at(state, r.enabled);
        if on != was {
            note(state, News::Enabled(on));
        }
    }
}

/// Once a frame: clears, goes the asked number of steps on, then emits what was counted.
unsafe extern "C-unwind" fn burst(item: usize, emitter: usize) {
    type Burst = extern "C-unwind" fn(usize, usize);
    type Rate = extern "C-unwind" fn(usize, f32);
    let (base, rules) = RULES.get().unwrap();
    let r = &rules.flat;
    // SAFETY: as in `update`.
    unsafe {
        let own = std::mem::transmute::<usize, Burst>(FLAT[4].load(Relaxed));
        let Some(missed) = missed(at(item, r.state), first(item)) else {
            return own(item, emitter);
        };
        let set_rate = std::mem::transmute::<usize, Rate>(base + r.set_rate as usize);
        let turn = |on: bool| set_rate(emitter, f32::from(on) * at::<f32>(item, r.rate));
        let forward = (item + r.forward as usize) as *mut u32;
        let emits = (item + r.emits as usize) as *mut i32;
        *emits = 0;
        own(item, emitter);
        if let Some(on) = missed.on() {
            turn(on);
        }
        missed.replay(emitter, |steps, next| {
            *forward = steps;
            if let News::Emit(n) = next {
                *emits = n;
            }
            own(item, emitter);
            if let News::Enabled(on) = next {
                turn(on);
            }
        });
    }
}

/// Draws a figure's name and health. It keeps them for the renderer that had them first.
unsafe extern "C-unwind" fn figure(this: usize, on: usize) {
    let (base, rules) = RULES.get().unwrap();
    let r = &rules.names;
    unsafe {
        if first(this) {
            let forget = base + r.forget as usize;
            std::mem::transmute::<usize, extern "C-unwind" fn(usize)>(forget)(this - r.of as usize);
        }
        let draw = FIGURE[0].load(Relaxed);
        std::mem::transmute::<usize, extern "C-unwind" fn(usize, usize)>(draw)(this, on);
    }
}

/// An explosion's emitters burst when they are made.
unsafe extern "C-unwind" fn explosion(object: usize) {
    let (base, rules) = RULES.get().unwrap();
    // SAFETY: as in `update`.
    unsafe {
        type Update = extern "C-unwind" fn(usize);
        std::mem::transmute::<usize, Update>(UPDATE[1].load(Relaxed))(object);
        type Forward = extern "C-unwind" fn(usize, u32);
        let forward: Forward = std::mem::transmute(base + rules.forward as usize);
        let of: usize = at(object, rules.of[1]);
        let made = NEWS
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|n| n.1 == of)
            .map(|n| n.0);
        let age = made.map_or(LIFE, |made| made.elapsed());
        REPLAY.set(true);
        for emitter in rules.emitters.iter().map(|&by| at::<usize>(object, by)) {
            if emitter != 0 {
                forward(emitter, steps(emitter, age).min(whole_life(emitter)));
                done(emitter);
            }
        }
        REPLAY.set(false);
    }
}

/// A step of one emitter, over the time since the last frame but not over a pause.
unsafe extern "C-unwind" fn step(emitter: usize, by: f32, more: f32, room: usize, detail: u32) {
    type Step = extern "C-unwind" fn(usize, f32, f32, usize, u32);
    let own = unsafe { std::mem::transmute::<usize, Step>(STEP.load(Relaxed)) };
    if !CATCHING.load(Relaxed) || REPLAY.get() {
        return own(emitter, by, more, room, detail);
    }
    let pause = match &mut *CATCH_UP.lock().unwrap() {
        Some(c) if !c.done.contains(&emitter) => {
            c.done.insert(emitter);
            c.now - c.since
        }
        _ => return,
    };
    // The second time is the particles', whatever the `TimeScale`.
    let time = pause.as_secs_f32() * unsafe { at::<f32>(emitter, RULES.get().unwrap().1.speed) };
    let steps = (time * FRAMES).ceil();
    for _ in 0..(steps as u32).min(unsafe { whole_life(emitter) }) {
        own(emitter, 0., time / steps, room, detail);
    }
}

unsafe extern "C-unwind" fn provide(trail: usize, old: usize, new: usize) {
    {
        let mut trails = TRAILS.lock().unwrap();
        let trails = trails.get_or_insert_default();
        match new {
            0 => trails.remove(&trail),
            provider => trails.insert(
                trail,
                Trail {
                    provider,
                    ..Default::default()
                },
            ),
        };
    }
    type Provide = extern "C-unwind" fn(usize, usize, usize);
    unsafe {
        std::mem::transmute::<usize, Provide>(PROVIDE[0].load(Relaxed))(trail, old, new);
    }
}

/// The engine frees a trail. It can still be noted: when a script takes its parent out again while
/// both come in, the engine tells the trail only that it came.
unsafe extern "C-unwind" fn freed(trail: usize, how: u32) -> usize {
    if let Some(trails) = &mut *TRAILS.lock().unwrap() {
        trails.remove(&trail);
    }
    type Free = extern "C-unwind" fn(usize, u32) -> usize;
    // SAFETY: the engine's own destructor and arguments.
    unsafe { std::mem::transmute::<usize, Free>(FREED[0].load(Relaxed))(trail, how) }
}

fn forget(trail: usize) {
    if let Some(t) = (TRAILS.lock().unwrap().as_mut()).and_then(|t| t.get_mut(&trail)) {
        t.on = false;
        t.ends.clear();
    }
}

/// A script calls `Clear` here, or on the other side of a test.
unsafe extern "C-unwind" fn cleared(trail: usize) {
    forget(trail);
    unsafe {
        std::mem::transmute::<usize, extern "C-unwind" fn(usize)>(CLEARED.load(Relaxed))(trail);
    }
}

unsafe extern "C-unwind" fn clears(event: usize, trail: usize, with: usize) {
    forget(trail);
    type Fire = extern "C-unwind" fn(usize, usize, usize);
    unsafe {
        std::mem::transmute::<usize, Fire>(CLEARS[0].load(Relaxed))(event, trail, with);
    }
}

/// Notes where the trails in `workspace` are, once a frame with its DataModel locked. As the engine does
/// for those it draws: a new point where an end went as far as `MinLength`.
pub unsafe fn note_trails(provider: usize, workspace: usize) {
    let (Some((base, rules)), Some(trails)) = (RULES.get(), &mut *TRAILS.lock().unwrap()) else {
        return;
    };
    let (r, now) = (&rules.trails, Instant::now());
    for (&trail, t) in trails.iter_mut().filter(|t| t.1.provider == provider) {
        // SAFETY: a trail of the DataModel, which nothing else changes meanwhile.
        unsafe {
            let mut up = trail;
            while up != 0 && up != workspace {
                up = at(up, r.parent);
            }
            if up == 0 {
                t.on = false;
                t.ends.clear();
                continue;
            }
            let on: bool = at(trail, r.enabled);
            // A script can set it to something that is no number.
            let lasts = Duration::try_from_secs_f32(at::<f32>(trail, r.lasts).min(20.));
            let lasts = lasts.unwrap_or_default();
            while t.ends.len() > usize::from(on) && now - t.ends[0].time > lasts {
                t.ends.pop_front();
            }
            // The engine reads the two attachments for what draws the trail: into this in its place.
            let mut node = [0usize; 128];
            let node = &raw mut node as usize;
            *((node + r.held as usize) as *mut [usize; 4]) = at(trail, r.ends);
            type Place = extern "C-unwind" fn(usize);
            let place = base + r.place as usize;
            std::mem::transmute::<usize, Place>(place)(node + r.view as usize);
            if !on || !at::<bool>(node, r.moves) {
                t.on = false;
                continue;
            }
            let places: [[f32; 3]; 2] = at(node, r.places);
            let first = !std::mem::replace(&mut t.on, true);
            if let Some(last) = t.ends.back_mut().filter(|_| !first) {
                let far = |n: usize| {
                    let by = |i: usize| (places[n][i] - last.places[n][i]).powi(2);
                    (by(0) + by(1) + by(2)).sqrt() >= at(trail, r.least)
                };
                if places == last.places || !far(0) && !far(1) {
                    continue;
                }
                if last.first {
                    last.time = now;
                }
            }
            t.ends.push_back(Ends {
                time: now,
                places,
                first,
            });
        }
    }
}

/// What draws a trail takes up where its ends are now. After a pause it first gets where they were.
unsafe extern "C-unwind" fn trail(stepped: usize) {
    let (base, rules) = RULES.get().unwrap();
    let r = &rules.trails;
    let node = stepped - r.stepped as usize;
    // SAFETY: the engine's own object, while the engine itself changes it here.
    unsafe {
        catch_up(base + r.push as usize, r, node);
        std::mem::transmute::<usize, extern "C-unwind" fn(usize)>(TRAIL[0].load(Relaxed))(stepped);
        // Where a point with more than a whole life left has its color, the engine reads memory of
        // others. It takes off less than `PAUSE` when the last frame was not that long ago.
        let life: f32 = at(node, r.life);
        for point in points(r, node) {
            point.left = point.left.min(life);
        }
    }
}

unsafe fn points<'a>(r: &Trails, node: usize) -> &'a mut [Point] {
    unsafe {
        let [from, to]: [usize; 2] = at(node, r.points);
        let count = (to - from) / size_of::<Point>();
        std::slice::from_raw_parts_mut(from as *mut Point, count)
    }
}

unsafe fn catch_up(push: usize, r: &Trails, node: usize) {
    let now = Instant::now();
    unsafe {
        let points = || points(r, node);
        // One pair has everything before it.
        let since = match points().len() {
            0 | 1 => None,
            2 => Some(life_ago(now)),
            _ => (CATCH_UP.lock().unwrap().as_mut())
                .filter(|_| CATCHING.load(Relaxed))
                .and_then(|c| c.done.insert(node).then_some(c.since)),
        };
        let Some(since) = since else {
            return;
        };
        let ends: Vec<Ends> = (TRAILS.lock().unwrap().as_ref())
            .and_then(|t| t.get(&at(node, r.of)))
            .map(|t| (t.ends.iter().copied().filter(|e| e.time > since)).collect())
            .unwrap_or_default();
        // The engine takes the last bit off itself.
        let left = |left: f32, since: Instant| {
            left - (now.saturating_duration_since(since).as_secs_f32() - PAUSE.as_secs_f32())
        };
        for point in points() {
            point.left = left(point.left, since);
        }
        let push: extern "C-unwind" fn(usize) = std::mem::transmute(push);
        let places = (node + r.places as usize) as *mut [[f32; 3]; 2];
        let [on, moves] = [r.on, r.moves].map(|by| (node + by as usize) as *mut bool);
        let [life, shortest] = [r.life, r.shortest].map(|by| (node + by as usize) as *mut f32);
        let strand = (node + r.strand as usize) as *mut u32;
        let own = (*places, *on, *moves, *life, *shortest);
        (*on, *shortest) = (true, 0.);
        let add = |to: [[f32; 3]; 2], left: f32| {
            (*places, *moves, *life) = (to, true, left);
            push(node);
        };
        // A strand of one pair, where the ends are now, waits for the next place.
        let count = points().len();
        let mut begun = count == 2 || points()[count - 3].strand != points()[count - 1].strand;
        for e in ends {
            let left = left(own.3, e.time);
            let [_, end] = e.places;
            if std::mem::take(&mut begun) {
                // The two before it lead there from the strand before.
                let places = [end, end, e.places[0], end];
                for (point, place) in points().iter_mut().rev().zip(places.into_iter().rev()) {
                    (point.place, point.left) = (place, left);
                }
                continue;
            }
            if e.first {
                if let Some(last) = points().last() {
                    add([last.place; 2], last.left);
                }
                add([end; 2], left);
                *strand += 1;
            }
            add(e.places, left);
        }
        (*places, *on, *moves, *life, *shortest) = own;
    }
}

pub fn install(base: usize, rules: &Rules) {
    if rules.step == 0 || RULES.set((base, rules.clone())).is_err() || !crate::headless::on() {
        return;
    }
    let detour = |rva: u32, n: u8, hook: usize, original| {
        // SAFETY: a function of the mapped host image and its prologue, per the manifest; the
        // engine has not run it yet.
        unsafe { crate::frame::detour(base + rva as usize, n.into(), hook, original) };
    };
    let hooks = [
        (
            made::<0> as *const () as usize,
            update as *const () as usize,
        ),
        (
            made::<1> as *const () as usize,
            explosion as *const () as usize,
        ),
    ];
    for (n, (made, update)) in hooks.into_iter().enumerate() {
        detour(rules.made[n], rules.made_prologue[n], made, &MADE[n]);
        detour(
            rules.update[n],
            rules.update_prologue[n],
            update,
            &UPDATE[n],
        );
    }
    detour(
        rules.enable,
        rules.enable_prologue,
        enable as *const () as usize,
        &ENABLE,
    );
    detour(
        rules.step,
        rules.step_prologue,
        step as *const () as usize,
        &STEP,
    );
    let flat = [
        made_flat as *const () as usize,
        emit_flat::<false> as *const () as usize,
        emit_flat::<true> as *const () as usize,
        publish as *const () as usize,
        burst as *const () as usize,
    ];
    for (n, hook) in flat.into_iter().enumerate() {
        let r = &rules.flat;
        detour(r.hooks[n], r.prologues[n], hook, &FLAT[n]);
    }
    let t = &rules.trails;
    detour(
        t.cleared,
        t.cleared_prologue,
        cleared as *const () as usize,
        &CLEARED,
    );
    // SAFETY: slots of the mapped host image, per the manifest.
    unsafe {
        let slot = |rva: u32, ours, theirs| {
            crate::frame::replace_slots(base + rva as usize, [ours], theirs);
        };
        slot(t.provide, provide as *const () as usize, &PROVIDE);
        // The same table begins with the destructor.
        slot(t.provide - 44 * 8, freed as *const () as usize, &FREED);
        slot(t.clears, clears as *const () as usize, &CLEARS);
        slot(t.step, trail as *const () as usize, &TRAIL);
        slot(rules.names.draw, figure as *const () as usize, &FIGURE);
    }
    for (rva, hook) in [
        (rules.emit, emit::<false> as *const () as usize),
        (rules.clear, emit::<true> as *const () as usize),
    ] {
        let mut jump = *b"\xff\x25\0\0\0\0        ";
        jump[6..].copy_from_slice(&hook.to_ne_bytes());
        // SAFETY: a function of its own, with its padding longer than this jump, which the engine has
        // not run yet.
        unsafe { crate::net::patch_code(base + rva as usize, &jump) };
    }
}
