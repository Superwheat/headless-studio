//! Files that take long come over several connections.
//!
//! Studio's curl puts all it asks of a server on one HTTP/2 connection, up to 123 files at a time.
//! Each packet that gets lost halves what a connection may carry, so on a line that loses 2 % of
//! them 38 MB had not come after 170 s. With one for each file they came in 27. On a line that is
//! only far away one is better, as each new one takes three round trips before its first file.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// Studio has up to 64 files on their way.
const CONNECTIONS: usize = 32;
/// On a good line 218 files took 0.25 s at the most, and 1.6 s over one with 300 ms there and back.
const LONG: Duration = Duration::from_secs(2);
/// curl's `CURLMOPT_MAX_CONCURRENT_STREAMS`: it opens one more connection to a server where each has
/// so many requests, and fills the first ones first.
const STREAMS: u32 = 16;
const CURLS: usize = 100;
/// `CURLMOPT_MAXCONNECTS`: with more than eight, Studio's curl closes each that is done with its file.
const KEPT: (u32, usize) = (6, 3 * CONNECTIONS);

struct Files {
    /// Handles whose address is a file's, with curl or not.
    known: BTreeSet<usize>,
    /// Those that bring a file or say where it is.
    bring: BTreeSet<usize>,
    /// All that curl has, and since when if it is a file.
    with: BTreeMap<usize, Option<Instant>>,
    /// One took too long. It stays so.
    spread: bool,
    streams: usize,
}

static FILES: Mutex<Files> = Mutex::new(Files {
    known: BTreeSet::new(),
    bring: BTreeSet::new(),
    with: BTreeMap::new(),
    spread: false,
    streams: CURLS,
});

impl Files {
    fn added(&mut self, handle: usize, now: Instant) -> Option<usize> {
        let file = self.known.contains(&handle);
        self.with.insert(handle, file.then_some(now));
        if !self.spread {
            return None;
        }
        // It counts for every server. What else is asked meanwhile stays on as few.
        let files = self.with.values().flatten().count();
        let streams = files.max(self.with.len() - files).div_ceil(CONNECTIONS);
        (std::mem::replace(&mut self.streams, streams) != streams).then_some(streams)
    }

    fn late(&mut self, now: Instant) -> Vec<usize> {
        let files = self.with.iter().filter_map(|(h, at)| Some(((*at)?, *h)));
        let quick = files.clone().all(|(at, _)| now - at < LONG);
        if self.spread || quick || files.clone().count() < 2 {
            return Vec::new();
        }
        self.spread = true;
        let mut files = Vec::from_iter(files);
        files.sort();
        files.into_iter().map(|file| file.1).collect()
    }
}

fn files() -> std::sync::MutexGuard<'static, Files> {
    FILES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The handle got a new address.
pub fn asks(handle: usize, url: &[u8]) {
    let files = &mut *files();
    let put = |of: &mut BTreeSet<usize>, is| match is {
        true => of.insert(handle),
        false => of.remove(&handle),
    };
    put(&mut files.known, hold::has_files(host_of(url)));
    put(&mut files.bring, hold::is_file(url));
}

/// Those that bring a file or say where it is, of all that curl has and of `others`.
pub fn bringing(others: impl Iterator<Item = usize>) -> Vec<usize> {
    let files = files();
    let all = files.with.keys().copied().chain(others);
    all.filter(|h| files.bring.contains(h)).collect()
}

/// The request goes to curl. Returns how many may share a connection now, if that is new.
pub fn added(handle: usize) -> Option<usize> {
    let on = Speed::FileConnections.on();
    on.then(|| files().added(handle, Instant::now())).flatten()
}

/// curl doesn't have the request any more.
pub fn ended(handle: usize) {
    files().with.remove(&handle);
}

/// Every request that curl has. None of them ends meanwhile.
pub fn each(look: impl FnMut(usize)) {
    files().with.keys().copied().for_each(look);
}

/// All files that curl has, the oldest first, once they turn out to take long. Those still without
/// an answer come sooner over a new connection.
pub fn late() -> Vec<usize> {
    let late = files().late(Instant::now());
    if !late.is_empty() {
        line(format_args!(
            "web: {} files take long, up to {CONNECTIONS} connections from now on",
            late.len()
        ));
    }
    late
}

/// # Safety
/// curl's own `curl_multi_setopt` and handle, on the thread that has it.
pub unsafe fn set(function: usize, multi: usize, streams: usize) {
    // SAFETY: caller contract; both options take a long.
    unsafe {
        let set: unsafe extern "C" fn(usize, u32, usize) -> i32 = std::mem::transmute(function);
        for (option, value) in [(STREAMS, streams), KEPT] {
            set(multi, option, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_that_take_long_get_connections_of_their_own() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut files = Files {
            known: (1..=200).collect(),
            bring: BTreeSet::new(),
            with: BTreeMap::new(),
            spread: false,
            streams: CURLS,
        };
        // A single file has the connection for itself, and what isn't a file doesn't count.
        assert!([1, 301, 302].map(|h| files.added(h, at(0))) == [None; 3]);
        assert!(files.late(at(60_000)).is_empty());
        files.with.remove(&1);
        assert_eq!(files.added(5, at(60_000)), None);
        assert!((6..=20).all(|h| files.added(h, at(60_100)).is_none()));
        assert_eq!(files.added(4, at(60_200)), None);
        assert!(files.late(at(61_999)).is_empty());
        let mut late = Vec::from_iter(5..=20);
        late.push(4);
        assert_eq!(files.late(at(62_000)), late);
        assert!(files.late(at(90_000)).is_empty());
        // One that goes out again counts once. Each has a connection of its own up to the 32nd.
        let mut added = |h| files.added(h, at(62_000));
        assert_eq!([5, 6].map(&mut added), [Some(1), None]);
        assert!((21..=35).all(|h| added(h).is_none()));
        assert_eq!([36, 37].map(&mut added), [Some(2), None]);
        // Many other questions at that moment stay on as few.
        assert_eq!((303..=400).filter_map(added).last(), Some(4));
    }
}
