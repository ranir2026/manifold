//! The method table. Names follow cmux's v2 socket API.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::config::{self, Shell};
use crate::core::{fail, Core, NewSurface, RpcError, RpcResult};
use crate::hooks;
use crate::layout::Dir;
use crate::model::*;
use crate::term::key_bytes;

pub const METHODS: &[&str] = &[
    "system.ping", "system.capabilities", "system.identify", "system.tree", "events.stream",
    "window.list", "window.current", "window.focus",
    "workspace.list", "workspace.create", "workspace.select", "workspace.current", "workspace.close",
    "workspace.rename", "workspace.update", "workspace.next", "workspace.previous", "workspace.last",
    "workspace.reorder", "workspace.equalize_splits",
    "pane.list", "pane.surfaces", "pane.focus", "pane.create", "pane.resize", "pane.last", "pane.swap",
    "pane.zoom", "pane.break", "pane.minimize",
    "surface.list", "surface.current", "surface.focus", "surface.split", "surface.create",
    "surface.close", "surface.send_text", "surface.send_key", "surface.paste", "surface.read_text",
    "surface.trigger_flash", "surface.clear_history", "surface.rename", "surface.move",
    "surface.reorder", "surface.split_off", "surface.health", "surface.next", "surface.previous",
    "surface.respawn",
    "notification.create", "notification.list", "notification.clear", "notification.mark_read",
    "notification.dismiss", "notification.open", "notification.jump_to_unread",
    "sidebar.set_status", "sidebar.clear_status", "sidebar.list_status", "sidebar.set_progress",
    "sidebar.clear_progress", "sidebar.log", "sidebar.list_log", "sidebar.clear_log",
    "agent.hook", "agent.view", "config.get", "config.reload",
    "browser.open_split", "browser.navigate", "browser.back", "browser.forward", "browser.reload",
    "browser.url.get", "browser.snapshot", "browser.eval", "browser.wait", "browser.click",
    "browser.dblclick", "browser.hover", "browser.focus", "browser.type", "browser.fill",
    "browser.press", "browser.check", "browser.uncheck", "browser.select", "browser.scroll",
    "browser.scroll_into_view", "browser.get", "browser.is", "browser.screenshot",
    "browser.console", "browser.errors", "browser.devtools", "browser.zoom",
];

struct P<'a>(&'a Value);

impl<'a> P<'a> {
    fn str(&self, k: &str) -> Option<&'a str> {
        self.0[k].as_str().filter(|s| !s.is_empty())
    }
    fn need(&self, k: &str) -> Result<&'a str, RpcError> {
        self.str(k).ok_or_else(|| RpcError { code: "invalid_params", message: format!("missing {k}") })
    }
    fn bool(&self, k: &str, default: bool) -> bool {
        self.0[k].as_bool().unwrap_or(default)
    }
    fn uint(&self, k: &str) -> Option<usize> {
        self.0[k].as_u64().map(|v| v as usize)
    }
    fn dir(&self, default: Option<Dir>) -> Result<Dir, RpcError> {
        match self.str("direction") {
            Some(s) => Dir::parse(s).ok_or_else(|| RpcError {
                code: "invalid_params",
                message: format!("direction must be left, right, up or down, not '{s}'"),
            }),
            None => default.ok_or_else(|| RpcError {
                code: "invalid_params",
                message: "missing direction".into(),
            }),
        }
    }
}

/// `UUID`, `kind:N`, or a plain index.
fn matches(handle: &str, kind: &str, id: &str, num: u32, index: usize) -> bool {
    if handle.eq_ignore_ascii_case(id) {
        return true;
    }
    match handle.split_once(':') {
        Some((k, n)) => {
            let same = k == kind || (k == "tab" && kind == "surface") || (k == "panel" && kind == "surface");
            same && n.parse() == Ok(num)
        }
        None => handle.parse() == Ok(index),
    }
}

fn resolve_ws(st: &State, h: Option<&str>) -> Result<usize, RpcError> {
    let found = match h {
        None => st.ws_index(&st.selected),
        Some(h) => st
            .workspaces
            .iter()
            .enumerate()
            .position(|(i, w)| matches(h, "workspace", &w.id, w.num, i)),
    };
    found.map_or_else(|| fail("not_found", format!("workspace not found: {}", h.unwrap_or("current"))), Ok)
}

fn resolve_pane(st: &State, p: &P) -> Result<(usize, usize), RpcError> {
    let h = p.str("pane_id");
    // A ref or id names one pane anywhere; an index only means something inside a workspace.
    if let Some(h) = h.filter(|h| h.parse::<usize>().is_err()) {
        for (i, w) in st.workspaces.iter().enumerate() {
            if let Some(j) = w.panes.iter().position(|x| matches(h, "pane", &x.id, x.num, usize::MAX)) {
                return Ok((i, j));
            }
        }
        return fail("not_found", format!("pane not found: {h}"));
    }
    let i = resolve_ws(st, p.str("workspace_id"))?;
    let w = &st.workspaces[i];
    let id = match h {
        Some(h) => {
            let order = w.layout.panes();
            h.parse::<usize>().ok().and_then(|n| order.get(n).cloned())
        }
        None => Some(w.focused_pane.clone()),
    };
    id.and_then(|id| w.panes.iter().position(|x| x.id == id))
        .map_or_else(|| fail("not_found", "pane not found"), |j| Ok((i, j)))
}

