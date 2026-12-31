//! What this program looks for in Studio, known again in another version of it.
//!
//! Most rules start from a text or a class of the engine and find their place in whatever version is
//! there. Some functions have neither, and a rule can fail once Roblox changes what it goes by. For
//! both `known.bin` has the functions of the proven Studio: for every instruction what it does and to
//! what kind of operand, and apart from that the field or number in it, both as hashes. Addresses and
//! registers are left out, which every build deals out anew. In another version a function is the one
//! whose instructions follow each other the same way, and which calls what this one calls.
//!
//! It also has where in these functions each value in the manifest shows, so that a value no rule
//! found is read from the same place in the version at hand. Where not all such places agree, or a
//! field has moved that the bridge has as a number of its own, the part is left out, which costs a
//! saving and not the place.
//!
//! The backend has cures for faults of Studio itself, whose places its `fixed.rs` lists by where they are
//! in the proven versions. The table has these too, under `/fixed/`, see [`Image::fixed`].
//!
//! `renium-prep known DIR` writes the table anew from a Studio in which everything was found, and
//! `renium-prep known DIR NAME=RVA:BYTES ...` adds functions that rules ask for by name.
use super::*;
use rustc_hash::{FxHashMap, FxHashSet};

static TABLE: &[u8] = include_bytes!("known.bin");

#[test]
fn table_covers_backend_fixes() {
    let table = Table::read(TABLE);
    for site in super::fixes::sites() {
        let path = format!("{FIXED}{site:x}");
        assert!(
            matches!(
                table.values.get(&path),
                Some(Shown::Code(..) | Shown::Method { .. } | Shown::Data(_))
            ),
            "no reference for {path}"
        );
    }
}

/// So much of both has to run side by side.
const SAME: f32 = 0.8;
/// Of a longer function the start is compared, in instructions.
const LONG: usize = 2048;

/// So much does if nothing but its instructions tells which function it is. A short one is too soon
/// like another.
const SURE: (f32, usize) = (0.85, 32);
/// So much does for a long one if every other function has so much less.
const CLEAR: (f32, f32, usize) = (0.6, 0.25, 64);
/// So much does if those who call it, or its class, say that it is the one.
const TOLD: f32 = 0.5;
const FIXED: &str = "/fixed/";

/// What an instruction does, and the field or number in it, 0 without one.
#[derive(Clone, Copy, PartialEq)]
struct Token(u16, u16);

#[derive(Default)]
struct Function {
    /// Empty for one that only holds values.
    name: String,
    /// Of its first unwind range, and of all that belongs to it.
    first: u32,
    bytes: u32,
    tokens: Vec<Token>,
    /// How far into it each instruction begins.
    lines: Vec<u16>,
    /// Which of these functions it calls, and on which line.
    calls: Vec<(u16, u16)>,
}

/// An instruction: the function's number in the table, and how far into it.
type Line = (u16, u16);

/// Where the proven Studio shows a value.
#[derive(Debug, Serialize, Deserialize)]
enum Shown {
    /// It is the address of this instruction, or so far into it.
    Code(Line, u8),
    /// These refer to it.
    Data(Vec<Line>),
    /// It is where the vftable of a class has a method, whose tables tells them apart by these hashes.
    Method {
        class: String,
        part: u32,
        index: u16,
        methods: Vec<u16>,
    },
    /// How much of the function's start a detour takes.
    Prologue(u16),
    /// These have it as their field, or as their number if it says so.
    Number(Vec<(u16, u16, bool)>),
    /// It is the number of a method of such a table.
    Index {
        class: String,
        index: u16,
        methods: Vec<u16>,
    },
    /// What this function uses of its objects: which instruction has which field.
    Fields(u16, Vec<(u16, u32)>),
    /// Nowhere.
    Nowhere,
}

/// One of the backend's fixed places in the Studio at hand.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub at: u32,
    /// Calls of this method where the number of callers changes between builds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<u32>,
    /// How much a detour takes, for what begins a function.
    #[serde(default, skip_serializing_if = "is_none")]
    pub start: u32,
    /// Whether nothing in that has changed.
    #[serde(skip)]
    pub exact: bool,
    /// The fields it uses, and where each is here.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<u32, u32>,
}

#[derive(Default)]
struct Table {
    functions: Vec<Function>,
    /// By where the manifest has them.
    values: BTreeMap<String, Shown>,
}

#[derive(Default)]
pub struct Known {
    table: OnceLock<Table>,
    /// Each text's hash by its address.
    texts: OnceLock<FxHashMap<u32, u32>>,
    /// What can be each function of the table here, the best first.
    found: OnceLock<Vec<Vec<Found>>>,
    /// What each that isn't here as it was has most in common with.
    like: OnceLock<Vec<Vec<u32>>>,
}

#[derive(Clone)]
pub struct Found {
    pub at: u32,
    /// How much runs side by side, 1 for all.
    same: f32,
    /// Where the instructions of the table's function are here, by how far into it they begin.
    lines: Vec<(u16, u32)>,
    /// Those whose field or number is another here.
    moved: Vec<u16>,
}

impl Found {
    /// The address of what begins `line` bytes into the proven function.
    pub fn line(&self, line: u16) -> Result<u32> {
        let to = self.lines.binary_search_by_key(&line, |l| l.0);
        to.map(|n| self.lines[n].1)
            .ok()
            .with_context(|| format!("line {line:#x} is not at {:#x}", self.at))
    }

    /// The function, if on each of these lines its field is where it was.
    pub fn same_on(&self, lines: &[u16]) -> Result<&Self> {
        for line in lines {
            self.line(*line)?;
            ensure!(
                !self.moved.contains(line),
                "another field on line {line:#x}"
            );
        }
        Ok(self)
    }

    /// The function, if every field it uses is where it was.
    pub fn unmoved(&self) -> Result<&Self> {
        ensure!(
            self.moved.is_empty(),
            "other fields at {:#x}, lines {:x?}",
            self.at,
            &self.moved[..self.moved.len().min(8)]
        );
        Ok(self)
    }
}

fn mix(h: u32, v: u32) -> u32 {
    (h ^ v).wrapping_mul(0x9e37_79b1).rotate_left(13)
}

fn short(h: u32) -> u16 {
    (h ^ h >> 16) as u16
}

/// The field an instruction reaches into, if it isn't one of the function's own on the stack.
fn field(i: &Instruction) -> Option<u32> {
    let own = [Register::RSP, Register::RBP].contains(&i.memory_base());
    let to = i.memory_displacement64() as u32;
    let memory = (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Memory);
    // Far off it is a place of the image, whose start is in the register.
    let near = to > i32::MAX as u32 || to < 0x10_0000;
    (memory && !own && !i.is_ip_rel_memory_operand() && to != 0 && near).then_some(to)
}

/// The number an instruction has in it. What is taken off the stack is the function's own.
fn number(i: &Instruction) -> Option<u32> {
    let kinds = (0..i.op_count()).map(|n| (n, i.op_kind(n)));
    let mut plain = kinds.filter(|(_, k)| {
        !matches!(
            k,
            OpKind::Register | OpKind::Memory | OpKind::NearBranch64 | OpKind::FarBranch32
        )
    });
    let n = plain.next()?.0;
    (i.op0_register() != Register::RSP).then(|| i.immediate(n) as u32)
}

/// What an instruction refers to: the function it calls or goes to, or what it reads or takes.
fn target(i: &Instruction) -> Option<u32> {
    if i.op_count() != 0 && i.op0_kind() == OpKind::NearBranch64 {
        return Some(i.near_branch_target() as u32);
    }
    (i.is_ip_rel_memory_operand()).then(|| i.ip_rel_memory_address() as u32)
}

