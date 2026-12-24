//! Claude Code integration: the launch shim, the hook settings, and the hook callback.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};

use crate::client::Client;

fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The user's own Claude: the first one on PATH that is not this shim.
fn real_claude() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    let mine = me.parent()?;
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|d| !d.as_os_str().is_empty() && !same_dir(d, mine))
        .flat_map(|d| [d.join("claude.exe"), d.join("claude.cmd")])
        .find(|p| p.is_file())
}

/// Hooks for one Claude launch. Tool hooks run in the background so they cost a turn nothing.
pub fn hook_settings(cmux: &str) -> Value {
    let hook = |event: &str, background: bool| {
        // The exec form (`args`) starts cmux.exe directly instead of through Git Bash each time.
        let mut h = json!({ "type": "command", "command": cmux, "args": ["hooks", "claude", event], "timeout": 10 });
        if background {
            h["async"] = json!(true);
        }
        json!([{ "matcher": "", "hooks": [h] }])
    };
    json!({ "hooks": {
        "SessionStart": hook("session-start", false),
        "SessionEnd": hook("session-end", false),
        "UserPromptSubmit": hook("prompt-submit", false),
        "Stop": hook("stop", false),
        "StopFailure": hook("stop-failure", false),
        "Notification": hook("notification", false),
        "SubagentStart": hook("subagent-start", false),
        "SubagentStop": hook("subagent-stop", false),
        "PostToolUse": hook("post-tool-use", true),
    }})
}

/// cmux.exe sits next to the shim.
pub fn own_path() -> String {
    std::env::current_exe()
        .map(|p| p.with_file_name("cmux.exe").to_string_lossy().into_owned())
        .unwrap_or_else(|_| "cmux".into())
}

/// Add our hooks to settings the user passed on the command line.
pub fn merge_settings(user: Value, ours: Value) -> Value {
    let Value::Object(mut user) = user else { return ours };
    let hooks = user.entry("hooks").or_insert_with(|| json!({}));
    if !hooks.is_object() {
        return Value::Object(user);
    }
    for (event, groups) in ours["hooks"].as_object().into_iter().flatten() {
        let list = hooks.as_object_mut().unwrap().entry(event.clone()).or_insert_with(|| json!([]));
        if let (Some(list), Some(groups)) = (list.as_array_mut(), groups.as_array()) {
            list.extend(groups.iter().cloned());
        }
    }
    Value::Object(user)
}

/// Commands that manage Claude itself; settings do not apply to them.
const PASS: [&str; 14] = [
    "mcp", "config", "update", "upgrade", "doctor", "install", "migrate-installer", "setup-token",
    "plugin", "agents", "auth", "--version", "-v", "--help",
];

pub fn build_args(mut args: Vec<OsString>, ours: Value) -> Vec<OsString> {
    let first = args.first().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    if PASS.contains(&first.as_str()) || first == "-h" {
        return args;
    }
    let mut settings = ours.clone();
    // Claude honours one --settings, so fold the user's into ours.
    let found = args.iter().take_while(|a| *a != "--").position(|a| {
        let a = a.to_string_lossy();
        a == "--settings" || a.starts_with("--settings=")
    });
    if let Some(i) = found {
        let a = args[i].to_string_lossy().into_owned();
        let (value, len) = match a.strip_prefix("--settings=") {
            Some(v) => (v.to_string(), 1),
            None => (args.get(i + 1).map(|v| v.to_string_lossy().into_owned()).unwrap_or_default(), 2),
        };
        let text = if value.trim_start().starts_with('{') {
            Some(value)
        } else {
            std::fs::read_to_string(&value).ok()
        };
        match text.and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            Some(user) => {
                settings = merge_settings(user, ours);
                args.drain(i..(i + len).min(args.len()));
            }
            // Let Claude report the problem with the user's own argument.
            None => return args,
        }
    }
    let mut out = vec![OsString::from("--settings"), settings.to_string().into()];
    out.append(&mut args);
    out
}

pub fn run_shim(args: Vec<OsString>) -> i32 {
    let Some(real) = real_claude() else {
        eprintln!("cmux: could not find Claude Code on PATH");
        return 127;
    };
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    let ours = !env("CMUX_SURFACE_ID").is_empty() && env("CMUX_CLAUDE_HOOKS_DISABLED") != "1";
    let print = if is_print(&args) { "1" } else { "0" };
    let mut args = if ours { build_args(args, hook_settings(&own_path())) } else { args };
    // Batch files re-parse their arguments, which mangles inline JSON; hand those a file.
    if real.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd")) && ours {
        if let Some(v) = args.get(1).filter(|_| args[0] == "--settings").cloned() {
            let f = std::env::temp_dir().join(format!("cmux-claude-{}.json", env("CMUX_SURFACE_ID")));
            if std::fs::write(&f, v.to_string_lossy().as_bytes()).is_ok() {
                args[1] = f.into();
            }
        }
    }
    ignore_ctrl_c();
    match Command::new(&real).args(&args).env("CMUX_CLAUDE_PRINT", print).status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("cmux: cannot start {}: {e}", real.display());
            126
        }
    }
}