fn resolve_surface(st: &State, p: &P) -> Result<String, RpcError> {
    let h = p.str("surface_id");
    if let Some(h) = h.filter(|h| h.parse::<usize>().is_err()) {
        return st
            .workspaces
            .iter()
            .flat_map(|w| w.surfaces())
            .find(|s| matches(h, "surface", &s.id, s.num, usize::MAX))
            .map_or_else(|| fail("not_found", format!("surface not found: {h}")), |s| Ok(s.id.clone()));
    }
    if h.is_none() && p.str("pane_id").is_some() {
        let (i, j) = resolve_pane(st, p)?;
        return Ok(st.workspaces[i].panes[j].selected.clone());
    }
    let w = &st.workspaces[resolve_ws(st, p.str("workspace_id"))?];
    match h {
        Some(h) => {
            let n: usize = h.parse().unwrap_or(usize::MAX);
            ordered(w).get(n).map(|s| s.id.clone())
        }
        None => w.focused_surface().map(|s| s.id.clone()),
    }
    .map_or_else(|| fail("not_found", "surface not found"), Ok)
}

/// Surfaces in the order the eye reads them.
fn ordered(w: &Workspace) -> Vec<&Surface> {
    w.layout.panes().iter().filter_map(|p| w.pane(p)).flat_map(|p| &p.surfaces).collect()
}

fn surface_ids(st: &State, id: &str) -> Map<String, Value> {
    let mut m = Map::new();
    if let Some(at) = st.find_surface(id) {
        let w = &st.workspaces[at.ws];
        let p = &w.panes[at.pane];
        m.insert("window_id".into(), json!(WINDOW_ID));
        m.insert("window_ref".into(), json!("window:1"));
        m.insert("workspace_id".into(), json!(w.id));
        m.insert("workspace_ref".into(), json!(format!("workspace:{}", w.num)));
        m.insert("pane_id".into(), json!(p.id));
        m.insert("pane_ref".into(), json!(format!("pane:{}", p.num)));
        m.insert("surface_id".into(), json!(id));
        m.insert("surface_ref".into(), json!(format!("surface:{}", p.surfaces[at.idx].num)));
        m.insert("surface_type".into(), json!(p.surfaces[at.idx].kind));
    }
    m
}

fn new_surface(p: &P) -> Result<NewSurface, RpcError> {
    let kind = match p.str("type") {
        None | Some("terminal") => Kind::Terminal,
        Some("browser") => Kind::Browser,
        Some(t) => return fail("invalid_params", format!("unknown surface type '{t}'")),
    };
    let shell = match &p.0["shell"] {
        Value::String(s) if !s.is_empty() => Some(Shell::Named(s.clone())),
        v @ Value::Array(_) => serde_json::from_value(v.clone()).ok(),
        _ => None,
    };
    let command = p.str("command").or_else(|| p.str("initial_command")).map(String::from);
    if command.is_some() && kind == Kind::Browser {
        return fail("invalid_params", "command is for terminals only");
    }
    Ok(NewSurface {
        kind,
        cwd: p.str("cwd").or_else(|| p.str("working_directory")).map(String::from),
        command,
        shell,
        url: p.str("url").map(normalize_url),
        view: None,
    })
}

/// What a person types into an address bar, minus searching.
pub fn normalize_url(s: &str) -> String {
    let s = s.trim();
    let lower = s.to_ascii_lowercase();
    if ["http:", "https:", "about:", "file:", "data:", "blob:"].iter().any(|p| lower.starts_with(p)) {
        return s.into();
    }
    let host = lower.split(['/', ':', '?']).next().unwrap_or("");
    let local = host == "localhost" || host.parse::<std::net::Ipv4Addr>().is_ok() || lower.starts_with('[');
    format!("{}://{s}", if local { "http" } else { "https" })
}

impl Core {
    pub fn call(self: &Arc<Self>, method: &str, params: &Value) -> RpcResult {
        let p = P(params);
        match method {
            "system.ping" => Ok(json!({ "pong": true })),
            "system.capabilities" => Ok(json!({
                "protocol": 2, "app": "cmux-win", "version": env!("CARGO_PKG_VERSION"), "methods": METHODS,
            })),
            "system.identify" => {
                let st = self.state.lock();
                let focused = st.focused_surface_id().map(|s| surface_ids(&st, &s));
                let caller = p.0["caller"]["surface_id"]
                    .as_str()
                    .map(|s| surface_ids(&st, s))
                    .filter(|m| !m.is_empty());
                Ok(json!({ "socket_path": self.pipe, "focused": focused, "caller": caller }))
            }
            "system.tree" => {
                let st = self.state.lock();
                let only = p.str("workspace_id").map(|h| resolve_ws(&st, Some(h))).transpose()?;
                let ws: Vec<Value> = (0..st.workspaces.len())
                    .filter(|i| only.is_none_or(|o| o == *i))
                    .map(|i| {
                        let w = &st.workspaces[i];
                        let mut v = st.ws_json(i);
                        v["panes"] = panes_in_order(w)
                            .map(|j| {
                                let mut pv = st.pane_json(w, j);
                                let pane = &w.panes[j];
                                pv["surfaces"] = (0..pane.surfaces.len())
                                    .map(|k| st.surface_json(w, pane, k))
                                    .collect();
                                pv
                            })
                            .collect();
                        v
                    })
                    .collect();
                let mut win = st.window_json();
                win["current"] = json!(true);
                win["active"] = json!(st.app_focused);
                win["workspaces"] = json!(ws);
                Ok(json!({ "windows": [win] }))
            }

            "window.list" => {
                let st = self.state.lock();
                let mut w = st.window_json();
                w["workspace_count"] = json!(st.workspaces.len());
                w["selected_workspace_id"] = json!(st.selected);
                Ok(json!({ "windows": [w] }))
            }
            "window.current" => Ok(json!({ "window_id": WINDOW_ID, "window_ref": "window:1" })),
            "window.focus" => {
                if let Some(h) = self.host() {
                    h.focus_window();
                }
                Ok(json!({ "window_id": WINDOW_ID, "window_ref": "window:1" }))
            }

            m if m.starts_with("workspace.") => self.workspace(m, &p),
            m if m.starts_with("pane.") => self.pane(m, &p),
            m if m.starts_with("surface.") => self.surface(m, &p),
            m if m.starts_with("notification.") => self.notification(m, &p),
            m if m.starts_with("sidebar.") => self.sidebar(m, &p),
            m if m.starts_with("browser.") => self.browser(m, &p),
            "agent.hook" => self.agent_hook(&p),
            // Asked by the view itself, which also reports an agent that went silent.
            "agent.view" => {
                let id = p.need("surface_id")?;
                match self.view_done(|s, _| s.id == id, p.0["done"].as_bool()) {
                    Some(done) => Ok(json!({ "done": done })),
                    None => fail("not_found", "no such view"),
                }
            }

            "config.get" => Ok(json!({
                "config": *self.config.read(),
                "path": config::config_path().to_string_lossy(),
                "error": *self.config_error.lock(),
                "shells": crate::shell::available(),
                "home": config::home().to_string_lossy(),
            })),
            "config.reload" => {
                let (c, e) = config::load(&config::config_path());
                *self.config.write() = c;
                *self.config_error.lock() = e.clone();
                self.emit("config", json!({}));
                match e {
                    Some(e) => fail("invalid_config", e),
                    None => Ok(json!({ "reloaded": true })),
                }
            }
            _ => fail("method_not_found", format!("unknown method '{method}'")),
        }
    }

