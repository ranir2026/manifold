//! One terminal: a ConPTY, a server-side screen, and at most one attached renderer.

use std::collections::BTreeMap;
use std::io::Read;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use parking_lot::{Condvar, Mutex};

use crate::pty::{self, Pty};

/// Things a program asked for through escape sequences.
#[derive(Clone, Debug, PartialEq)]
pub enum TermEvent {
    Title(String),
    Cwd(String),
    Notify { title: String, body: String },
    /// OSC 9;4: None clears it.
    Progress(Option<f64>),
    Bell,
}

#[derive(Default)]
struct Hooks {
    events: Vec<TermEvent>,
    replies: Vec<u8>,
    clear_scrollback: bool,
    /// OSC 99 notifications can arrive in chunks.
    kitty: BTreeMap<String, (String, String)>,
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).chars().filter(|c| !c.is_control()).take(2000).collect()
}

/// `file://host/C:/dir` or a plain path.
fn parse_cwd(raw: &str) -> Option<String> {
    let raw = raw.trim().trim_matches('"');
    let path = if let Some(rest) = raw.strip_prefix("file://") {
        let p = &rest[rest.find('/')?..];
        let p = percent_decode(p);
        let b = p.as_bytes();
        // /C:/x is a drive path, /c/x is how Git Bash spells one.
        if b.len() >= 3 && b[2] == b':' {
            p[1..].replace('/', "\\")
        } else if b.len() >= 3 && b[1].is_ascii_alphabetic() && b[2] == b'/' {
            format!("{}:{}", b[1].to_ascii_uppercase() as char, p[2..].replace('/', "\\"))
        } else {
            p
        }
    } else {
        raw.to_string()
    };
    (!path.is_empty()).then_some(path)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&String::from_utf8_lossy(&b[i + 1..i + 3]), 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Hooks {
    fn osc(&mut self, p: &[&[u8]]) {
        let Some(code) = p.first() else { return };
        // A title or body may itself contain semicolons.
        let join = |from: usize| text(&p.get(from..).unwrap_or(&[]).join(&b';'));
        match *code {
            b"7" => self.events.extend(parse_cwd(&join(1)).map(TermEvent::Cwd)),
            b"9" => match p.get(1).copied() {
                Some(b"9") => self.events.extend(parse_cwd(&join(2)).map(TermEvent::Cwd)),
                Some(b"4") => {
                    let num = |i: usize| p.get(i).and_then(|v| text(v).parse::<f64>().ok());
                    let value = match num(2) {
                        Some(1.0) | Some(2.0) | Some(4.0) => {
                            Some((num(3).unwrap_or(0.0) / 100.0).clamp(0.0, 1.0))
                        }
                        Some(3.0) => Some(-1.0),
                        _ => None,
                    };
                    self.events.push(TermEvent::Progress(value));
                }
                // Other ConEmu subcommands are plain small numbers.
                Some(n) if p.len() > 2 && n.iter().all(u8::is_ascii_digit) && n.len() < 3 => {}
                Some(_) => {
                    let body = join(1);
                    if !body.trim().is_empty() {
                        self.events.push(TermEvent::Notify { title: String::new(), body });
                    }
                }
                None => {}
            },
            b"777" if p.get(1).copied() == Some(b"notify") => {
                self.events.push(TermEvent::Notify {
                    title: p.get(2).map(|t| text(t)).unwrap_or_default(),
                    body: join(3),
                });
            }
            b"99" => self.kitty_notify(&text(p.get(1).copied().unwrap_or(b"")), p.get(2..).unwrap_or(&[]).join(&b';')),
            _ => {}
        }
    }

    fn kitty_notify(&mut self, meta: &str, payload: Vec<u8>) {
        let mut id = String::new();
        let (mut done, mut b64, mut kind) = (true, false, "title".to_string());
        for kv in meta.split(':') {
            match kv.split_once('=') {
                Some(("i", v)) => id = v.into(),
                Some(("d", v)) => done = v != "0",
                Some(("e", v)) => b64 = v == "1",
                Some(("p", v)) => kind = v.into(),
                _ => {}
            }
        }
        let payload = if b64 {
            base64::engine::general_purpose::STANDARD.decode(&payload).unwrap_or_default()
        } else {
            payload
        };
        if self.kitty.len() > 32 {
            self.kitty.clear();
        }
        let entry = self.kitty.entry(id.clone()).or_default();
        match kind.as_str() {
            "title" => entry.0.push_str(&text(&payload)),
            "body" => entry.1.push_str(&text(&payload)),
            // Queries, closes and icons are not notifications.
            _ => {
                self.kitty.remove(&id);
                return;
            }
        }
        if done {
            let (title, body) = self.kitty.remove(&id).unwrap_or_default();
            if !title.is_empty() || !body.is_empty() {
                self.events.push(TermEvent::Notify { title, body });
            }
        }
    }
}

impl vt100::Callbacks for Hooks {
    fn audible_bell(&mut self, _: &mut vt100::Screen) {
        self.events.push(TermEvent::Bell);
    }
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.events.push(TermEvent::Title(text(title)));
    }
    fn unhandled_osc(&mut self, _: &mut vt100::Screen, params: &[&[u8]]) {
        self.osc(params);
    }
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        let first = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        match (i1, c, first) {
            (None, 'J', 3) => self.clear_scrollback = true,
            (None, 'c', 0) => self.replies.extend(b"\x1b[?61;6;22c"),
            (None, 'n', 5) => self.replies.extend(b"\x1b[0n"),
            (None, 'n', 6) => {
                let (r, c) = screen.cursor_position();
                self.replies.extend(format!("\x1b[{};{}R", r + 1, c + 1).bytes());
            }
            _ => {}
        }
    }
}

