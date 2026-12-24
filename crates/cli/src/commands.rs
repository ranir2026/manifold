use serde_json::{json, Value};

use crate::client::{default_pipe, Client, Res};
use crate::{browser, claude};

const HELP: &str = "\
cmux - control a running cmux window

Usage: cmux [--socket <pipe>] [--json] [--id-format refs|uuids|both] <command> [options]
       cmux <folder>                 open a folder as a workspace

Look
  tree                               windows, workspaces, panes, surfaces
  identify                           where am I?
  list-workspaces | list-panes | list-pane-surfaces | list-surfaces
  current-workspace
  read-screen [--scrollback] [--lines n]
  surface-health

Arrange
  new-workspace [--name t] [--cwd dir] [--command c] [--shell s] [--env K=V] [--focus true]
  select-workspace | close-workspace | rename-workspace <title>
  next-workspace | previous-workspace | last-workspace
  reorder-workspace --index n
  workspace-action <pin|unpin|set-color|set-description|clear-color|clear-description> [value]
  new-split <left|right|up|down> [--command c] [--focus true]
  new-pane [--type terminal|browser] [--direction d] [--url u]
  new-surface [--type terminal|browser] [--pane p] [--url u] [--command c]
  focus-pane [--pane p | --direction d] | last-pane | zoom-pane | equalize-splits
  minimize-pane [--pane p] | restore-pane --pane p
  resize-pane --pane p (-L|-R|-U|-D) [--amount percent]
  swap-pane --pane a --target-pane b
  focus-surface | close-surface | rename-tab <title> | respawn-surface
  move-surface --surface s --pane p [--index n]
  split-off <direction> | detach-tab
  trigger-flash

Type
  send <text>                        \\n is Enter; Windows paths are left alone
  send --paste <text>                as one paste
  send-key <key>                     enter, ctrl-c, up, shift-tab ...
  clear-history