    fn ws_reply(&self, id: &str) -> RpcResult {
        let st = self.state.lock();
        let i = resolve_ws(&st, Some(id))?;
        let w = &st.workspaces[i];
        let mut m = w.focused_surface().map(|s| surface_ids(&st, &s.id)).unwrap_or_default();
        m.insert("workspace_id".into(), json!(w.id));
        m.insert("workspace_ref".into(), json!(format!("workspace:{}", w.num)));
        m.insert("title".into(), json!(w.title()));
        Ok(Value::Object(m))
    }

    fn surface_reply(&self, id: &str) -> RpcResult {
        Ok(Value::Object(surface_ids(&self.state.lock(), id)))
    }

    fn workspace(self: &Arc<Self>, method: &str, p: &P) -> RpcResult {
        match method {
            "workspace.list" => {
                let st = self.state.lock();
                return Ok(json!({
                    "window_id": WINDOW_ID, "window_ref": "window:1",
                    "workspaces": (0..st.workspaces.len()).map(|i| st.ws_json(i)).collect::<Vec<_>>(),
                }));
            }
            "workspace.create" => {
                let n = new_surface(p)?;
                if let Some(c) = &n.cwd {
                    if !std::path::Path::new(c).is_dir() {
                        return fail("invalid_params", format!("not a directory: {c}"));
                    }
                }
                let env: BTreeMap<String, String> =
                    serde_json::from_value(p.0["env"].clone()).unwrap_or_default();
                let id = self.create_workspace(
                    n,
                    p.str("title").or_else(|| p.str("name")).map(String::from),
                    p.str("description").map(String::from),
                    env,
                    p.bool("focus", false),
                )?;
                return self.ws_reply(&id);
            }
            _ => {}
        }
        let mut st = self.state.lock();
        if st.workspaces.is_empty() {
            return fail("not_found", "no workspaces");
        }
        let i = resolve_ws(&st, p.str("workspace_id"))?;
        let id = st.workspaces[i].id.clone();
        let n = st.workspaces.len();
        let target = match method {
            "workspace.current" => return self.done(st, false, &id),
            "workspace.close" => {
                drop(st);
                self.close_workspace(&id)?;
                return Ok(json!({ "workspace_id": id }));
            }
            "workspace.select" => {
                p.need("workspace_id")?;
                id
            }
            "workspace.next" => st.workspaces[(resolve_ws(&st, None)? + 1) % n].id.clone(),
            "workspace.previous" => st.workspaces[(resolve_ws(&st, None)? + n - 1) % n].id.clone(),
            "workspace.last" => match st.history.iter().rev().nth(1) {
                Some(h) => h.clone(),
                None => return fail("not_found", "no previous workspace"),
            },
            "workspace.rename" => {
                let t = p.str("title").map(str::trim).unwrap_or("");
                st.workspaces[i].custom_title = (!t.is_empty()).then(|| t.to_string());
                return self.done(st, true, &id);
            }
            "workspace.update" => {
                let w = &mut st.workspaces[i];
                if let Some(v) = p.0.get("description") {
                    w.description = v.as_str().filter(|s| !s.is_empty()).map(String::from);
                }
                if let Some(v) = p.0.get("color") {
                    w.color = v.as_str().filter(|s| valid_color(s)).map(String::from);
                }
                if let Some(v) = p.0["pinned"].as_bool() {
                    w.pinned = v;
                    // Pinned ones stay together at the top.
                    st.workspaces.sort_by_key(|w| !w.pinned);
                }
                return self.done(st, true, &id);
            }
            "workspace.reorder" => {
                let Some(to) = p.uint("index") else { return fail("invalid_params", "missing index") };
                let w = st.workspaces.remove(i);
                let at = to.min(st.workspaces.len());
                st.workspaces.insert(at, w);
                st.workspaces.sort_by_key(|w| !w.pinned);
                return self.done(st, true, &id);
            }
            "workspace.equalize_splits" => {
                st.workspaces[i].equalize();
                return self.done(st, true, &id);
            }
            _ => return fail("method_not_found", format!("unknown method '{method}'")),
        };
        st.select(&target);
        drop(st);
        self.publish("workspace.selected", json!({ "workspace_id": target }));
        self.changed();
        self.ws_reply(&target)
    }

