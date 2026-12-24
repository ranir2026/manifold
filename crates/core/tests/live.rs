//! Real shells, real pipe, no window.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use manifold_core::config::{Config, Shell};
use manifold_core::Core;
use serde_json::{json, Value};

static N: AtomicUsize = AtomicUsize::new(0);

struct T {
    core: Arc<Core>,
    dir: PathBuf,
}
impl Drop for T {
    fn drop(&mut self) {
        self.core.shutdown();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
impl T {
    fn at(dir: PathBuf, shell: &str) -> T {
        let mut c = Config::default();
        c.terminal.shell = Shell::Named(shell.into());
        c.sidebar.show_pull_requests = false;
        let pipe = format!(r"\\.\pipe\manifold-test-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst));
        T { core: Core::new(dir.clone(), dir.join("bin"), pipe, c), dir }
    }
    fn new(shell: &str) -> T {
        let dir = std::env::temp_dir()
            .join(format!("manifold-live-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&dir).unwrap();
        let t = T::at(dir, shell);
        t.core.ensure_workspace().unwrap();
        t
    }
    fn call(&self, m: &str, p: Value) -> Value {
        self.core.call(m, &p).unwrap_or_else(|e| panic!("{m}: {} {}", e.code, e.message))
    }
    fn err(&self, m: &str, p: Value) -> String {
        self.core.call(m, &p).expect_err(m).code.to_string()
    }
    fn wait(&self, what: &str, f: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(25);
        while !f() {
            if Instant::now() > end {
                panic!("timed out waiting for {what}; screen:\n{}", self.screen(json!({})));
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }
    fn screen(&self, mut p: Value) -> String {
        p["scrollback"] = json!(true);
        self.core.call("surface.read_text", &p).map(|v| v["text"].as_str().unwrap().to_string()).unwrap_or_default()
    }
    fn wait_text(&self, p: Value, s: &str) {
        self.wait(s, || self.screen(p.clone()).contains(s));
    }
}

#[test]
fn cmd_runs_and_reports_directory() {
    let t = T::new("cmd");
    t.wait_text(json!({}), ">");
    t.call("surface.send_text", json!({ "text": "cd /d C:\\Windows\necho sum%OS%\n" }));
    t.wait_text(json!({}), "sumWindows_NT");
    t.wait("cwd", || t.call("workspace.list", json!({}))["workspaces"][0]["current_directory"] == "C:\\Windows");
}

#[test]
fn powershell_prompt_reports_directory_and_env() {
    let t = T::new("powershell");
    t.wait_text(json!({}), "PS ");
    t.call("surface.send_text", json!({ "text": "cd C:\\Windows\n\"id=$env:MANIFOLD_SURFACE_ID\"\n" }));
    let id = t.call("surface.current", json!({}))["surface_id"].as_str().unwrap().to_string();
    t.wait_text(json!({}), &format!("id={id}"));
    t.wait("cwd", || t.call("workspace.list", json!({}))["workspaces"][0]["current_directory"] == "C:\\Windows");
}

#[test]
fn git_bash_reports_directory() {
    if !manifold_core::shell::available().contains(&"bash".to_string()) {
        return;
    }
    let t = T::new("bash");
    t.wait_text(json!({}), "$");
    t.call("surface.send_text", json!({ "text": "cd /c/Windows; echo a$((40+2))b\n" }));
    t.wait_text(json!({}), "a42b");
    t.wait("cwd", || t.call("workspace.list", json!({}))["workspaces"][0]["current_directory"] == "C:\\Windows");
}

#[test]
fn escape_sequence_notification_marks_the_pane() {
    let t = T::new("powershell");
    let first = t.call("surface.current", json!({}))["surface_id"].clone();
    t.call("surface.split", json!({ "direction": "right", "focus": true }));
    t.wait_text(json!({ "surface_id": first }), "PS ");
    t.call("surface.send_text", json!({ "surface_id": first,
        "text": "[Console]::Write([char]27 + ']777;notify;Build;all green' + [char]7)\n" }));
    t.wait("notification", || !t.call("notification.list", json!({}))["notifications"].as_array().unwrap().is_empty());
    let n = t.call("notification.list", json!({}))["notifications"][0].clone();
    assert_eq!((n["title"].as_str(), n["body"].as_str()), (Some("Build"), Some("all green")));
    assert_eq!(n["surface_id"], first);
    assert_eq!(n["is_read"], false);
    t.call("notification.jump_to_unread", json!({}));
    assert_eq!(t.call("surface.current", json!({}))["surface_id"], first);
    assert_eq!(t.err("notification.jump_to_unread", json!({})), "not_found");
}

#[test]
fn layout_and_handles() {
    let t = T::new("cmd");
    let a = t.call("surface.current", json!({}));
    let b = t.call("surface.split", json!({ "direction": "right" }));
    // Splitting does not steal focus unless asked.
    assert_eq!(t.call("surface.current", json!({}))["surface_id"], a["surface_id"]);
    let c = t.call("surface.create", json!({ "pane_id": b["pane_ref"], "focus": true }));
    assert_eq!(c["pane_id"], b["pane_id"]);
    assert_eq!(t.call("pane.focus", json!({ "direction": "left" }))["surface_id"], a["surface_id"]);
    assert_eq!(t.err("pane.focus", json!({ "direction": "left" })), "not_found");
    assert_eq!(t.call("pane.last", json!({}))["surface_id"], c["surface_id"]);
    // Move the tab out to its own workspace; its id and number survive.
    let out = t.call("pane.break", json!({ "surface_id": c["surface_ref"] }));
    assert_eq!(out["surface_id"], c["surface_id"]);
    assert_eq!(out["surface_ref"], c["surface_ref"]);
    assert_ne!(out["workspace_id"], a["workspace_id"]);
    assert_eq!(t.call("workspace.list", json!({}))["workspaces"].as_array().unwrap().len(), 2);
    // And back again.
    t.call("surface.move", json!({ "surface_id": c["surface_id"], "target_pane_id": a["pane_id"], "index": 0 }));
    let ws = t.call("workspace.list", json!({}))["workspaces"].clone();
    assert_eq!(ws.as_array().unwrap().len(), 1);
    assert_eq!(ws[0]["surface_count"], 3);
    t.call("surface.split_off", json!({ "surface_id": c["surface_id"], "direction": "down" }));
    assert_eq!(t.call("pane.list", json!({}))["panes"].as_array().unwrap().len(), 3);
    t.call("surface.close", json!({ "surface_id": b["surface_id"] }));
    assert_eq!(t.call("pane.list", json!({}))["panes"].as_array().unwrap().len(), 2);
    assert_eq!(t.err("surface.focus", json!({ "surface_id": b["surface_ref"] })), "not_found");
}

#[test]
fn panes_even_out_when_one_opens_or_closes() {
    let t = T::new("cmd");
    let widths = || -> Vec<f64> {
        let st = t.core.state.lock();
        st.workspaces[0].layout.rects().iter().map(|(_, r)| (r.w * 100.0).round()).collect()
    };
    let b = t.call("surface.split", json!({ "direction": "right" }));
    let c = t.call("surface.split", json!({ "surface_id": b["surface_id"], "direction": "right" }));
    assert_eq!(widths(), [33.0, 33.0, 33.0]);
    // A size set by hand stays until the next change of panes.
    t.call("pane.resize", json!({ "pane_id": c["pane_id"], "direction": "left", "amount": 10 }));
    assert_eq!(widths()[2], 43.0);
    t.call("surface.create", json!({ "pane_id": b["pane_id"] }));
    assert_eq!(widths()[2], 43.0);
    t.call("surface.close", json!({ "surface_id": c["surface_id"] }));
    assert_eq!(widths(), [50.0, 50.0]);

    t.core.config.write().panes.auto_resize = false;
    t.call("surface.split", json!({ "surface_id": b["surface_id"], "direction": "right" }));
    assert_eq!(widths(), [50.0, 25.0, 25.0]);
}

#[test]
fn unused_panes_minimize_and_come_back() {
    let t = T::new("cmd");
    let a = t.call("surface.current", json!({}));
    let split = |cmd: Value| t.call("surface.split", json!({ "direction": "right", "command": cmd }));
    let (empty, done, busy) = (split(Value::Null), split(json!("echo done%OS%")), split(json!("ping -t localhost")));
    let page = t.call("surface.split", json!({ "direction": "right", "type": "browser", "url": "http://localhost:1/" }));
    let at = |s: &Value| json!({ "surface_id": s["surface_id"] });
    t.wait_text(at(&empty), ">");
    t.wait("the command to finish", || t.screen(at(&done)).split("doneWindows_NT").nth(1).is_some_and(|x| x.contains('>')));
    t.wait_text(at(&busy), "Reply");
    // Oldest first, whatever the layout.
    let hidden = || -> Vec<Value> {
        t.core.state.lock().workspaces[0].panes.iter()
            .filter(|p| p.minimized).map(|p| json!(p.id)).collect()
    };
    let shown = || t.core.state.lock().workspaces[0].visible_layout().rects();

    // Nobody is looking, so no time passes.
    t.core.tidy(1000.0);
    assert!(hidden().is_empty());
    t.core.state.lock().app_focused = true;
    t.core.tidy(29.0);
    assert!(hidden().is_empty());
    t.core.tidy(2.0);
    assert_eq!(hidden(), [empty["pane_id"].clone()]);
    // The rest share the space evenly.
    assert!(shown().iter().all(|(_, r)| (r.w - 0.25).abs() < 1e-9), "{:?}", shown());
    t.core.tidy(200.0);
    assert_eq!(hidden(), [empty["pane_id"].clone(), done["pane_id"].clone()]);
    // The focused pane, the running one and the page stay, however long it takes.
    t.core.tidy(9999.0);
    assert_eq!(shown().len(), 3);

    // Something runs in one: it returns without taking focus.
    t.call("surface.send_text", json!({ "surface_id": done["surface_id"], "text": "ping -t localhost\n" }));
    t.core.tidy(1.0);
    assert_eq!(hidden(), [empty["pane_id"].clone()]);
    assert_eq!(t.call("surface.current", json!({}))["surface_id"], a["surface_id"]);
    // The user brings the other back: it stays, even unused.
    t.call("pane.focus", json!({ "pane_id": empty["pane_id"] }));
    t.call("pane.focus", json!({ "pane_id": a["pane_id"] }));
    t.core.tidy(9999.0);
    assert!(hidden().is_empty());

    // By hand, even while running, and then it stays down.
    t.call("pane.minimize", json!({ "pane_id": busy["pane_id"] }));
    t.core.tidy(1.0);
    assert_eq!(hidden(), [busy["pane_id"].clone()]);
    // Focus moves on when the focused pane goes, and closing the rest brings the last one back.
    t.call("pane.minimize", json!({ "pane_id": a["pane_id"] }));
    assert_ne!(t.call("surface.current", json!({}))["surface_id"], a["surface_id"]);
    for s in [&empty, &done, &page] {
        t.call("surface.close", at(s));
    }
    assert_eq!(shown().len(), 1);
    assert_eq!(hidden().len(), 1);
    let last = t.call("surface.current", json!({}));
    assert_eq!(t.err("pane.minimize", json!({ "pane_id": last["pane_id"] })), "invalid_state");
}

#[test]
fn exiting_a_shell_closes_its_pane_and_the_last_one_is_replaced() {
    let t = T::new("cmd");
    t.wait_text(json!({}), ">");
    let b = t.call("surface.split", json!({ "direction": "down" }));
    t.wait_text(json!({ "surface_id": b["surface_id"] }), ">");
    std::thread::sleep(Duration::from_millis(2100));
    t.call("surface.send_text", json!({ "surface_id": b["surface_id"], "text": "exit\n" }));
    t.wait("pane to close", || t.call("pane.list", json!({}))["panes"].as_array().unwrap().len() == 1);
    let old = t.call("workspace.current", json!({}))["workspace_id"].clone();
    t.call("workspace.close", json!({}));
    assert_ne!(t.call("workspace.current", json!({}))["workspace_id"], old);
}

#[test]
fn a_shell_that_dies_at_once_stays_visible() {
    let t = T::new("cmd");
    let s = t.call("workspace.create", json!({ "shell": ["cmd.exe", "/c", "exit 3"] }));
    t.wait("exit code", || {
        t.call("surface.list", json!({ "workspace_id": s["workspace_id"] }))["surfaces"][0]["exited"] == 3
    });
}

#[test]
fn claude_hooks_drive_state() {
    let t = T::new("cmd");
    let s = t.call("surface.split", json!({ "direction": "right" }));
    let sid = "0199b0b8-5a1e-7d43-9d0f-3a8f4f1f2c11";
    let hook = |event: &str, extra: Value| {
        let mut p = json!({ "session_id": sid, "cwd": "C:\\x\\proj" });
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        t.call("agent.hook", json!({ "event": event, "surface_id": s["surface_id"], "payload": p }))
    };
    let state = || t.call("surface.list", json!({}))["surfaces"][1]["agent"]["lifecycle"].clone();
    let count = || t.call("notification.list", json!({}))["notifications"].as_array().unwrap().len();
    // Let the shell print its prompt first, since a prompt means no agent.
    t.wait_text(json!({ "surface_id": s["surface_id"] }), ">");
    std::thread::sleep(Duration::from_millis(300));
    let started = hook("session-start", json!({ "cwd": "C:\\Windows" }));
    assert!(started["context"].as_str().unwrap().contains(&format!("in {}.", s["surface_ref"].as_str().unwrap())));
    let sent = hook("prompt-submit", json!({}))["context"].as_str().unwrap().to_string();
    assert!(sent.contains("surface:1 (empty shell, free to use)"), "{sent}");
    t.core.config.write().automation.claude_opens_panes = false;
    assert!(hook("session-start", json!({}))["context"].is_null());
    assert_eq!(t.call("surface.list", json!({}))["surfaces"][1]["current_directory"], "C:\\Windows");
    hook("prompt-submit", json!({}));
    assert_eq!(state(), "running");
    hook("notification", json!({ "notification_type": "permission_prompt", "message": "Claude needs your permission to use Bash" }));
    assert_eq!(state(), "needsInput");
    assert_eq!(count(), 1);
    hook("post-tool-use", json!({}));
    assert_eq!(state(), "running");
    hook("stop", json!({ "last_assistant_message": "Fixed it." }));
    assert_eq!(state(), "idle");
    let n = t.call("notification.list", json!({}))["notifications"][0].clone();
    assert_eq!((n["subtitle"].as_str(), n["body"].as_str()), (Some("Completed in proj"), Some("Fixed it.")));
    // The idle reminder repeats what stop already said, and a late tool hook changes nothing.
    hook("notification", json!({ "notification_type": "idle_prompt", "message": "Claude is waiting for your input" }));
    hook("post-tool-use", json!({}));
    assert_eq!((count(), state()), (2, json!("idle")));
    hook("session-end", json!({}));
    assert_eq!(state(), Value::Null);
    // Unknown surfaces are ignored, not errors: a hook must never break Claude.
    assert_eq!(t.call("agent.hook", json!({ "event": "stop", "surface_id": "nope", "payload": {} }))["ignored"], true);
}

#[test]
fn session_round_trip() {
    let t = T::new("cmd");
    t.wait_text(json!({}), ">");
    t.call("surface.send_text", json!({ "text": "cd /d C:\\Windows\necho keep%OS%me\n" }));
    t.wait_text(json!({}), "keepWindows_NTme");
    t.wait("cwd", || t.call("workspace.list", json!({}))["workspaces"][0]["current_directory"] == "C:\\Windows");
    let b = t.call("surface.split", json!({ "direction": "down" }));
    t.call("surface.create", json!({ "type": "browser", "url": "example.com", "pane_id": b["pane_id"] }));
    t.call("workspace.rename", json!({ "title": "mine" }));
    let before = t.call("system.tree", json!({}));
    t.core.save_session().unwrap();
    t.core.shutdown();

    let u = T::at(t.dir.clone(), "cmd");
    assert!(u.core.restore_session());
    let after = u.call("system.tree", json!({}));
    let shape = |v: &Value| {
        v["windows"][0]["workspaces"][0]["panes"].as_array().unwrap().iter()
            .flat_map(|p| p["surfaces"].as_array().unwrap().iter()
                .map(|s| (s["id"].clone(), s["type"].clone(), s["current_directory"].clone(), s["url"].clone())))
            .collect::<Vec<_>>()
    };
    assert_eq!(shape(&before), shape(&after));
    assert_eq!(after["windows"][0]["workspaces"][0]["title"], "mine");
    u.wait_text(json!({}), "-- restored --");
    let text = u.screen(json!({}));
    assert!(text.contains("keepWindows_NTme"), "{text}");
    u.wait("a new prompt below the old text", || {
        u.screen(json!({})).split("-- restored --").nth(1).is_some_and(|s| s.contains("C:\\Windows>"))
    });
}

#[test]
fn damaged_session_is_set_aside() {
    let t = T::new("cmd");
    std::fs::write(t.dir.join("session.json"), "{oops").unwrap();
    let u = T::at(t.dir.clone(), "cmd");
    assert!(!u.core.restore_session());
    assert!(t.dir.join("session.broken.json").exists());
}

#[test]
fn renderer_attaches_without_losing_output() {
    use parking_lot::Mutex;
    let t = T::new("cmd");
    t.wait_text(json!({}), ">");
    t.call("surface.send_text", json!({ "text": "for /L %i in (1,1,200) do @echo row%i\n" }));
    t.wait_text(json!({}), "row50");
    let id = t.call("surface.current", json!({}))["surface_id"].as_str().unwrap().to_string();
    let term = t.core.term(&id).unwrap();
    let live: Arc<Mutex<Vec<u8>>> = Default::default();
    let sink = live.clone();
    let replay = term.attach(Box::new(move |b| sink.lock().extend(b)));
    t.wait_text(json!({}), "row200");
    std::thread::sleep(Duration::from_millis(200));
    let mut p = vt100::Parser::new(replay.rows, replay.cols, 5000);
    p.process(&replay.data);
    p.process(&live.lock());
    p.screen_mut().set_scrollback(usize::MAX);
    let mut all = String::new();
    let max = p.screen().scrollback();
    for off in (0..=max).rev() {
        p.screen_mut().set_scrollback(off);
        all.push_str(&p.screen().contents());
        all.push('\n');
    }
    for i in 1..=200 {
        assert!(all.contains(&format!("row{i}")), "row{i} is missing");
    }
}

#[test]
fn pipe_speaks_json_lines() {
    let t = T::new("cmd");
    manifold_core::server::serve(t.core.clone()).unwrap();
    // The name is taken now, so a second app must fail instead of sharing it.
    assert!(manifold_core::server::serve(t.core.clone()).is_err());
    let open = || {
        let f = std::fs::OpenOptions::new().read(true).write(true).open(&t.core.pipe).unwrap();
        (BufReader::new(f.try_clone().unwrap()), f)
    };
    let ask = |r: &mut BufReader<std::fs::File>, w: &mut std::fs::File, line: &str| -> Value {
        w.write_all(line.as_bytes()).unwrap();
        w.write_all(b"\n").unwrap();
        let mut s = String::new();
        r.read_line(&mut s).unwrap();
        serde_json::from_str(&s).unwrap()
    };
    let (mut r, mut w) = open();
    let v = ask(&mut r, &mut w, r#"{"id":1,"method":"system.ping"}"#);
    assert_eq!(v, json!({ "id": 1, "ok": true, "result": { "pong": true } }));
    let v = ask(&mut r, &mut w, r#"{"id":"x","method":"nope","params":{}}"#);
    assert_eq!((v["ok"].clone(), v["error"]["code"].clone()), (json!(false), json!("method_not_found")));

    let (mut er, mut ew) = open();
    assert_eq!(ask(&mut er, &mut ew, r#"{"id":1,"method":"events.stream"}"#)["ok"], true);
    ask(&mut r, &mut w, r#"{"id":2,"method":"workspace.create","params":{"title":"w"}}"#);
    let mut s = String::new();
    er.read_line(&mut s).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&s).unwrap()["name"], "workspace.created");
    assert_eq!(ask(&mut r, &mut w, "garbage")["error"]["code"], "parse_error");
}

#[test]
fn subagents_are_listed_on_their_session() {
    let t = T::new("cmd");
    let id = t.call("surface.list", json!({}))["surfaces"][0]["id"].clone();
    t.wait_text(json!({}), ">");
    std::thread::sleep(Duration::from_millis(300));
    let main = t.dir.join("s.jsonl");
    let hook = |event: &str| t.call("agent.hook", json!({ "event": event, "surface_id": id,
        "payload": { "session_id": "0199b0b8-5a1e-7d43-9d0f-3a8f4f1f2c11", "transcript_path": main } }));
    let list = || {
        t.core.poll_subagents();
        t.call("surface.list", json!({}))["surfaces"][0]["subagents"].clone()
    };
    hook("session-start");
    hook("prompt-submit");
    assert_eq!(list(), json!([]));
    let dir = t.dir.join("s").join("subagents");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("agent-a1.jsonl"), "{\"type\":\"user\",\"message\":{\"content\":\"Look\"}}\n").unwrap();
    std::fs::write(dir.join("agent-a1.meta.json"), r#"{"description":"Look around","agentType":"Explore"}"#).unwrap();
    let a = list();
    assert_eq!((&a[0]["name"], &a[0]["state"], &a[0]["now"]), (&json!("Look around"), &json!("running"), &json!("Starting")));
    assert_eq!(t.call("surface.list", json!({}))["surfaces"].as_array().unwrap().len(), 1, "no panes for subagents");
    std::fs::write(dir.join("agent-a1.meta.json"), r#"{"description":"Look around","finished":true}"#).unwrap();
    assert_eq!(list()[0]["state"], "done");
    std::thread::sleep(Duration::from_millis(60));
    hook("prompt-submit");
    assert_eq!(list(), json!([]));
    hook("session-end");
    assert_eq!(list(), Value::Null);
}

#[test]
fn claude_sessions_are_kept_and_titled() {
    let t = T::new("cmd");
    let id = t.call("surface.list", json!({}))["surfaces"][0]["id"].clone();
    t.wait_text(json!({}), ">");
    std::thread::sleep(Duration::from_millis(300));
    let sid = "0199b0b8-5a1e-7d43-9d0f-3a8f4f1f2c11";
    let file = t.dir.join("s.jsonl");
    let hook = |event: &str, sid: &str, prompt: &str, print: bool| t.call("agent.hook", json!({ "event": event, "surface_id": id, "print": print,
        "payload": { "session_id": sid, "transcript_path": file, "cwd": t.dir, "prompt": prompt } }));
    let list = || t.call("claude.list", json!({}))["sessions"].clone();
    hook("session-start", sid, "", false);
    assert_eq!(list(), json!([]), "an unused session is not kept");
    hook("prompt-submit", sid, "why is the  build slow?", false);
    assert_eq!((&list()[0]["title"], &list()[0]["surface_id"], &list()[0]["lifecycle"]), (&json!("why is the build slow?"), &id, &json!("running")));
    std::fs::write(&file, "{\"type\":\"user\"}\n{\"type\":\"ai-title\",\"aiTitle\":\"Speed up the build\"}\n{\"type\":\"last-prompt\",\"lastPrompt\":\"ok\"}\n").unwrap();
    t.core.poll_titles();
    assert_eq!(list()[0]["title"], "Speed up the build");
    // A script's one-off question, run from inside the session, is not one of them.
    assert_eq!(hook("prompt-submit", "11111111-5a1e-7d43-9d0f-3a8f4f1f2c11", "x", true)["ignored"], true);
    assert_eq!(list().as_array().unwrap().len(), 1);
    // Clicking an open one goes there instead of starting another.
    t.call("claude.open", json!({ "session_id": sid }));
    assert_eq!(t.call("workspace.list", json!({}))["workspaces"].as_array().unwrap().len(), 1);
    t.call("claude.rename", json!({ "session_id": sid, "title": "Mine" }));
    hook("session-end", sid, "", false);
    assert_eq!((&list()[0]["title"], &list()[0]["surface_id"]), (&json!("Mine"), &Value::Null));
    t.core.load_sessions();
    assert_eq!(list()[0]["title"], "Mine", "survives a restart");
    t.call("claude.forget", json!({ "session_id": sid }));
    assert!(file.is_file());
    t.core.load_sessions();
    assert_eq!(list(), json!([]));
    assert_eq!(t.err("claude.open", json!({ "session_id": sid })), "not_found");
}
