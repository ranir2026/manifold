//! Owns the state and the terminals. The interface and the pipe both go through `Core::call`.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::{Mutex, RwLock};
use serde_json::{json, Value};

use crate::config::{self, Config};
use crate::layout::{Dir, Node};
use crate::meta;
use crate::model::*;
use crate::shell;
use crate::term::{Activity, Spawn, TermEvent, Terminal};

#[derive(Clone, Debug)]
pub struct RpcError {
    pub code: &'static str,
    pub message: String,
}
pub type RpcResult = Result<Value, RpcError>;

pub fn fail<T>(code: &'static str, message: impl Into<String>) -> Result<T, RpcError> {
    Err(RpcError { code, message: message.into() })
}

/// What the core needs from the window.
pub trait Host: Send + Sync {
    /// State changed; draw again soon.
    fn changed(&self) {}
    /// A one-off for the interface, such as a flash.
    fn emit(&self, _event: &str, _payload: Value) {}
    fn browser(&self, _method: &str, _surface: &str, _params: &Value) -> RpcResult {
        fail("unavailable", "browser panes need the app window")
    }
    fn toast(&self, _n: &Notification, _sound: bool) {}
    fn focus_window(&self) {}
}

pub struct Core {
    pub state: Mutex<State>,
    pub terms: Mutex<HashMap<String, Arc<Terminal>>>,
    pub config: RwLock<Config>,
    pub config_error: Mutex<Option<String>>,
    pub data_dir: PathBuf,
    /// Holds cmux.exe and the claude shim; first on PATH in every terminal.
    pub bin_dir: PathBuf,
    pub pipe: String,
    host: OnceLock<Arc<dyn Host>>,
    subs: Mutex<Vec<SyncSender<String>>>,
    seq: std::sync::atomic::AtomicU64,
    size: Mutex<(u16, u16)>,
    pub closing: AtomicBool,
    /// Subagents that just started; the quick ones never get a view.
    pub(crate) starting: Mutex<std::collections::HashSet<String>>,
}

pub struct NewSurface {
    pub kind: Kind,
    pub cwd: Option<String>,
    pub command: Option<String>,
    pub shell: Option<config::Shell>,
    pub url: Option<String>,
    pub view: Option<AgentView>,
}

impl Default for NewSurface {
    fn default() -> Self {
        NewSurface { kind: Kind::Terminal, cwd: None, command: None, shell: None, url: None, view: None }
    }
}

/// Markers of an outer Claude Code or terminal that must not leak into new shells.
const SCRUB: [&str; 8] = [
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SSE_PORT",
    "WT_SESSION",
    "WT_PROFILE_ID",
    "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
];

pub fn scrub_environment() {
    // "Ignore Ctrl+C" is inherited from some launchers and would reach every program we start.
    unsafe {
        let _ = windows::Win32::System::Console::SetConsoleCtrlHandler(None, false);
    }
    for k in SCRUB {
        std::env::remove_var(k);
    }
}

impl Core {
    pub fn new(data_dir: PathBuf, bin_dir: PathBuf, pipe: String, config: Config) -> Arc<Core> {
        let _ = std::fs::create_dir_all(&data_dir);
        Arc::new(Core {
            state: Default::default(),
            terms: Default::default(),
            config: RwLock::new(config),
            config_error: Default::default(),
            data_dir,
            bin_dir,
            pipe,
            host: OnceLock::new(),
            subs: Default::default(),
            seq: Default::default(),
            size: Mutex::new((100, 30)),
            closing: AtomicBool::new(false),
            starting: Default::default(),
        })
    }

    pub fn set_host(&self, host: Arc<dyn Host>) {
        let _ = self.host.set(host);
    }
    pub fn host(&self) -> Option<&Arc<dyn Host>> {
        self.host.get()
    }
    /// Call with no lock held.
    pub fn changed(&self) {
        for w in self.state.lock().workspaces.iter_mut().filter(|w| w.uneven) {
            self.even_out(w);
            w.uneven = false;
        }
        if let Some(h) = self.host() {
            h.changed();
        }
    }
    pub fn emit(&self, event: &str, payload: Value) {
        if let Some(h) = self.host() {
            h.emit(event, payload);
        }
    }

    /// Send an event to `cmux events` listeners. A listener that stopped reading is dropped.
    pub fn publish(&self, name: &str, payload: Value) {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let line = json!({ "type": "event", "seq": seq, "name": name, "at": now_ms(), "payload": payload })
            .to_string();
        self.subs.lock().retain(|s| s.try_send(line.clone()).is_ok());
    }
    pub fn subscribe(&self) -> Receiver<String> {
        let (tx, rx) = std::sync::mpsc::sync_channel(1024);
        self.subs.lock().push(tx);
        rx
    }

