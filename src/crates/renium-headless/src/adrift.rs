//! Team Create without a connection. Roblox ends the session of an editor that it hasn't heard for a
//! minute, and then its place stands still. So that engine goes, and what was changed since the line was
//! cut waits here (team_changes.luau of the backend packed it). Once Roblox can be reached, the place opens
//! again and gets it back.
use super::*;
use renium_headless::first_answers;
use std::sync::mpsc::{Receiver, channel};
use std::thread;

pub struct Adrift {
    place: Value,
    /// What was changed in each session that ended so, the first one first.
    changes: Vec<PathBuf>,
    /// Those that are in the place again, and what of them could not be.
    done: Vec<PathBuf>,
    missing: Vec<String>,
    /// The copy of the whole place from the end of each, as `Engine::rescued` has it.
    copies: Vec<Value>,
    /// How long to wait after the next try that fails though Roblox answers.
    pause: Duration,
    /// Tells when Roblox answers.
    answers: Receiver<()>,
}

/// Some 100 s after the last word of an editor Roblox clears its session away, and with it a new one of the
/// same account. Until then that can begin without the last version too. The session has ended after 55.
const CLEARED: Duration = Duration::from_secs(50);

/// Asks every two seconds, and first after `pause`.
fn ask(pause: Duration) -> Receiver<()> {
    let (tell, answers) = channel();
    thread::spawn(move || {
        thread::sleep(pause);
        while !first_answers::reachable() {
            thread::sleep(Duration::from_secs(2));
        }
        // The place can be closed by now.
        let _ = tell.send(());
    });
    answers
}

impl Adrift {
    /// `engine` lost its session.
    pub fn new(engine: Engine) -> Self {
        let mut adrift = Self {
            place: engine.place.clone(),
            changes: Vec::new(),
            done: Vec::new(),
            missing: Vec::new(),
            copies: Vec::new(),
            pause: Duration::from_secs(15),
            answers: channel().1,
        };
        adrift.keep(engine);
        adrift.wait(CLEARED);
        adrift
    }

    /// Takes what `engine` leaves behind.
    fn keep(&mut self, mut engine: Engine) {
        if let Some(changes) = engine.cut.take() {
            match changes.metadata().is_ok_and(|file| file.len() == 0) {
                true => _ = std::fs::remove_file(changes),
                false => self.changes.push(changes),
            }
        }
        self.copies.extend(engine.rescued.take());
    }

    fn wait(&mut self, pause: Duration) {
        self.answers = ask(pause);
        engine::waits(Some(&self.place), self.holds());
    }

    /// Whether Roblox lacks something that is here.
    pub fn holds(&self) -> bool {
        !self.changes.is_empty()
    }

    /// Where that is.
    pub fn copy(&self) -> Option<Value> {
        self.holds().then(|| self.last_copy())
    }

    fn last_copy(&self) -> Value {
        let changes = self.changes.last().or(self.done.last());
        let changes = || json!({ "place": self.place, "copy": changes });
        self.copies.last().cloned().unwrap_or_else(changes)
    }

    pub fn left(&self) -> Result<(), String> {
        let Some(about) = self.copy() else {
            return Ok(());
        };
        let copy = about["copy"].as_str().unwrap_or_default();
        Err(format!(
            "Roblox cannot be reached and lacks the last changes in Team Create; a copy with them is {copy}"
        ))
    }

    /// Puts everything into `engine`. A session can end once more meanwhile.
    fn fill(&mut self, engine: &mut Engine) -> Result<(), String> {
        while let Some(changes) = self.changes.first() {
            let put = engine.put_back(changes);
            if let Some(gone) = &engine.gone {
                return Err(gone.clone());
            }
            self.missing.extend(put.err());
            // From here on it counts as changed in this session.
            self.done.push(self.changes.remove(0));
        }
        Ok(())
    }

    /// The place is open again. Says so, and lets go of the files that nobody needs any more.
    fn back(&self) -> Value {
        let mut text =
            "The connection to Roblox was cut off, which ended the session of Team Create. \
                        The place is open again"
                .to_owned();
        if !self.done.is_empty() {
            text += ", with what was changed in that time";
        }
        let mut needed = None;
        if !self.missing.is_empty() {
            let copy = self.last_copy();
            let copy = copy["copy"].as_str().unwrap_or_default();
            text += &format!(
                ", except {}. A copy from then is {copy}",
                self.missing.join(", ")
            );
            needed = Some(PathBuf::from(copy));
        }
        let copies = self.copies.iter().filter_map(|c| c["copy"].as_str());
        for file in self.done.iter().cloned().chain(copies.map(PathBuf::from)) {
            if needed.as_ref() != Some(&file) {
                let _ = std::fs::remove_file(file);
            }
        }
        json!({ "level": "warning", "from": "headless", "text": text })
    }
}

impl Drop for Adrift {
    fn drop(&mut self) {
        engine::waits(None, false);
    }
}

impl Session {
    /// If a silent line ended the session of the place, waits until `until` for Roblox, and then opens it
    /// again.
    pub fn rejoin(&mut self, until: Instant, from: u64) -> Result<(), String> {
        while let Some(adrift) = &self.adrift {
            check_stop(Some(from), None)?;
            let left = until.saturating_duration_since(Instant::now());
            let turn = left.min(Duration::from_millis(100));
            if adrift.answers.recv_timeout(turn).is_ok() {
                return self.open_again(from);
            }
            if left.is_zero() {
                return Err(engine::cut_off(adrift.holds()));
            }
        }
        Ok(())
    }

    /// The same between two requests, without waiting.
    pub fn drifts(&mut self) {
        let answers = |adrift: &Adrift| adrift.answers.try_recv().is_ok();
        if self.adrift.as_ref().is_some_and(answers)
            && let Err(why) = self.open_again(0)
        {
            eprintln!("renium-headless: {why}");
        }
    }

    /// Before the place closes, Roblox gets what it lacks, or whoever closes it hears where that is.
    pub fn settle(&mut self, until: Instant, from: u64) -> Result<(), String> {
        if self.adrift.as_ref().is_some_and(Adrift::holds) {
            let _ = self.rejoin(until, from);
        }
        self.adrift.take().map_or(Ok(()), |adrift| adrift.left())
    }

    fn open_again(&mut self, from: u64) -> Result<(), String> {
        let Some(mut adrift) = self.adrift.take() else {
            return Ok(());
        };
        // The request that waits may have little time left, but the place opens for all later ones too.
        let opened = self
            .start(&adrift.place, Duration::from_secs(180), from)
            .and_then(|engine| {
                // Roblox can begin the next session without what the last one had saved.
                let until = Instant::now() + Duration::from_secs(300);
                self.up_to_date(engine, &adrift.place, until, from)
            });
        let filled = opened.and_then(|mut engine| match adrift.fill(&mut engine) {
            Ok(()) => Ok(engine),
            Err(why) => {
                adrift.keep(engine);
                Err(why)
            }
        });
        match filled {
            Ok(mut engine) => {
                engine.print(adrift.back());
                self.engine = Some(engine);
                Ok(())
            }
            Err(why) => {
                adrift.wait(adrift.pause);
                adrift.pause = (adrift.pause * 2).min(Duration::from_secs(300));
                let waits = engine::cut_off(adrift.holds());
                self.adrift = Some(adrift);
                Err(format!("{waits}. It could not yet: {why}"))
            }
        }
    }
}
