//! What the sides of a place print between two answers.
use serde_json::{Value, json};

/// Of the output in one answer, this many first lines and as many last ones.
const LINES: usize = 250;

/// Studio can report a failed or unfinished close handler only in its log.
pub fn closing_error(line: &str) -> Option<Value> {
    let message = line.splitn(5, ',').nth(4)?;
    let log = message.strip_prefix("Warning [FLog::CloseDataModel] ")?;
    let text = match log.strip_prefix("Drain still waiting on close handler: ") {
        Some(handler) => format!("Timed out waiting for {}", handler.trim_end()),
        None => log
            .strip_prefix("onBoundCloseFunctionError - ")?
            .trim_end()
            .to_owned(),
    };
    Some(json!({ "level": "error", "from": "server", "text": text }))
}

#[derive(Default)]
pub struct Output {
    pub lines: Vec<Value>,
    pub missed: usize,
}

impl Output {
    /// Somebody reads all of it, and a script can print without end: the first lines stay, the last
    /// and the errors.
    pub fn print(&mut self, line: Value) {
        if self.lines.len() == 2 * LINES {
            let one = |i: &usize| self.lines[*i]["level"] != "error";
            let one = (LINES..2 * LINES).find(one).unwrap_or(LINES);
            self.lines.remove(one);
            self.missed += 1;
        }
        self.lines.push(line);
    }

    /// Output lines since the last call.
    pub fn take(&mut self) -> Vec<Value> {
        let missed = std::mem::take(&mut self.missed);
        if missed > 0 {
            let text = format!("{missed} lines are left out here");
            let line = json!({ "level": "warning", "from": "headless", "text": text });
            self.lines.insert(LINES.min(self.lines.len()), line);
        }
        std::mem::take(&mut self.lines)
    }

    /// The errors of that output, and only them.
    pub fn errors(&mut self) -> Vec<Value> {
        self.lines
            .extract_if(.., |o| o["level"] == "error")
            .collect()
    }
}