impl<'a> Image<'a> {
    fn token(&self, i: &Instruction, texts: &FxHashMap<u32, u32>) -> Token {
        let mut does = mix(0, i.mnemonic() as u32);
        for n in 0..i.op_count() {
            let kind = match i.op_kind(n) {
                OpKind::Register => i.op_register(n).size() as u32,
                OpKind::Memory => {
                    let at = if i.is_ip_rel_memory_operand() {
                        let to = i.ip_rel_memory_address() as u32;
                        match texts.get(&to) {
                            Some(&text) => text | 1,
                            None if self.is_code(to) => 2,
                            None => 4,
                        }
                    } else {
                        let own = [Register::RSP, Register::RBP].contains(&i.memory_base());
                        6 + u32::from(own) + 2 * u32::from(i.memory_index() != Register::None)
                    };
                    mix(i.memory_size().size() as u32, at)
                }
                OpKind::NearBranch64 => 0x20,
                _ => 0x21,
            };
            does = mix(does, kind);
        }
        let has = [field(i), number(i)].map(|n| n.unwrap_or(0));
        let has = if has == [0; 2] {
            0
        } else {
            mix(has[0], has[1]) | 1
        };
        Token(short(does), short(has))
    }

    fn tokens(&self, code: &[Instruction]) -> Vec<Token> {
        let texts = self.known.texts.get_or_init(|| {
            (self.texts.iter())
                .map(|&t| (t as u32, (t >> 32) as u32))
                .collect()
        });
        let mut tokens: Vec<_> = code.iter().map(|i| self.token(i, texts)).collect();
        // MSVC spells the inline string test as either capacity <= 15 or capacity < 16.
        // Only pair the two instructions across moves, which leave the flags alone.
        for (n, &cmp) in code.iter().enumerate() {
            if cmp.code() == Code::Cmp_rm64_imm8
                && cmp.immediate8() == 15
                && let Some((j, &jump)) = code
                    .iter()
                    .enumerate()
                    .skip(n + 1)
                    .find(|(_, i)| i.mnemonic() != Mnemonic::Mov)
                && jump.mnemonic() == Mnemonic::Jbe
            {
                let (mut cmp, mut jump) = (cmp, jump);
                cmp.set_immediate8(16);
                jump.set_code(Code::Jb_rel32_64);
                tokens[n] = self.token(&cmp, texts);
                tokens[j] = self.token(&jump, texts);
            }
        }
        tokens
    }

    /// The instructions from `at` on to the end of the unwind range in which `bytes` end, or nearly.
    fn span(&self, at: u32, bytes: u32) -> Result<Vec<Instruction>> {
        let table = self.pe.exception()?.image();
        let mut i = table.partition_point(|f| f.EndAddress <= at);
        let mut end = table
            .get(i)
            .filter(|f| f.BeginAddress <= at)
            .map_or(at + bytes, |f| f.EndAddress);
        while end - at < bytes * 7 / 8
            && let Some(next) = table.get(i + 1)
            && next.BeginAddress == end
        {
            (i, end) = (i + 1, next.EndAddress);
        }
        let code = self.pe.derva_slice::<u8>(at, (end - at) as usize)?;
        let code = Decoder::with_ip(64, code, at.into(), DecoderOptions::NONE);
        Ok(code.into_iter().filter(counts).collect())
    }

    pub(super) fn one(&self, at: u32) -> Result<Instruction> {
        let code = (self.pe.derva_slice::<u8>(at, 15)).or_else(|_| self.pe.derva_slice(at, 1))?;
        Ok(Decoder::with_ip(64, code, at.into(), DecoderOptions::NONE).decode())
    }

    /// What `f` calls or refers to on that line of the proven function.
    pub fn refers(&self, f: &Found, line: u16) -> Result<u32> {
        let at = f.line(line)?;
        target(&self.one(at)?).with_context(|| format!("{at:#x} refers to nothing"))
    }

    fn table(&self) -> &Table {
        self.known.table.get_or_init(|| Table::read(TABLE))
    }

    fn entry_of(&self, name: &str) -> Result<usize> {
        let at = (self.table().functions.iter()).position(|f| f.name == name);
        at.with_context(|| format!("no function {name} in the table"))
    }

    /// Lays the function at `at` beside that of the table, if it has enough in common with it.
    fn beside(&self, at: u32, n: usize) -> Result<Found> {
        self.beside_by(at, n, SAME)
    }

    fn beside_by(&self, at: u32, n: usize, least: f32) -> Result<Found> {
        let of = &self.table().functions[n];
        let mut code = self.span(at, of.bytes)?;
        code.truncate(LONG);
        let here = self.tokens(&code);
        let most = 2. * of.tokens.len().min(here.len()) as f32;
        let all = (of.tokens.len() + here.len()) as f32;
        let pairs = if most / all < least {
            Vec::new()
        } else {
            align(&of.tokens, &here)
        };
        let same = 2. * pairs.len() as f32 / all;
        ensure!(
            same >= least,
            "{at:#x} is {:.0}% of {}",
            same * 100.,
            of.name
        );
        let lines = (pairs.iter()).map(|&(a, b)| (of.lines[a], code[b].ip() as u32));
        let moved = (pairs.iter()).filter(|&&(a, b)| of.tokens[a].1 != here[b].1);
        Ok(Found {
            at,
            same,
            lines: lines.collect(),
            moved: moved.map(|&(a, _)| of.lines[a]).collect(),
        })
    }

    /// The function at `at`, if it is the one called `name`.
    pub fn is(&self, at: u32, name: &str) -> Result<Found> {
        self.beside(at, self.entry_of(name)?)
    }

    /// All that can be the function called `name`.
    pub fn all(&self, name: &str) -> Result<&[Found]> {
        Ok(&self.found()[self.entry_of(name)?])
    }

    /// The value the manifest has at `path`, from where the proven Studio shows it.
    pub fn value(&self, path: &str) -> Result<u32> {
        let shown = self.table().values.get(path);
        self.shown(shown.with_context(|| format!("no {path} in the table"))?)
    }

    /// The one function called `name`.
    pub fn known(&self, name: &str) -> Result<&Found> {
        self.nth(self.entry_of(name)?)
    }

    fn nth(&self, n: usize) -> Result<&Found> {
        let found = &self.found()[n];
        let name = &self.table().functions[n].name;
        let best = found
            .first()
            .with_context(|| format!("nothing like {name}"))?;
        if let Some(next) = found.get(1) {
            // It lacks far more of the function than the best does.
            ensure!(
                1. - next.same > 0.02 + 2. * (1. - best.same),
                "{} functions like {name}: {:#x} {:.0}%, {:#x} {:.0}%",
                found.len(),
                best.at,
                best.same * 100.,
                next.at,
                next.same * 100.
            );
        }
        Ok(best)
    }

    fn found(&self) -> &[Vec<Found>] {
        (self.known.found).get_or_init(|| {
            self.look()
                .unwrap_or_else(|_| vec![Vec::new(); self.table().functions.len()])
        })
    }