    fn done(&self, st: parking_lot::MutexGuard<State>, changed: bool, ws: &str) -> RpcResult {
        drop(st);
        if changed {
            self.changed();
        }
        self.ws_reply(ws)
    }

    fn pane(self: &Arc<Self>, method: &str, p: &P) -> RpcResult {
        if method == "pane.create" {
            let n = new_surface(p)?;
            let target = resolve_surface(&self.state.lock(), p)?;
            let id = self.split(&target, p.dir(Some(Dir::Right))?, n, p.bool("focus", false))?;
            return self.surface_reply(&id);
        }
        let mut st = self.state.lock();
        if method == "pane.list" {
            let w = &st.workspaces[resolve_ws(&st, p.str("workspace_id"))?];
            return Ok(json!({
                "workspace_id": w.id, "workspace_ref": format!("workspace:{}", w.num),
                "panes": panes_in_order(w).map(|j| st.pane_json(w, j)).collect::<Vec<_>>(),
            }));
        }
        let (i, j) = resolve_pane(&st, p)?;
        let pane = st.workspaces[i].panes[j].id.clone();
        match method {
            "pane.surfaces" => {
                let w = &st.workspaces[i];
                let pn = &w.panes[j];
                return Ok(json!({
                    "workspace_id": w.id, "workspace_ref": format!("workspace:{}", w.num),
                    "pane_id": pane, "pane_ref": format!("pane:{}", pn.num),
                    "surfaces": (0..pn.surfaces.len()).map(|k| st.surface_json(w, pn, k)).collect::<Vec<_>>(),
                }));
            }
            "pane.focus" | "pane.last" => {
                let w = &mut st.workspaces[i];
                let target = if method == "pane.last" {
                    w.previous_pane.clone().filter(|x| w.pane(x).is_some())
                } else if p.str("direction").is_some() {
                    w.visible_layout().neighbour(&pane, p.dir(None)?)
                } else {
                    Some(pane)
                };
                let Some(target) = target else { return fail("not_found", "no pane there") };
                w.focus_pane(&target);
                if method == "pane.last" || p.bool("select_workspace", true) {
                    let id = w.id.clone();
                    st.select(&id);
                }
            }
            "pane.resize" => {
                let amount = p.0["amount"].as_f64().unwrap_or(5.0) / 100.0;
                let dir = p.dir(None)?;
                let w = &mut st.workspaces[i];
                let mut seen = w.visible_layout();
                if !seen.resize(&pane, dir, amount) {
                    return fail("invalid_state", "the pane has no split on that side");
                }
                w.layout.adopt_ratios(&seen);
            }
            "pane.minimize" => {
                let w = &mut st.workspaces[i];
                if p.bool("minimized", true) {
                    if w.panes[j].minimized {
                        // Already there; from now on it stays until asked for.
                        w.panes[j].auto_minimized = false;
                    } else if !w.minimize_pane(&pane, false) {
                        return fail("invalid_state", "it is the only pane in view");
                    }
                } else if w.panes[j].minimized {
                    w.panes[j].restore();
                    w.panes[j].keep = true;
                    w.uneven = true;
                }
            }
            "pane.zoom" => {
                let w = &mut st.workspaces[i];
                let on = p.0["zoomed"].as_bool().unwrap_or(!w.zoomed);
                w.focus_pane(&pane);
                w.zoomed = on && w.panes.len() > 1;
            }
            "pane.swap" => {
                let other = P(&json!({ "pane_id": p.need("target_pane_id")?, "workspace_id": p.0["workspace_id"] }))
                    .clone_pane(&st)?;
                if other.0 != i {
                    return fail("invalid_params", "panes must be in the same workspace");
                }
                let o = st.workspaces[i].panes[other.1].id.clone();
                st.workspaces[i].layout.swap(&pane, &o);
            }
            "pane.break" => {
                let s = match p.str("surface_id") {
                    Some(_) => resolve_surface(&st, p)?,
                    None => st.workspaces[i].panes[j].selected.clone(),
                };
                return self.break_out(st, &s, p.bool("focus", true));
            }
            _ => return fail("method_not_found", format!("unknown method '{method}'")),
        }
        st.mark_focused_read();
        let w = &st.workspaces[i];
        let sel = w.pane(&w.focused_pane).map(|x| x.selected.clone()).unwrap_or_default();
        drop(st);
        self.changed();
        self.surface_reply(&sel)
    }