    pub fn term(&self, surface: &str) -> Option<Arc<Terminal>> {
        self.terms.lock().get(surface).cloned()
    }

    // ---- terminals ----

    fn environment(
        &self,
        ws: &str,
        surface: &str,
        extra: &BTreeMap<String, String>,
        shell_env: Vec<(String, String)>,
    ) -> BTreeMap<String, String> {
        let mut env = extra.clone();
        env.extend(shell_env);
        let bin = self.bin_dir.to_string_lossy().into_owned();
        let path = std::env::var("PATH").unwrap_or_default();
        let set: [(&str, String); 10] = [
            ("PATH", format!("{bin};{path}")),
            ("CMUX_BIN_DIR", bin),
            ("CMUX_SOCKET_PATH", self.pipe.clone()),
            ("CMUX_WORKSPACE_ID", ws.into()),
            ("CMUX_SURFACE_ID", surface.into()),
            ("CMUX_TAB_ID", surface.into()),
            ("TERM_PROGRAM", "cmux".into()),
            ("COLORTERM", "truecolor".into()),
            // Lets cmux.exe find its way home from inside WSL.
            ("WSLENV", {
                let old = std::env::var("WSLENV").unwrap_or_default();
                let ours = "CMUX_SOCKET_PATH:CMUX_WORKSPACE_ID:CMUX_SURFACE_ID:CMUX_BIN_DIR/p";
                if old.is_empty() { ours.into() } else { format!("{old}:{ours}") }
            }),
            (
                "CMUX_CLAUDE_HOOKS_DISABLED",
                if self.config.read().automation.claude_code_integration { "0" } else { "1" }
                    .into(),
            ),
        ];
        env.extend(set.map(|(k, v)| (k.to_string(), v)));
        env
    }

    pub fn start_terminal(
        self: &Arc<Self>,
        surface: &str,
        command: Option<String>,
        restore: Option<String>,
    ) -> Result<(), RpcError> {
        let (cwd, shell, ws, env) = {
            let st = self.state.lock();
            let Some(at) = st.find_surface(surface) else {
                return fail("not_found", "surface is gone");
            };
            let w = &st.workspaces[at.ws];
            let s = &w.panes[at.pane].surfaces[at.idx];
            (s.cwd.clone(), s.shell.clone(), w.id.clone(), w.env.clone())
        };
        let (shell, scrollback) = {
            let c = self.config.read();
            (shell.unwrap_or_else(|| c.terminal.shell.clone()), c.terminal.scrollback)
        };
        let r = shell::resolve(&shell, &self.data_dir);
        let (cols, rows) = *self.size.lock();
        let spec = Spawn {
            argv: r.argv,
            cwd: Some(PathBuf::from(&cwd)).filter(|p| p.is_dir()).or_else(|| Some(config::home())),
            env: self.environment(&ws, surface, &env, r.env),
            cols,
            rows,
            scrollback,
            restore,
            command,
        };
        let (a, b) = (Arc::downgrade(self), Arc::downgrade(self));
        let (ida, idb) = (surface.to_string(), surface.to_string());
        let started = Instant::now();
        // Held across the insert so an instant exit still finds its terminal.
        let mut terms = self.terms.lock();
        let term = Terminal::spawn(
            spec,
            move |events| {
                if let Some(c) = a.upgrade() {
                    c.on_term_events(&ida, events);
                }
            },
            move |code| {
                if let Some(c) = b.upgrade() {
                    c.on_term_exit(&idb, code, started.elapsed());
                }
            },
        )
        .map_err(|e| RpcError { code: "spawn_failed", message: format!("cannot start {}: {e}", r.name) })?;
        terms.insert(surface.into(), term);
        Ok(())
    }

    fn on_term_events(self: &Arc<Self>, surface: &str, events: Vec<TermEvent>) {
        let mut dirty = false;
        for e in events {
            match e {
                TermEvent::Title(t) => {
                    let mut st = self.state.lock();
                    if let Some(s) = st.surface_mut(surface) {
                        let t = if meaningful_title(&t) { t.trim().to_string() } else { String::new() };
                        dirty |= s.title != t;
                        s.title = t;
                    }
                }
                TermEvent::Cwd(c) => {
                    let mut st = self.state.lock();
                    if let Some(s) = st.surface_mut(surface) {
                        // A shell prompt means whatever agent ran here is no longer in front.
                        dirty |= s.agent.take().is_some() || s.cwd != c;
                        if s.cwd != c {
                            s.git = None;
                            s.cwd = c;
                        }
                    }
                }
                TermEvent::Progress(p) => {
                    if let Some(s) = self.state.lock().surface_mut(surface) {
                        dirty |= s.progress != p;
                        s.progress = p;
                    }
                }
                TermEvent::Notify { title, body } => {
                    let agent = self.state.lock().surface(surface).is_some_and(|s| s.agent.is_some());
                    // The hooks already say this with more context.
                    if !agent {
                        self.notify(surface, &title, "", &body, true);
                    }
                }
                TermEvent::Bell => self.publish("surface.bell", json!({ "surface_id": surface })),
            }
        }
        if dirty {
            self.changed();
        }
    }