    fn look(&self) -> Result<Vec<Vec<Found>>> {
        let of = &self.table().functions;
        let ranges = self.pe.exception()?.image();
        // As they were, but for addresses and registers.
        let mut by_size = FxHashMap::<u32, Vec<usize>>::default();
        for (n, f) in of.iter().enumerate() {
            by_size.entry(f.first).or_default().push(n);
        }
        let exact: Vec<(usize, Found)> = (ranges.par_iter())
            .flat_map_iter(|r| {
                let same = by_size.get(&(r.EndAddress - r.BeginAddress));
                let same = same.into_iter().flatten();
                same.map(|&n| (n, r.BeginAddress))
            })
            .filter_map(|(n, at)| {
                let mut code = self.span(at, of[n].bytes).ok()?;
                code.truncate(LONG);
                (code.len() == of[n].tokens.len() && self.tokens(&code) == of[n].tokens)
                    .then(|| Some((n, self.beside(at, n).ok()?)))?
            })
            .collect();
        let mut found = vec![Vec::new(); of.len()];
        for (n, f) in exact {
            found[n].push(f);
        }
        let left: Vec<usize> = (0..of.len()).filter(|&n| found[n].is_empty()).collect();
        if !left.is_empty() {
            let like = self.most_like(&left)?;
            let mut all = vec![Vec::new(); of.len()];
            for (&n, like) in left.iter().zip(&like) {
                all[n].clone_from(like);
            }
            let _ = self.known.like.set(all);
            let like: Vec<Vec<Found>> = (left.par_iter().zip(like))
                .map(|(&n, like)| {
                    (like.iter())
                        .filter_map(|&at| self.beside(at, n).ok())
                        .collect()
                })
                .collect();
            for (n, like) in left.into_iter().zip(like) {
                found[n] = like;
            }
        }
        // Of several alike it is the one that calls the right ones and is called by them.
        for _ in 0..8 {
            let before: usize = found.iter().map(Vec::len).sum();
            for (a, f) in of.iter().enumerate() {
                for &(line, b) in &f.calls {
                    let b = usize::from(b);
                    let to = |f: &Found| self.refers(f, line).ok();
                    let called: Vec<Option<u32>> = found[a].iter().map(to).collect();
                    // Small callers can have thousands of matches. Compare the distinct
                    // targets in parallel, keeping the call order to break ties.
                    let mut seen: FxHashSet<_> = found[b].iter().map(|f| f.at).collect();
                    let new: Vec<_> = called
                        .iter()
                        .flatten()
                        .copied()
                        .filter(|at| seen.insert(*at))
                        .collect();
                    found[b].par_extend(
                        new.into_par_iter()
                            .with_min_len(32)
                            .filter_map(|at| self.beside(at, b).ok()),
                    );
                    let right = |at: &u32| found[b].iter().any(|f| f.at == *at);
                    if !called.iter().flatten().any(right) {
                        continue;
                    }
                    let mut keep = called.iter().map(|at| at.as_ref().is_none_or(right));
                    let keep: Vec<bool> = keep.by_ref().collect();
                    let mut n = keep.iter();
                    found[a].retain(|_| *n.next().unwrap());
                    if called.iter().all(Option::is_some) {
                        found[b].retain(|f| called.contains(&Some(f.at)));
                    }
                }
            }
            if found.iter().map(Vec::len).sum::<usize>() == before {
                break;
            }
        }
        // Of two alike functions in the table each has its own here.
        let mut best = FxHashMap::<u32, f32>::default();
        for f in found.iter().flatten() {
            let best = best.entry(f.at).or_default();
            *best = best.max(f.same);
        }
        for found in &mut found {
            if found.iter().any(|f| f.same == best[&f.at]) {
                found.retain(|f| f.same == best[&f.at]);
            }
            found.sort_by(|a, b| b.same.total_cmp(&a.same));
        }
        Ok(found)
    }

    /// For each of these functions those here that share the most groups of three instructions.
    fn most_like(&self, wants: &[usize]) -> Result<Vec<Vec<u32>>> {
        const KEEP: usize = 12;
        let groups = |t: &[Token]| -> FxHashSet<u64> { t.windows(3).map(group).collect() };
        let mut wanted = FxHashMap::<u64, Vec<u16>>::default();
        let mut sizes = Vec::new();
        for (n, &f) in wants.iter().enumerate() {
            let groups = groups(&self.table().functions[f].tokens);
            sizes.push(groups.len());
            for g in groups {
                wanted.entry(g).or_default().push(n as u16);
            }
        }
        let best = |mut a: Vec<Vec<(f32, u32)>>, b: Vec<Vec<(f32, u32)>>| {
            for (a, b) in a.iter_mut().zip(b) {
                a.extend(b);
                a.sort_by(|a, b| b.0.total_cmp(&a.0));
                a.truncate(KEEP);
            }
            a
        };
        let none = || vec![Vec::new(); wants.len()];
        let found = (self.pe.exception()?.image().par_chunks(1024))
            .map(|chunk| {
                let mut found = none();
                let mut shared = vec![0u32; wants.len()];
                for f in chunk {
                    let Ok(code) = self.span(f.BeginAddress, 1) else {
                        continue;
                    };
                    let groups = groups(&self.tokens(&code));
                    shared.fill(0);
                    for g in &groups {
                        for &n in wanted.get(g).into_iter().flatten() {
                            shared[usize::from(n)] += 1;
                        }
                    }
                    for (n, &shared) in shared.iter().enumerate().filter(|s| *s.1 != 0) {
                        let whole = 2. * shared as f32 / (sizes[n] + groups.len()) as f32;
                        // A split function can match its first piece. A handful
                        // of common instructions must not crowd out long matches.
                        let piece =
                            0.8 * shared as f32 / groups.len().max(12).max(sizes[n] / 4) as f32;
                        let score = whole.max(piece);
                        let here: &mut Vec<(f32, u32)> = &mut found[n];
                        // Keep the earlier match on a tie, as in the final stable sort.
                        if here.len() < KEEP || score > here[KEEP - 1].0 {
                            let i = here.partition_point(|p| p.0 >= score);
                            here.insert(i, (score, f.BeginAddress));
                            here.truncate(KEEP);
                        }
                    }
                }
                found
            })
            .reduce(none, best);
        let at = |f: Vec<(f32, u32)>| f.into_iter().map(|f| f.1).collect();
        Ok(found.into_iter().map(at).collect())
    }

    /// The methods of the vftable at `table`, each as a hash of what it does.
    fn methods(&self, table: u32) -> Vec<u16> {
        let slots = (table..).step_by(8);
        let method = |slot| {
            let at = self.pointer(slot).filter(|&at| self.is_code(at))?;
            let code = self.span(at, 1).or_else(|_| self.pieces(at)).ok()?;
            let does = |h, t: Token| mix(h, t.0.into());
            Some(short(self.tokens(&code).into_iter().fold(0, does)))
        };
        slots.map_while(method).collect()
    }

    /// The address in the image that is written at `at`.
    pub(super) fn pointer(&self, at: u32) -> Option<u32> {
        let to = self.pe.derva_copy::<u64>(at).ok()?;
        u32::try_from(to.checked_sub(self.base)?).ok()
    }

    /// The class and part of it whose vftable `slot` is in, and where that starts.
    fn class_of(&self, slot: u32) -> Option<(String, u32, u32)> {
        let start = (0..512).map(|n| slot - 8 * n).find_map(|table| {
            let locator = self.pointer(table - 8).filter(|&at| !self.is_code(at))?;
            let word = |n: u32| self.pe.derva_copy::<u32>(locator + 4 * n).ok();
            (word(0) == Some(1) && word(5) == Some(locator)).then_some((table, locator))
        });
        let (table, locator) = start.filter(|(table, _)| {
            (*table..slot)
                .step_by(8)
                .all(|at| self.pointer(at).is_some_and(|to| self.is_code(to)))
        })?;
        let word = |n: u32| self.pe.derva_copy::<u32>(locator + 4 * n).ok();
        let name = self.pe.derva_c_str(word(3)? + 16).ok()?;
        Some((name.to_str().ok()?.to_owned(), word(1)?, table))
    }