/// Ctrl+C belongs to Claude; the shim must outlive it so the shell keeps waiting.
fn ignore_ctrl_c() {
    unsafe extern "system" fn handler(_: u32) -> i32 {
        1
    }
    extern "system" {
        fn SetConsoleCtrlHandler(h: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
    }
    // A handler, unlike the null form, is not inherited by the child.
    unsafe { SetConsoleCtrlHandler(Some(handler), 1) };
}

/// `cmux hooks claude <event>`: forward the payload on stdin. Never fails, so it can never
/// interrupt Claude.
pub fn hook(pipe: &str, event: &str) {
    let mut input = String::new();
    let _ = std::io::stdin().take(8 << 20).read_to_string(&mut input);
    let payload: Value = serde_json::from_str(&input).unwrap_or_else(|_| json!({}));
    let Ok(surface) = std::env::var("CMUX_SURFACE_ID") else { return };
    let quiet = std::env::var("CMUX_CLAUDE_PRINT").is_ok_and(|v| v == "1");
    if quiet && event.starts_with("subagent") {
        return;
    }
    let Ok(mut c) = Client::open(pipe) else { return };
    let reply = c.call(
        "agent.hook",
        json!({ "agent": "claude", "event": event, "surface_id": surface, "payload": slim(payload) }),
    );
    if let Some(out) = reply.ok().and_then(|r| hook_context(event, &r)).filter(|_| !quiet) {
        println!("{out}");
    }
}

/// What Claude Code reads from the output of the hooks that may add context.
fn hook_context(event: &str, reply: &Value) -> Option<Value> {
    let name = match event {
        "session-start" => "SessionStart",
        "prompt-submit" => "UserPromptSubmit",
        _ => return None,
    };
    let text = reply["context"].as_str()?;
    Some(json!({ "hookSpecificOutput": { "hookEventName": name, "additionalContext": text } }))
}

/// `claude -p` is a script's one-off question; it should not rearrange the window.
fn is_print(args: &[OsString]) -> bool {
    args.iter().take_while(|a| *a != "--").any(|a| a == "-p" || a == "--print")
}

/// Tool output can be huge and the app does not use it.
fn slim(mut v: Value) -> Value {
    if let Some(o) = v.as_object_mut() {
        o.remove("tool_input");
        o.remove("tool_response");
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }
    fn settings(v: &[OsString]) -> Value {
        assert_eq!(v[0], "--settings");
        serde_json::from_str(&v[1].to_string_lossy()).unwrap()
    }

    #[test]
    fn adds_hooks_and_keeps_arguments() {
        let out = build_args(args(&["--resume", "abc", "fix it"]), hook_settings("cmux"));
        assert_eq!(out[2..], args(&["--resume", "abc", "fix it"])[..]);
        let s = settings(&out);
        assert_eq!(s["hooks"]["Stop"][0]["hooks"][0]["command"], "cmux");
        assert_eq!(s["hooks"]["Stop"][0]["hooks"][0]["args"], json!(["hooks", "claude", "stop"]));
        assert_eq!(s["hooks"]["PostToolUse"][0]["hooks"][0]["async"], true);
    }

    #[test]
    fn tells_interactive_sessions_about_panes() {
        let r = json!({ "ok": true, "context": "panes" });
        let out = hook_context("session-start", &r).unwrap();
        assert_eq!(out["hookSpecificOutput"]["hookEventName"], "SessionStart");
        assert_eq!(out["hookSpecificOutput"]["additionalContext"], "panes");
        assert_eq!(hook_context("prompt-submit", &r).unwrap()["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit");
        assert!(hook_context("stop", &r).is_none());
        assert!(hook_context("session-start", &json!({ "ok": true })).is_none());
        assert!(is_print(&args(&["--model", "haiku", "-p", "hi"])));
        assert!(!is_print(&args(&["--model", "haiku", "--", "-p"])));
    }

    #[test]
    fn management_commands_pass_through() {
        for c in ["mcp", "--version", "update", "-h"] {
            assert_eq!(build_args(args(&[c]), hook_settings("cmux")), args(&[c]));
        }
    }

    #[test]
    fn merges_user_settings() {
        let user = r#"{"model":"x","hooks":{"Stop":[{"hooks":[{"type":"command","command":"mine"}]}]}}"#;
        for a in [args(&["--settings", user, "hi"]), args(&[&format!("--settings={user}"), "hi"])] {
            let out = build_args(a, hook_settings("cmux"));
            let s = settings(&out);
            assert_eq!(s["model"], "x");
            assert_eq!(s["hooks"]["Stop"].as_array().unwrap().len(), 2);
            assert_eq!(out[2..], args(&["hi"])[..]);
        }
        let bad = args(&["--settings", "no-such-file.json"]);
        assert_eq!(build_args(bad.clone(), hook_settings("cmux")), bad);
    }
}