    /// Move a surface into a workspace of its own.
    fn break_out(
        self: &Arc<Self>,
        mut st: parking_lot::MutexGuard<State>,
        surface: &str,
        focus: bool,
    ) -> RpcResult {
        let at = st.find_surface(surface).ok_or(RpcError { code: "not_found", message: "gone".into() })?;
        if st.workspaces[at.ws].surfaces().count() < 2 {
            return fail("invalid_state", "the workspace has only this surface");
        }
        let mut s = st.workspaces[at.ws].panes[at.pane].surfaces[at.idx].clone();
        let num = s.num;
        // Swap a stand-in through the normal path, then drop it.
        s.id = new_id();
        let pane = Pane::new(s.clone());
        let mut w = Workspace {
            id: new_id(),
            num: 0,
            custom_title: None,
            description: None,
            color: None,
            pinned: false,
            env: st.workspaces[at.ws].env.clone(),
            layout: crate::layout::Node::leaf(&pane.id),
            focused_pane: pane.id.clone(),
            panes: vec![pane],
            previous_pane: None,
            zoomed: false,
            uneven: false,
            status: vec![],
            progress: None,
            log: vec![],
        };
        st.number_workspace(&mut w);
        w.panes[0].surfaces[0].num = num;
        let (ws, target, stand_in) = (w.id.clone(), w.panes[0].id.clone(), s.id);
        st.workspaces.insert(at.ws + 1, w);
        drop(st);
        self.move_surface(surface, &target, None, focus)?;
        let mut st = self.state.lock();
        if let Some(pn) = st.ws_mut(&ws).and_then(|w| w.pane_mut(&target)) {
            pn.surfaces.retain(|x| x.id != stand_in);
        }
        drop(st);
        self.changed();
        self.surface_reply(surface)
    }

    fn surface(self: &Arc<Self>, method: &str, p: &P) -> RpcResult {
        if method == "surface.list" {
            let st = self.state.lock();
            let w = &st.workspaces[resolve_ws(&st, p.str("workspace_id"))?];
            let mut all = vec![];
            for j in panes_in_order(w) {
                for k in 0..w.panes[j].surfaces.len() {
                    let mut v = st.surface_json(w, &w.panes[j], k);
                    v["index"] = json!(all.len());
                    all.push(v);
                }
            }
            return Ok(json!({
                "workspace_id": w.id, "workspace_ref": format!("workspace:{}", w.num), "surfaces": all,
            }));
        }
        if method == "surface.create" {
            let n = new_surface(p)?;
            let (ws, pane) = {
                let st = self.state.lock();
                let (i, j) = resolve_pane(&st, p)?;
                (st.workspaces[i].id.clone(), st.workspaces[i].panes[j].id.clone())
            };
            let id = self.add_surface(&ws, &pane, n, p.bool("focus", false))?;
            return self.surface_reply(&id);
        }

        let id = resolve_surface(&self.state.lock(), p)?;
        let term = || {
            self.term(&id).ok_or_else(|| RpcError {
                code: "invalid_state",
                message: "that surface is not a running terminal".into(),
            })
        };
        let io = |e: std::io::Error| RpcError { code: "io_error", message: e.to_string() };
        match method {
            "surface.current" => {}
            "surface.focus" => {
                let mut st = self.state.lock();
                self.focus_surface_in(&mut st, &id);
                drop(st);
                self.publish("surface.focused", json!({ "surface_id": id }));
                self.changed();
            }
            "surface.next" | "surface.previous" => {
                let mut st = self.state.lock();
                let at = st.find_surface(&id).ok_or(RpcError { code: "not_found", message: "gone".into() })?;
                let s = &st.workspaces[at.ws].panes[at.pane].surfaces;
                let step = if method == "surface.next" { 1 } else { s.len() - 1 };
                let next = s[(at.idx + step) % s.len()].id.clone();
                self.focus_surface_in(&mut st, &next);
                drop(st);
                self.changed();
                return self.surface_reply(&next);
            }
            "surface.split" => {
                let new = self.split(&id, p.dir(None)?, new_surface(p)?, p.bool("focus", false))?;
                return self.surface_reply(&new);
            }
            "surface.close" => {
                let reply = self.surface_reply(&id)?;
                self.close_surface(&id)?;
                return Ok(reply);
            }
            "surface.respawn" => {
                if let Some(t) = self.terms.lock().remove(&id) {
                    t.kill();
                }
                if let Some(s) = self.state.lock().surface_mut(&id) {
                    if s.kind != Kind::Terminal {
                        return fail("invalid_state", "that surface is not a terminal");
                    }
                    s.exited = None;
                    s.agent = None;
                }
                self.start_terminal(&id, p.str("command").map(String::from), None)?;
                self.emit("respawned", json!({ "surface_id": id }));
                self.changed();
            }
            "surface.send_text" => {
                let text = p.0["text"].as_str().unwrap_or("").replace("\r\n", "\r").replace('\n', "\r");
                term()?.write(text.as_bytes()).map_err(io)?;
            }
            "surface.paste" => term()?.paste(p.0["text"].as_str().unwrap_or("")).map_err(io)?,
            "surface.send_key" => {
                let key = p.need("key")?;
                let t = term()?;
                let Some(b) = key_bytes(key, t.application_cursor()) else {
                    return fail("invalid_params", format!("unknown key '{key}'"));
                };
                t.write(&b).map_err(io)?;
            }
            "surface.read_text" => {
                let lines = p.uint("lines");
                let text = term()?.read_text(p.bool("scrollback", lines.is_some()), lines);
                let mut v = self.surface_reply(&id)?;
                v["text"] = json!(text);
                return Ok(v);
            }
            "surface.clear_history" => {
                let n = self.config.read().terminal.scrollback;
                term()?.clear_history(n);
                self.emit("clear", json!({ "surface_id": id }));
            }
            "surface.trigger_flash" => self.emit("flash", json!({ "surface_id": id })),
            "surface.rename" => {
                let t = p.str("title").map(str::trim).unwrap_or("");
                if let Some(s) = self.state.lock().surface_mut(&id) {
                    s.custom_title = (!t.is_empty()).then(|| t.to_string());
                }
                self.changed();
            }
            "surface.health" => {
                let mut v = self.surface_reply(&id)?;
                let t = self.term(&id);
                v["running"] = json!(t.is_some());
                v["pid"] = json!(t.as_ref().map(|t| t.pid));
                v["size"] = json!(t.map(|t| t.size()).map(|(c, r)| json!({ "cols": c, "rows": r })));
                return Ok(v);
            }
            "surface.split_off" => {
                let target = match p.str("target_surface_id") {
                    Some(t) => resolve_surface(&self.state.lock(), &P(&json!({ "surface_id": t })))?,
                    None => {
                        // Beside the pane it came from.
                        let st = self.state.lock();
                        let at = st.find_surface(&id).ok_or(RpcError { code: "not_found", message: "gone".into() })?;
                        let pn = &st.workspaces[at.ws].panes[at.pane];
                        pn.surfaces.iter().find(|s| s.id != id).map_or(id.clone(), |s| s.id.clone())
                    }
                };
                self.split_off(&id, &target, p.dir(None)?, p.bool("focus", false))?;
            }
            "surface.move" | "surface.reorder" => {
                let pane = {
                    let st = self.state.lock();
                    if p.str("target_pane_id").is_some() || p.str("target_workspace_id").is_some() {
                        let q = json!({ "pane_id": p.0["target_pane_id"], "workspace_id": p.0["target_workspace_id"] });
                        let (i, j) = resolve_pane(&st, &P(&q))?;
                        st.workspaces[i].panes[j].id.clone()
                    } else {
                        let at = st.find_surface(&id).ok_or(RpcError { code: "not_found", message: "gone".into() })?;
                        st.workspaces[at.ws].panes[at.pane].id.clone()
                    }
                };
                self.move_surface(&id, &pane, p.uint("index"), p.bool("focus", false))?;
            }
            _ => return fail("method_not_found", format!("unknown method '{method}'")),
        }
        self.surface_reply(&id)
    }