pub type Sink = Box<dyn Fn(&[u8]) + Send>;

struct View {
    parser: vt100::Parser<Hooks>,
    sink: Option<Sink>,
    attach_id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    /// No prompt seen yet, or a shell that never reports one.
    Unknown,
    /// Waiting at an empty prompt; nothing was ever run here.
    Unused,
    /// Waiting at an empty prompt after a command.
    Finished,
    /// Something was typed or is running.
    Busy,
}

/// What xterm sends by itself: focus changes and answers to queries. Not a sign of use.
fn is_report(d: &[u8]) -> bool {
    d == b"\x1b[I"
        || d == b"\x1b[O"
        || (matches!(d, [0x1b, b'[' | b']' | b'P', ..])
            && matches!(d.last(), Some(b'c' | b'R' | b'n' | b'y' | b'\\' | 7)))
}

pub struct Terminal {
    pub pid: u32,
    pub started: Instant,
    pty: Pty,
    activity: Mutex<Activity>,
    ran: AtomicBool,
    view: Mutex<View>,
    unacked: AtomicUsize,
    acked: (Mutex<()>, Condvar),
}

pub struct Spawn {
    pub argv: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
    pub cols: u16,
    pub rows: u16,
    pub scrollback: usize,
    /// Text of the previous session, shown above the new shell.
    pub restore: Option<String>,
    /// Typed into the shell once it is ready.
    pub command: Option<String>,
}

pub struct Replay {
    pub cols: u16,
    pub rows: u16,
    pub data: Vec<u8>,
    pub attach_id: u64,
}

/// Stop reading from the pty when the renderer is this far behind.
const HIGH_WATER: usize = 2 * 1024 * 1024;

fn new_parser(rows: u16, cols: u16, scrollback: usize) -> vt100::Parser<Hooks> {
    vt100::Parser::new_with_callbacks(rows.max(1), cols.max(2), scrollback, Hooks::default())
}