    /// The value that stands where the proven Studio showed it.
    fn shown(&self, shown: &Shown) -> Result<u32> {
        let at = |n: u16| self.nth(n.into());
        let agree = |found: Vec<u32>| {
            let first = *found.first().context("none of its places is left")?;
            ensure!(
                found.iter().all(|f| *f == first),
                "its places disagree: {found:x?}"
            );
            Ok(first)
        };
        match shown {
            // A new prologue can move the old first instruction into the body.
            Shown::Code((f, 0), 0) => Ok(at(*f)?.at),
            Shown::Code((f, line), into) => Ok(at(*f)?.line(*line)? + u32::from(*into)),
            Shown::Data(places) => {
                let to = |&(f, line): &Line| self.refers(at(f).ok()?, line).ok();
                agree(places.iter().filter_map(to).collect())
            }
            Shown::Prologue(f) => Ok(prologue(self, at(*f)?.at)?.into()),
            Shown::Number(places) => agree(
                (places.iter())
                    .filter_map(|&(f, line, plain)| {
                        let i = self.one(at(f).ok()?.line(line).ok()?).ok()?;
                        if plain { number(&i) } else { field(&i) }
                    })
                    .collect(),
            ),
            Shown::Method {
                class,
                part,
                index,
                methods,
            } => {
                let tables = self.vftables(self.text(class)? - 16)?;
                let table = tables.iter().find(|t| t.0 == *part);
                let table = table.context("no such vftable")?.1;
                Ok(table + 8 * moved_to(methods, &self.methods(table), (*index).into())? as u32)
            }
            Shown::Index {
                class,
                index,
                methods,
            } => Ok(moved_to(methods, &self.methods(self.class(class)?), (*index).into())? as u32),
            Shown::Fields(..) | Shown::Nowhere => bail!("nothing shows it"),
        }
    }

    fn by_calls(&self, path: &str, n: usize, whose: &[Option<Found>]) -> Option<Found> {
        let source = &self.table().functions[n];
        let calls: Vec<_> = source
            .calls
            .iter()
            .filter_map(|&(line, to)| Some((line, whose[usize::from(to)].as_ref()?.at)))
            .collect();
        if path == "/fixed/4668acb" {
            // The neighboring debugger commands have the same arguments and
            // bodies. The literal can be a suffix of a longer string.
            let mut matching = self.found()[n].iter().filter(|f| {
                self.whole(f.at).is_ok_and(|code| {
                    code.iter().any(|i| {
                        i.is_ip_rel_memory_operand()
                            && self
                                .pe
                                .derva_c_str(i.ip_rel_memory_address() as u32)
                                .is_ok_and(|s| s.as_ref() == b"pause")
                    })
                })
            });
            let pause = matching.next()?;
            return matching.next().is_none().then(|| pause.clone());
        }
        if calls.is_empty() {
            return None;
        }
        let like = &self.known.like.get()?[n];
        let mut matches = like.iter().filter_map(|&at| {
            let f = self.beside_by(at, n, CLEAR.0).ok()?;
            // One common callee alone cannot tell two similar functions apart.
            if (calls.len() < 2 && f.same < 0.95) || !f.moved.is_empty() {
                return None;
            }
            calls
                .iter()
                .all(|&(line, to)| self.refers(&f, line).ok() == Some(to))
                .then_some(f)
        });
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    }

    /// Which function here is each of the table's, as far as that is certain.
    fn whose(&self) -> Vec<Option<Found>> {
        let table = self.table();
        let sure = |n: usize, f: &Found| {
            let whole = f.same == 1. && f.moved.is_empty();
            whole || f.same >= SURE.0 && table.functions[n].tokens.len() >= SURE.1
        };
        // Nothing else is anything like it.
        let clear = |n: usize| {
            let (least, apart, long) = CLEAR;
            let like = self.known.like.get().map_or(&[][..], |like| &like[n]);
            if table.functions[n].tokens.len() < long || !self.found()[n].is_empty() {
                return None;
            }
            let mut like: Vec<Found> = (like.iter())
                .filter_map(|&at| self.beside_by(at, n, least - apart).ok())
                .collect();
            like.sort_by(|a, b| b.same.total_cmp(&a.same));
            let next = like.get(1).map_or(0., |f| f.same);
            let best = like.into_iter().next()?;
            (best.same >= least && best.same - next >= apart).then_some(best)
        };
        let mut whose: Vec<_> = (0..table.functions.len())
            .into_par_iter()
            .map(|n| {
                let found = self.nth(n).ok().filter(|f| sure(n, f)).cloned();
                found.or_else(|| clear(n))
            })
            .collect();
        // Where the class of a function has it.
        let classes: Vec<(usize, u32)> = (table.values.iter())
            .filter(|v| v.0.starts_with(FIXED))
            .filter_map(|(path, slot)| {
                let of = path.strip_suffix(".class")?;
                let Shown::Code((f, _), _) = table.values.get(of)? else {
                    return None;
                };
                Some((usize::from(*f), self.pointer(self.shown(slot).ok()?)?))
            })
            .collect();
        let mut refused = vec![false; whose.len()];
        // Those that changed more, or that others are like, are known by the others.
        for _ in 0..4 {
            // Short related methods can compile to nearly identical code. Check who
            // each calls, and in which order, before accepting one of them.
            for (path, value) in &table.values {
                if !path.starts_with(FIXED) {
                    continue;
                }
                let Shown::Code((n, _), _) = *value else {
                    continue;
                };
                let n = usize::from(n);
                if !refused[n] && whose[n].is_none() {
                    whose[n] = self.by_calls(path, n, &whose);
                }
            }
            let mut told = vec![Vec::new(); whose.len()];
            for &(n, at) in &classes {
                told[n].push(at);
            }
            for (f, of) in whose.iter().zip(&table.functions) {
                let Some(f) = f else { continue };
                for &(line, n) in &of.calls {
                    told[usize::from(n)].extend(self.refers(f, line).ok());
                }
            }
            let mut more = false;
            for (n, told) in told.into_iter().enumerate() {
                // In a caller that changed, another call can stand there now.
                let says = |at: u32| told.iter().filter(|t| **t == at).count();
                let mut like: Vec<Found> = Vec::new();
                for &at in &told {
                    // Only a different address can contradict one we have already accepted.
                    if whose[n].as_ref().is_none_or(|f| f.at != at)
                        && like.iter().all(|f| f.at != at)
                    {
                        like.extend(self.beside_by(at, n, TOLD).ok());
                    }
                }
                let against = |l: &Found, f: &Found| {
                    l.at != f.at && l.same > f.same - 0.05 && 4 * says(l.at) > says(f.at)
                };
                match &whose[n] {
                    // They speak against each other, so it stays out.
                    Some(f) if like.iter().any(|l| against(l, f)) => {
                        whose[n] = None;
                        refused[n] = true;
                    }
                    None if like.len() == 1 && !refused[n] => {
                        whose[n] = like.pop();
                        more = true;
                    }
                    _ => {}
                }
            }
            if !more {
                break;
            }
        }
        whose
    }