    fn notification(self: &Arc<Self>, method: &str, p: &P) -> RpcResult {
        let by_id = |st: &State| -> Result<usize, RpcError> {
            let id = p.need("id")?;
            let id = id.strip_prefix("notification:").unwrap_or(id);
            st.notifications
                .iter()
                .position(|n| n.id.eq_ignore_ascii_case(id))
                .map_or_else(|| fail("not_found", "notification not found"), Ok)
        };
        match method {
            "notification.create" => {
                let title = p.str("title").unwrap_or("");
                let (sub, body) = (p.str("subtitle").unwrap_or(""), p.str("body").unwrap_or(""));
                if title.is_empty() && body.is_empty() {
                    return fail("invalid_params", "a notification needs a title or a body");
                }
                let desktop = p.0["effects"]["desktop"].as_bool().unwrap_or(true);
                let (ws, surface) = {
                    let st = self.state.lock();
                    if p.str("surface_id").is_some() || p.str("workspace_id").is_none() {
                        let s = resolve_surface(&st, p)?;
                        let at = st.find_surface(&s).expect("just resolved");
                        (st.workspaces[at.ws].id.clone(), Some(s))
                    } else {
                        (st.workspaces[resolve_ws(&st, p.str("workspace_id"))?].id.clone(), None)
                    }
                };
                let id = self.notify_in(&ws, surface.clone(), title, sub, body, desktop);
                let mut v = match &surface {
                    Some(s) => self.surface_reply(s)?,
                    None => self.ws_reply(&ws)?,
                };
                v["id"] = json!(id);
                v["notification_ref"] = json!(id.map(|i| format!("notification:{i}")));
                Ok(v)
            }
            "notification.list" => {
                let st = self.state.lock();
                Ok(json!({ "notifications": st.notifications.iter().rev()
                    .map(|n| st.notification_json(n)).collect::<Vec<_>>() }))
            }
            "notification.clear" | "notification.mark_read" => {
                let mut st = self.state.lock();
                let keep: Box<dyn Fn(&Notification) -> bool> = if p.str("id").is_some() {
                    let id = st.notifications[by_id(&st)?].id.clone();
                    Box::new(move |n| n.id != id)
                } else if p.str("surface_id").is_some() {
                    let s = resolve_surface(&st, p)?;
                    Box::new(move |n| n.surface_id.as_ref() != Some(&s))
                } else if p.str("workspace_id").is_some() {
                    let w = st.workspaces[resolve_ws(&st, p.str("workspace_id"))?].id.clone();
                    Box::new(move |n| n.workspace_id != w)
                } else {
                    Box::new(|_| false)
                };
                let mut count = 0;
                if method == "notification.clear" {
                    let before = st.notifications.len();
                    st.notifications.retain(|n| keep(n));
                    count = before - st.notifications.len();
                } else {
                    for n in st.notifications.iter_mut().filter(|n| !keep(n) && !n.is_read) {
                        n.is_read = true;
                        count += 1;
                    }
                }
                drop(st);
                self.changed();
                Ok(json!({ "count": count }))
            }
            "notification.dismiss" => {
                let mut st = self.state.lock();
                if p.bool("all_read", false) {
                    st.notifications.retain(|n| !n.is_read);
                } else {
                    let i = by_id(&st)?;
                    st.notifications.remove(i);
                }
                drop(st);
                self.changed();
                Ok(json!({ "dismissed": true }))
            }
            "notification.open" | "notification.jump_to_unread" => {
                let mut st = self.state.lock();
                let i = if method == "notification.open" {
                    by_id(&st)?
                } else {
                    match st.notifications.iter().rposition(|n| !n.is_read) {
                        Some(i) => i,
                        None => return fail("not_found", "no unread notifications"),
                    }
                };
                st.notifications[i].is_read = true;
                let n = st.notifications[i].clone();
                let focused = n.surface_id.as_deref().is_some_and(|s| self.focus_surface_in(&mut st, s));
                if !focused {
                    st.select(&n.workspace_id);
                }
                drop(st);
                self.changed();
                if let Some(s) = &n.surface_id {
                    self.emit("flash", json!({ "surface_id": s }));
                }
                self.ws_reply(&n.workspace_id)
            }
            _ => fail("method_not_found", format!("unknown method '{method}'")),
        }
    }