impl Terminal {
    /// `on_events` and `on_exit` run on the reader thread with no terminal lock held.
    pub fn spawn(
        spec: Spawn,
        on_events: impl Fn(Vec<TermEvent>) + Send + 'static,
        on_exit: impl FnOnce(u32) + Send + 'static,
    ) -> std::io::Result<Arc<Terminal>> {
        let (cols, rows) = (spec.cols.max(2), spec.rows.max(1));
        let (pty, mut reader) =
            pty::spawn(&spec.argv, spec.cwd.as_deref().map(Path::new), &spec.env, cols, rows)?;
        let mut parser = new_parser(rows, cols, spec.scrollback);
        if let Some(old) = spec.restore.filter(|t| !t.trim().is_empty()) {
            parser.process(old.trim_end().replace("\r\n", "\n").replace('\n', "\r\n").as_bytes());
            parser.process(b"\x1b[0m\r\n\x1b[2m-- restored --\x1b[0m");
            // The console host starts by clearing the screen, so move all of it to scrollback.
            parser.process("\r\n".repeat(rows as usize).as_bytes());
            parser.process(b"\x1b[H");
            *parser.callbacks_mut() = Hooks::default();
        }
        let term = Arc::new(Terminal {
            pid: pty.pid,
            started: Instant::now(),
            pty,
            activity: Mutex::new(Activity::Unknown),
            ran: AtomicBool::new(false),
            view: Mutex::new(View { parser, sink: None, attach_id: 0 }),
            unacked: AtomicUsize::new(0),
            acked: Default::default(),
        });

        let t = term.clone();
        let scrollback = spec.scrollback;
        let command = Arc::new(Mutex::new(spec.command));
        if command.lock().is_some() {
            // Shells that never report a prompt still get the command.
            let (t, command) = (term.clone(), command.clone());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(4));
                t.type_command(&command);
            });
        }
        std::thread::Builder::new().name("pty-read".into()).spawn(move || {
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let (events, replies) = t.feed(&buf[..n], scrollback);
                if !replies.is_empty() {
                    let _ = t.pty.write(&replies);
                }
                let prompt = events.iter().any(|e| matches!(e, TermEvent::Cwd(_)));
                if prompt {
                    let ran = t.ran.load(Ordering::SeqCst);
                    *t.activity.lock() = if ran { Activity::Finished } else { Activity::Unused };
                }
                if !events.is_empty() {
                    on_events(events);
                }
                if prompt {
                    t.type_command(&command);
                }
                t.wait_for_renderer();
            }
        })?;
        let t = term.clone();
        std::thread::Builder::new().name("pty-wait".into()).spawn(move || {
            let code = t.pty.wait();
            on_exit(code);
        })?;
        Ok(term)
    }

    fn feed(&self, data: &[u8], scrollback: usize) -> (Vec<TermEvent>, Vec<u8>) {
        let mut v = self.view.lock();
        // A parser bug must cost one redraw, not the terminal.
        if catch_unwind(AssertUnwindSafe(|| v.parser.process(data))).is_err() {
            let (rows, cols) = v.parser.screen().size();
            v.parser = new_parser(rows, cols, scrollback);
        }
        if std::mem::take(&mut v.parser.callbacks_mut().clear_scrollback) {
            drop_scrollback(&mut v.parser, scrollback);
        }
        let hooks = v.parser.callbacks_mut();
        let events = std::mem::take(&mut hooks.events);
        let mut replies = std::mem::take(&mut hooks.replies);
        if let Some(sink) = &v.sink {
            // The renderer is a real terminal and answers queries itself.
            replies.clear();
            self.unacked.fetch_add(data.len(), Ordering::SeqCst);
            sink(data);
        }
        (events, replies)
    }

    fn type_command(&self, command: &Mutex<Option<String>>) {
        if let Some(c) = command.lock().take() {
            let _ = self.write(format!("{c}\r").as_bytes());
        }
    }

    fn wait_for_renderer(&self) {
        let mut g = self.acked.0.lock();
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.unacked.load(Ordering::SeqCst) > HIGH_WATER {
            if self.acked.1.wait_until(&mut g, deadline).timed_out() {
                // A renderer that went away must not freeze the program.
                self.unacked.store(0, Ordering::SeqCst);
            }
        }
    }

    pub fn ack(&self, bytes: usize) {
        let _ = self.unacked.try_update(Ordering::SeqCst, Ordering::SeqCst, |v| {
            Some(v.saturating_sub(bytes))
        });
        let _g = self.acked.0.lock();
        self.acked.1.notify_all();
    }

    /// Make `sink` the renderer. The replay and later output have no gap between them.
    pub fn attach(&self, sink: Sink) -> Replay {
        let mut v = self.view.lock();
        let (rows, cols) = v.parser.screen().size();
        let mut data = vec![];
        for line in scrollback_rows(&mut v.parser, true) {
            data.extend(line);
            data.extend(b"\x1b[0m\r\n");
        }
        let s = v.parser.screen();
        if s.alternate_screen() {
            data.extend(b"\x1b[?1049h");
        }
        // The cursor may sit on the last history line; push it out of view before drawing.
        else if !data.is_empty() {
            data.extend("\r\n".repeat(rows as usize - 1).bytes());
        }
        data.extend(s.state_formatted());
        self.unacked.store(0, Ordering::SeqCst);
        v.attach_id += 1;
        v.sink = Some(sink);
        Replay { cols, rows, data, attach_id: v.attach_id }
    }

    pub fn detach(&self, attach_id: u64) {
        let mut v = self.view.lock();
        if v.attach_id == attach_id {
            v.sink = None;
            self.unacked.store(0, Ordering::SeqCst);
        }
    }

    pub fn activity(&self) -> Activity {
        *self.activity.lock()
    }

    pub fn write(&self, data: &[u8]) -> std::io::Result<()> {
        if !is_report(data) {
            if data.contains(&b'\r') || data.contains(&b'\n') {
                self.ran.store(true, Ordering::SeqCst);
            }
            *self.activity.lock() = Activity::Busy;
        }
        self.pty.write(data)
    }

    /// Paste text the way a terminal does, so shells do not run it line by line.
    pub fn paste(&self, s: &str) -> std::io::Result<()> {
        let bracketed = self.view.lock().parser.screen().bracketed_paste();
        let s = s.replace("\r\n", "\r").replace('\n', "\r");
        if bracketed {
            let s = s.replace("\x1b[201~", "");
            self.write(format!("\x1b[200~{s}\x1b[201~").as_bytes())
        } else {
            self.write(s.as_bytes())
        }
    }

    pub fn application_cursor(&self) -> bool {
        self.view.lock().parser.screen().application_cursor()
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let (cols, rows) = (cols.clamp(2, 1000), rows.clamp(1, 1000));
        {
            let mut v = self.view.lock();
            if v.parser.screen().size() == (rows, cols) {
                return;
            }
            v.parser.screen_mut().set_size(rows, cols);
        }
        self.pty.resize(cols, rows);
    }

    pub fn size(&self) -> (u16, u16) {
        let (r, c) = self.view.lock().parser.screen().size();
        (c, r)
    }

    /// Plain text of the screen, optionally with history, optionally only the last `lines`.
    pub fn read_text(&self, scrollback: bool, lines: Option<usize>) -> String {
        let mut v = self.view.lock();
        let mut out: Vec<String> = vec![];
        if scrollback {
            out.extend(
                scrollback_rows(&mut v.parser, false)
                    .into_iter()
                    .map(|l| String::from_utf8_lossy(&l).trim_end().to_string()),
            );
        }
        let cols = v.parser.screen().size().1;
        out.extend(v.parser.screen().rows(0, cols).map(|l| l.trim_end().to_string()));
        while out.last().is_some_and(|l| l.is_empty()) {
            out.pop();
        }
        if let Some(n) = lines {
            out.drain(..out.len().saturating_sub(n));
        }
        out.join("\n")
    }

    /// Colored text for session restore. Full-screen programs restore as nothing.
    pub fn snapshot(&self, max_lines: usize) -> String {
        let mut v = self.view.lock();
        if v.parser.screen().alternate_screen() {
            return String::new();
        }
        let mut rows = scrollback_rows(&mut v.parser, true);
        let s = v.parser.screen();
        rows.extend(s.rows_formatted(0, s.size().1));
        let plain: Vec<String> = s.rows(0, s.size().1).collect();
        for l in plain.iter().rev() {
            if !l.trim().is_empty() {
                break;
            }
            rows.pop();
        }
        rows.drain(..rows.len().saturating_sub(max_lines));
        rows.iter()
            .map(|r| format!("{}\x1b[0m", String::from_utf8_lossy(r)))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn clear_history(&self, scrollback: usize) {
        drop_scrollback(&mut self.view.lock().parser, scrollback);
    }

    pub fn kill(&self) {
        self.pty.kill();
    }
}

