//! Saving the window on quit and bringing it back.

use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::core::Core;
use crate::hooks::valid_session_id;
use crate::model::*;

#[derive(Serialize, Deserialize)]
struct Saved {
    version: u32,
    selected: String,
    workspaces: Vec<Workspace>,
}

const HISTORY_LINES: usize = 2000;

/// Replace a file in one step, so a crash leaves the old one.
fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

impl Core {
    pub fn save_session(&self) -> std::io::Result<()> {
        let (json, live) = {
            let st = self.state.lock();
            let live: Vec<String> =
                st.workspaces.iter().flat_map(|w| w.surfaces()).map(|s| s.id.clone()).collect();
            let saved = serde_json::json!({
                "version": 1, "selected": st.selected, "workspaces": st.workspaces,
            });
            (serde_json::to_vec_pretty(&saved)?, live)
        };
        write_atomic(&self.data_dir.join("session.json"), &json)?;
        let dir = self.data_dir.join("scrollback");
        std::fs::create_dir_all(&dir)?;
        let terms: Vec<_> =
            self.terms.lock().iter().map(|(k, t)| (k.clone(), t.clone())).collect();
        for (id, t) in terms {
            write_atomic(&dir.join(format!("{id}.txt")), t.snapshot(HISTORY_LINES).as_bytes())?;
        }
        for f in std::fs::read_dir(&dir)?.flatten() {
            let stem = f.path().file_stem().map(|s| s.to_string_lossy().into_owned());
            if stem.is_some_and(|s| !live.contains(&s)) {
                let _ = std::fs::remove_file(f.path());
            }
        }
        Ok(())
    }

    /// Returns false when there was nothing usable to restore.
    pub fn restore_session(self: &Arc<Self>) -> bool {
        let path = self.data_dir.join("session.json");
        let Ok(text) = std::fs::read_to_string(&path) else { return false };
        let saved: Saved = match serde_json::from_str(&text) {
            Ok(s) => s,
            Err(_) => {
                // Keep it for inspection instead of overwriting it at the next save.
                let _ = std::fs::rename(&path, self.data_dir.join("session.broken.json"));
                return false;
            }
        };
        let resume = {
            let c = self.config.read();
            c.automation.resume_agents_on_restore && c.automation.claude_code_integration
        };
        let mut start = vec![];
        // Their subagents ended with the app.
        let mut old_views = vec![];
        {
            let mut st = self.state.lock();
            for mut w in saved.workspaces.into_iter().filter(consistent) {
                st.number_workspace(&mut w);
                for p in &mut w.panes {
                    for s in &mut p.surfaces {
                        let agent = s.agent.take();
                        if s.view.is_some() {
                            old_views.push(s.id.clone());
                            continue;
                        }
                        if s.kind == Kind::Terminal {
                            let command = agent
                                .filter(|a| resume && a.kind == "claude" && valid_session_id(&a.session_id))
                                .map(|a| format!("claude --resume {}", a.session_id));
                            start.push((s.id.clone(), command));
                        }
                    }
                }
                st.workspaces.push(w);
            }
            for id in old_views {
                self.detach_surface(&mut st, &id);
            }
            let pick = match st.ws(&saved.selected) {
                Some(w) => Some(w.id.clone()),
                None => st.workspaces.first().map(|w| w.id.clone()),
            };
            if let Some(id) = pick {
                st.select(&id);
            }
        }
        for (id, command) in start {
            let old = std::fs::read_to_string(self.data_dir.join("scrollback").join(format!("{id}.txt")));
            if self.start_terminal(&id, command, old.ok()).is_err() {
                if let Some(s) = self.state.lock().surface_mut(&id) {
                    s.exited = Some(1);
                }
            }
        }
        self.changed();
        !self.state.lock().workspaces.is_empty()
    }

    /// Stop every terminal. Call after `save_session`.
    pub fn shutdown(&self) {
        self.closing.store(true, std::sync::atomic::Ordering::SeqCst);
        let terms: Vec<_> = self.terms.lock().drain().map(|(_, t)| t).collect();
        for t in terms {
            t.kill();
        }
    }
}

/// A hand-edited or damaged workspace must not break the ones around it.
fn consistent(w: &Workspace) -> bool {
    let mut a = w.layout.panes();
    let mut b: Vec<String> = w.panes.iter().map(|p| p.id.clone()).collect();
    a.sort();
    b.sort();
    // File names come from surface ids.
    let safe = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    a == b
        && w.pane(&w.focused_pane).is_some()
        && w.panes.iter().all(|p| p.surfaces.iter().any(|s| s.id == p.selected))
        && w.surfaces().all(|s| safe(&s.id))
}
