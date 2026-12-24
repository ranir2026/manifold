//! The Claude sessions that ran in Manifold, kept after their terminal closes so they can be reopened.
//! Titles are the ones Claude Code writes into its own transcript as the talk develops.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::core::{fail, Core, NewSurface, RpcResult};
use crate::hooks::{one_line, valid_session_id};
use crate::model::now_ms;

const KEEP: usize = 100;
/// Claude repeats the title all through the file, so the end is enough for a long one.
const TAIL: u64 = 4 << 20;

/// Where a title came from; a better source replaces a worse one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    #[default]
    Prompt,
    Claude,
    /// `/rename` in Claude.
    Renamed,
    /// Renamed in the sidebar.
    User,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClaudeSession {
    pub id: String,
    pub title: String,
    pub from: Source,
    /// Where it was started; `claude --resume` looks there.
    pub cwd: String,
    pub transcript: String,
    pub at: u64,
}

impl ClaudeSession {
    fn retitle(&mut self, from: Source, title: &str) -> bool {
        let title = one_line(title, 80);
        if title.is_empty() || from < self.from || (from == self.from && title == self.title) {
            return false;
        }
        (self.from, self.title) = (from, title);
        true
    }
}

/// Reads the titles a transcript gained since the last look.
#[derive(Default)]
pub struct Titles {
    path: String,
    offset: u64,
}

impl Titles {
    fn poll(&mut self, path: &str) -> Vec<(Source, String)> {
        let mut out = vec![];
        if self.path != path {
            *self = Titles { path: path.into(), offset: 0 };
        }
        let Ok(len) = std::fs::metadata(path).map(|m| m.len()) else { return out };
        if len <= self.offset {
            return out;
        }
        self.offset = self.offset.max(len.saturating_sub(TAIL));
        let mut bytes = vec![];
        let ok = std::fs::File::open(path).and_then(|mut f| {
            f.seek(SeekFrom::Start(self.offset))?;
            f.read_to_end(&mut bytes)
        });
        let Some(end) = ok.ok().and_then(|_| bytes.iter().rposition(|b| *b == b'\n')) else { return out };
        self.offset += end as u64 + 1;
        for line in bytes[..end].split(|b| *b == b'\n') {
            // Title lines are short; the long ones are the talk itself.
            if line.len() > 4096 || !line.windows(6).any(|w| w == b"-title" || w == b"-promp") {
                continue;
            }
            let Ok(v) = serde_json::from_slice::<Value>(line) else { continue };
            let (from, key) = match v["type"].as_str() {
                Some("custom-title") => (Source::Renamed, "customTitle"),
                Some("ai-title") => (Source::Claude, "aiTitle"),
                Some("last-prompt") => (Source::Prompt, "lastPrompt"),
                _ => continue,
            };
            if let Some(t) = v[key].as_str() {
                out.push((from, t.into()));
            }
        }
        out
    }
}

impl Core {
    fn sessions_file(&self) -> std::path::PathBuf {
        self.data_dir.join("claude-sessions.json")
    }

    /// Claude deletes old transcripts, and a session without one cannot be resumed.
    pub fn load_sessions(&self) {
        let list: Vec<ClaudeSession> = std::fs::read(self.sessions_file()).ok()
            .and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        self.state.lock().sessions =
            list.into_iter().filter(|s| valid_session_id(&s.id) && Path::new(&s.transcript).is_file()).collect();
    }

    fn save_sessions(&self) {
        let list = self.state.lock().sessions.clone();
        if let Ok(b) = serde_json::to_vec_pretty(&list) {
            let _ = crate::session::write_atomic(&self.sessions_file(), &b);
        }
    }

