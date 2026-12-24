//! Everything the app remembers: workspaces, panes, surfaces and notifications.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::layout::Node;

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string().to_uppercase()
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Terminal,
    Browser,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Agent {
    pub kind: String,
    pub session_id: String,
    pub cwd: String,
    /// running, idle or needsInput
    pub lifecycle: String,
    pub last_message: String,
    /// Where Claude writes this session, and when the user last sent it something.
    #[serde(skip)]
    pub transcript: String,
    #[serde(skip)]
    pub since: u64,
    #[serde(skip)]
    pub subagents: Vec<crate::agents::Subagent>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GitInfo {
    pub branch: String,
    pub dirty: bool,
    pub pr: Option<PullRequest>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PullRequest {
    pub number: u64,
    pub state: String,
    pub url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Surface {
    pub id: String,
    #[serde(default)]
    pub num: u32,
    pub kind: Kind,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub custom_title: Option<String>,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub shell: Option<crate::config::Shell>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub agent: Option<Agent>,
    #[serde(default)]
    pub git: Option<GitInfo>,
    #[serde(default, skip_deserializing)]
    pub ports: Vec<u16>,
    #[serde(default, skip_deserializing)]
    pub progress: Option<f64>,
    #[serde(default, skip_deserializing)]
    pub loading: bool,
    /// The shell ended before the user could see why; keep it on screen.
    #[serde(default, skip_deserializing)]
    pub exited: Option<u32>,
}

impl Surface {
    pub fn new(kind: Kind) -> Surface {
        Surface {
            id: new_id(),
            num: 0,
            kind,
            title: String::new(),
            custom_title: None,
            cwd: String::new(),
            shell: None,
            url: String::new(),
            agent: None,
            git: None,
            ports: vec![],
            progress: None,
            loading: false,
            exited: None,
        }
    }

    pub fn display_title(&self) -> String {
        if let Some(t) = self.custom_title.as_ref().filter(|t| !t.is_empty()) {
            return t.clone();
        }
        if !self.title.is_empty() {
            return self.title.clone();
        }
        match self.kind {
            Kind::Browser if self.url.is_empty() || self.url == "about:blank" => "New tab".into(),
            Kind::Browser => self.url.clone(),
            Kind::Terminal => basename(&self.cwd).unwrap_or_else(|| "Terminal".into()),
        }
    }
}

pub fn basename(path: &str) -> Option<String> {
    let t = path.trim_end_matches(['\\', '/']);
    let b = t.rsplit(['\\', '/']).next()?;
    (!b.is_empty()).then(|| b.to_string())
}

/// Windows shells set the title to their own exe path, which says nothing useful.
pub fn meaningful_title(t: &str) -> bool {
    let l = t.trim().to_ascii_lowercase();
    let l = l.strip_prefix("administrator: ").unwrap_or(&l);
    !(l.is_empty()
        || l == "windows powershell"
        || l == "powershell"
        || l == "command prompt"
        || (l.ends_with(".exe") && l.contains(['\\', '/'])))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pane {
    pub id: String,
    #[serde(default)]
    pub num: u32,
    pub surfaces: Vec<Surface>,
    pub selected: String,
    /// Out of the layout, shown as a button in the title bar. Its programs keep running.
    #[serde(default)]
    pub minimized: bool,
    /// Minimized by the app, so it comes back by itself when it is used again.
    #[serde(default)]
    pub auto_minimized: bool,
    /// The user brought it back; leave it alone until something runs in it.
    #[serde(skip)]
    pub keep: bool,
    /// Seconds in view with nothing happening in it.
    #[serde(skip)]
    pub idle: f64,
}

impl Pane {
    pub fn new(s: Surface) -> Pane {
        Pane {
            id: new_id(),
            num: 0,
            selected: s.id.clone(),
            surfaces: vec![s],
            minimized: false,
            auto_minimized: false,
            keep: false,
            idle: 0.0,
        }
    }
    pub fn minimize(&mut self, auto: bool) {
        self.minimized = true;
        self.auto_minimized = auto;
        self.idle = 0.0;
    }
    pub fn restore(&mut self) {
        self.minimized = false;
        self.auto_minimized = false;
        self.idle = 0.0;
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub value: f64,
    pub label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    pub level: String,
    pub source: Option<String>,
    pub message: String,
    pub at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Workspace {
    pub id: String,
    #[serde(default)]
    pub num: u32,
    #[serde(default)]
    pub custom_title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub layout: Node,
    pub panes: Vec<Pane>,
    pub focused_pane: String,
    #[serde(default)]
    pub previous_pane: Option<String>,
    #[serde(default)]
    pub zoomed: bool,
    /// A pane came back or went away, so sizes need evening out.
    #[serde(skip)]
    pub uneven: bool,
    #[serde(default)]
    pub status: Vec<Status>,
    #[serde(default, skip_deserializing)]
    pub progress: Option<Progress>,
    #[serde(default)]
    pub log: Vec<LogEntry>,
}

impl Workspace {
    pub fn pane(&self, id: &str) -> Option<&Pane> {
        self.panes.iter().find(|p| p.id == id)
    }
    pub fn pane_mut(&mut self, id: &str) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|p| p.id == id)
    }
    pub fn surfaces(&self) -> impl Iterator<Item = &Surface> {
        self.panes.iter().flat_map(|p| &p.surfaces)
    }
    pub fn focused_surface(&self) -> Option<&Surface> {
        let p = self.pane(&self.focused_pane)?;
        p.surfaces.iter().find(|s| s.id == p.selected)
    }
    /// The layout as drawn, without minimized panes. The focused pane is always in it.
    pub fn visible_layout(&self) -> Node {
        let hidden = self.panes.iter().filter(|p| p.minimized && p.id != self.focused_pane);
        hidden.fold(self.layout.clone(), |l, p| l.clone().without(&p.id).unwrap_or(l))
    }
    pub fn equalize(&mut self) {
        let mut seen = self.visible_layout();
        seen.equalize();
        self.layout.adopt_ratios(&seen);
        self.uneven = false;
    }
    /// Focus never rests on something out of sight.
    fn show_focused(&mut self) {
        let id = self.focused_pane.clone();
        if let Some(p) = self.pane_mut(&id).filter(|p| p.minimized) {
            p.restore();
            p.keep = true;
            self.uneven = true;
        }
    }
    pub fn minimize_pane(&mut self, id: &str, auto: bool) -> bool {
        let seen = self.visible_layout().panes();
        let Some(next) = seen.iter().find(|p| *p != id).cloned() else { return false };
        if self.focused_pane == id {
            let back = self.previous_pane.take().filter(|p| p != id && seen.contains(p));
            self.focused_pane = back.unwrap_or(next);
        }
        let Some(p) = self.pane_mut(id) else { return false };
        p.minimize(auto);
        self.zoomed = false;
        self.uneven = true;
        true
    }
    pub fn focus_pane(&mut self, id: &str) {
        if self.focused_pane != id && self.pane(id).is_some() {
            self.previous_pane = Some(std::mem::replace(&mut self.focused_pane, id.into()));
            self.zoomed = false;
        }
        self.show_focused();
    }
    pub fn title(&self) -> String {
        if let Some(t) = self.custom_title.as_ref().filter(|t| !t.is_empty()) {
            return t.clone();
        }
        self.focused_surface().map(|s| s.display_title()).unwrap_or_else(|| "Workspace".into())
    }
    pub fn cwd(&self) -> String {
        self.focused_surface()
            .map(|s| s.cwd.clone())
            .filter(|c| !c.is_empty())
            .or_else(|| self.surfaces().map(|s| s.cwd.clone()).find(|c| !c.is_empty()))
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Notification {
    pub id: String,
    pub workspace_id: String,
    pub surface_id: Option<String>,
    pub title: String,
    pub subtitle: String,
    pub body: String,
    pub created_at: u64,
    pub is_read: bool,
}

#[derive(Default)]
pub struct State {
    pub workspaces: Vec<Workspace>,
    pub selected: String,
    /// Most recent last; used by "last workspace" and when the selected one closes.
    pub history: Vec<String>,
    pub notifications: Vec<Notification>,
    /// Claude sessions that ran here, latest first.
    pub sessions: Vec<crate::sessions::ClaudeSession>,
    pub app_focused: bool,
    nums: [u32; 3],
}

/// Where a surface lives.
#[derive(Clone, Copy, Debug)]
pub struct At {
    pub ws: usize,
    pub pane: usize,
    pub idx: usize,
}

const MAX_NOTIFICATIONS: usize = 200;

impl State {
    pub fn number_workspace(&mut self, w: &mut Workspace) {
        self.nums[0] += 1;
        w.num = self.nums[0];
        for p in &mut w.panes {
            self.number_pane(p);
        }
    }
    pub fn number_pane(&mut self, p: &mut Pane) {
        self.nums[1] += 1;
        p.num = self.nums[1];
        for s in &mut p.surfaces {
            self.number_surface(s);
        }
    }
    pub fn number_surface(&mut self, s: &mut Surface) {
        self.nums[2] += 1;
        s.num = self.nums[2];
    }

    pub fn find_surface(&self, id: &str) -> Option<At> {
        for (ws, w) in self.workspaces.iter().enumerate() {
            for (pane, p) in w.panes.iter().enumerate() {
                if let Some(idx) = p.surfaces.iter().position(|s| s.id == id) {
                    return Some(At { ws, pane, idx });
                }
            }
        }
        None
    }
    pub fn surface(&self, id: &str) -> Option<&Surface> {
        self.find_surface(id).map(|a| &self.workspaces[a.ws].panes[a.pane].surfaces[a.idx])
    }
    pub fn surface_mut(&mut self, id: &str) -> Option<&mut Surface> {
        self.find_surface(id).map(|a| &mut self.workspaces[a.ws].panes[a.pane].surfaces[a.idx])
    }
    pub fn ws_index(&self, id: &str) -> Option<usize> {
        self.workspaces.iter().position(|w| w.id == id)
    }
    pub fn ws(&self, id: &str) -> Option<&Workspace> {
        self.workspaces.iter().find(|w| w.id == id)
    }
    pub fn ws_mut(&mut self, id: &str) -> Option<&mut Workspace> {
        self.workspaces.iter_mut().find(|w| w.id == id)
    }
    pub fn focused_surface_id(&self) -> Option<String> {
        self.ws(&self.selected)?.focused_surface().map(|s| s.id.clone())
    }

    pub fn select(&mut self, id: &str) {
        if self.ws(id).is_none() {
            return;
        }
        self.selected = id.into();
        self.history.retain(|h| h != id);
        self.history.push(id.into());
        self.mark_focused_read();
    }

    /// Looking at a pane reads its notifications.
    pub fn mark_focused_read(&mut self) {
        let Some(s) = self.focused_surface_id() else { return };
        let w = self.selected.clone();
        for n in &mut self.notifications {
            if n.workspace_id == w && n.surface_id.as_ref().is_none_or(|x| *x == s) {
                n.is_read = true;
            }
        }
    }

    pub fn notify(&mut self, mut n: Notification) {
        if n.surface_id.is_some() {
            // Only the newest one per surface stays unread, so badges count panes, not messages.
            for old in &mut self.notifications {
                if old.surface_id == n.surface_id {
                    old.is_read = true;
                }
            }
        }
        if n.title.is_empty() {
            n.title = n
                .surface_id
                .as_deref()
                .and_then(|s| self.surface(s))
                .map(|s| s.display_title())
                .unwrap_or_else(|| "Manifold".into());
        }
        self.notifications.push(n);
        let extra = self.notifications.len().saturating_sub(MAX_NOTIFICATIONS);
        self.notifications.drain(..extra);
    }

    pub fn window_json(&self) -> Value {
        json!({ "id": WINDOW_ID, "ref": "window:1" })
    }

    pub fn ws_json(&self, i: usize) -> Value {
        let w = &self.workspaces[i];
        let latest = self.notifications.iter().rev().find(|n| n.workspace_id == w.id);
        json!({
            "id": w.id, "ref": format!("workspace:{}", w.num), "index": i,
            "title": w.title(), "custom_title": w.custom_title,
            "description": w.description, "color": w.color, "pinned": w.pinned,
            "selected": w.id == self.selected,
            "current_directory": w.cwd(),
            "unread": self.notifications.iter().filter(|n| n.workspace_id == w.id && !n.is_read).count(),
            "latest_notification": latest.map(|n| if n.body.is_empty() { &n.title } else { &n.body }),
            "pane_count": w.panes.len(),
            "surface_count": w.surfaces().count(),
            "progress": w.progress,
        })
    }

    pub fn pane_json(&self, w: &Workspace, i: usize) -> Value {
        let p = &w.panes[i];
        json!({
            "id": p.id, "ref": format!("pane:{}", p.num), "index": i,
            "focused": p.id == w.focused_pane, "minimized": p.minimized,
            "surface_count": p.surfaces.len(),
            "selected_surface_id": p.selected,
            "selected_surface_ref": p.surfaces.iter().find(|s| s.id == p.selected)
                .map(|s| format!("surface:{}", s.num)),
            "surface_ids": p.surfaces.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
        })
    }

    pub fn surface_json(&self, w: &Workspace, p: &Pane, i: usize) -> Value {
        let s = &p.surfaces[i];
        json!({
            "id": s.id, "ref": format!("surface:{}", s.num), "index_in_pane": i,
            "pane_id": p.id, "pane_ref": format!("pane:{}", p.num),
            "type": s.kind, "title": s.display_title(),
            "selected": s.id == p.selected, "selected_in_pane": s.id == p.selected,
            "focused": s.id == p.selected && p.id == w.focused_pane,
            "current_directory": s.cwd, "url": (s.kind == Kind::Browser).then_some(&s.url),
            "ports": s.ports, "git": s.git, "agent": s.agent, "exited": s.exited,
            "subagents": s.agent.as_ref().map(|a| &a.subagents),
        })
    }

    pub fn notification_json(&self, n: &Notification) -> Value {
        let mut v = serde_json::to_value(n).unwrap_or_default();
        v["workspace_ref"] = json!(self.ws(&n.workspace_id).map(|w| format!("workspace:{}", w.num)));
        v["surface_ref"] = json!(n
            .surface_id
            .as_deref()
            .and_then(|s| self.surface(s))
            .map(|s| format!("surface:{}", s.num)));
        v["tab_title"] = json!(self.ws(&n.workspace_id).map(|w| w.title()));
        v
    }

    /// The terminal a Claude session is open in.
    pub fn session_surface(&self, id: &str) -> Option<String> {
        self.workspaces.iter().flat_map(|w| w.surfaces())
            .find(|s| s.agent.as_ref().is_some_and(|a| a.session_id == id)).map(|s| s.id.clone())
    }

    pub fn sessions_json(&self) -> Value {
        let open: std::collections::HashMap<&str, (&str, &str)> = self.workspaces.iter().flat_map(|w| w.surfaces())
            .filter_map(|s| s.agent.as_ref().map(|a| (a.session_id.as_str(), (s.id.as_str(), a.lifecycle.as_str())))).collect();
        self.sessions.iter().map(|s| {
            let o = open.get(s.id.as_str());
            json!({ "id": s.id, "title": s.title, "cwd": s.cwd, "at": s.at,
                "surface_id": o.map(|o| o.0), "lifecycle": o.map(|o| o.1) })
        }).collect()
    }

    /// Everything the interface draws.
    pub fn snapshot(&self) -> Value {
        json!({
            "selected": self.selected,
            "workspaces": self.workspaces.iter().enumerate().map(|(i, w)| {
                let mut v = self.ws_json(i);
                v["layout"] = json!(w.visible_layout());
                v["focused_pane"] = json!(w.focused_pane);
                v["zoomed"] = json!(w.zoomed);
                v["status"] = json!(w.status);
                v["log"] = json!(w.log.last());
                v["panes"] = w.panes.iter().map(|p| json!({
                    "id": p.id, "selected": p.selected, "minimized": p.minimized,
                    "surfaces": p.surfaces.iter().map(|s| json!({
                        "id": s.id, "num": s.num, "kind": s.kind, "title": s.display_title(),
                        "cwd": s.cwd, "url": s.url, "agent": s.agent, "git": s.git,
                        "ports": s.ports, "progress": s.progress, "loading": s.loading,
                        "exited": s.exited,
                        "subagents": s.agent.as_ref().map(|a| &a.subagents),
                        "unread": self.notifications.iter()
                            .any(|n| !n.is_read && n.surface_id.as_deref() == Some(&s.id)),
                    })).collect::<Vec<_>>(),
                })).collect();
                v
            }).collect::<Vec<_>>(),
            "sessions": self.sessions_json(),
            "notifications": self.notifications.iter().rev()
                .map(|n| self.notification_json(n)).collect::<Vec<_>>(),
        })
    }
}

pub const WINDOW_ID: &str = "00000000-0000-4000-8000-000000000001";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert!(!meaningful_title("C:\\Windows\\System32\\cmd.exe"));
        assert!(!meaningful_title("Administrator: Windows PowerShell"));
        assert!(meaningful_title("npm run dev"));
        assert_eq!(basename("C:\\a\\b\\").as_deref(), Some("b"));
        assert_eq!(basename("C:\\").as_deref(), Some("C:"));
    }
}
