//! `cmux agent-view <transcript>`: follow one subagent's transcript as readable text.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};

use crate::client::Client;

const DIM: &str = "\x1b[90m";
const BOLD: &str = "\x1b[1m";
const TOOL: &str = "\x1b[36m";
const BAD: &str = "\x1b[31m";
const OFF: &str = "\x1b[0m";
/// Redrawn when the pane changes width; older ones are dropped.
const KEEP: usize = 400;
/// With no news for this long, the agent was probably stopped without a goodbye.
const STALE: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, PartialEq)]
struct Block {
    style: &'static str,
    /// Goes before the first line; the rest are indented to match.
    lead: &'static str,
    text: String,
    gap: bool,
}

/// Transcripts hold whatever tools and pages said, so nothing in them may steer the terminal.
fn clean(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\t', "    ").chars().filter(|c| *c == '\n' || !c.is_control()).collect()
}

fn head(s: &str, max: usize) -> String {
    let s = clean(s);
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    let mut out: Vec<String> = lines.iter().take(max).map(|l| {
        let t: String = l.chars().take(200).collect();
        if t.len() < l.len() { t + "…" } else { t }
    }).collect();
    if lines.len() > max {
        out.push(format!("… {} more lines", lines.len() - max));
    }
    out.join("\n")
}

fn tool_line(name: &str, input: &Value) -> String {
    let key = ["command", "file_path", "path", "pattern", "url", "query", "skill", "description", "prompt"]
        .iter().find_map(|k| input[*k].as_str().filter(|s| !s.is_empty()));
    let what = match key {
        Some(s) => head(s, 3),
        None if input.as_object().is_none_or(|o| o.is_empty()) => String::new(),
        None => head(&input.to_string(), 1),
    };
    format!("{}  {what}", clean(name)).trim_end().to_string()
}