    /// `prompt` is what the user just typed; None when a session merely opened.
    pub(crate) fn record_session(&self, id: &str, cwd: &str, transcript: &str, prompt: Option<&str>) {
        if !valid_session_id(id) || transcript.is_empty() || (prompt.is_none() && !Path::new(transcript).is_file()) {
            return;
        }
        {
            let mut st = self.state.lock();
            let i = st.sessions.iter().position(|s| s.id == id).unwrap_or_else(|| {
                st.sessions.push(ClaudeSession { id: id.into(), cwd: cwd.into(), at: now_ms(), ..Default::default() });
                st.sessions.len() - 1
            });
            let s = &mut st.sessions[i];
            s.transcript = transcript.into();
            if let Some(p) = prompt {
                s.at = now_ms();
                // The opening question names it until Claude does; later ones say less.
                if s.title.is_empty() {
                    s.retitle(Source::Prompt, p);
                }
            }
            st.sessions.sort_by_key(|s| std::cmp::Reverse(s.at));
            st.sessions.truncate(KEEP);
        }
        self.save_sessions();
    }

    /// Pick up new titles of the sessions that are open.
    pub fn poll_titles(&self) {
        let open: Vec<(String, String)> = {
            let st = self.state.lock();
            st.sessions.iter().filter(|s| st.session_surface(&s.id).is_some())
                .map(|s| (s.id.clone(), s.transcript.clone())).collect()
        };
        let mut dirty = false;
        let mut titles = self.titles.lock();
        titles.retain(|k, _| open.iter().any(|o| o.0 == *k));
        for (id, path) in open {
            let new = titles.entry(id.clone()).or_default().poll(&path);
            let mut st = self.state.lock();
            let Some(s) = st.sessions.iter_mut().find(|s| s.id == id) else { continue };
            for (from, t) in new {
                if from > Source::Prompt || s.title.is_empty() {
                    dirty |= s.retitle(from, &t);
                }
            }
        }
        drop(titles);
        if dirty {
            self.save_sessions();
            self.changed();
        }
    }

    pub(crate) fn claude_call(self: &Arc<Self>, method: &str, p: &Value) -> RpcResult {
        if method == "claude.list" {
            return Ok(json!({ "sessions": self.state.lock().sessions_json() }));
        }
        let id = p["session_id"].as_str().unwrap_or("").to_string();
        let Some(s) = self.state.lock().sessions.iter().find(|s| s.id == id).cloned() else {
            return fail("not_found", "no such Claude session");
        };
        match method {
            "claude.open" => {
                // Claude takes a moment to report in; a second click must not start it twice. Held to
                // the end, so that click waits for the first.
                let mut opening = self.opening.lock();
                let open = {
                    let st = self.state.lock();
                    opening.retain(|_, (surface, at)| at.elapsed() < Duration::from_secs(20) && st.surface(surface).is_some());
                    st.session_surface(&id).or_else(|| opening.get(&id).map(|o| o.0.clone()))
                };
                if let Some(surface) = open {
                    return self.call("surface.focus", &json!({ "surface_id": surface }));
                }
                if !Path::new(&s.cwd).is_dir() {
                    return fail("not_found", format!("the folder of this session is gone: {}", s.cwd));
                }
                if !Path::new(&s.transcript).is_file() {
                    return fail("not_found", "Claude no longer has this session");
                }
                let n = NewSurface { cwd: Some(s.cwd), command: Some(format!("claude --resume {id}")), ..Default::default() };
                let ws = self.create_workspace(n, None, None, Default::default(), true)?;
                if let Some(x) = self.state.lock().ws(&ws).and_then(|w| w.focused_surface()) {
                    opening.insert(id, (x.id.clone(), Instant::now()));
                }
                return self.call("workspace.current", &json!({}));
            }
            "claude.rename" => {
                let mut st = self.state.lock();
                if let Some(s) = st.sessions.iter_mut().find(|s| s.id == id) {
                    s.retitle(Source::User, p["title"].as_str().unwrap_or(""));
                }
            }
            // Only the list forgets it: the transcript is Claude's.
            "claude.forget" => self.state.lock().sessions.retain(|s| s.id != id),
            _ => return fail("method_not_found", format!("unknown method '{method}'")),
        }
        self.save_sessions();
        self.changed();
        Ok(json!({ "ok": true }))
    }
}