Tell
  notify --title t [--subtitle s] [--body b] [--desktop false] | notify --clear
  list-notifications | clear-notifications | jump-to-unread
  mark-notification-read [--id n | --all] | dismiss-notification --id n
  set-status <key> <value> [--icon i] [--color #hex] | clear-status <key> | list-status
  set-progress <0..1> [--label l] | clear-progress
  log [--level l] [--source s] <message> | list-log | clear-log
  events                             follow events as JSON lines

Other
  browser <command>                  cmux browser help
  config [path|show|reload] | ping | capabilities | version

Targets: --workspace, --pane and --surface take workspace:2, surface:5, a UUID or an index.
Inside a cmux terminal they default to that terminal.";

#[derive(Clone, Copy, PartialEq)]
pub enum Ids {
    Refs,
    Uuids,
    Both,
}

pub struct Args {
    pub rest: Vec<String>,
    pub json: bool,
    pub ids: Ids,
}

impl Args {
    pub fn flag(&mut self, name: &str) -> bool {
        let end = self.end();
        match self.rest[..end].iter().position(|a| a == name) {
            Some(i) => {
                self.rest.remove(i);
                true
            }
            None => false,
        }
    }
    /// Options stop at `--`; everything after it is text.
    fn end(&self) -> usize {
        self.rest.iter().position(|a| a == "--").unwrap_or(self.rest.len())
    }
    pub fn opt(&mut self, name: &str) -> Res<Option<String>> {
        let end = self.end();
        let eq = format!("{name}=");
        let Some(i) = self.rest[..end].iter().position(|a| a == name || a.starts_with(&eq)) else {
            return Ok(None);
        };
        let a = self.rest.remove(i);
        if let Some(v) = a.strip_prefix(&eq) {
            return Ok(Some(v.into()));
        }
        if i >= self.rest.len() || self.rest[i] == "--" {
            return Err(format!("{name} needs a value"));
        }
        Ok(Some(self.rest.remove(i)))
    }
    pub fn next(&mut self) -> Option<String> {
        if self.rest.first().is_some_and(|a| a == "--") {
            self.rest.remove(0);
        }
        (!self.rest.is_empty()).then(|| self.rest.remove(0))
    }
    pub fn take_rest(&mut self) -> String {
        if self.rest.first().is_some_and(|a| a == "--") {
            self.rest.remove(0);
        }
        std::mem::take(&mut self.rest).join(" ")
    }
    pub fn finish(&self) -> Res<()> {
        match self.rest.first() {
            Some(a) => Err(format!("unexpected argument '{a}'")),
            None => Ok(()),
        }
    }
    pub fn focus(&mut self) -> Res<Option<bool>> {
        if self.flag("--no-focus") {
            return Ok(Some(false));
        }
        match self.opt("--focus")?.as_deref() {
            None => Ok(None),
            Some("true") | Some("1") => Ok(Some(true)),
            Some("false") | Some("0") => Ok(Some(false)),
            Some(v) => Err(format!("--focus must be true or false, not '{v}'")),
        }
    }
    pub fn workspace(&mut self) -> Res<Option<String>> {
        Ok(self.opt("--workspace")?.or_else(|| env("CMUX_WORKSPACE_ID")))
    }
    /// Explicit target first, then the terminal we were run in.
    fn target(&mut self) -> Res<Value> {
        let mut p = json!({});
        let surface = match self.opt("--surface")? {
            Some(s) => Some(s),
            None => self.opt("--panel")?,
        };
        let (pane, ws) = (self.opt("--pane")?, self.opt("--workspace")?);
        let explicit = surface.is_some() || pane.is_some() || ws.is_some();
        if let Some(s) = surface {
            p["surface_id"] = json!(s);
        }
        if let Some(s) = pane {
            p["pane_id"] = json!(s);
        }
        if let Some(s) = ws {
            p["workspace_id"] = json!(s);
        }
        if !explicit {
            if let Some(s) = env("CMUX_SURFACE_ID") {
                p["surface_id"] = json!(s);
            }
        }
        Ok(p)
    }
    fn ws_target(&mut self) -> Res<Value> {
        Ok(match self.workspace()? {
            Some(w) => json!({ "workspace_id": w }),
            None => json!({}),
        })
    }
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

fn handle(v: &Value, kind: &str, ids: Ids) -> Option<String> {
    let (id, r) = (v[format!("{kind}_id")].as_str(), v[format!("{kind}_ref")].as_str());
    pick(id, r, ids)
}
fn pick(id: Option<&str>, r: Option<&str>, ids: Ids) -> Option<String> {
    Some(match ids {
        Ids::Refs => r.or(id)?.into(),
        Ids::Uuids => id.or(r)?.into(),
        Ids::Both => format!("{} ({})", r?, id?),
    })
}
fn item(v: &Value, ids: Ids) -> String {
    pick(v["id"].as_str(), v["ref"].as_str(), ids).unwrap_or_default()
}

pub fn summary(v: &Value, ids: &Ids) -> String {
    let mut parts = vec!["OK".to_string()];
    parts.extend(["surface", "workspace"].iter().filter_map(|k| handle(v, k, *ids)));
    parts.join(" ")
}

/// `\\n`, `\\r` and `\\t` as in cmux, except inside Windows paths, where `C:\\new` must stay a path.
/// A `\\n` that ends the text always means Enter.
fn unescape(s: &str) -> String {
    let (body, tail) = match s.strip_suffix("\\n").or_else(|| s.strip_suffix("\\r")) {
        // An escaped backslash before the letter is not an escape.
        Some(b) if b.chars().rev().take_while(|c| *c == '\\').count() % 2 == 0 => (b, &s[s.len() - 2..]),
        _ => (s, ""),
    };
    let mut out = String::new();
    for token in body.split_inclusive(char::is_whitespace) {
        let bare = token.trim_start_matches(['"', '\'', '(', '=', '&']);
        let b = bare.as_bytes();
        let drive = b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
        if drive || ["\\\\", ".\\", "..\\", "~\\", "$env:", "%"].iter().any(|p| bare.starts_with(p)) {
            out.push_str(token);
        } else {
            unescape_into(token, &mut out);
        }
    }
    unescape_into(tail, &mut out);
    out
}

fn unescape_into(s: &str, out: &mut String) {
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
}

fn tree(v: &Value, ids: Ids) -> String {
    let mut lines = vec![];
    let list = |v: &Value, k: &str| v[k].as_array().cloned().unwrap_or_default();
    let branch = |last: bool| if last { ("└── ", "    ") } else { ("├── ", "│   ") };
    for w in list(v, "windows") {
        lines.push(format!("window {} [current]", item(&w, ids)));
        let ws = list(&w, "workspaces");
        for (i, s) in ws.iter().enumerate() {
            let (b, pad) = branch(i + 1 == ws.len());
            let sel = if s["selected"] == true { " [selected]" } else { "" };
            lines.push(format!("{b}workspace {} {}{sel}", item(s, ids), s["title"]));
            let panes = list(s, "panes");
            for (j, p) in panes.iter().enumerate() {
                let (b, pad2) = branch(j + 1 == panes.len());
                let foc = if p["focused"] == true { " [focused]" } else { "" };
                let min = if p["minimized"] == true { " [minimized]" } else { "" };
                lines.push(format!("{pad}{b}pane {}{foc}{min}", item(p, ids)));
                let ss = list(p, "surfaces");
                for (k, x) in ss.iter().enumerate() {
                    let (b, _) = branch(k + 1 == ss.len());
                    let sel = if x["selected"] == true { " [selected]" } else { "" };
                    let url = x["url"].as_str().map(|u| format!(" {u}")).unwrap_or_default();
                    lines.push(format!(
                        "{pad}{pad2}{b}surface {} [{}] {}{sel}{url}",
                        item(x, ids), x["type"].as_str().unwrap_or(""), x["title"]
                    ));
                }
            }
        }
    }
    lines.join("\n")
}

fn creation(a: &mut Args, p: &mut Value) -> Res<()> {
    for (flag, key) in [("--type", "type"), ("--url", "url"), ("--command", "command"), ("--shell", "shell")] {
        if let Some(v) = a.opt(flag)? {
            p[key] = json!(v);
        }
    }
    let cwd = match a.opt("--cwd")? {
        Some(v) => Some(v),
        None => a.opt("--working-directory")?,
    };
    if let Some(v) = cwd {
        p["cwd"] = json!(absolute(&v)?);
    }
    if let Some(f) = a.focus()? {
        p["focus"] = json!(f);
    }
    Ok(())
}

fn absolute(p: &str) -> Res<String> {
    let full = std::path::absolute(p).map_err(|e| format!("{p}: {e}"))?;
    Ok(full.to_string_lossy().trim_end_matches('\\').to_string())
        .map(|s: String| if s.ends_with(':') { s + "\\" } else { s })
}

pub fn run(argv: Vec<String>) -> Res<()> {
    let mut a = Args { rest: argv, json: false, ids: Ids::Refs };
    // Only options before the command are global here; text after it may look the same.
    let mut pipe = env("CMUX_SOCKET_PATH").unwrap_or_else(default_pipe);
    loop {
        match a.rest.first().map(String::as_str) {
            Some("--json") => {
                a.rest.remove(0);
                a.json = true;
            }
            Some("--socket") if a.rest.len() > 1 => {
                a.rest.remove(0);
                pipe = a.rest.remove(0);
            }
            Some("--id-format") if a.rest.len() > 1 => {
                a.rest.remove(0);
                a.ids = ids(&a.rest.remove(0))?;
            }
            _ => break,
        }
    }
    let Some(cmd) = a.next() else {
        println!("{HELP}");
        return Ok(());
    };
    match cmd.as_str() {
        "help" | "--help" | "-h" => {
            println!("{HELP}");
            return Ok(());
        }
        "version" | "--version" | "-v" => {
            println!("cmux {} (windows)", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        // Started by the app, one per subagent.
        "agent-view" => {
            let path = a.next().ok_or("usage: cmux agent-view <transcript> [type]")?;
            crate::view::run(&pipe, &path, &a.next().unwrap_or_else(|| "agent".into()));
        }
        "hooks" => {
            if a.next().as_deref() != Some("claude") {
                return Err("usage: cmux hooks claude <event>".into());
            }
            match a.next().as_deref() {
                Some("inject-settings") => println!("{}", claude::hook_settings(&claude::own_path())),
                Some(e) => claude::hook(&pipe, e),
                None => return Err("usage: cmux hooks claude <event>".into()),
            }
            return Ok(());
        }
        _ => {}
    }
    if a.rest.first().is_some_and(|x| x == "--help" || x == "-h") {
        println!("{}", if cmd == "browser" { browser::HELP } else { HELP });
        return Ok(());
    }
    a.json |= a.flag("--json");
    if let Some(f) = a.opt("--id-format")? {
        a.ids = ids(&f)?;
    }

    let c = &mut Client::open(&pipe)?;
    // One window for now; accept the option so shared scripts keep working.
    let _ = a.opt("--window")?;

    let show = |a: &Args, v: Value, text: String| {
        if a.json {
            println!("{}", serde_json::to_string_pretty(&v).unwrap());
        } else {
            println!("{text}");
        }
    };
    // Commands that send parameters and print `OK surface:1 workspace:1`.
    let (method, p): (&str, Value) = match cmd.as_str() {
        "browser" => return browser::run(c, a),
        "ping" => {
            c.call("system.ping", json!({}))?;
            println!("PONG");
            return Ok(());
        }
        "capabilities" => {
            println!("{}", serde_json::to_string_pretty(&c.call("system.capabilities", json!({}))?).unwrap());
            return Ok(());
        }
        "identify" => {
            let v = c.call("system.identify", json!({ "caller": { "surface_id": env("CMUX_SURFACE_ID") } }))?;
            println!("{}", serde_json::to_string_pretty(&v).unwrap());
            return Ok(());
        }
        "tree" => {
            let p = match a.opt("--workspace")? {
                Some(w) => json!({ "workspace_id": w }),
                None => json!({}),
            };
            a.flag("--all");
            a.finish()?;
            let v = c.call("system.tree", p)?;
            let t = tree(&v, a.ids);
            show(&a, v, t);
            return Ok(());
        }
        "config" => {
            match a.next().as_deref() {
                Some("reload") => {
                    c.call("config.reload", json!({}))?;
                    println!("OK");
                }
                Some("path") => println!("{}", c.call("config.get", json!({}))?["path"].as_str().unwrap_or("")),
                _ => println!("{}", serde_json::to_string_pretty(&c.call("config.get", json!({}))?).unwrap()),
            }
            return Ok(());
        }
        "reload-config" => ("config.reload", json!({})),
        "events" => {
            c.call("events.stream", json!({}))?;
            while let Some(v) = c.read()? {
                println!("{v}");
            }
            return Ok(());
        }

        "list-workspaces" | "list-windows" => {
            a.finish()?;
            let v = c.call("workspace.list", json!({}))?;
            let t = rows(&v["workspaces"], a.ids, "No workspaces", |w| {
                (w["selected"] == true, format!("  {}", w["title"].as_str().unwrap_or("")), "  [selected]")
            });
            show(&a, v, t);
            return Ok(());
        }
        "list-panes" => {
            let p = a.ws_target()?;
            a.finish()?;
            let v = c.call("pane.list", p)?;
            let t = rows(&v["panes"], a.ids, "No panes", |x| {
                let n = x["surface_count"].as_u64().unwrap_or(0);
                (x["focused"] == true, format!("  [{n} surface{}]", if n == 1 { "" } else { "s" }), "  [focused]")
            });
            show(&a, v, t);
            return Ok(());
        }
        "list-pane-surfaces" | "list-surfaces" | "list-panels" => {
            let mut p = a.ws_target()?;
            if let Some(x) = a.opt("--pane")? {
                p["pane_id"] = json!(x);
            }
            a.finish()?;
            let v = c.call(if cmd == "list-pane-surfaces" { "pane.surfaces" } else { "surface.list" }, p)?;
            let t = rows(&v["surfaces"], a.ids, "No surfaces", |x| {
                (x["selected"] == true, format!("  {}", x["title"].as_str().unwrap_or("")), "  [selected]")
            });
            show(&a, v, t);
            return Ok(());
        }
        "current-workspace" => {
            let v = c.call("workspace.current", a.ws_target()?)?;
            let t = handle(&v, "workspace", a.ids).unwrap_or_default();
            show(&a, v, t);
            return Ok(());
        }
        "read-screen" | "capture-pane" => {
            let mut p = a.target()?;
            if a.flag("--scrollback") {
                p["scrollback"] = json!(true);
            }
            if let Some(n) = a.opt("--lines")? {
                p["lines"] = json!(n.parse::<u64>().map_err(|_| "bad --lines")?);
            }
            a.finish()?;
            let v = c.call("surface.read_text", p)?;
            let t = v["text"].as_str().unwrap_or("").to_string();
            show(&a, v, t);
            return Ok(());
        }
        "surface-health" => {
            let v = c.call("surface.health", a.target()?)?;
            println!("{}", serde_json::to_string_pretty(&v).unwrap());
            return Ok(());
        }

        "new-workspace" => {
            let mut p = json!({});
            creation(&mut a, &mut p)?;
            let name = match a.opt("--name")? {
                Some(n) => Some(n),
                None => a.opt("--title")?,
            };
            if let Some(n) = name {
                p["title"] = json!(n);
            }
            if let Some(d) = a.opt("--description")? {
                p["description"] = json!(d);
            }
            while let Some(kv) = a.opt("--env")? {
                let (k, v) = kv.split_once('=').ok_or("--env needs KEY=VALUE")?;
                p["env"][k] = json!(v);
            }
            if p["cwd"].is_null() {
                p["cwd"] = json!(absolute(".")?);
            }
            ("workspace.create", p)
        }
        "select-workspace" | "close-workspace" => {
            let w = match a.opt("--workspace")? {
                Some(w) => Some(w),
                None => a.next(),
            };
            // Closing by accident is worse than an extra word.
            let w = w.or_else(|| if cmd == "close-workspace" { env("CMUX_WORKSPACE_ID") } else { None });
            let w = w.ok_or("which workspace? use --workspace")?;
            (if cmd == "select-workspace" { "workspace.select" } else { "workspace.close" }, json!({ "workspace_id": w }))
        }
        "next-workspace" => ("workspace.next", json!({})),
        "previous-workspace" => ("workspace.previous", json!({})),
        "last-workspace" => ("workspace.last", json!({})),
        "rename-workspace" | "rename-window" => {
            let mut p = a.ws_target()?;
            p["title"] = json!(a.take_rest());
            ("workspace.rename", p)
        }
        "reorder-workspace" => {
            let mut p = a.ws_target()?;
            p["index"] = json!(number(&mut a, "--index")?);
            ("workspace.reorder", p)
        }
        "workspace-action" => {
            let mut p = a.ws_target()?;
            let action = match a.opt("--action")? {
                Some(x) => x,
                None => a.next().ok_or("missing action")?,
            };
            match action.as_str() {
                "pin" => p["pinned"] = json!(true),
                "unpin" => p["pinned"] = json!(false),
                "set-color" => p["color"] = json!(a.next().ok_or("missing color")?),
                "clear-color" => p["color"] = Value::Null,
                "set-description" => p["description"] = json!(a.take_rest()),
                "clear-description" => p["description"] = Value::Null,
                x => return Err(format!("unknown workspace action '{x}'")),
            }
            ("workspace.update", p)
        }
        "equalize-splits" => ("workspace.equalize_splits", a.ws_target()?),

        "new-split" => {
            let mut p = a.target()?;
            creation(&mut a, &mut p)?;
            p["direction"] = json!(a.next().ok_or("which direction? left, right, up or down")?);
            ("surface.split", p)
        }
        "new-pane" => {
            let mut p = a.target()?;
            creation(&mut a, &mut p)?;
            if let Some(d) = a.opt("--direction")? {
                p["direction"] = json!(d);
            }
            ("pane.create", p)
        }
        "new-surface" => {
            let mut p = json!({});
            match a.opt("--pane")? {
                Some(x) => p["pane_id"] = json!(x),
                None => p = a.ws_target()?,
            }
            creation(&mut a, &mut p)?;
            ("surface.create", p)
        }
        "focus-pane" => {
            let mut p = json!({});
            if let Some(d) = a.opt("--direction")? {
                p["direction"] = json!(d);
            } else {
                let x = match a.opt("--pane")? {
                    Some(x) => x,
                    None => a.next().ok_or("which pane? use --pane or --direction")?,
                };
                p["pane_id"] = json!(x);
            }
            if let Some(w) = a.opt("--workspace")? {
                p["workspace_id"] = json!(w);
            }
            ("pane.focus", p)
        }
        "last-pane" => ("pane.last", a.ws_target()?),
        "zoom-pane" => ("pane.zoom", pane_target(&mut a)?),
        "minimize-pane" | "restore-pane" => {
            let mut p = pane_target(&mut a)?;
            p["minimized"] = json!(cmd == "minimize-pane");
            ("pane.minimize", p)
        }
        "resize-pane" => {
            let mut p = pane_target(&mut a)?;
            for (f, d) in [("-L", "left"), ("-R", "right"), ("-U", "up"), ("-D", "down")] {
                if a.flag(f) {
                    p["direction"] = json!(d);
                }
            }
            if let Some(n) = a.opt("--amount")? {
                p["amount"] = json!(n.parse::<f64>().map_err(|_| "bad --amount")?);
            }
            ("pane.resize", p)
        }
        "swap-pane" => {
            let mut p = pane_target(&mut a)?;
            p["target_pane_id"] = json!(a.opt("--target-pane")?.ok_or("missing --target-pane")?);
            ("pane.swap", p)
        }
        "break-pane" | "detach-tab" | "move-tab-to-new-workspace" => {
            let mut p = a.target()?;
            if let Some(f) = a.focus()? {
                p["focus"] = json!(f);
            }
            ("pane.break", p)
        }
        "focus-surface" | "focus-panel" => ("surface.focus", a.target()?),
        "close-surface" => ("surface.close", a.target()?),
        "respawn-surface" => ("surface.respawn", a.target()?),
        "trigger-flash" => ("surface.trigger_flash", a.target()?),
        "clear-history" => ("surface.clear_history", a.target()?),
        "rename-tab" => {
            let mut p = a.target()?;
            p["title"] = json!(a.take_rest());
            ("surface.rename", p)
        }
        "move-surface" | "reorder-surface" => {
            let mut p = json!({ "surface_id": a.opt("--surface")?.or_else(|| env("CMUX_SURFACE_ID")) });
            if let Some(x) = a.opt("--pane")? {
                p["target_pane_id"] = json!(x);
            }
            if let Some(x) = a.opt("--workspace")? {
                p["target_workspace_id"] = json!(x);
            }
            if a.rest.iter().any(|x| x.starts_with("--index")) {
                p["index"] = json!(number(&mut a, "--index")?);
            }
            if let Some(f) = a.focus()? {
                p["focus"] = json!(f);
            }
            ("surface.move", p)
        }
        "split-off" => {
            let mut p = a.target()?;
            p["direction"] = json!(a.next().ok_or("which direction?")?);
            ("surface.split_off", p)
        }

        "send" | "send-panel" => {
            let paste = a.flag("--paste");
            a.flag("--force");
            let mut p = a.target()?;
            let text = a.take_rest();
            if text.is_empty() {
                return Err("nothing to send".into());
            }
            p["text"] = json!(if paste { text } else { unescape(&text) });
            (if paste { "surface.paste" } else { "surface.send_text" }, p)
        }
        "send-key" | "send-key-panel" => {
            a.flag("--force");
            let mut p = a.target()?;
            p["key"] = json!(a.next().ok_or("which key?")?);
            ("surface.send_key", p)
        }

        "notify" => {
            let clear = a.flag("--clear");
            let mut p = a.target()?;
            if clear {
                a.finish()?;
                ("notification.clear", p)
            } else {
                for k in ["title", "subtitle", "body"] {
                    if let Some(v) = a.opt(&format!("--{k}"))? {
                        p[k] = json!(v);
                    }
                }
                if let Some(d) = a.opt("--desktop")? {
                    p["effects"] = json!({ "desktop": d.parse::<bool>().map_err(|_| "--desktop must be true or false")? });
                }
                a.finish()?;
                let v = c.call("notification.create", p)?;
                let t = format!("OK {}", pick(v["id"].as_str(), v["notification_ref"].as_str(), a.ids).unwrap_or_default());
                show(&a, v, t);
                return Ok(());
            }
        }
        "list-notifications" => {
            a.finish()?;
            let v = c.call("notification.list", json!({}))?["notifications"].clone();
            let t = v.as_array().unwrap().iter().enumerate().map(|(i, n)| {
                let s = |k: &str| n[k].as_str().unwrap_or("").to_string();
                format!("{i}:{}|{}|{}|{}|{}|{}|{}", s("id"), s("workspace_id"), s("surface_id"),
                    if n["is_read"] == true { "read" } else { "unread" }, s("title"), s("subtitle"), s("body"))
            }).collect::<Vec<_>>().join("\n");
            let t = if t.is_empty() { "No notifications".into() } else { t };
            show(&a, v, t);
            return Ok(());
        }
        "clear-notifications" | "mark-notification-read" => {
            let mut p = json!({});
            a.flag("--all");
            for (f, k) in [("--id", "id"), ("--workspace", "workspace_id"), ("--surface", "surface_id")] {
                if let Some(v) = a.opt(f)? {
                    p[k] = json!(v);
                }
            }
            (if cmd.starts_with("clear") { "notification.clear" } else { "notification.mark_read" }, p)
        }
        "dismiss-notification" => {
            if a.flag("--all-read") {
                ("notification.dismiss", json!({ "all_read": true }))
            } else {
                ("notification.dismiss", json!({ "id": a.opt("--id")?.ok_or("missing --id")? }))
            }
        }
        "jump-to-unread" => ("notification.jump_to_unread", json!({})),

        "set-status" => {
            let mut p = a.ws_target()?;
            for k in ["icon", "color"] {
                if let Some(v) = a.opt(&format!("--{k}"))? {
                    p[k] = json!(v);
                }
            }
            p["key"] = json!(a.next().ok_or("missing key")?);
            p["value"] = json!(a.take_rest());
            ("sidebar.set_status", p)
        }
        "clear-status" => {
            let mut p = a.ws_target()?;
            p["key"] = json!(a.next().ok_or("missing key")?);
            ("sidebar.clear_status", p)
        }
        "list-status" => {
            let v = c.call("sidebar.list_status", a.ws_target()?)?;
            let t = v["status"].as_array().into_iter().flatten()
                .map(|s| format!("{}={}", s["key"].as_str().unwrap_or(""), s["value"].as_str().unwrap_or("")))
                .collect::<Vec<_>>().join("\n");
            show(&a, v, t);
            return Ok(());
        }
        "set-progress" => {
            let mut p = a.ws_target()?;
            if let Some(l) = a.opt("--label")? {
                p["label"] = json!(l);
            }
            let v = a.next().ok_or("missing value")?;
            p["value"] = json!(v.parse::<f64>().map_err(|_| "progress must be a number from 0 to 1")?);
            ("sidebar.set_progress", p)
        }
        "clear-progress" => ("sidebar.clear_progress", a.ws_target()?),
        "log" => {
            let mut p = a.ws_target()?;
            for k in ["level", "source"] {
                if let Some(v) = a.opt(&format!("--{k}"))? {
                    p[k] = json!(v);
                }
            }
            p["message"] = json!(a.take_rest());
            ("sidebar.log", p)
        }
        "clear-log" => ("sidebar.clear_log", a.ws_target()?),
        "list-log" => {
            let v = c.call("sidebar.list_log", a.ws_target()?)?;
            let t = v["log"].as_array().into_iter().flatten()
                .map(|l| format!("[{}] {}", l["level"].as_str().unwrap_or(""), l["message"].as_str().unwrap_or("")))
                .collect::<Vec<_>>().join("\n");
            show(&a, v, t);
            return Ok(());
        }
        // Raw access, for methods without a command.
        "rpc" => {
            let m = a.next().ok_or("usage: cmux rpc <method> [json]")?;
            let p = a.next().unwrap_or_else(|| "{}".into());
            let p = serde_json::from_str(&p).map_err(|e| format!("bad JSON: {e}"))?;
            println!("{}", serde_json::to_string_pretty(&c.call(&m, p)?).unwrap());
            return Ok(());
        }
        path if std::path::Path::new(path).exists() => {
            let full = absolute(path)?;
            let dir = if std::path::Path::new(&full).is_dir() {
                full
            } else {
                std::path::Path::new(&full).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or(full)
            };
            c.call("window.focus", json!({}))?;
            ("workspace.create", json!({ "cwd": dir, "focus": true }))
        }
        other => return Err(format!("unknown command '{other}'. Try: cmux help")),
    };
    a.finish()?;
    let v = c.call(method, p)?;
    let t = summary(&v, &a.ids);
    show(&a, v, t);
    Ok(())
}

fn ids(s: &str) -> Res<Ids> {
    match s {
        "refs" => Ok(Ids::Refs),
        "uuids" => Ok(Ids::Uuids),
        "both" => Ok(Ids::Both),
        _ => Err("--id-format must be refs, uuids or both".into()),
    }
}

fn number(a: &mut Args, name: &str) -> Res<u64> {
    let v = a.opt(name)?.ok_or(format!("missing {name}"))?;
    v.parse().map_err(|_| format!("bad {name}"))
}

/// Pane commands act on the caller's pane unless told otherwise.
fn pane_target(a: &mut Args) -> Res<Value> {
    let mut p = json!({});
    if let Some(x) = a.opt("--pane")? {
        p["pane_id"] = json!(x);
    }
    if let Some(w) = a.opt("--workspace")? {
        p["workspace_id"] = json!(w);
    }
    Ok(p)
}

fn rows(list: &Value, ids: Ids, none: &str, f: impl Fn(&Value) -> (bool, String, &'static str)) -> String {
    let Some(l) = list.as_array().filter(|l| !l.is_empty()) else { return none.into() };
    l.iter()
        .map(|x| {
            let (on, text, tag) = f(x);
            format!("{}{}{text}{}", if on { "* " } else { "  " }, item(x, ids), if on { tag } else { "" })
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(v: &[&str]) -> Args {
        Args { rest: v.iter().map(|s| s.to_string()).collect(), json: false, ids: Ids::Refs }
    }

    #[test]
    fn options() {
        let mut x = a(&["right", "--surface", "surface:2", "--focus=true", "--", "--surface", "y"]);
        assert_eq!(x.opt("--surface").unwrap().as_deref(), Some("surface:2"));
        assert_eq!(x.focus().unwrap(), Some(true));
        assert_eq!(x.next().as_deref(), Some("right"));
        // After `--` nothing is an option.
        assert_eq!(x.opt("--surface").unwrap(), None);
        assert_eq!(x.take_rest(), "--surface y");
        assert!(a(&["--body"]).opt("--body").is_err());
        assert!(a(&["--focus", "maybe"]).focus().is_err());
    }

    #[test]
    fn escapes() {
        assert_eq!(unescape("ls\\n"), "ls\n");
        assert_eq!(unescape("C:\\Users\\x"), "C:\\Users\\x");
        assert_eq!(unescape("a\\\\nb"), "a\\nb");
        assert_eq!(unescape("one\\ntwo\\tx\\n"), "one\ntwo\tx\n");
        // Paths with letters that look like escapes.
        assert_eq!(unescape("cd C:\\Users\\me\\new\\temp\\n"), "cd C:\\Users\\me\\new\\temp\n");
        assert_eq!(unescape("cd '.\\new'; ls\\n"), "cd '.\\new'; ls\n");
        assert_eq!(unescape("\\n"), "\n");
    }
}
