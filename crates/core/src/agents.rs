//! What each subagent of a Claude session is doing, read from the transcripts Claude Code writes
//! to `<session>/subagents/agent-<id>.jsonl` with a small `.meta.json` beside each.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value;

use crate::hooks::one_line;
use crate::model::basename;

const STEPS: usize = 6;
/// File times come from a coarser clock than ours and can be this far behind it.
const CLOCK_LAG_MS: u64 = 20;
/// An agent this long silent after its session went idle was stopped without a last word.
const SILENT_MS: u64 = 5 * 60 * 1000;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Subagent {
    pub id: String,
    pub name: String,
    pub kind: String,
    /// running, done or stopped
    pub state: String,
    /// The current action, in words.
    pub now: String,
    /// The latest actions, oldest first.
    pub steps: Vec<String>,
    pub task: String,
    pub result: String,
    pub started: u64,
    pub ended: Option<u64>,
}

#[derive(Default)]
struct Tail {
    path: PathBuf,
    offset: u64,
    modified: u64,
    named: bool,
    a: Subagent,
}

/// The subagents of one Claude session.
#[derive(Default)]
pub struct Tracker {
    dir: PathBuf,
    tails: HashMap<String, Tail>,
}

fn ms(t: std::io::Result<SystemTime>) -> u64 {
    t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

impl Tracker {
    /// Read what is new. `since` is when the user last sent a message: a finished round stays
    /// until then. `idle` says that the main session is not working.
    pub fn poll(&mut self, transcript: &str, since: u64, now: u64, idle: bool) -> Vec<Subagent> {
        let dir = Path::new(transcript).with_extension("").join("subagents");
        if dir != self.dir {
            *self = Tracker { dir, tails: HashMap::new() };
        }
        if self.tails.values().all(|t| t.a.state != "running" && t.modified < since) {
            self.tails.clear();
        }
        for e in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let file = e.file_name().to_string_lossy().into_owned();
            let Some(id) = file.strip_prefix("agent-").and_then(|f| f.strip_suffix(".jsonl")) else { continue };
            // The directory entry lags behind while the file is open, so ask the file.
            let Ok(m) = std::fs::metadata(e.path()) else { continue };
            let modified = ms(m.modified());
            if !self.tails.contains_key(id) {
                if modified + CLOCK_LAG_MS < since {
                    continue;
                }
                let a = Subagent { id: id.into(), state: "running".into(), now: "Starting".into(), started: ms(m.created()), ..Default::default() };
                self.tails.insert(id.into(), Tail { path: e.path(), a, ..Default::default() });
            }
            let t = self.tails.get_mut(id).unwrap();
            t.modified = modified;
            t.read(m.len());
            t.meta();
            if t.a.state == "running" && idle && now.saturating_sub(modified) > SILENT_MS {
                t.a.state = "stopped".into();
            }
            t.a.ended = (t.a.state != "running").then_some(modified);
        }
        // Claude's own helpers have no metadata worth showing.
        let mut out: Vec<Subagent> = self.tails.values().filter(|t| t.named).map(|t| t.a.clone()).collect();
        out.sort_by(|a, b| (a.started, &a.id).cmp(&(b.started, &b.id)));
        out
    }
}

impl Tail {
    fn meta(&mut self) {
        if self.named && self.a.state != "running" {
            return;
        }
        let v: Value = std::fs::read(self.path.with_extension("meta.json")).ok()
            .and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let s = |k: &str| one_line(v[k].as_str().unwrap_or(""), 80);
        let (name, kind) = (s("description"), s("agentType"));
        if !kind.is_empty() || !name.is_empty() {
            self.named = true;
            self.a.name = if name.is_empty() { kind.clone() } else { name };
            self.a.kind = kind;
        }
        if v["finished"] == true && self.a.state == "running" {
            self.a.state = "done".into();
        }
    }

    fn read(&mut self, len: u64) {
        if len <= self.offset {
            return;
        }
        let mut bytes = vec![];
        let ok = std::fs::File::open(&self.path).and_then(|mut f| {
            f.seek(SeekFrom::Start(self.offset))?;
            f.read_to_end(&mut bytes)
        });
        // A line still being written waits for the next round.
        let Some(end) = ok.ok().and_then(|_| bytes.iter().rposition(|b| *b == b'\n')) else { return };
        self.offset += end as u64 + 1;
        for line in bytes[..end].split(|b| *b == b'\n') {
            if let Ok(v) = serde_json::from_slice(line) {
                self.entry(&v);
            }
        }
    }

    fn step(&mut self, s: String) {
        if self.a.steps.last() != Some(&s) {
            self.a.steps.push(s);
        }
        if self.a.steps.len() > STEPS {
            self.a.steps.remove(0);
        }
    }

    fn entry(&mut self, v: &Value) {
        let m = &v["message"];
        let texts = || -> String {
            match &m["content"] {
                Value::String(s) => s.clone(),
                Value::Array(a) => a.iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join(" "),
                _ => String::new(),
            }
        };
        match v["type"].as_str() {
            Some("user") => {
                let t = texts();
                if t.starts_with("[Request interrupted") {
                    self.a.state = "stopped".into();
                    return;
                }
                if self.a.task.is_empty() && v["isMeta"] != true {
                    self.a.task = one_line(&t, 400);
                }
                self.a.state = "running".into();
            }
            Some("assistant") => {
                let text = one_line(&texts(), 600);
                self.a.state = "running".into();
                if !text.is_empty() {
                    if m["stop_reason"] == "end_turn" {
                        self.a.state = "done".into();
                    } else {
                        self.step(one_line(&text, 160));
                    }
                    self.a.result = text;
                }
                for c in m["content"].as_array().into_iter().flatten().filter(|c| c["type"] == "tool_use") {
                    let name = c["name"].as_str().unwrap_or("");
                    // How a background agent hands in its answer.
                    if name == "SubagentHandback" {
                        self.a.result = one_line(c["input"]["message"].as_str().unwrap_or(""), 600);
                        self.a.now = "Handing in the result".into();
                        continue;
                    }
                    self.a.now = describe(name, &c["input"]);
                    self.step(self.a.now.clone());
                }
            }
            _ => {}
        }
    }
}