    fn on_term_exit(self: &Arc<Self>, surface: &str, code: u32, lived: Duration) {
        if self.closing.load(Ordering::SeqCst) {
            return;
        }
        self.terms.lock().remove(surface);
        self.publish("surface.exited", json!({ "surface_id": surface, "code": code }));
        // A shell that dies at once has something to say; closing it would hide the reason and
        // could respawn forever.
        if lived < Duration::from_secs(2) {
            if let Some(s) = self.state.lock().surface_mut(surface) {
                s.exited = Some(code);
            }
            self.changed();
            return;
        }
        let _ = self.close_surface(surface);
    }

    pub fn set_size_hint(&self, cols: u16, rows: u16) {
        *self.size.lock() = (cols.clamp(20, 500), rows.clamp(5, 200));
    }

    // ---- structure ----

    fn build_surface(&self, n: &NewSurface, inherit: &str) -> Surface {
        let mut s = Surface::new(n.kind);
        s.shell = n.shell.clone();
        s.view = n.view.clone();
        s.loading = n.view.is_some();
        s.url = n.url.clone().unwrap_or_default();
        if n.kind == Kind::Browser && s.url.is_empty() {
            s.url = self.config.read().browser.home.clone();
        }
        if n.kind == Kind::Terminal {
            s.cwd = n
                .cwd
                .clone()
                .filter(|c| !c.is_empty())
                .or_else(|| (!inherit.is_empty()).then(|| inherit.to_string()))
                .filter(|c| std::path::Path::new(c).is_dir())
                .unwrap_or_else(|| config::home().to_string_lossy().into_owned());
        }
        s
    }

    fn start(self: &Arc<Self>, s: &Surface, n: NewSurface) -> Result<(), RpcError> {
        match s.kind {
            Kind::Terminal => {
                let r = self.start_terminal(&s.id, n.command, None);
                if r.is_err() {
                    let _ = self.close_surface(&s.id);
                }
                r
            }
            // The window creates the web view when it sees the surface.
            Kind::Browser => Ok(()),
        }
    }

