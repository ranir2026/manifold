//! Turning Claude Code hook payloads into lifecycle and notification text.
//! The rules follow cmux's `classifyClaudeNotification` and `summarizeClaudeHookStop`.

use serde_json::Value;

use crate::model::basename;

/// What a new Claude session is told about where it runs. Facts, not orders: that is what Claude
/// Code asks of hook context, and the user's own instructions should win.
pub fn pane_context(surface: u32) -> String {
    format!(
        r#"This session runs in surface:{surface} of cmux, a terminal app with split panes. The `cmux` command is on PATH in every shell here and controls the panes around this one. The user likes panes to be opened for them, without having to ask, when something keeps running or is worth watching:
- a dev server, watcher or log: `cmux new-split right --command "npm run dev"`
- a web page or local site: `cmux browser open http://localhost:3000`
- a second extra pane fits best under the first: `cmux new-split down --surface surface:N --command "..."`
These print the new surface:N and leave keyboard focus here. `cmux read-screen --surface surface:N` reads a terminal pane, `cmux tree` lists what is open, `cmux close-surface --surface surface:N` closes one, and `cmux help` has the rest. Pane sizes adjust by themselves.
Short commands whose output only Claude needs belong in the normal shell tool. One or two extra panes are usually plenty, an open pane can be reused, and panes Claude did not open belong to the user."#
    )
}

pub fn one_line(s: &str, max: usize) -> String {
    let t = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= max {
        return t;
    }
    let mut t: String = t.chars().take(max - 1).collect();
    t.push('…');
    t
}

fn first<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().filter_map(|k| v[*k].as_str()).find(|s| !s.trim().is_empty())
}

/// (subtitle, body). An empty body means there is nothing worth saying.
pub fn notification(p: &Value) -> (&'static str, String) {
    let nested = if p["notification"].is_object() { &p["notification"] } else { &p["data"] };
    let keys = ["message", "body", "text", "prompt", "error", "description"];
    let msg = first(p, &keys).or_else(|| first(nested, &keys)).unwrap_or("");
    let msg = one_line(msg, 180);
    let kind = first(p, &["notification_type", "matcher", "reason"]).unwrap_or("");
    let all = format!("{kind} {msg}").to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| all.contains(w));
    let or = |d: &str| if msg.is_empty() { d.to_string() } else { msg.clone() };
    if has(&["permission", "approve", "approval"]) {
        ("Permission", or("Approval needed"))
    } else if has(&["error", "failed", "exception"]) {
        ("Error", or("Claude reported an error"))
    } else if has(&["complete", "finished", "done"]) {
        ("Completed", or("Task completed"))
    } else if has(&["idle", "wait", "input"]) {
        ("Waiting", or("Waiting for input"))
    } else {
        ("Attention", msg)
    }
}

/// (subtitle, body) for the end of a turn.
pub fn stop(p: &Value, failed: bool) -> (String, String) {
    let cwd = p["cwd"].as_str().unwrap_or("");
    let project = basename(cwd);
    if failed {
        let e = first(p, &["error_details", "error", "message"]).unwrap_or("The turn ended early");
        return ("Error".into(), one_line(e, 200));
    }
    let subtitle = match &project {
        Some(n) => format!("Completed in {n}"),
        None => "Completed".into(),
    };
    let last = first(p, &["last_assistant_message", "lastAssistantMessage"])
        .map(str::to_string)
        .or_else(|| p["transcript_path"].as_str().and_then(last_message));
    let body = match last {
        Some(m) => one_line(&m, 200),
        None => match &project {
            Some(n) => format!("Claude session completed in {n}"),
            None => "Claude session completed".into(),
        },
    };
    (subtitle, body)
}

/// The last assistant text in a transcript, reading at most its final megabyte.
fn last_message(path: &str) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(1 << 20))).ok()?;
    let mut bytes = vec![];
    f.read_to_end(&mut bytes).ok()?;
    String::from_utf8_lossy(&bytes).lines().rev().find_map(|l| {
        let v: Value = serde_json::from_str(l).ok()?;
        let m = &v["message"];
        if m["role"] != "assistant" {
            return None;
        }
        let text = match &m["content"] {
            Value::String(s) => s.clone(),
            Value::Array(a) => {
                a.iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join(" ")
            }
            _ => return None,
        };
        (!text.trim().is_empty()).then_some(text)
    })
}

/// Session ids end up on a command line, so only the shape Claude uses is accepted.
pub fn valid_session_id(s: &str) -> bool {
    (8..=64).contains(&s.len())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !s.starts_with('-')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classifies() {
        let c = |v| notification(&v);
        assert_eq!(c(json!({"message":"Claude needs your permission to use Bash"})).0, "Permission");
        assert_eq!(
            c(json!({"notification_type":"idle_prompt","message":"Claude is waiting for your input"})).0,
            "Waiting"
        );
        assert_eq!(c(json!({"message":"build failed"})).0, "Error");
        assert_eq!(c(json!({})), ("Attention", String::new()));
        assert_eq!(c(json!({"notification_type":"permission_prompt"})).1, "Approval needed");
    }

    #[test]
    fn stop_text() {
        let (s, b) = stop(&json!({"cwd":"C:\\x\\proj","last_assistant_message":"All\n done."}), false);
        assert_eq!((s.as_str(), b.as_str()), ("Completed in proj", "All done."));
        assert_eq!(stop(&json!({}), false).1, "Claude session completed");
        assert_eq!(stop(&json!({"error":"overloaded"}), true), ("Error".into(), "overloaded".into()));
        assert_eq!(one_line(&"a".repeat(300), 10).chars().count(), 10);
    }

    #[test]
    fn session_ids() {
        assert!(valid_session_id("0199b0b8-5a1e-7d43-9d0f-3a8f4f1f2c11"));
        assert!(!valid_session_id("x; rm -rf /"));
        assert!(!valid_session_id("--dangerously"));
    }
}
