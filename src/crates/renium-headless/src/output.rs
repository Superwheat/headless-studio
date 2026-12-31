//! What the sides of a place print between two answers.
use serde_json::{Value, json};
use std::collections::VecDeque;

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
    /// Studio's get_console_output can read a message again after a command returned it.
    history: VecDeque<u8>,
    /// Keep a bounded record of game errors across requests in the same test.
    pub play_errors: String,
    play_stack: bool,
}

impl Output {
    pub fn begin_play(&mut self) {
        self.play_errors.clear();
        self.play_stack = false;
    }

    /// Somebody reads all of it, and a script can print without end: the first lines stay, the last
    /// and the errors.
    pub fn print(&mut self, line: Value) {
        if let Some(text) = line["text"].as_str() {
            // Studio sends a failing script's path and line as a separate stack frame.
            const ERRORS: usize = 4096;
            let from = line["from"].as_str().unwrap_or_default();
            let error =
                line["level"] == "error" && (from == "server" || from.starts_with("client"));
            let stack = self.play_stack && line["level"] == "info";
            let frame = stack && text.starts_with("Script '");
            self.play_stack = error || frame || (stack && text == "Stack Begin");
            if self.play_errors.len() < ERRORS && (error || frame) {
                let end = text.floor_char_boundary(ERRORS - self.play_errors.len());
                if error {
                    self.play_errors.push_str(&format!("[{from}] "));
                }
                self.play_errors.push_str(&text[..end]);
                self.play_errors.push('\n');
            }
            const LIMIT: usize = 20_000;
            let bytes = text.as_bytes();
            let tail = &bytes[bytes.len().saturating_sub(LIMIT - 1)..];
            let keep = LIMIT - 1 - tail.len();
            self.history
                .drain(..self.history.len().saturating_sub(keep));
            self.history.extend(tail);
            self.history.push_back(b'\n');
        }
        if self.lines.len() == 2 * LINES {
            let one = |i: &usize| self.lines[*i]["level"] != "error";
            let one = (LINES..2 * LINES).find(one).unwrap_or(LINES);
            self.lines.remove(one);
            self.missed += 1;
        }
        self.lines.push(line);
    }

    pub fn console(&mut self) -> String {
        let bytes = self.history.make_contiguous();
        let start = bytes.iter().position(|b| b & 0xc0 != 0x80).unwrap_or(0);
        String::from_utf8_lossy(&bytes[start..]).into_owned()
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

#[test]
fn runtime_errors_keep_their_source_across_requests_but_not_across_tests() {
    let mut out = Output::default();
    out.print(json!({"level":"error","from":"server","text":"missing child"}));
    out.take();
    for text in [
        "Stack Begin",
        "Script 'ServerScriptService.Main', Line 9",
        "Stack End",
    ] {
        out.print(json!({"level":"info","from":"studio","text":text}));
    }
    assert_eq!(
        out.play_errors,
        "[server] missing child\nScript 'ServerScriptService.Main', Line 9\n"
    );
    out.begin_play();
    out.print(json!({"level":"print","from":"client","text":"error"}));
    assert!(out.play_errors.is_empty());
}
