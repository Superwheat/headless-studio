//! Notices a session of Team Create that Roblox began with an outdated version of the place, and joins
//! again with the last one: see `renium_headless::team`.
use super::*;
use renium_headless::team;

impl Engine {
    fn versions(&mut self, place: u64) -> Result<Vec<team::Version>, String> {
        let answer = self.ask_roblox(&team::versions_url(place), false)?;
        team::versions(&answer).ok_or_else(|| "Roblox's list of the versions is new to us".into())
    }

    fn unshared(&mut self, universe: u64) -> bool {
        let rights = self.ask_roblox(&team::rights_url(universe), false);
        rights.is_ok_and(|rights| team::unshared(&rights))
    }

    fn restore_version(&mut self, place: u64, version: u64) -> Result<(), String> {
        self.ask_roblox(&team::restore_url(place, version), true)
            .map(drop)
    }

    fn warn(&mut self, text: String) {
        self.output
            .print(json!({ "level": "warning", "from": "headless", "text": text }));
    }
}

impl Session {
    /// Another engine with `place`, whose Team Create is off while the session of `engine` goes on.
    pub(super) fn out_of_team(
        &mut self,
        mut engine: Engine,
        place: &Value,
        until: Instant,
        from: u64,
    ) -> Result<Engine, String> {
        // Everything in it is saved. The next session still keeps its distance to this one.
        engine.team = false;
        let joined = engine.joined.take();
        let output = std::mem::take(&mut engine.output);
        engine.shutdown()?;
        drop(engine);
        let left = until.saturating_duration_since(Instant::now());
        let mut engine = self
            .start(place, left.max(Duration::from_secs(60)), from)
            .map_err(|e| format!("Team Create is off, but the place did not open again: {e}"))?;
        (engine.joined, engine.sent, engine.began) = (joined, true, Some(false));
        let begun = std::mem::replace(&mut engine.output, output);
        begun.lines.into_iter().for_each(|l| engine.output.print(l));
        #[cfg(windows)]
        engine.mark();
        Ok(engine)
    }

    /// `engine`, or another one if its session of `place` lacks the last version. The end of that
    /// session makes a version too, so this restores the one it lacked before it joins again.
    pub(super) fn up_to_date(
        &mut self,
        mut engine: Engine,
        place: &Value,
        until: Instant,
        from: u64,
    ) -> Result<Engine, String> {
        // A session that was there already has more than the versions made of it.
        let (Some(universe), Some(id)) = (place["universeId"].as_u64(), place["placeId"].as_u64())
        else {
            return Ok(engine);
        };
        let (unchanged, lacks) = (team::unchanged(id), team::lacks(id));
        engine.same = None;
        if !engine.team || engine.began == Some(false) && lacks.is_none() {
            return Ok(engine);
        }
        // Without an answer it is as in Studio, which doesn't look.
        let (Ok(versions), Ok([number, owner, me])) = (engine.versions(id), engine.session())
        else {
            return Ok(engine);
        };
        let last = versions.first().map_or(0, |v| v.number);
        team::set_lacks(id, None);
        let new = engine.began == Some(true);
        if let Some(lost) = lacks.filter(|&lacks| team::lost(lacks, number, last, new)) {
            engine.warn(format!(
                "We were ended while we restored version {lost} of this place, which Roblox had left \
                 out of a Team Create session. If changes are missing, restore version {lost} from \
                 the version history once everybody has left."
            ));
            return Ok(engine);
        }
        if engine.began == Some(false) {
            return Ok(engine);
        }
        if number >= last || unchanged.is_some_and(|u| team::same(&versions, number, u, me)) {
            engine.same = Some([number, last]);
            return Ok(engine);
        }
        if engine.began.is_none() || owner != me || !engine.unshared(universe) {
            engine.warn(format!(
                "Roblox began this Team Create session with version {number} of the place, but the \
                 newest is {last}. If changes are missing, restore version {last} from the version \
                 history once everybody has left."
            ));
            return Ok(engine);
        }
        let history = format!("Version {last} is in the place's version history");
        let lacks = format!("Roblox began this Team Create session without version {last}");
        let (mut seen, mut restored) = (last, false);
        team::set_lacks(id, Some(last));
        for pause in [20, 40, 60].map(Duration::from_secs) {
            // There is nothing to save in it.
            engine.team = false;
            engine.shutdown()?;
            // On the Mac the next one takes over the folder of this session.
            drop(engine);
            let ended = self
                .restore(id, last, seen, me, from)
                .map_err(|e| format!("{lacks}, and we could not restore it: {e}. {history}"))?;
            restored |= ended.is_some();
            seen = ended.unwrap_or(seen);
            let end = Instant::now() + pause;
            // It takes some seconds to join.
            if end + pause > until {
                break;
            }
            while Instant::now() < end {
                check_stop(Some(from), None)?;
                std::thread::sleep(Duration::from_millis(50));
            }
            engine = self.start(place, until.saturating_duration_since(Instant::now()), from)?;
            let Ok([number, ..]) = engine.session() else {
                return Ok(engine);
            };
            // What was restored has a new number.
            if number == last || restored && number > seen || engine.began != Some(true) {
                team::set_lacks(id, None);
                let how = if restored { "restored it and " } else { "" };
                engine.warn(format!("{lacks}, so we {how}joined again."));
                return Ok(engine);
            }
            // Roblox can be late with what the end of the session before made.
            seen = seen.max(number);
        }
        Err(format!(
            "{lacks}. It is the newest again. Open the place again in a minute"
        ))
    }

    /// Makes `last` the newest version again, once the session that began without it has ended, and
    /// returns the version that its end made. Of a short session Roblox can make none.
    fn restore(
        &mut self,
        id: u64,
        last: u64,
        seen: u64,
        me: u64,
        from: u64,
    ) -> Result<Option<u64>, String> {
        // Only a signed-in engine can ask Roblox.
        let file = tempfile::Builder::new()
            .suffix(".rbxlx")
            .tempfile()
            .map_err(|e| e.to_string())?;
        let file = file.into_temp_path();
        std::fs::write(&file, r#"<roblox version="4"></roblox>"#).map_err(|e| e.to_string())?;
        let plugins = std::mem::take(&mut self.plugins);
        let own = std::mem::take(&mut self.own_plugins);
        let engine = self.start(&json!(&*file), Duration::from_secs(60), from);
        (self.plugins, self.own_plugins) = (plugins, own);
        let mut engine = engine?;
        let end = Instant::now() + Duration::from_secs(10);
        let versions = loop {
            let versions = engine.versions(id)?;
            if versions.first().is_some_and(|v| v.number > seen) {
                break versions;
            }
            if Instant::now() > end {
                return Ok(None);
            }
            engine.wait(Duration::from_millis(500))?;
        };
        let ended =
            team::own_end(&versions, seen, me).ok_or("somebody saved the place in the meantime")?;
        engine.restore_version(id, last)?;
        // Ours has the next number and isn't in the list. If one is, somebody saved right before.
        if engine.versions(id)?.iter().any(|v| v.number == ended + 1) {
            engine.restore_version(id, ended + 1)?;
            return Err("somebody saved the place in the meantime".into());
        }
        Ok(Some(ended))
    }
}