    fn sidebar(self: &Arc<Self>, method: &str, p: &P) -> RpcResult {
        let mut st = self.state.lock();
        let i = resolve_ws(&st, p.str("workspace_id"))?;
        let w = &mut st.workspaces[i];
        let color = p.str("color").filter(|c| valid_color(c)).map(String::from);
        match method {
            "sidebar.set_status" => {
                let s = Status {
                    key: p.need("key")?.into(),
                    value: hooks::one_line(p.need("value")?, 200),
                    icon: p.str("icon").map(String::from),
                    color,
                };
                match w.status.iter_mut().find(|x| x.key == s.key) {
                    Some(x) => *x = s,
                    None => w.status.push(s),
                }
            }
            "sidebar.clear_status" => {
                let key = p.need("key")?;
                w.status.retain(|s| s.key != key);
            }
            "sidebar.list_status" => {
                let mut all: Vec<Value> = w.status.iter().map(|s| json!(s)).collect();
                all.extend(w.surfaces().filter_map(|s| s.agent.as_ref().map(|a| (s, a))).map(|(s, a)| {
                    json!({ "key": format!("{}_code", a.kind), "value": lifecycle_label(&a.lifecycle), "surface_id": s.id })
                }));
                return Ok(json!({ "status": all }));
            }
            "sidebar.set_progress" => {
                let Some(v) = p.0["value"].as_f64() else { return fail("invalid_params", "missing value") };
                w.progress = Some(Progress { value: v.clamp(0.0, 1.0), label: p.str("label").map(String::from) });
            }
            "sidebar.clear_progress" => w.progress = None,
            "sidebar.log" => {
                w.log.push(LogEntry {
                    level: p.str("level").unwrap_or("info").into(),
                    source: p.str("source").map(String::from),
                    message: hooks::one_line(p.need("message")?, 500),
                    at: now_ms(),
                });
                let extra = w.log.len().saturating_sub(100);
                w.log.drain(..extra);
            }
            "sidebar.list_log" => return Ok(json!({ "log": w.log })),
            "sidebar.clear_log" => w.log.clear(),
            _ => return fail("method_not_found", format!("unknown method '{method}'")),
        }
        let id = w.id.clone();
        self.done(st, true, &id)
    }

    fn browser(self: &Arc<Self>, method: &str, p: &P) -> RpcResult {
        if method == "browser.open_split" {
            let mut v = p.0.clone();
            v["type"] = json!("browser");
            if v["direction"].is_null() {
                v["direction"] = json!("right");
            }
            return self.surface("surface.split", &P(&v));
        }
        let id = {
            let st = self.state.lock();
            let id = match resolve_surface(&st, p) {
                Ok(id) if st.surface(&id).is_some_and(|s| s.kind == Kind::Browser) => Some(id),
                // Naming a terminal by mistake is an error; leaving it out means "the browser here".
                Ok(_) if p.str("surface_id").is_none() => None,
                Ok(_) => return fail("invalid_params", "that surface is not a browser"),
                Err(e) => return Err(e),
            };
            let found = id.or_else(|| {
                let w = &st.workspaces[resolve_ws(&st, p.str("workspace_id")).ok()?];
                let shown = |s: &&Surface| w.panes.iter().any(|p| p.selected == s.id);
                let all: Vec<&Surface> = ordered(w).into_iter().filter(|s| s.kind == Kind::Browser).collect();
                all.iter().find(|s| shown(s)).or(all.first()).map(|s| s.id.clone())
            });
            match found {
                Some(id) => id,
                None => return fail("not_found", "no browser in this workspace; open one with: cmux browser open <url>"),
            }
        };
        if method == "browser.url.get" {
            let mut v = self.surface_reply(&id)?;
            v["url"] = json!(self.state.lock().surface(&id).map(|s| s.url.clone()));
            return Ok(v);
        }
        let mut params = p.0.clone();
        if method == "browser.navigate" {
            params["url"] = json!(normalize_url(p.need("url")?));
        }
        let Some(h) = self.host() else { return fail("unavailable", "no window") };
        let mut out = h.browser(method, &id, &params)?;
        if let (Value::Object(m), Value::Object(ids)) = (&mut out, self.surface_reply(&id)?) {
            for (k, v) in ids {
                m.entry(k).or_insert(v);
            }
        }
        Ok(out)
    }