fn drop_scrollback(p: &mut vt100::Parser<Hooks>, scrollback: usize) {
    let (rows, cols) = p.screen().size();
    let alt = p.screen().alternate_screen();
    let state = p.screen().state_formatted();
    let hooks = std::mem::take(p.callbacks_mut());
    *p = new_parser(rows, cols, scrollback);
    if alt {
        p.process(b"\x1b[?1049h");
    }
    p.process(&state);
    *p.callbacks_mut() = hooks;
}

fn scrollback_rows(p: &mut vt100::Parser<Hooks>, formatted: bool) -> Vec<Vec<u8>> {
    let (rows, cols) = p.screen().size();
    let s = p.screen_mut();
    s.set_scrollback(usize::MAX);
    let mut left = s.scrollback();
    let mut out = Vec::with_capacity(left);
    while left > 0 {
        s.set_scrollback(left);
        let take = left.min(rows as usize);
        if formatted {
            out.extend(s.rows_formatted(0, cols).take(take));
        } else {
            out.extend(s.rows(0, cols).take(take).map(String::into_bytes));
        }
        left -= take;
    }
    s.set_scrollback(0);
    out
}

/// Bytes for a named key such as `enter`, `ctrl-c`, `shift+tab` or `up`.
pub fn key_bytes(name: &str, app_cursor: bool) -> Option<Vec<u8>> {
    let lower = name.trim().to_ascii_lowercase();
    let mut parts: Vec<&str> = lower.split(['+', '-']).filter(|p| !p.is_empty()).collect();
    let key = if lower.ends_with(['+', '-']) { &lower[lower.len() - 1..] } else { parts.pop()? };
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    for m in parts {
        match m {
            "ctrl" | "control" | "c" => ctrl = true,
            "alt" | "opt" | "option" | "meta" | "m" => alt = true,
            "shift" | "s" => shift = true,
            _ => return None,
        }
    }
    let modifier = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;
    let csi = |c: char| {
        if modifier > 1 {
            format!("\x1b[1;{modifier}{c}")
        } else if app_cursor {
            format!("\x1bO{c}")
        } else {
            format!("\x1b[{c}")
        }
    };
    let tilde = |n: u8| {
        if modifier > 1 { format!("\x1b[{n};{modifier}~") } else { format!("\x1b[{n}~") }
    };
    let named = match key {
        "up" => Some(csi('A')),
        "down" => Some(csi('B')),
        "right" => Some(csi('C')),
        "left" => Some(csi('D')),
        "home" => Some(csi('H')),
        "end" => Some(csi('F')),
        "insert" => Some(tilde(2)),
        "delete" | "del" => Some(tilde(3)),
        "pageup" | "pgup" => Some(tilde(5)),
        "pagedown" | "pgdn" => Some(tilde(6)),
        "f1" => Some("\x1bOP".into()),
        "f2" => Some("\x1bOQ".into()),
        "f3" => Some("\x1bOR".into()),
        "f4" => Some("\x1bOS".into()),
        "f5" => Some(tilde(15)),
        "f6" => Some(tilde(17)),
        "f7" => Some(tilde(18)),
        "f8" => Some(tilde(19)),
        "f9" => Some(tilde(20)),
        "f10" => Some(tilde(21)),
        "f11" => Some(tilde(23)),
        "f12" => Some(tilde(24)),
        "tab" if shift => Some("\x1b[Z".into()),
        // Claude Code reads escape + return as a new line.
        "enter" | "return" if shift => Some("\x1b\r".into()),
        _ => None,
    };
    if let Some(s) = named {
        return Some(s.into_bytes());
    }
    let mut out = vec![];
    if alt {
        out.push(0x1b);
    }
    match key {
        "enter" | "return" => out.push(b'\r'),
        "tab" => out.push(b'\t'),
        "escape" | "esc" => out.push(0x1b),
        "backspace" => out.push(if ctrl { 0x08 } else { 0x7f }),
        "space" => out.push(if ctrl { 0 } else { b' ' }),
        k if k.chars().count() == 1 => {
            let c = k.chars().next()?;
            if ctrl {
                match c {
                    'a'..='z' => out.push(c as u8 - b'a' + 1),
                    '[' | '\\' | ']' | '^' | '_' => out.push(c as u8 - 0x40),
                    _ => return None,
                }
            } else {
                // The original case matters for a plain letter.
                let c = name.trim().chars().last().unwrap_or(c);
                let c = if shift { c.to_ascii_uppercase() } else { c };
                out.extend(c.to_string().bytes());
            }
        }
        _ => return None,
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(s: &str) -> Vec<TermEvent> {
        let mut p = new_parser(10, 40, 100);
        p.process(s.as_bytes());
        std::mem::take(&mut p.callbacks_mut().events)
    }
    fn note(title: &str, body: &str) -> TermEvent {
        TermEvent::Notify { title: title.into(), body: body.into() }
    }

    #[test]
    fn notifications() {
        assert_eq!(events("\x1b]9;hello; world\x07"), [note("", "hello; world")]);
        assert_eq!(events("\x1b]777;notify;T;B;C\x07"), [note("T", "B;C")]);
        assert_eq!(events("\x1b]99;;Hi\x1b\\"), [note("Hi", "")]);
        assert_eq!(
            events("\x1b]99;i=1:d=0;Hi\x1b\\\x1b]99;i=1:p=body;there\x1b\\"),
            [note("Hi", "there")]
        );
        assert_eq!(events("\x1b]99;i=1:p=?;\x1b\\"), []);
    }

    #[test]
    fn osc9_subcommands_are_not_notifications() {
        assert_eq!(events("\x1b]9;4;1;50\x07"), [TermEvent::Progress(Some(0.5))]);
        assert_eq!(events("\x1b]9;4;0;\x07"), [TermEvent::Progress(None)]);
        assert_eq!(events("\x1b]9;9;C:\\a b\x07"), [TermEvent::Cwd("C:\\a b".into())]);
        assert_eq!(events("\x1b]9;1;100\x07"), []);
    }

    #[test]
    fn cwd_forms() {
        assert_eq!(parse_cwd("file://pc/C:/a%20b").as_deref(), Some("C:\\a b"));
        assert_eq!(parse_cwd("file://pc/c/Users/x").as_deref(), Some("C:\\Users\\x"));
        assert_eq!(parse_cwd("file://pc/home/x").as_deref(), Some("/home/x"));
        assert_eq!(parse_cwd("\"C:\\x\"").as_deref(), Some("C:\\x"));
    }

    #[test]
    fn reports_are_not_typing() {
        for r in ["\x1b[I", "\x1b[O", "\x1b[?1;2c", "\x1b[12;40R", "\x1b]10;rgb:0/0/0\x1b\\"] {
            assert!(is_report(r.as_bytes()), "{r:?}");
        }
        for r in ["a", "\r", "\x1b[A", "\x1b", "\x03", "\x1b[200~x\x1b[201~"] {
            assert!(!is_report(r.as_bytes()), "{r:?}");
        }
    }

    #[test]
    fn keys() {
        assert_eq!(key_bytes("enter", false).unwrap(), b"\r");
        assert_eq!(key_bytes("ctrl-c", false).unwrap(), b"\x03");
        assert_eq!(key_bytes("C+c", false).unwrap(), b"\x03");
        assert_eq!(key_bytes("up", true).unwrap(), b"\x1bOA");
        assert_eq!(key_bytes("ctrl+right", false).unwrap(), b"\x1b[1;5C");
        assert_eq!(key_bytes("shift-tab", false).unwrap(), b"\x1b[Z");
        assert_eq!(key_bytes("alt+x", false).unwrap(), b"\x1bx");
        assert_eq!(key_bytes("Y", false).unwrap(), b"Y");
        assert_eq!(key_bytes("-", false).unwrap(), b"-");
        assert!(key_bytes("bogus", false).is_none());
    }

    #[test]
    fn history_reads_in_order_and_clears() {
        let mut p = new_parser(4, 20, 1000);
        for i in 0..25 {
            p.process(format!("line{i}\r\n").as_bytes());
        }
        let rows = scrollback_rows(&mut p, false);
        assert_eq!(rows.len(), 22);
        assert_eq!(rows[0], b"line0");
        assert_eq!(rows[21], b"line21");
        p.process(b"\x1b[3J");
        assert!(p.callbacks().clear_scrollback);
        drop_scrollback(&mut p, 1000);
        assert!(scrollback_rows(&mut p, false).is_empty());
        assert!(p.screen().contents().contains("line24"));
    }
}
