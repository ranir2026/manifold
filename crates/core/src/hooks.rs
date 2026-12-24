//! Turning Claude Code hook payloads into lifecycle and notification text.
//! The rules follow cmux's `classifyClaudeNotification` and `summarizeClaudeHookStop`.

use serde_json::Value;

use crate::model::basename;

/// What a new Claude session is told about where it runs. Facts, not orders: that is what Claude
/// Code asks of hook context, and the user's own instructions should win.
pub fn pane_context(surface: u32, shell: &str, panes: &str) -> String {
    format!(
        r#"This session runs inside Manifold (also called cmux), a terminal app with split panes, in surface:{surface}. "This app", "the window" and "panes" usually mean Manifold. The `cmux` command is on PATH in every shell and controls the panes around this one.

The user wants Claude to judge when a pane helps and to open it unprompted, without asking first. They see only this chat and the panes, so output of background tasks and of the normal shell tool is mostly invisible to them.

A pane helps when there is something to watch or look at beside the chat:
- it keeps running: a dev server, watcher, simulation, log
- it takes a while: a build, install or test run of more than about 20 seconds
- it is visual: a page, site, chart, image or HTML file that Claude just made or started
- a subagent runs a long command whose raw output matters (subagents know about cmux only if their prompt says so). The subagents themselves need no pane: Manifold already lists what each is doing above this chat
- the user asks for a demo of this app
A pane is clutter for quick commands, reading, searching or editing files, git, questions, and output only Claude needs.

How:
- `cmux new-split right --command "npm run dev"` opens a terminal, `cmux browser open <url>` a browser (http, https or file:///C:/... URLs). Both print the new surface:N and leave keyboard focus here. The current folder carries over.
- From the second extra pane on, `cmux new-split down --surface surface:N --command "..."` or `cmux browser open <url> --surface surface:N --direction down` stacks it under pane N, which keeps this chat wide.
- Panes run {shell}.
- `cmux read-screen --surface surface:N` reads a terminal pane, `cmux send --surface surface:N "command
"` types into one, `cmux tree` lists them, `cmux help` has the rest.
- A free or finished pane can be reused instead of opening another. Panes Claude opened are closed with `cmux close-surface --surface surface:N` once nobody needs them; others belong to the user. Sizes adjust and unused panes minimize by themselves.

Other panes right now: {panes}."#
    )
}

/// The short version that goes with each message, so it stays current in a long session.
pub fn prompt_context(panes: &str) -> String {
    format!(
        "Other Manifold panes right now: {panes}. Something to watch or look at (server, long run, page) \
         goes in a pane unprompted; quick commands and answers do not."
    )
}

pub fn shell_note(shell: &crate::config::Shell) -> String {
    use crate::config::Shell::*;
    match shell {
        Named(n) => match n.trim().to_ascii_lowercase().as_str() {
            "cmd" | "cmd.exe" => "cmd.exe".into(),
            "pwsh" | "pwsh.exe" => "PowerShell 7".into(),
            "bash" | "git-bash" | "gitbash" => "Git Bash".into(),
            "wsl" | "wsl.exe" => "bash in WSL".into(),
            _ => "Windows PowerShell 5.1, where `;` separates commands and `&&` is an error".into(),
        },
        Argv(a) => a.first().and_then(|p| basename(p)).unwrap_or_else(|| "a custom shell".into()),
    }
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

/// Claude Code hands a session the reports of its background agents as if they were prompts.
pub fn from_agent(prompt: &str) -> bool {
    let p = prompt.trim_start();
    ["<task-notification>", "<agent-message", "Another Claude session sent a message:"].iter().any(|s| p.starts_with(s))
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
    fn reports_are_not_the_user() {
        assert!(from_agent("<task-notification>\n<task-id>a1</task-id>"));
        assert!(from_agent("Another Claude session sent a message:\n<agent-message from=\"a1\">"));
        assert!(!from_agent("what is a <task-notification>?"));
    }

    #[test]
    fn session_ids() {
        assert!(valid_session_id("0199b0b8-5a1e-7d43-9d0f-3a8f4f1f2c11"));
        assert!(!valid_session_id("x; rm -rf /"));
        assert!(!valid_session_id("--dangerously"));
    }
}