    fn agent_hook(self: &Arc<Self>, p: &P) -> RpcResult {
        let event = p.need("event")?;
        let body = &p.0["payload"];
        // Nested sessions inherit the surface; an unknown one is simply not ours to report on.
        let Some(id) = p.str("surface_id").filter(|s| self.state.lock().surface(s).is_some()) else {
            return Ok(json!({ "ignored": true }));
        };
        let session = body["session_id"].as_str().unwrap_or("").to_string();
        let kind = p.str("agent").unwrap_or("claude").to_string();
        let mut was = String::new();
        {
            let mut st = self.state.lock();
            let Some(s) = st.surface_mut(id) else { return Ok(json!({ "ignored": true })) };
            if event == "session-end" {
                // `/clear` ends one session and starts the next in the same process.
                if s.agent.as_ref().is_some_and(|a| a.session_id == session) {
                    s.agent = None;
                }
            } else {
                // `cd x; claude` never shows a prompt in x, so the shell could not tell us.
                if let Some(c) = body["cwd"].as_str().filter(|_| event == "session-start") {
                    if s.cwd != c && std::path::Path::new(c).is_dir() {
                        s.cwd = c.into();
                        s.git = None;
                    }
                }
                let a = s.agent.get_or_insert_with(Agent::default);
                was = a.lifecycle.clone();
                a.kind = kind;
                if hooks::valid_session_id(&session) {
                    a.session_id = session;
                }
                if let Some(c) = body["cwd"].as_str() {
                    a.cwd = c.into();
                }
                match event {
                    "session-start" => a.lifecycle = "idle".into(),
                    "prompt-submit" => a.lifecycle = "running".into(),
                    "stop" | "stop-failure" => a.lifecycle = "idle".into(),
                    // Only answers a pending question; a late one must not undo a finished turn.
                    "post-tool-use" if was == "needsInput" => a.lifecycle = "running".into(),
                    _ => {}
                }
            }
            if event == "prompt-submit" {
                for n in &mut st.notifications {
                    if n.surface_id.as_deref() == Some(id) {
                        n.is_read = true;
                    }
                }
            }
        }
        match event {
            // Sent before Claude works on it: the last round's finished views have been seen.
            "prompt-submit" => self.close_views(|v, _| v.owner == id && v.done),
            "subagent-start" if self.config.read().automation.show_subagents => {
                let agent = body["agent_id"].as_str().unwrap_or("");
                // Claude's own helpers have no type.
                let kind = body["agent_type"].as_str().unwrap_or("");
                let main = body["transcript_path"].as_str().unwrap_or("");
                if hooks::valid_session_id(agent) && !kind.is_empty() && !main.is_empty() {
                    let file = format!("agent-{}.jsonl", agent.trim_start_matches("agent-"));
                    let path = std::path::Path::new(main).with_extension("").join("subagents").join(file);
                    self.subagent_started(id, agent, kind, &path);
                }
            }
            "subagent-stop" => {
                let agent = body["agent_id"].as_str().unwrap_or("");
                if !self.starting.lock().remove(agent) {
                    self.view_done(|_, v| v.agent_id == agent, Some(true));
                }
            }
            "stop" | "stop-failure" => {
                let (sub, text) = hooks::stop(body, event == "stop-failure");
                if let Some(a) = self.state.lock().surface_mut(id).and_then(|s| s.agent.as_mut()) {
                    a.last_message = text.clone();
                }
                self.notify(id, "Claude Code", &sub, &text, true);
            }
            "notification" => {
                let (sub, text) = hooks::notification(body);
                let needs = matches!(sub, "Permission" | "Waiting");
                if needs {
                    if let Some(a) = self.state.lock().surface_mut(id).and_then(|s| s.agent.as_mut()) {
                        // The idle reminder after a finished turn is not a new question.
                        if sub == "Permission" || was == "running" {
                            a.lifecycle = "needsInput".into();
                        }
                    }
                }
                let reminder = sub == "Waiting" && was == "idle";
                if !text.is_empty() && !reminder {
                    self.notify(id, "Claude Code", sub, &text, true);
                }
            }
            _ => {}
        }
        self.publish(
            &format!("agent.{event}"),
            json!({ "surface_id": id, "session_id": body["session_id"] }),
        );
        self.changed();
        let mut out = json!({ "ok": true });
        let (on, shell) = {
            let c = self.config.read();
            (c.automation.claude_opens_panes, hooks::shell_note(&c.terminal.shell))
        };
        if on && matches!(event, "session-start" | "prompt-submit") {
            let panes = self.describe_panes(id);
            let num = self.state.lock().surface(id).map_or(0, |s| s.num);
            out["context"] = json!(if event == "session-start" {
                hooks::pane_context(num, &shell, &panes)
            } else {
                hooks::prompt_context(&panes)
            });
        }
        Ok(out)
    }
}

impl P<'_> {
    fn clone_pane(&self, st: &State) -> Result<(usize, usize), RpcError> {
        resolve_pane(st, self)
    }
}

pub fn lifecycle_label(l: &str) -> &'static str {
    match l {
        "running" => "Running",
        "needsInput" => "Needs input",
        _ => "Idle",
    }
}

/// Colors reach a style attribute, so only hex is let through.
fn valid_color(s: &str) -> bool {
    s.strip_prefix('#').is_some_and(|h| {
        matches!(h.len(), 3 | 6 | 8) && h.chars().all(|c| c.is_ascii_hexdigit())
    })
}

fn panes_in_order(w: &Workspace) -> impl Iterator<Item = usize> + '_ {
    w.layout.panes().into_iter().filter_map(|id| w.panes.iter().position(|p| p.id == id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(normalize_url("localhost:3000/x"), "http://localhost:3000/x");
        assert_eq!(normalize_url("127.0.0.1"), "http://127.0.0.1");
        assert_eq!(normalize_url("example.com"), "https://example.com");
        assert_eq!(normalize_url("about:blank"), "about:blank");
    }

    #[test]
    fn colors() {
        assert!(valid_color("#ff9500"));
        assert!(!valid_color("red;background:url(x)"));
        assert!(!valid_color("#ggg"));
    }

    #[test]
    fn handles() {
        assert!(matches("surface:3", "surface", "ID", 3, 9));
        assert!(matches("tab:3", "surface", "ID", 3, 9));
        assert!(!matches("pane:3", "surface", "ID", 3, 9));
        assert!(matches("id", "surface", "ID", 3, 9));
        assert!(matches("9", "surface", "ID", 3, 9));
    }
}