    pub fn create_workspace(
        self: &Arc<Self>,
        n: NewSurface,
        title: Option<String>,
        description: Option<String>,
        env: BTreeMap<String, String>,
        focus: bool,
    ) -> Result<String, RpcError> {
        let (id, surface) = {
            let mut st = self.state.lock();
            let inherit = st.ws(&st.selected).map(|w| w.cwd()).unwrap_or_default();
            let s = self.build_surface(&n, &inherit);
            let pane = Pane::new(s.clone());
            let mut w = Workspace {
                id: new_id(),
                num: 0,
                custom_title: title.filter(|t| !t.trim().is_empty()),
                description,
                color: None,
                pinned: false,
                env,
                layout: Node::leaf(&pane.id),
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
            let id = w.id.clone();
            let at = st.ws_index(&st.selected).map_or(st.workspaces.len(), |i| i + 1);
            let pinned = st.workspaces.iter().filter(|w| w.pinned).count();
            st.workspaces.insert(at.max(pinned), w);
            if focus || st.selected.is_empty() {
                st.select(&id);
            }
            (id, s)
        };
        self.start(&surface, n)?;
        self.publish("workspace.created", json!({ "workspace_id": id, "surface_id": surface.id }));
        self.changed();
        Ok(id)
    }

    pub fn split(
        self: &Arc<Self>,
        target: &str,
        dir: Dir,
        n: NewSurface,
        focus: bool,
    ) -> Result<String, RpcError> {
        let s = {
            let mut st = self.state.lock();
            let Some(at) = st.find_surface(target) else {
                return fail("not_found", "surface not found");
            };
            let inherit = st.workspaces[at.ws].panes[at.pane].surfaces[at.idx].cwd.clone();
            let inherit =
                if inherit.is_empty() { st.workspaces[at.ws].cwd() } else { inherit };
            let s = self.build_surface(&n, &inherit);
            self.insert_split(&mut st, at, dir, s.clone(), focus);
            s
        };
        self.start(&s, n)?;
        self.publish("surface.created", json!({ "surface_id": s.id }));
        self.changed();
        Ok(s.id)
    }

    /// After a pane opened or closed. Dragging a divider or `resize-pane` stays as set until then.
    fn even_out(&self, w: &mut Workspace) {
        if self.config.read().panes.auto_resize {
            w.equalize();
        }
    }

    fn insert_split(&self, st: &mut State, at: At, dir: Dir, s: Surface, focus: bool) {
        let mut pane = Pane::new(s);
        let keep = pane.surfaces[0].num;
        st.number_pane(&mut pane);
        if keep != 0 {
            pane.surfaces[0].num = keep;
        }
        let w = &mut st.workspaces[at.ws];
        let target = w.panes[at.pane].id.clone();
        w.layout.split(&target, &pane.id, dir, &new_id());
        self.even_out(w);
        let id = pane.id.clone();
        w.panes.push(pane);
        w.zoomed = false;
        if focus {
            w.focus_pane(&id);
        }
    }

    pub fn add_surface(
        self: &Arc<Self>,
        ws: &str,
        pane: &str,
        n: NewSurface,
        focus: bool,
    ) -> Result<String, RpcError> {
        let s = {
            let mut st = self.state.lock();
            let inherit = st.ws(ws).map(|w| w.cwd()).unwrap_or_default();
            let mut s = self.build_surface(&n, &inherit);
            st.number_surface(&mut s);
            let Some(w) = st.ws_mut(ws) else { return fail("not_found", "workspace not found") };
            let Some(p) = w.pane_mut(pane) else { return fail("not_found", "pane not found") };
            let at = p.surfaces.iter().position(|x| x.id == p.selected).map_or(0, |i| i + 1);
            p.surfaces.insert(at, s.clone());
            if focus {
                p.selected = s.id.clone();
                w.focus_pane(pane);
            }
            s
        };
        self.start(&s, n)?;
        self.publish("surface.created", json!({ "surface_id": s.id }));
        self.changed();
        Ok(s.id)
    }

    /// Take a surface out of the tree, removing the pane and workspace it leaves empty.
    pub(crate) fn detach_surface(&self, st: &mut State, id: &str) -> Option<Surface> {
        let at = st.find_surface(id)?;
        let w = &mut st.workspaces[at.ws];
        let p = &mut w.panes[at.pane];
        let s = p.surfaces.remove(at.idx);
        if !p.surfaces.is_empty() {
            if p.selected == id {
                p.selected = p.surfaces[at.idx.min(p.surfaces.len() - 1)].id.clone();
            }
            return Some(s);
        }
        let pane = w.panes.remove(at.pane).id;
        match w.layout.clone().without(&pane) {
            Some(l) => {
                w.layout = l;
                w.zoomed = false;
                if w.focused_pane == pane {
                    let back = w.previous_pane.take();
                    let seen = |p: &String| w.pane(p).is_some_and(|p| !p.minimized);
                    let back = back.filter(seen);
                    let next = back.or_else(|| w.layout.panes().into_iter().find(seen));
                    let next = next.unwrap_or_else(|| w.layout.panes()[0].clone());
                    w.focus_pane(&next);
                    w.previous_pane = None;
                }
                self.even_out(w);
            }
            None => self.drop_workspace(st, at.ws),
        }
        Some(s)
    }

    fn drop_workspace(&self, st: &mut State, i: usize) {
        let w = st.workspaces.remove(i);
        st.history.retain(|h| *h != w.id);
        st.notifications.retain(|n| n.workspace_id != w.id);
        if st.selected == w.id {
            st.selected.clear();
            let next = st
                .workspaces
                .get(i)
                .or_else(|| st.workspaces.last())
                .map(|w| w.id.clone());
            if let Some(n) = next {
                st.select(&n);
            }
        }
    }

    pub fn close_surface(self: &Arc<Self>, id: &str) -> Result<(), RpcError> {
        let gone = {
            let mut st = self.state.lock();
            let gone = self.detach_surface(&mut st, id);
            st.notifications.retain(|n| n.surface_id.as_deref() != Some(id));
            st.mark_focused_read();
            gone
        };
        if gone.is_none() {
            return fail("not_found", "surface not found");
        }
        let term = self.terms.lock().remove(id);
        if let Some(t) = term {
            t.kill();
        }
        self.publish("surface.closed", json!({ "surface_id": id }));
        self.ensure_workspace()?;
        self.changed();
        Ok(())
    }

    pub fn close_workspace(self: &Arc<Self>, id: &str) -> Result<(), RpcError> {
        let ids: Vec<String> = {
            let mut st = self.state.lock();
            let Some(i) = st.ws_index(id) else { return fail("not_found", "workspace not found") };
            let ids = st.workspaces[i].surfaces().map(|s| s.id.clone()).collect();
            self.drop_workspace(&mut st, i);
            ids
        };
        for s in ids {
            let term = self.terms.lock().remove(&s);
            if let Some(t) = term {
                t.kill();
            }
        }
        self.publish("workspace.closed", json!({ "workspace_id": id }));
        self.ensure_workspace()?;
        self.changed();
        Ok(())
    }

    /// The window always has something in it.
    pub fn ensure_workspace(self: &Arc<Self>) -> Result<(), RpcError> {
        if self.closing.load(Ordering::SeqCst) || !self.state.lock().workspaces.is_empty() {
            return Ok(());
        }
        let cwd = Some(config::home().to_string_lossy().into_owned());
        self.create_workspace(NewSurface { cwd, ..Default::default() }, None, None, BTreeMap::new(), true)
            .map(|_| ())
    }

    /// Move a surface into a new split beside `target`.
    pub fn split_off(&self, id: &str, target: &str, dir: Dir, focus: bool) -> Result<(), RpcError> {
        let mut st = self.state.lock();
        let (Some(from), Some(to)) = (st.find_surface(id), st.find_surface(target)) else {
            return fail("not_found", "surface not found");
        };
        let same = from.ws == to.ws && from.pane == to.pane;
        if same && st.workspaces[from.ws].panes[from.pane].surfaces.len() < 2 {
            return fail("invalid_state", "the pane has only this surface");
        }
        let anchor = st.workspaces[to.ws].panes[to.pane].id.clone();
        let Some(s) = self.detach_surface(&mut st, id) else { return fail("not_found", "gone") };
        let Some((ws, pane)) = st.workspaces.iter().enumerate().find_map(|(i, w)| {
            w.panes.iter().position(|p| p.id == anchor).map(|p| (i, p))
        }) else {
            return fail("internal", "target pane is gone");
        };
        self.retag(&mut st, id, ws);
        self.insert_split(&mut st, At { ws, pane, idx: 0 }, dir, s, focus);
        drop(st);
        self.changed();
        Ok(())
    }

    /// Move a surface to a pane, at `index` or the end.
    pub fn move_surface(
        &self,
        id: &str,
        pane: &str,
        index: Option<usize>,
        focus: bool,
    ) -> Result<(), RpcError> {
        let mut st = self.state.lock();
        if !st.workspaces.iter().any(|w| w.pane(pane).is_some()) {
            return fail("not_found", "pane not found");
        }
        let Some(from) = st.find_surface(id) else { return fail("not_found", "surface not found") };
        let p = &mut st.workspaces[from.ws].panes[from.pane];
        if p.id == pane {
            // Going through detach would close a pane that holds only this surface.
            let s = p.surfaces.remove(from.idx);
            let at = index.unwrap_or(usize::MAX).min(p.surfaces.len());
            p.surfaces.insert(at, s);
        } else {
            let Some(s) = self.detach_surface(&mut st, id) else { return fail("not_found", "gone") };
            let i = st.workspaces.iter().position(|w| w.pane(pane).is_some()).unwrap_or(0);
            self.retag(&mut st, id, i);
            let w = &mut st.workspaces[i];
            if let Some(p) = w.pane_mut(pane) {
                let at = index.unwrap_or(usize::MAX).min(p.surfaces.len());
                p.surfaces.insert(at, s);
                p.selected = id.into();
            }
        }
        if focus {
            self.focus_surface_in(&mut st, id);
        }
        drop(st);
        self.changed();
        Ok(())
    }

    /// Notifications follow a surface to its new workspace.
    fn retag(&self, st: &mut State, surface: &str, ws: usize) {
        let id = st.workspaces[ws].id.clone();
        for n in &mut st.notifications {
            if n.surface_id.as_deref() == Some(surface) {
                n.workspace_id = id.clone();
            }
        }
    }

    pub fn focus_surface_in(&self, st: &mut State, id: &str) -> bool {
        let Some(at) = st.find_surface(id) else { return false };
        let w = &mut st.workspaces[at.ws];
        w.panes[at.pane].selected = id.into();
        let (pane, ws) = (w.panes[at.pane].id.clone(), w.id.clone());
        w.focus_pane(&pane);
        st.select(&ws);
        true
    }

    // ---- notifications ----

    pub fn notify(
        &self,
        surface: &str,
        title: &str,
        subtitle: &str,
        body: &str,
        desktop: bool,
    ) -> Option<String> {
        let ws = {
            let st = self.state.lock();
            let at = st.find_surface(surface)?;
            st.workspaces[at.ws].id.clone()
        };
        self.notify_in(&ws, Some(surface.to_string()), title, subtitle, body, desktop)
    }

    pub fn notify_in(
        &self,
        ws: &str,
        surface: Option<String>,
        title: &str,
        subtitle: &str,
        body: &str,
        desktop: bool,
    ) -> Option<String> {
        let mut n = Notification {
            id: new_id(),
            workspace_id: ws.into(),
            surface_id: surface,
            title: title.trim().into(),
            subtitle: subtitle.trim().into(),
            body: body.trim().into(),
            created_at: now_ms(),
            is_read: false,
        };
        let (watching, app) = {
            let mut st = self.state.lock();
            st.ws(ws)?;
            let watching = st.app_focused
                && st.selected == ws
                && (n.surface_id.is_none() || st.focused_surface_id() == n.surface_id);
            n.is_read = watching;
            st.notify(n.clone());
            n.title = st.notifications.last().map(|x| x.title.clone()).unwrap_or(n.title);
            (watching, st.app_focused)
        };
        let c = self.config.read().notifications.clone();
        if desktop && c.desktop && !watching && !(app && c.suppress_when_app_focused) {
            if let Some(h) = self.host() {
                h.toast(&n, c.sound);
            }
        }
        if let Some(s) = &n.surface_id {
            self.emit("flash", json!({ "surface_id": s }));
        }
        self.publish("notification.created", serde_json::to_value(&n).unwrap_or_default());
        self.changed();
        Some(n.id)
    }

    // ---- tidying ----

    /// Minimize panes nobody uses, and bring back the ones that came to life. `secs` is the time
    /// since the last call. Time only counts while the user can see the pane sitting there.
    pub fn tidy(self: &Arc<Self>, secs: f64) {
        let cfg = self.config.read().panes.clone();
        let limit = |n: u32| (n > 0).then_some(n as f64);
        let (empty, finished) = (limit(cfg.minimize_empty_after), limit(cfg.minimize_finished_after));
        let act: HashMap<String, Activity> =
            self.terms.lock().iter().map(|(k, t)| (k.clone(), t.activity())).collect();
        let mut dirty = false;
        {
            let mut st = self.state.lock();
            let unread: Vec<String> = st.notifications.iter().filter(|n| !n.is_read)
                .filter_map(|n| n.surface_id.clone()).collect();
            let (looking, selected) = (st.app_focused, st.selected.clone());
            for w in &mut st.workspaces {
                let counts = looking && w.id == selected && !w.zoomed;
                let focus = w.focused_pane.clone();
                let mut hide = vec![];
                for p in &mut w.panes {
                    let busy = p.surfaces.iter().any(|s| {
                        s.agent.is_some() || s.view.as_ref().is_some_and(|v| !v.done) || act.get(&s.id) == Some(&Activity::Busy)
                    });
                    if busy {
                        p.keep = false;
                        if p.minimized && p.auto_minimized {
                            p.restore();
                            w.uneven = true;
                            dirty = true;
                        }
                    }
                    // The pane waits as long as its slowest tab; None means one is in use.
                    let wait = p.surfaces.iter().try_fold(0f64, |max, s| {
                        let quiet = s.exited.is_none() && s.ports.is_empty()
                            && s.agent.is_none() && !unread.contains(&s.id);
                        let n = match (s.kind, act.get(&s.id)) {
                            _ if !quiet => None,
                            _ if s.view.is_some() => empty.filter(|_| s.view.as_ref().is_some_and(|v| v.done)),
                            (Kind::Browser, _) if matches!(s.url.as_str(), "" | "about:blank") => empty,
                            (Kind::Terminal, Some(Activity::Unused)) => empty,
                            (Kind::Terminal, Some(Activity::Finished)) => finished,
                            _ => None,
                        };
                        n.map(|n| max.max(n))
                    });
                    match wait.filter(|_| !p.minimized && !p.keep && p.id != focus) {
                        None => p.idle = 0.0,
                        Some(n) if counts => {
                            p.idle += secs;
                            if p.idle >= n {
                                hide.push(p.id.clone());
                            }
                        }
                        Some(_) => {}
                    }
                }
                for id in hide {
                    dirty |= w.minimize_pane(&id, true);
                }
            }
        }
        if dirty {
            self.changed();
        }
        self.close_views(|v, st| st.surface(&v.owner).is_none_or(|s| s.agent.is_none()));
    }

    // ---- subagent views ----

    /// Views that match, except one the user is in or brought back.
    pub(crate) fn close_views(self: &Arc<Self>, gone: impl Fn(&AgentView, &State) -> bool) {
        let ids: Vec<String> = {
            let st = self.state.lock();
            st.workspaces.iter().flat_map(|w| w.panes.iter().map(move |p| (w, p)))
                .filter(|(w, p)| !p.keep && !(st.selected == w.id && w.focused_pane == p.id))
                .flat_map(|(_, p)| &p.surfaces)
                .filter(|s| s.view.as_ref().is_some_and(|v| gone(v, &st)))
                .map(|s| s.id.clone()).collect()
        };
        for id in ids {
            let _ = self.close_surface(&id);
        }
    }

    pub(crate) fn subagent_started(self: &Arc<Self>, owner: &str, agent: &str, kind: &str, transcript: &std::path::Path) {
        // Resumed: its view may still be here.
        let again = {
            let mut st = self.state.lock();
            let s = st.workspaces.iter_mut().flat_map(|w| &mut w.panes).flat_map(|p| &mut p.surfaces)
                .find(|s| s.view.as_ref().is_some_and(|v| v.agent_id == agent));
            s.map(|s| {
                s.loading = true;
                s.view.as_mut().map(|v| v.done = false)
            }).is_some()
        };
        if again || !self.starting.lock().insert(agent.into()) {
            return;
        }
        let (core, owner, agent, kind) = (Arc::downgrade(self), owner.to_string(), agent.to_string(), kind.to_string());
        let path = transcript.to_string_lossy().into_owned();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1200));
            let Some(core) = core.upgrade() else { return };
            // One at a time, so each sees where the last one went. Gone means it already finished.
            let mut starting = core.starting.lock();
            if starting.remove(&agent) && !core.closing.load(Ordering::SeqCst) {
                let _ = core.open_view(&owner, &agent, &kind, path);
            }
        });
    }

    fn open_view(self: &Arc<Self>, owner: &str, agent: &str, kind: &str, path: String) -> Result<(), RpcError> {
        const MAX: usize = 3;
        let exe = self.bin_dir.join("cmux.exe").to_string_lossy().into_owned();
        let n = NewSurface {
            shell: Some(config::Shell::Argv(vec![exe, "agent-view".into(), path, kind.into()])),
            view: Some(AgentView { agent_id: agent.into(), owner: owner.into(), done: false }),
            ..Default::default()
        };
        let (ws, zoomed, target, dir, tab) = {
            let st = self.state.lock();
            let Some(at) = st.find_surface(owner) else { return fail("not_found", "surface is gone") };
            let w = &st.workspaces[at.ws];
            let mine = &w.panes[at.pane].id;
            let order = w.visible_layout().panes();
            let seen: Vec<&Pane> = order.iter().filter(|p| *p != mine).filter_map(|p| w.pane(p)).collect();
            let views: Vec<&&Pane> = seen.iter().filter(|p| p.surfaces.iter().all(|s| s.view.is_some())).collect();
            let tab = (views.len() >= MAX)
                .then(|| views.iter().min_by_key(|p| p.surfaces.len()).map(|p| p.id.clone())).flatten();
            // Under what is already beside the chat, so the chat keeps its width.
            let (target, dir) = match views.last().copied().or(seen.last()) {
                Some(p) => (p.selected.clone(), Dir::Down),
                None => (owner.to_string(), Dir::Right),
            };
            (w.id.clone(), w.zoomed, target, dir, tab)
        };
        match tab {
            Some(p) => self.add_surface(&ws, &p, n, false)?,
            None => self.split(&target, dir, n, false)?,
        };
        if zoomed {
            if let Some(w) = self.state.lock().ws_mut(&ws) {
                w.zoomed = true;
            }
            self.changed();
        }
        Ok(())
    }

    /// Mark a view by agent or surface. Returns whether it is done.
    pub(crate) fn view_done(&self, find: impl Fn(&Surface, &AgentView) -> bool, done: Option<bool>) -> Option<bool> {
        let (now, dirty) = {
            let mut st = self.state.lock();
            let s = st.workspaces.iter_mut().flat_map(|w| &mut w.panes).flat_map(|p| &mut p.surfaces)
                .find(|s| s.view.as_ref().is_some_and(|v| find(s, v)))?;
            let v = s.view.as_mut()?;
            let was = v.done;
            v.done = done.unwrap_or(was);
            let now = v.done;
            s.loading = !now;
            (now, was != now)
        };
        if dirty {
            self.changed();
        }
        Some(now)
    }

    pub fn watch_idle_panes(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(1));
            match weak.upgrade() {
                Some(c) if !c.closing.load(Ordering::SeqCst) => c.tidy(1.0),
                _ => return,
            }
        });
    }

    /// One line on the panes around `surface`, for the Claude session in it. Leaves out titles:
    /// programs and web pages choose those, and this text lands in Claude's context.
    pub fn describe_panes(&self, surface: &str) -> String {
        let act: HashMap<String, Activity> =
            self.terms.lock().iter().map(|(k, t)| (k.clone(), t.activity())).collect();
        let st = self.state.lock();
        let Some(at) = st.find_surface(surface) else { return String::new() };
        let mut out = vec![];
        for p in &st.workspaces[at.ws].panes {
            for s in p.surfaces.iter().filter(|s| s.id != surface) {
                let what = match (s.kind, act.get(&s.id)) {
                    (Kind::Browser, _) => {
                        // Scheme and host only.
                        let site: String = s.url.split('/').take(3).collect::<Vec<_>>().join("/");
                        let site: String = site.chars().filter(|c| !c.is_whitespace()).take(80).collect();
                        format!("browser on {}", if site.is_empty() { "a blank page" } else { &site })
                    }
                    _ if s.view.is_some() => "live view of a subagent, managed by cmux".into(),
                    _ if s.agent.is_some() => "another Claude session".into(),
                    (_, Some(Activity::Unused)) => "empty shell, free to use".into(),
                    (_, Some(Activity::Finished)) => "shell, its command has finished".into(),
                    _ => "shell, in use".into(),
                };
                let min = if p.minimized { ", minimized" } else { "" };
                out.push(format!("surface:{} ({what}{min})", s.num));
            }
        }
        if out.is_empty() { "none".into() } else { out.join(", ") }
    }

    // ---- outside facts ----

    /// Keep branches, pull requests and ports fresh. Runs until the app closes.
    pub fn watch_sidebar(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        std::thread::spawn(move || {
            struct Seen {
                branch: String,
                dirty_at: Option<Instant>,
                pr_at: Option<Instant>,
            }
            let mut seen: HashMap<String, Seen> = HashMap::new();
            let mut last_ports = (vec![], vec![]);
            loop {
                std::thread::sleep(Duration::from_millis(1500));
                let Some(core) = weak.upgrade() else { return };
                if core.closing.load(Ordering::SeqCst) {
                    return;
                }
                let cfg = core.config.read().sidebar.clone();
                let surfaces: Vec<(String, String)> = core
                    .state
                    .lock()
                    .workspaces
                    .iter()
                    .flat_map(|w| w.surfaces())
                    .filter(|s| s.kind == Kind::Terminal)
                    .map(|s| (s.id.clone(), s.cwd.clone()))
                    .collect();

                if cfg.show_ports {
                    let pids: HashMap<u32, String> =
                        core.terms.lock().iter().map(|(k, t)| (t.pid, k.clone())).collect();
                    let mut roots: Vec<u32> = pids.keys().copied().collect();
                    let mut open = meta::listeners();
                    roots.sort_unstable();
                    open.sort_unstable();
                    // Finding a listener's ancestors means scanning every process, so only do it
                    // when a listener or a terminal came or went.
                    let now = (roots, open);
                    let same = now == last_ports;
                    let ports =
                        if same { HashMap::new() } else { meta::ports_by_root(&now.0, &now.1) };
                    last_ports = now;
                    let mut changed = false;
                    let mut st = core.state.lock();
                    for (pid, id) in pids.iter().filter(|_| !same) {
                        let p = ports.get(pid).cloned().unwrap_or_default();
                        if let Some(s) = st.surface_mut(id) {
                            changed |= s.ports != p;
                            s.ports = p;
                        }
                    }
                    drop(st);
                    if changed {
                        core.changed();
                    }
                }

                // One lookup per directory, however many surfaces share it.
                let mut dirs: HashMap<&str, Option<GitInfo>> = HashMap::new();
                for (_, cwd) in &surfaces {
                    if cwd.is_empty() || dirs.contains_key(cwd.as_str()) {
                        continue;
                    }
                    let path = PathBuf::from(cwd);
                    let info = meta::git_dir(&path).and_then(|g| meta::branch(&g)).map(|branch| {
                        let old = core.state.lock().workspaces.iter().flat_map(|w| w.surfaces())
                            .find(|s| s.cwd == *cwd).and_then(|s| s.git.clone());
                        let mut info = old.unwrap_or_default();
                        let new = seen.get(cwd).is_none_or(|s| s.branch != branch);
                        if new {
                            info = GitInfo::default();
                            seen.insert(cwd.clone(), Seen {
                                branch: branch.clone(),
                                dirty_at: None,
                                pr_at: None,
                            });
                        }
                        let entry = seen.get_mut(cwd).expect("just inserted");
                        if entry.dirty_at.is_none_or(|t| t.elapsed() > Duration::from_secs(8)) {
                            info.dirty = meta::dirty(&path).unwrap_or(false);
                            entry.dirty_at = Some(Instant::now());
                        }
                        let trunk = ["main", "master", "trunk", "develop"].contains(&branch.as_str());
                        let due = entry.pr_at.is_none_or(|t| t.elapsed() > Duration::from_secs(120));
                        if cfg.show_pull_requests && !trunk && due {
                            info.pr = meta::pull_request(&path);
                            entry.pr_at = Some(Instant::now());
                        }
                        info.branch = branch;
                        info
                    });
                    dirs.insert(cwd, info);
                }
                let mut changed = false;
                let mut st = core.state.lock();
                for (id, cwd) in &surfaces {
                    let info = dirs.get(cwd.as_str()).cloned().flatten();
                    if let Some(s) = st.surface_mut(id).filter(|s| s.cwd == *cwd) {
                        changed |= s.git != info;
                        s.git = info;
                    }
                }
                drop(st);
                seen.retain(|k, _| surfaces.iter().any(|(_, c)| c == k));
                if changed {
                    core.changed();
                }
            }
        });
    }
}