    /// The places that the backend's `fixed.rs` has for the Studios it knows, by the same number. What
    /// isn't certain is left out, and the cures that need it with it.
    pub(super) fn find_sites(&self) -> BTreeMap<u32, Place> {
        let values = &self.table().values;
        let places = || (values.iter()).filter_map(|(p, v)| Some((p.strip_prefix(FIXED)?, v)));
        if places().next().is_none() {
            return BTreeMap::new();
        }
        let whose = self.whose();
        let of = |f: u16| whose[usize::from(f)].as_ref();
        let place = |name: &str, shown: &Shown| -> Option<Place> {
            let at = match shown {
                Shown::Code((f, 0), 0) => of(*f)?.at,
                Shown::Code((n, line), into) => {
                    let function = &self.table().functions[usize::from(*n)];
                    let f = of(*n)?;
                    let line_is = f.line(*line).ok();
                    let mut code = self.span(f.at, function.bytes).ok()?;
                    code.truncate(LONG);
                    let calls = &function.calls;
                    let to = calls.iter().find(|c| c.0 == *line).map(|c| c.1);
                    let at = if let Some(to) = to {
                        // A call goes to the same function as before, as often as before.
                        let at = of(to)?.at;
                        let here = code.iter().filter(|i| target(i) == Some(at));
                        let here: Vec<u32> = here.map(|i| i.ip() as u32).collect();
                        let before = || calls.iter().filter(|c| c.1 == to);
                        let whole = function.tokens.len() < LONG && code.len() < LONG;
                        if whole && here.len() == before().count() {
                            here[before().position(|c| c.0 == *line)?]
                        } else {
                            line_is.filter(|at| f.same >= SURE.0 && here.contains(at))?
                        }
                    } else {
                        // Or it stands among the same ones as before, and only there.
                        let n = function.lines.binary_search(line).ok()?;
                        let from = n.saturating_sub(4);
                        let want = &function.tokens[from..(n + 5).min(function.tokens.len())];
                        let among = |here: &[Token]| {
                            let same = here.iter().zip(want).filter(|(a, b)| a.0 == b.0);
                            same.count() + 1 >= want.len()
                        };
                        let only = |at: u32| {
                            let here = self.tokens(&code);
                            let mut all = here.windows(want.len()).enumerate();
                            let first = all.by_ref().find(|w| among(w.1));
                            first.is_some_and(|w| code[w.0 + n - from].ip() as u32 == at)
                                && !all.any(|w| among(w.1))
                        };
                        let field = values.contains_key(&format!("{FIXED}{name}.fields"));
                        line_is.filter(|&at| {
                            f.same >= SURE.0 || only(at) || field && f.same >= CLEAR.0
                        })?
                    };
                    if line_is.is_some_and(|is| is != at) {
                        return None;
                    }
                    at + u32::from(*into)
                }
                Shown::Data(places) => {
                    let to = |&(f, line): &Line| self.refers(of(f)?, line).ok();
                    let mut to = places.iter().filter_map(to);
                    let first = to.next()?;
                    to.all(|at| at == first).then_some(first)?
                }
                shown => self.shown(shown).ok()?,
            };
            let mut place = Place {
                at,
                ..Place::default()
            };
            if let Shown::Code((f, line), 0) = shown {
                let f = of(*f)?;
                if *line == 0 {
                    place.start = prologue(self, at).map_or(0, u32::from);
                    place.exact = f.same == 1. && f.moved.is_empty();
                }
                if let Some(Shown::Fields(_, uses)) = values.get(&format!("{FIXED}{name}.fields")) {
                    let mut now = BTreeMap::<u32, Option<u32>>::new();
                    for &(line, was) in uses {
                        let Ok(at) = f.line(line) else { continue };
                        let is = self.one(at).ok().and_then(|i| field(&i));
                        let one = now.entry(was).or_insert(is);
                        if *one != is {
                            *one = None; // two objects have it, one of them elsewhere
                        }
                    }
                    let now = now.into_iter().filter_map(|(was, is)| Some((was, is?)));
                    place.fields = now.collect();
                }
            }
            Some(place)
        };
        places()
            .filter(|(name, _)| !name.contains('.'))
            .filter_map(|(name, shown)| {
                Some((u32::from_str_radix(name, 16).ok()?, place(name, shown)?))
            })
            .collect()
    }

    /// Adds what tells a fixed place again in a Studio where its function has changed: who calls it, what
    /// a call goes to, its class, and the fields it uses.
    fn anchor(
        &self,
        new: &mut Writer,
        values: &[(String, u32)],
        holds: impl Fn(u32) -> Option<(u32, u32)>,
    ) -> Result<()> {
        let places: Vec<_> = (values.iter())
            .filter(|(path, at)| path.starts_with(FIXED) && self.is_code(*at))
            .collect();
        let mut of: Vec<u32> = Vec::new();
        for &(path, at) in &places {
            let f = holds(*at).map_or(*at, |f| f.0);
            of.push(f);
            if f != *at {
                let one = self.one(*at)?;
                if one.is_call_near()
                    && let Some(to) = target(&one).filter(|&to| self.is_code(to))
                {
                    of.push(to);
                    new.add("", to, holds(to).map_or(0x80, |f| f.1 - f.0))?;
                } else if let Some(field) = field(&one) {
                    let ((n, line), _) = new.place(f, *at)?;
                    let shown = Shown::Fields(n, vec![(line, field)]);
                    new.table.values.insert(format!("{path}.fields"), shown);
                }
                continue;
            }
            let code = self.span(f, 0x20)?;
            let uses = code.iter().take(LONG).filter_map(|i| {
                let line = u16::try_from(i.ip() as u32 - f).ok()?;
                Some((line, field(i).filter(|f| *f < 0x10_0000)?))
            });
            let uses: Vec<_> = uses.collect();
            let ((n, _), _) = new.place(f, f)?;
            let shown = Shown::Fields(n, uses);
            new.table.values.insert(format!("{path}.fields"), shown);
            let slots = self.ro_pointer_slots_many(&[f]).concat();
            if let Some((class, part, table, slot)) = (slots.iter())
                .filter_map(|&slot| self.class_of(slot).map(|c| (c.0, c.1, c.2, slot)))
                .min_by_key(|c| (c.3 - c.2, c.0.clone()))
            {
                let shown = Shown::Method {
                    class,
                    part,
                    index: ((slot - table) / 8) as u16,
                    methods: self.methods(table),
                };
                new.table.values.insert(format!("{path}.class"), shown);
            }
        }
        of.sort_unstable();
        of.dedup();
        let callers = self.scan(&of, Mnemonic::Call)?;
        for (by, named) in callers.into_iter().zip(self.scan(&of, Mnemonic::Lea)?) {
            // One that nothing calls is given to somebody.
            let by = if by.is_empty() { named } else { by };
            let mut by: Vec<_> = by.into_iter().filter_map(&holds).collect();
            by.sort_by_key(|f| (f.1 - f.0 < 0x80, f.1 - f.0));
            by.dedup();
            for (from, end) in by.into_iter().take(2) {
                new.add("", from, end - from)?;
            }
        }
        Ok(())
    }

    /// Fills in what no rule found, each part whole or not at all.
    pub fn fill(&self, rules: &mut Value) {
        let mut parts = BTreeMap::<&str, Vec<(&str, &Shown)>>::new();
        for (path, shown) in &self.table().values {
            if !path.starts_with(FIXED) {
                parts.entry(together(path)).or_default().push((path, shown));
            }
        }
        for (part, values) in parts {
            let empty = |path: &str| {
                let at = rules.pointer(path);
                at.is_none_or(|v| v.is_null() || v.as_u64() == Some(0))
            };
            let wanted: Vec<_> = values.into_iter().filter(|v| empty(v.0)).collect();
            if wanted.is_empty() {
                continue;
            }
            let found: Result<Vec<_>> = (wanted.iter())
                .map(|(path, shown)| {
                    let value = self.shown(shown).with_context(|| path.to_string())?;
                    Ok((*path, value.into()))
                })
                .collect();
            match found {
                Ok(found) => {
                    eprintln!("renium-prep: {part} is as in the Studio before");
                    found.into_iter().for_each(|(path, v)| put(rules, path, v));
                }
                Err(e) => eprintln!("renium-prep: {part} is not as in the Studio before: {e:#}"),
            }
        }
    }

