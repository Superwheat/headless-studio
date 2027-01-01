//! A busy player's workers can wake on every processor. A hundred such players left
//! the server's own network thread waiting for a processor nearly half the time.
use rustix::thread::{CpuSet, Pid, sched_getaffinity, sched_setaffinity};
use std::fs;

pub fn place(players: &[&str]) {
    let Ok(all) = sched_getaffinity(None) else {
        return;
    };
    let cpus: Vec<_> = (0..CpuSet::MAX_CPU).filter(|&i| all.is_set(i)).collect();
    if cpus.len() < 4 || players.is_empty() {
        return;
    }
    // Leave room for the server without restricting it. Give each player its own
    // processors where possible. With more players than processors, take turns.
    let pool = &cpus[cpus.len().div_ceil(5).min(16)..];
    let mut shared = CpuSet::new();
    for &cpu in pool {
        shared.set(cpu);
    }
    for (i, player) in players.iter().enumerate() {
        let mut set = CpuSet::new();
        for &cpu in pool.iter().skip(i % pool.len()).step_by(players.len()) {
            set.set(cpu);
        }
        let _ = place_one(player, &all, &shared, &set);
    }
}

fn place_one(player: &str, all: &CpuSet, shared: &CpuSet, set: &CpuSet) -> Option<()> {
    let (pid, start) = player.split_once(':')?;
    let dir = format!("/proc/{}", pid.parse::<u32>().ok()?);
    let threads = fs::read_dir(format!("{dir}/task")).ok()?;
    // A player can already have left. Check the process start time (stat field 22).
    let stat = fs::read_to_string(format!("{dir}/stat")).ok()?;
    if stat.rsplit_once(") ")?.1.split_whitespace().nth(19)? != start {
        return None;
    }
    for thread in threads.flatten() {
        let name = thread.file_name();
        let tid = Pid::from_raw(name.to_str()?.parse().ok()?)?;
        // Respect both the caller's mask and any thread Studio placed itself.
        if sched_getaffinity(Some(tid)).as_ref() == Ok(all) {
            // Share the player CPUs for the main thread. At first capture
            // Mesa sizes its renderer from the CPUs it inherits here.
            let set = if name == pid { shared } else { set };
            let _ = sched_setaffinity(Some(tid), set);
        }
    }
    Some(())
}