fn result_text(c: &Value) -> String {
    match c {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(|x| match x["type"].as_str() {
            Some("text") => x["text"].as_str().unwrap_or("").to_string(),
            Some(t) => format!("[{t}]"),
            None => String::new(),
        }).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// What one transcript line shows. `first` is true until the task itself has been shown.
fn blocks(line: &Value, first: &mut bool) -> Vec<Block> {
    let mut out = vec![];
    let content = &line["message"]["content"];
    let b = |style, lead, text: String, gap| Block { style, lead, text, gap };
    match line["type"].as_str() {
        Some("user") if line["isMeta"] != true => {
            let said = match content {
                Value::String(s) => Some(s.clone()),
                Value::Array(a) => {
                    for r in a.iter().filter(|x| x["type"] == "tool_result") {
                        let bad = r["is_error"] == true;
                        let t = head(&result_text(&r["content"]), if bad { 6 } else { 3 });
                        if !t.is_empty() {
                            out.push(b(if bad { BAD } else { DIM }, "  ", t, false));
                        }
                    }
                    let t: Vec<&str> = a.iter().filter(|x| x["type"] == "text").filter_map(|x| x["text"].as_str()).collect();
                    (!t.is_empty()).then(|| t.join("\n"))
                }
                _ => None,
            };
            if let Some(s) = said.filter(|s| !s.trim_start().starts_with('<') && !s.trim().is_empty()) {
                out.push(b(DIM, if *first { "Task: " } else { "Message: " }, head(&s, 6), true));
                *first = false;
            }
        }
        Some("assistant") => {
            for x in content.as_array().into_iter().flatten() {
                match x["type"].as_str() {
                    Some("text") => {
                        let t = clean(x["text"].as_str().unwrap_or(""));
                        if !t.trim().is_empty() {
                            out.push(b("", "", t.trim().into(), true));
                        }
                    }
                    Some("thinking") => {
                        let t = x["thinking"].as_str().unwrap_or("");
                        if !t.trim().is_empty() {
                            out.push(b(DIM, "", head(t, 8), true));
                        }
                    }
                    // The report itself, sent as a tool call.
                    Some("tool_use") if x["input"]["message"].is_string() && x["name"] == "SubagentHandback" => {
                        out.push(b("", "", clean(x["input"]["message"].as_str().unwrap_or("")), true));
                    }
                    Some("tool_use") => {
                        out.push(b(TOOL, "› ", tool_line(x["name"].as_str().unwrap_or("?"), &x["input"]), true));
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    out
}

/// Terminal cells, near enough: East Asian and emoji take two.
fn cells(c: char) -> usize {
    match c as u32 {
        0x300..=0x36f | 0x200b..=0x200f | 0xfe00..=0xfe0f => 0,
        0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0xfe30..=0xfe6f
        | 0xff00..=0xff60 | 0x1f300..=0x1faff | 0x20000..=0x3fffd => 2,
        _ => 1,
    }
}
fn width(s: &str) -> usize {
    s.chars().map(cells).sum()
}

/// Break at spaces; only a word longer than the line is cut.
fn wrap(line: &str, max: usize) -> Vec<String> {
    let max = max.max(8);
    let pad: String = line.chars().take_while(|c| *c == ' ').take(max / 2).collect();
    let mut out = vec![];
    let mut cur = pad.clone();
    let mut fresh = true;
    for word in line.split(' ').filter(|w| !w.is_empty()) {
        if !fresh && width(&cur) + 1 + width(word) > max {
            out.push(std::mem::replace(&mut cur, pad.clone()));
            fresh = true;
        }
        if !fresh {
            cur.push(' ');
        }
        for c in word.chars() {
            if width(&cur) + cells(c) > max {
                out.push(std::mem::replace(&mut cur, pad.clone()));
            }
            cur.push(c);
        }
        fresh = false;
    }
    out.push(cur);
    out
}

/// `**bold**`, headings and `code`, the marks that otherwise get in the way of reading.
fn marks(line: &str) -> String {
    let (line, heading) = match line.trim_start_matches('#') {
        r if r.len() < line.len() && r.starts_with(' ') => (r.trim_start(), true),
        _ => (line, false),
    };
    let mut out = String::from(if heading { BOLD } else { "" });
    let toggle = |s: &str, mark: &str, on: &str, off: &str| {
        // An odd one out is just a character.
        if s.matches(mark).count() % 2 == 1 { return s.to_string() }
        s.split(mark).enumerate().map(|(i, p)| if i % 2 == 1 { format!("{on}{p}{off}") } else { p.into() }).collect()
    };
    out += &toggle(&toggle(line, "**", BOLD, "\x1b[22m"), "`", TOOL, "\x1b[39m");
    out + OFF
}

fn draw(b: &Block, cols: usize) -> String {
    let mut out = String::from(if b.gap { "\r\n" } else { "" });
    let indent = if b.lead.trim_end().ends_with(':') { 0 } else { width(b.lead) };
    // One column spare, so a full line never wraps by itself.
    let max = cols.saturating_sub(indent + 1);
    let text = if indent == 0 { format!("{}{}", b.lead, b.text) } else { b.text.clone() };
    let mut first = true;
    for line in text.lines() {
        for l in wrap(line, max) {
            let lead = if indent == 0 { "" } else if first { b.lead } else { &"        "[..indent] };
            let body = if b.style.is_empty() { marks(&l) } else { format!("{l}{OFF}") };
            out += &format!("{}{lead}{body}\r\n", b.style);
            first = false;
        }
    }
    out
}

mod console {
    #[repr(C)]
    #[derive(Default)]
    struct Info { size: [i16; 2], cursor: [i16; 2], attr: u16, window: [i16; 4], max: [i16; 2] }
    extern "system" {
        fn GetStdHandle(n: u32) -> isize;
        fn GetConsoleScreenBufferInfo(h: isize, i: *mut Info) -> i32;
        fn GetConsoleMode(h: isize, m: *mut u32) -> i32;
        fn SetConsoleMode(h: isize, m: u32) -> i32;
    }
    const OUT: u32 = -11i32 as u32;
    pub fn allow_colors() {
        let mut m = 0;
        unsafe {
            let h = GetStdHandle(OUT);
            if GetConsoleMode(h, &mut m) != 0 {
                SetConsoleMode(h, m | 5);
            }
        }
    }
    pub fn cols() -> usize {
        let mut i = Info::default();
        let ok = unsafe { GetConsoleScreenBufferInfo(GetStdHandle(OUT), &mut i) };
        if ok == 0 { 100 } else { (i.window[2] - i.window[0] + 1).max(20) as usize }
    }
}

/// Reads whole lines as they are added.
struct Tail {
    path: PathBuf,
    at: u64,
    part: Vec<u8>,
}
impl Tail {
    fn next(&mut self) -> Vec<Value> {
        let Ok(mut f) = File::open(&self.path) else { return vec![] };
        let mut new = vec![];
        if f.seek(SeekFrom::Start(self.at)).is_err() || f.read_to_end(&mut new).is_err() {
            return vec![];
        }
        self.at += new.len() as u64;
        self.part.extend(new);
        let Some(end) = self.part.iter().rposition(|b| *b == b'\n') else { return vec![] };
        let rest = self.part.split_off(end + 1);
        let whole = std::mem::replace(&mut self.part, rest);
        whole.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice(l).ok()).collect()
    }
}

fn meta(path: &Path) -> Value {
    std::fs::read(path.with_extension("meta.json")).ok()
        .and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

pub fn run(pipe: &str, path: &str, kind: &str) -> ! {
    console::allow_colors();
    let path = PathBuf::from(path);
    let surface = std::env::var("CMUX_SURFACE_ID").unwrap_or_default();
    let mut tail = Tail { path: path.clone(), at: 0, part: vec![] };
    let mut shown: Vec<Block> = vec![];
    let (mut first, mut titled, mut done, mut stale) = (true, false, false, false);
    let mut cols = console::cols();
    let mut asked = Instant::now() - Duration::from_secs(9);
    let mut client = Client::open(pipe).ok();
    let mut out = std::io::stdout();
    let mut news = Instant::now();
    loop {
        let mut add = vec![];
        if !titled {
            let m = meta(&path);
            let name = m["description"].as_str().map(clean).filter(|s| !s.trim().is_empty());
            // The description may land a moment after the transcript.
            if name.is_some() || news.elapsed() > Duration::from_secs(2) {
                titled = true;
                let name = name.unwrap_or_else(|| clean(kind)).replace('\n', " ");
                let _ = write!(out, "\x1b]2;{name}\x07");
                add.push(Block { style: BOLD, lead: "", text: name, gap: false });
                add.push(Block { style: DIM, lead: "", text: format!("Subagent, {}", clean(kind)), gap: false });
            }
        }
        if titled {
            let lines = tail.next();
            if !lines.is_empty() {
                news = Instant::now();
            }
            add.extend(lines.iter().flat_map(|l| blocks(l, &mut first)));
        }
        if asked.elapsed() > Duration::from_millis(700) {
            asked = Instant::now();
            // Counts from the file, so a view opened on an old transcript is not mistaken for live.
            let quiet = std::fs::metadata(&path).and_then(|m| m.modified()).ok()
                .and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|d| d > STALE);
            let mut p = json!({ "surface_id": surface });
            if quiet != stale {
                stale = quiet;
                p["done"] = json!(quiet);
            }
            let reply = client.as_mut().and_then(|c| c.call("agent.view", p).ok());
            if reply.is_none() {
                client = Client::open(pipe).ok();
            }
            let now = reply.map_or(done, |r| r["done"] == true);
            if now != done {
                done = now;
                let text = if done { "Finished. This view closes with your next message." } else { "Working again" };
                add.push(Block { style: DIM, lead: "", text: text.into(), gap: true });
            }
        }
        let c = console::cols();
        if c != cols {
            cols = c;
            let _ = write!(out, "\x1b[2J\x1b[3J\x1b[H");
            for b in &shown {
                let _ = write!(out, "{}", draw(b, cols));
            }
        }
        for b in &add {
            let _ = write!(out, "{}", draw(b, cols));
        }
        let _ = out.flush();
        shown.extend(add);
        let extra = shown.len().saturating_sub(KEEP);
        shown.drain(..extra);
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_lines_become_text() {
        let mut first = true;
        let mut show = |v: Value| blocks(&v, &mut first).into_iter().map(|b| format!("{}{}", b.lead, b.text)).collect::<Vec<_>>();
        assert_eq!(show(json!({ "type": "user", "message": { "content": "Count files" } })), ["Task: Count files"]);
        assert!(show(json!({ "type": "user", "isMeta": true, "message": { "content": "hidden" } })).is_empty());
        assert!(show(json!({ "type": "user", "message": { "content": "<system-reminder>x" } })).is_empty());
        assert!(show(json!({ "type": "api-request-blob", "message": { "content": [{ "type": "text", "text": "x" }] } })).is_empty());
        assert_eq!(show(json!({ "type": "assistant", "message": { "content": [
            { "type": "thinking", "thinking": "" }, { "type": "text", "text": "Looking." },
            { "type": "tool_use", "name": "Bash", "input": { "command": "ls", "description": "List" } }] } })), ["Looking.", "› Bash  ls"]);
        assert_eq!(show(json!({ "type": "user", "message": { "content": [
            { "type": "tool_result", "content": "a\nb\nc\nd\ne" }] } })), ["  a\nb\nc\n… 2 more lines"]);
    }

    #[test]
    fn content_cannot_steer_the_terminal() {
        assert_eq!(clean("a\x1b]2;evil\x07b\u{9b}2Jc\r\nd"), "a]2;evilb2Jc\nd");
    }

    #[test]
    fn wraps_at_words() {
        assert_eq!(wrap("the quick brown fox", 10), ["the quick", "brown fox"]);
        assert_eq!(wrap("  - one two three", 10), ["  - one", "  two", "  three"]);
        assert_eq!(wrap("abcdefghijkl", 8), ["abcdefgh", "ijkl"]);
        assert_eq!(wrap("", 10), [""]);
        assert!(wrap(&"漢".repeat(9), 8).iter().all(|l| width(l) <= 8));
    }

    #[test]
    fn light_markdown() {
        assert_eq!(marks("a **b** `c`"), format!("a {BOLD}b\x1b[22m {TOOL}c\x1b[39m{OFF}"));
        assert_eq!(marks("2 ** 3"), format!("2 ** 3{OFF}"));
        assert_eq!(marks("## Hi"), format!("{BOLD}Hi{OFF}"));
        assert_eq!(marks("#tag"), format!("#tag{OFF}"));
    }

    #[test]
    fn tail_waits_for_whole_lines() {
        let p = std::env::temp_dir().join(format!("cmux-tail-{}.jsonl", std::process::id()));
        std::fs::write(&p, "{\"a\":1}\n{\"a\"").unwrap();
        let mut t = Tail { path: p.clone(), at: 0, part: vec![] };
        assert_eq!(t.next(), [json!({ "a": 1 })]);
        assert!(t.next().is_empty());
        std::fs::OpenOptions::new().append(true).open(&p).unwrap().write_all(b":2}\n").unwrap();
        assert_eq!(t.next(), [json!({ "a": 2 })]);
        std::fs::remove_file(p).unwrap();
    }
}