    /// How the table does here against what the rules find, for whoever changes either.
    pub fn compare(&self, rules: &Value) -> String {
        let mut out = String::new();
        let [mut right, mut wrong, mut none] = [0; 3];
        let values = self.table().values.iter();
        for (path, shown) in values.filter(|v| !v.0.starts_with(FIXED)) {
            let rule = rules.pointer(path).and_then(Value::as_u64).unwrap_or(0);
            if rule == 0 {
                let here = self.shown(shown);
                out += &format!("{path}: no rule, {here:x?}\n");
                continue;
            }
            if matches!(shown, Shown::Nowhere) {
                continue;
            }
            match self.shown(shown) {
                Ok(at) if u64::from(at) == rule => right += 1,
                Ok(at) => {
                    wrong += 1;
                    out += &format!("{path}: {at:#x}, the rule has {rule:#x}, {shown:?}\n");
                }
                Err(e) => {
                    none += 1;
                    out += &format!("{path}: {e:#}\n");
                }
            }
        }
        format!("{out}{right} the same, {wrong} others, {none} not found\n")
    }

    /// The same Studio with another table.
    fn with(&self, table: Vec<u8>) -> Result<Self> {
        let image = Image::new(self.pe)?;
        let _ = image.known.table.set(Table::read(&table));
        Ok(image)
    }

    /// The table of this Studio, in which the rules found all of `rules`: the named functions of the
    /// present one, `more`, and what shows the values. In `older` ones it has to agree with the rules.
    pub fn write_known(
        &self,
        rules: &Value,
        older: &[&[u8]],
        more: &[(String, u32, u32)],
    ) -> Result<Vec<u8>> {
        let ranges = self.pe.exception()?.image();
        let mut new = Writer {
            image: self,
            table: Table::default(),
            at: Vec::new(),
        };
        for f in self.table().functions.iter().filter(|f| !f.name.is_empty()) {
            if more.iter().all(|m| m.0 != f.name) {
                new.add(&f.name, self.known(&f.name)?.at, f.bytes)?;
            }
        }
        for (name, at, bytes) in more {
            new.add(name, *at, *bytes)?;
        }

        let mut values = Vec::new();
        numbers(rules, String::new(), &mut values);
        // Whether a destructor still omits a Release must be checked in this build.
        values.retain(|(path, _)| {
            !path.starts_with("/render/headless/unreleased_adapters/")
                && !path.starts_with("/render/headless/allocation_time/")
                && !path.starts_with("/luau/saver/zstd_cpu/")
                && !path.starts_with("/render/headless/sky/")
                && !path.starts_with("/render/headless/light_grid/")
                && !path.starts_with("/render/headless/atlas_upload/")
                && !path.starts_with("/render/headless/dynamic_upload/")
                && !path.starts_with("/render/headless/players/target/")
                && !path.starts_with("/render/headless/slides/")
                && path != "/render/headless/text_measure"
                && !path.starts_with("/render/headless/cursor_indices/")
        });
        // These rules also require checks of the data layout or the other callers.
        values.retain(|(path, _)| !path.starts_with("/render/headless/selection/"));
        values.retain(|(path, _)| {
            !matches!(
                part(path),
                "/luau/thread_classes"
                    | "/render/hulls"
                    | "/render/shared_hulls"
                    | "/render/place_numbers"
                    | "/render/cut_rows"
                    | "/render/nesting"
                    | "/render/drag_changes"
                    | "/render/path_cost"
                    | "/render/scripted_step"
                    | "/render/given_bytes"
                    | "/render/sweep_part"
                    | "/render/joint_pose"
                    | "/render/component_check"
                    | "/render/collision_shape"
                    | "/render/history_steps"
                    | "/render/layout_checks"
                    | "/render/layout_parent"
                    | "/render/samples"
                    | "/render/vorbis"
                    | "/render/layout_owner"
                    | "/render/reference_properties"
                    | "/render/instance_casts"
                    | "/render/drag_turn"
                    | "/render/fit_runs"
                    | "/render/shaping"
                    | "/render/mip_levels"
                    | "/render/join_tasks"
                    | "/render/shared_strings"
                    | "/render/terrain_queue"
                    | "/render/terrain_length"
                    | "/render/terrain_grid"
                    | "/render/terrain_write"
                    | "/render/lighting_result"
                    | "/render/move_calls"
                    | "/render/event_calls"
                    | "/render/checked_methods"
                    | "/render/checked_calls"
                    | "/render/property_calls"
                    | "/render/child_signal"
                    | "/render/terrain_contacts"
                    | "/render/style_link"
                    | "/render/drag_detectors"
                    | "/render/animation_track"
                    | "/render/voice_speed"
                    | "/render/object_checks"
                    | "/render/humanoid_workspace"
                    | "/render/materials"
                    | "/render/physics_steps"
                    | "/render/table_row"
                    | "/render/union_uploads"
            )
        });
        let holds = |at: u32| {
            let i = ranges.partition_point(|f| f.EndAddress <= at);
            let f = ranges.get(i).filter(|f| f.BeginAddress <= at)?;
            Some((f.BeginAddress, f.EndAddress))
        };
        let is_data = |at: u32| {
            let sections = self.pe.section_headers();
            (sections.iter()).any(|s| {
                (s.VirtualAddress..s.VirtualAddress + s.VirtualSize).contains(&at)
                    && !self.is_code(at)
            })
        };
        // Which functions refer to the data among them.
        let data: FxHashSet<u32> = (values.iter().map(|v| v.1).filter(|&v| is_data(v))).collect();
        let refers: Vec<(u32, u32, u32)> = (ranges.par_iter())
            .flat_map_iter(|r| {
                let code = self.span(r.BeginAddress, 1).unwrap_or_default();
                let refers = code
                    .into_iter()
                    .filter(Instruction::is_ip_rel_memory_operand);
                let refers = refers.map(|i| (i.ip_rel_memory_address() as u32, i.ip() as u32));
                (refers.filter(|r| data.contains(&r.0)))
                    .map(|(to, ip)| (to, r.BeginAddress, ip))
                    .collect::<Vec<_>>()
            })
            .collect();
        let mut by_part = BTreeMap::<&str, Vec<u32>>::new();
        for (path, v) in &values {
            if *v >= 0x8000 && !is_data(*v) {
                let f = holds(*v).map_or(*v, |f| f.0);
                let part = by_part.entry(part(path)).or_default();
                part.extend((!part.contains(&f)).then_some(f));
            }
        }
        let seen = self.seen.get().map(|s| s.lock().unwrap().clone());
        let mut seen: Vec<u32> = seen.into_iter().flatten().collect();
        seen.sort_unstable();
        // These are read from a function that is a part of its own.
        for (of, from) in [
            ("global_offset", "api/lua_newthread"),
            ("context_flags", "loadstring"),
            ("context_bit", "loadstring"),
        ] {
            let [of, from] = [of, from].map(|name| format!("/luau/{name}"));
            if let Some((_, f)) = values.iter().find(|v| v.0 == from)
                && let Some((path, _)) = values.iter().find(|v| v.0 == of)
            {
                by_part.entry(part(path)).or_default().push(*f);
            }
        }
        for (n, (path, v)) in values.iter().enumerate() {
            let own = by_part.get(part(path)).map_or(&[][..], |f| f);
            let index = path.strip_prefix("/render/headless/view/");
            let index = index.is_some_and(|n| n != "17");
            let shown = if index {
                let class = ".?AVRenderView@Graphics@RBX@@".to_owned();
                Some(Shown::Index {
                    methods: self.methods(self.class(&class)?),
                    class,
                    index: *v as u16,
                })
            } else if *v >= 0x8000 && self.is_code(*v) {
                let f = holds(*v).map_or(*v, |f| f.0);
                (new.place(f, *v).ok()).map(|(place, into)| Shown::Code(place, into))
            } else if is_data(*v) {
                let mut from: Vec<_> = refers.iter().filter(|r| r.0 == *v).collect();
                let bytes = |f| holds(f).map_or(0, |f| f.1 - f.0);
                from.sort_by_key(|r| (!own.contains(&r.1), bytes(r.1) < 0x40, bytes(r.1) > 0x1000));
                let places = from
                    .iter()
                    .filter_map(|r| Some(new.place(r.1, r.2).ok()?.0));
                let places: Vec<Line> = places.take(4).collect();
                if places.is_empty() {
                    self.class_of(*v).map(|(class, part, table)| Shown::Method {
                        class,
                        part,
                        index: ((v - table) / 8) as u16,
                        methods: self.methods(table),
                    })
                } else {
                    Some(Shown::Data(places))
                }
            } else if let Some(f) = n.checked_sub(1).map(|n| values[n].1)
                && self.is_code(f)
                && prologue(self, f).is_ok_and(|n| u32::from(n) == *v)
            {
                new.place(f, f).ok().map(|p| Shown::Prologue(p.0.0))
            } else {
                let mut places = Vec::new();
                let mut look = |new: &mut Writer, f: u32, most: usize| {
                    for i in self.span(f, 0x20).unwrap_or_default() {
                        let has = [field(&i), number(&i)].map(|n| n == Some(*v));
                        if has != [false; 2]
                            && places.len() < most
                            && let Ok(((f, line), _)) = new.place(f, i.ip() as u32)
                        {
                            places.push((f, line, !has[0]));
                        }
                    }
                    places.len()
                };
                let mut found = 0;
                for &f in own {
                    found = look(&mut new, f, usize::MAX);
                }
                // A larger one is rare enough to be the same wherever a rule came by it.
                if found == 0 && *v >= 0x80 {
                    for &f in &seen {
                        look(&mut new, f, 12);
                    }
                }
                (!places.is_empty()).then_some(Shown::Number(places))
            };
            let shown = shown.unwrap_or(Shown::Nowhere);
            new.table.values.insert(path.clone(), shown);
        }
        self.anchor(&mut new, &values, holds)?;
        // What is there several times, or has no unwind range, is known by who calls it.
        for _ in 0..4 {
            new.connect();
            let image = self.with(new.table.write()?)?;
            let alone = |n: usize| image.nth(n).is_ok_and(|f| f.at == new.at[n]);
            let vague: Vec<u32> = (0..new.at.len())
                .filter(|&n| !alone(n))
                .map(|n| new.at[n])
                .collect();
            let mut callers = Vec::new();
            for kind in [Mnemonic::Call, Mnemonic::Lea, Mnemonic::Jmp] {
                for by in self.scan(&vague, kind)? {
                    let by = by.into_iter().filter_map(holds);
                    let mut by: Vec<_> = by.filter(|f| !new.at.contains(&f.0)).collect();
                    by.sort_by_key(|f| (f.1 - f.0 < 0x60, f.1 - f.0));
                    callers.extend(by.into_iter().take(3));
                }
            }
            if callers.is_empty() {
                break;
            }
            for (from, end) in callers {
                new.add("", from, end - from)?;
            }
        }
        new.connect();
        for bytes in older {
            let image = Image::new(PeFile::from_bytes(*bytes)?)?.with(new.table.write()?)?;
            let rules = as_json(&by_rules(&image)?)?;
            for (path, shown) in &mut new.table.values {
                let rule = rules.pointer(path).and_then(Value::as_u64);
                if let Some(rule) = rule.filter(|n| *n != 0) {
                    image.agree(shown, rule as u32);
                }
            }
        }
        for (path, shown) in &new.table.values {
            if matches!(shown, Shown::Nowhere) {
                eprintln!("renium-prep: nothing shows {path}");
            }
        }
        new.table.write()
    }