/// A tool call in plain words.
fn describe(tool: &str, input: &Value) -> String {
    let s = |k: &str| input[k].as_str().map(|s| one_line(s, 90)).filter(|s| !s.is_empty());
    let file = || s("file_path").or_else(|| s("notebook_path")).and_then(|p| basename(&p)).unwrap_or_else(|| "a file".into());
    let quoted = |k: &str| s(k).map_or("…".into(), |q| format!("“{q}”"));
    match tool {
        "Read" => format!("Reading {}", file()),
        "Edit" | "MultiEdit" | "NotebookEdit" => format!("Editing {}", file()),
        "Write" => format!("Writing {}", file()),
        "Grep" => format!("Searching for {}", quoted("pattern")),
        "Glob" => format!("Looking for files {}", s("pattern").unwrap_or_default()),
        "Bash" | "PowerShell" => s("description").unwrap_or_else(|| format!("Running {}", s("command").unwrap_or_default())),
        "WebSearch" => format!("Searching the web for {}", quoted("query")),
        "WebFetch" => {
            let url = s("url").unwrap_or_default();
            format!("Reading {}", url.split('/').nth(2).unwrap_or("a web page"))
        }
        "Agent" | "Task" => format!("Starting a subagent: {}", s("description").unwrap_or_default()),
        t if t.starts_with("mcp__") => {
            let mut p = t[5..].splitn(2, "__");
            let server = p.next().unwrap_or("").replace('_', " ");
            format!("Using {server}: {}", p.next().unwrap_or("").replace('_', " "))
        }
        "" => "Working".into(),
        t => format!("Using {t}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    #[test]
    fn words() {
        let d = |t, i| describe(t, &i);
        assert_eq!(d("Read", json!({"file_path":"C:\\a\\b.rs"})), "Reading b.rs");
        assert_eq!(d("Bash", json!({"command":"npm\n test"})), "Running npm test");
        assert_eq!(d("Bash", json!({"command":"x","description":"List files"})), "List files");
        assert_eq!(d("WebFetch", json!({"url":"https://a.dev/x/y"})), "Reading a.dev");
        assert_eq!(d("mcp__my_db__run_query", json!({})), "Using my db: run query");
        assert_eq!(d("Grep", json!({"pattern":"TODO"})), "Searching for “TODO”");
    }

    #[test]
    fn follows_a_round() {
        let root = std::env::temp_dir().join(format!("manifold-agents-{}", std::process::id()));
        let dir = root.join("s").join("subagents");
        std::fs::create_dir_all(&dir).unwrap();
        let main = root.join("s.jsonl").to_string_lossy().into_owned();
        let file = |n: &str| dir.join(format!("agent-{n}"));
        let add = |n: &str, s: String| {
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(file(n)).unwrap();
            f.write_all(s.as_bytes()).unwrap();
        };
        let line = |v: Value| format!("{v}\n");
        let mut t = Tracker::default();
        let far = 9_000_000_000_000;
        // Left over from before the message: never shown.
        add("a1.jsonl", line(json!({"type":"user","message":{"content":"Count files"}})));
        assert!(t.poll(&main, far, far, false).is_empty());
        // No metadata: one of Claude's helpers.
        assert!(t.poll(&main, 1, 2, false).is_empty());
        std::fs::write(file("a1.meta.json"), r#"{"description":"Count","agentType":"Explore"}"#).unwrap();
        let use_ = line(json!({"type":"assistant","message":{"stop_reason":"tool_use","content":[{"type":"tool_use","name":"Read","input":{"file_path":"/x/é.md"}}]}}));
        let (half, rest) = use_.split_at(use_.len() - 9);
        add("a1.jsonl", half.into());
        let a = &t.poll(&main, 1, 2, false)[0];
        assert_eq!((a.name.as_str(), a.kind.as_str(), a.now.as_str(), a.task.as_str()), ("Count", "Explore", "Starting", "Count files"));
        add("a1.jsonl", rest.into());
        let a = &t.poll(&main, 1, 2, false)[0];
        assert_eq!((a.now.as_str(), a.state.as_str(), a.ended), ("Reading é.md", "running", None));
        // Still running, so a new message does not hide it; long silence in an idle session does.
        assert_eq!(t.poll(&main, far, 2, true).len(), 1);
        assert_eq!(t.poll(&main, 1, far, true)[0].state, "stopped");
        add("a1.jsonl", line(json!({"type":"assistant","message":{"stop_reason":"end_turn","content":[{"type":"text","text":"Seven."}]}})));
        let a = &t.poll(&main, 1, 2, false)[0];
        assert_eq!((a.state.as_str(), a.result.as_str(), a.ended.is_some()), ("done", "Seven.", true));
        assert!(t.poll(&main, far, far, false).is_empty());
        let _ = std::fs::remove_dir_all(root);
    }
}