    /// Takes the places from it that show something else than the rule finds here.
    fn agree(&self, shown: &mut Shown, rule: u32) {
        let other = |one: Shown| self.shown(&one).is_ok_and(|v| v != rule);
        let none = match &mut *shown {
            Shown::Data(places) => {
                places.retain(|p| !other(Shown::Data(vec![*p])));
                places.is_empty()
            }
            Shown::Number(places) => {
                places.retain(|p| !other(Shown::Number(vec![*p])));
                places.is_empty()
            }
            Shown::Nowhere => false,
            shown => self.shown(shown).is_ok_and(|v| v != rule),
        };
        if none {
            *shown = Shown::Nowhere;
        }
    }
}

struct Writer<'i, 'a> {
    image: &'i Image<'a>,
    table: Table,
    /// Where each function is.
    at: Vec<u32>,
}

impl Writer<'_, '_> {
    fn add(&mut self, name: &str, at: u32, bytes: u32) -> Result<u16> {
        if name.is_empty()
            && let Some(n) = self.at.iter().position(|a| *a == at)
        {
            return Ok(n as u16);
        }
        let mut code = self.image.span(at, bytes)?;
        let end = code.last().context("no code")?.next_ip() as u32;
        code.truncate(LONG);
        code.retain(|i| i.ip() as u32 - at < 0x10000);
        let ranges = self.image.pe.exception()?.image();
        let first = ranges.binary_search_by_key(&at, |f| f.BeginAddress);
        self.table.functions.push(Function {
            name: name.to_owned(),
            first: first.map_or(0, |i| ranges[i].EndAddress - at),
            bytes: end - at,
            tokens: self.image.tokens(&code),
            lines: code.iter().map(|i| (i.ip() as u32 - at) as u16).collect(),
            calls: Vec::new(),
        });
        self.at.push(at);
        Ok(self.at.len() as u16 - 1)
    }

    /// The place of `ip` in the function at `f`, and how far it is into the instruction there.
    fn place(&mut self, f: u32, ip: u32) -> Result<(Line, u8)> {
        let code = self.image.span(f, 0x20)?;
        let n = code.partition_point(|i| i.next_ip() as u32 <= ip);
        let i = code.get(n).filter(|i| i.ip() as u32 <= ip);
        let i = i.with_context(|| format!("no code at {ip:#x}"))?;
        let line = i.ip() as u32 - f;
        ensure!(n < LONG && line < 0x10000, "{ip:#x} is far into {f:#x}");
        // A short piece of a function says too little.
        let bytes = code.last().unwrap().next_ip() as u32 - f;
        let n = self.add("", f, bytes.max(0x80))?;
        Ok(((n, line as u16), (ip - i.ip() as u32) as u8))
    }

    /// Notes which of the functions call which.
    fn connect(&mut self) {
        let places: FxHashMap<u32, usize> = self.at.iter().copied().zip(0..).collect();
        for (n, f) in self.table.functions.iter_mut().enumerate() {
            f.calls.clear();
            for &line in &f.lines {
                let i = self.image.one(self.at[n] + u32::from(line)).ok();
                let to = i.as_ref().and_then(target);
                if let Some(&to) = to.and_then(|to| places.get(&to)).filter(|to| **to != n) {
                    f.calls.push((line, to as u16));
                }
            }
        }
    }
}

/// The part of the manifest a value belongs to, such as `/render/fonts`.
fn part(path: &str) -> &str {
    let mut ends = path.match_indices('/').map(|m| m.0).skip(2);
    &path[..ends.next().unwrap_or(path.len())]
}

/// Values with names of their own that are of no use without each other. Without the first of these
/// sets there is no headless.
const SETS: [&[&str]; 5] = [
    &[
        "/render/headless/create_view",
        "/render/headless/renderer",
        "/render/headless/make",
        "/render/headless/construct",
        "/render/headless/device_error",
        "/render/headless/take_out",
        "/render/headless/workspace",
        "/render/headless/workspace_of",
        "/render/headless/camera_of",
        "/render/headless/container_of",
        "/render/headless/camera_viewport",
        "/render/headless/gui",
        "/render/headless/gui_rect",
        "/render/headless/insets",
        "/render/headless/insets_of",
        "/render/headless/camera_base",
        "/render/headless/camera_near",
        "/render/headless/near",
        "/render/headless/screen",
        "/render/headless/screen_size",
        "/render/headless/shown",
        "/render/headless/quality",
        "/render/headless/quality_set",
        "/render/headless/end_test",
    ],
    &["/render/headless/room", "/render/headless/room_step"],
    &[
        "/render/headless/loaded",
        "/render/headless/texture",
        "/render/headless/images",
    ],
    &[
        "/auth/login",
        "/auth/login_fn",
        "/auth/reauth",
        "/auth/reauth_fn",
        "/auth/reason",
        "/auth/token_limit",
    ],
    &[
        "/auth/authorize_url",
        "/auth/receive_code",
        "/auth/await_browser",
    ],
];

/// What is found with it or not at all: of the big parts only what stands together in them.
fn together(path: &str) -> &str {
    let below = ["/render/headless/", "/luau/api/"]
        .iter()
        .find(|p| path.starts_with(**p));
    let from = below.map_or(0, |p| p.len() - 1);
    let mut ends = path[from..].match_indices('/').map(|m| m.0);
    let end = if from == 0 { ends.nth(2) } else { ends.nth(1) };
    let part = &path[..end.map_or(path.len(), |n| from + n)];
    // How long the start of a function is, and where a pointer to it lies.
    let mut of = ["_prologue", "_slot"].into_iter();
    let part = of.find_map(|end| part.strip_suffix(end)).unwrap_or(part);
    (SETS.iter().find(|set| set.contains(&part))).map_or(part, |set| set[0])
}

/// Every number in it that isn't 0, by its path.
fn numbers(at: &Value, path: String, out: &mut Vec<(String, u32)>) {
    match at {
        Value::Object(map) => (map.iter())
            .filter(|(k, _)| *k != "rules")
            .for_each(|(k, v)| numbers(v, format!("{path}/{k}"), out)),
        Value::Array(list) => {
            (list.iter().enumerate()).for_each(|(n, v)| numbers(v, format!("{path}/{n}"), out))
        }
        v => {
            if let Some(n) = v
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n != 0)
            {
                out.push((path, n));
            }
        }
    }
}

/// Writes `value` there, with the lists and objects on the way that are missing.
fn put(mut at: &mut Value, path: &str, value: Value) {
    for key in path.split('/').skip(1) {
        at = if let Ok(n) = key.parse::<usize>() {
            if !at.is_array() {
                *at = Value::Array(Vec::new());
            }
            let list = at.as_array_mut().unwrap();
            if list.len() <= n {
                list.resize(n + 1, 0.into());
            }
            &mut list[n]
        } else {
            if !at.is_object() {
                *at = Value::Object(Default::default());
            }
            at.as_object_mut()
                .unwrap()
                .entry(key)
                .or_insert(Value::Null)
        };
    }
    *at = value;
}

/// Where the method `index` of `from` is in `to`, by the methods that do the same in both.
fn moved_to(from: &[u16], to: &[u16], index: usize) -> Result<usize> {
    let row = |of: &[u16]| of.iter().map(|&m| Token(m, 0)).collect::<Vec<_>>();
    let pairs = align(&row(from), &row(to));
    let after = pairs.partition_point(|p| p.0 < index);
    let next = pairs.get(after).copied().unwrap_or((from.len(), to.len()));
    let before = after.checked_sub(1).map(|n| pairs[n]);
    let (a, b) = before.map_or((0, 0), |(a, b)| (a + 1, b + 1));
    ensure!(
        next.0 == index || next.0 - a == next.1 - b,
        "its vftable has other methods there"
    );
    Ok(if next.0 == index {
        next.1
    } else {
        b + index - a
    })
}

fn counts(i: &Instruction) -> bool {
    !matches!(i.mnemonic(), Mnemonic::Nop | Mnemonic::Int3)
}

fn group(three: &[Token]) -> u64 {
    three.iter().fold(0, |g, t| g << 16 | u64::from(t.0))
}

impl Table {
    /// How long the functions are, these, and then the values as JSON.
    fn write(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        for f in &self.functions {
            out.push(f.name.len() as u8);
            out.extend(f.name.as_bytes());
            for n in [f.first, f.bytes] {
                out.extend(n.to_le_bytes());
            }
            let mut words = |words: &[u16]| words.iter().for_each(|w| out.extend(w.to_le_bytes()));
            words(&[f.tokens.len() as u16, f.calls.len() as u16]);
            f.tokens.iter().for_each(|t| words(&[t.0, t.1]));
            words(&f.lines);
            f.calls.iter().for_each(|c| words(&[c.0, c.1]));
        }
        let size = (out.len() as u32).to_le_bytes();
        Ok([&size[..], &out, &serde_json::to_vec(&self.values)?].concat())
    }

    fn read(from: &[u8]) -> Self {
        let Some((size, from)) = from.split_first_chunk::<4>() else {
            return Self::default();
        };
        let (mut at, values) = from.split_at(u32::from_le_bytes(*size) as usize);
        let mut take = |n: usize| {
            let (taken, left) = at.split_at_checked(n)?;
            at = left;
            Some(taken)
        };
        let mut functions = Vec::new();
        while let Some(len) = take(1) {
            let name = String::from_utf8_lossy(take(len[0].into()).unwrap()).into_owned();
            let mut size = || u32::from_le_bytes(take(4).unwrap().try_into().unwrap());
            let (first, bytes) = (size(), size());
            let mut words = |n: usize| -> Vec<u16> {
                let (words, _) = take(2 * n).unwrap().as_chunks();
                words.iter().map(|w| u16::from_le_bytes(*w)).collect()
            };
            let counts = words(2);
            let [tokens, calls] = [counts[0], counts[1]].map(usize::from);
            let two = |w: Vec<u16>| -> Vec<(u16, u16)> {
                w.as_chunks().0.iter().map(|&[a, b]| (a, b)).collect()
            };
            functions.push(Function {
                name,
                first,
                bytes,
                tokens: two(words(2 * tokens))
                    .into_iter()
                    .map(|t| Token(t.0, t.1))
                    .collect(),
                lines: words(tokens),
                calls: two(words(2 * calls)),
            });
        }
        let values = serde_json::from_slice(values).unwrap_or_default();
        Self { functions, values }
    }
}

/// The longest rows of instructions that do the same in both, those with the same field first.
fn align(a: &[Token], b: &[Token]) -> Vec<(usize, usize)> {
    if a == b {
        return (0..a.len()).map(|i| (i, i)).collect();
    }
    #[derive(Clone, Copy)]
    enum Go {
        Both,
        A,
        B,
    }
    let worth = |a: Token, b: Token| (a.0 == b.0).then(|| 4 + u32::from(a.1 == b.1));
    let wide = b.len();
    // Only the way is kept for each pair, for these tables have millions of them.
    let mut way = vec![Go::Both; a.len() * wide];
    let mut below = vec![0u32; wide];
    for i in (0..a.len()).rev() {
        let (mut across, mut right) = (0, 0);
        for j in (0..wide).rev() {
            let both = worth(a[i], b[j]).map(|w| w + across);
            let best = both.unwrap_or(0).max(below[j]).max(right);
            way[i * wide + j] = if both == Some(best) {
                Go::Both
            } else if best == below[j] {
                Go::A
            } else {
                Go::B
            };
            across = std::mem::replace(&mut below[j], best);
            right = best;
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() && j < wide {
        match way[i * wide + j] {
            Go::Both => {
                out.push((i, j));
                (i, j) = (i + 1, j + 1);
            }
            Go::A => i += 1,
            Go::B => j += 1,
        }
    }
    out
}
