//! `%USERPROFILE%\.config\manifold\manifold.json` (JSON with comments), plus the terminal look from a
//! Ghostty config when there is one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub terminal: TerminalConfig,
    pub panes: PanesConfig,
    pub notifications: NotificationConfig,
    pub automation: AutomationConfig,
    pub sidebar: SidebarConfig,
    pub browser: BrowserConfig,
    pub shortcuts: Shortcuts,
    pub commands: Vec<CustomCommand>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TerminalConfig {
    /// powershell, pwsh, cmd, bash, wsl, or a full command line as an array.
    pub shell: Shell,
    pub font_family: String,
    pub font_size: f64,
    /// Line spacing as a multiple of the font's own height.
    pub line_height: f64,
    /// Longest line, in characters, while an agent runs in the terminal. 0 uses the whole pane.
    pub agent_max_columns: u16,
    /// Lift faint text to at least this contrast with its background. 1 leaves colors alone.
    pub minimum_contrast: f64,
    pub scrollback: usize,
    pub copy_on_select: bool,
    pub cursor_style: String,
    pub cursor_blink: bool,
    pub theme: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PanesConfig {
    /// Even out a workspace's panes whenever one opens or closes.
    pub auto_resize: bool,
    /// Seconds before an unused shell or blank browser pane is minimized. 0 never does.
    pub minimize_empty_after: u32,
    /// The same for a terminal whose command has finished.
    pub minimize_finished_after: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Shell {
    Named(String),
    Argv(Vec<String>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NotificationConfig {
    pub desktop: bool,
    pub sound: bool,
    pub suppress_when_app_focused: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AutomationConfig {
    pub claude_code_integration: bool,
    /// Tell Claude sessions that they can open panes, and when that helps.
    pub claude_opens_panes: bool,
    /// List what each subagent is doing at the top of the pane.
    pub show_subagents: bool,
    /// Connect each Claude session to Remote Control: claude.ai/code and the Claude phone app.
    pub phone_access: bool,
    /// Let those sessions send notifications to the phone.
    pub phone_notifications: bool,
    pub resume_agents_on_restore: bool,
    /// "user": any program running as you may connect. "off": no pipe.
    pub socket_control_mode: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SidebarConfig {
    pub width: f64,
    pub show_pull_requests: bool,
    pub show_ports: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BrowserConfig {
    pub home: String,
    pub search: String,
    pub open_links_in_app: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Shortcuts {
    pub bindings: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomCommand {
    pub name: String,
    pub command: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            terminal: Default::default(),
            panes: Default::default(),
            notifications: Default::default(),
            automation: Default::default(),
            sidebar: Default::default(),
            browser: Default::default(),
            shortcuts: Default::default(),
            commands: vec![],
        }
    }
}
impl Default for TerminalConfig {
    fn default() -> Self {
        TerminalConfig {
            shell: Shell::Named("powershell".into()),
            font_family: "Cascadia Mono, Consolas, monospace".into(),
            font_size: 14.0,
            line_height: 1.25,
            agent_max_columns: 100,
            minimum_contrast: 4.5,
            scrollback: 10_000,
            copy_on_select: false,
            cursor_style: "block".into(),
            cursor_blink: false,
            theme: BTreeMap::new(),
        }
    }
}
impl Default for PanesConfig {
    fn default() -> Self {
        PanesConfig { auto_resize: true, minimize_empty_after: 30, minimize_finished_after: 180 }
    }
}
impl Default for NotificationConfig {
    fn default() -> Self {
        NotificationConfig { desktop: true, sound: false, suppress_when_app_focused: false }
    }
}
impl Default for AutomationConfig {
    fn default() -> Self {
        AutomationConfig {
            claude_code_integration: true,
            claude_opens_panes: true,
            show_subagents: true,
            phone_access: true,
            phone_notifications: false,
            resume_agents_on_restore: true,
            socket_control_mode: "user".into(),
        }
    }
}
impl Default for SidebarConfig {
    fn default() -> Self {
        SidebarConfig { width: 240.0, show_pull_requests: true, show_ports: true }
    }
}
impl Default for BrowserConfig {
    fn default() -> Self {
        BrowserConfig {
            home: "about:blank".into(),
            search: "https://www.google.com/search?q=".into(),
            open_links_in_app: true,
        }
    }
}

/// Remove comments and trailing commas, leaving strings alone.
pub fn strip_jsonc(src: &str) -> String {
    let c: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let (mut i, mut in_str) = (0, false);
    while i < c.len() {
        let ch = c[i];
        if in_str {
            out.push(ch);
            if ch == '\\' && i + 1 < c.len() {
                i += 1;
                out.push(c[i]);
            } else if ch == '"' {
                in_str = false;
            }
        } else if ch == '"' {
            in_str = true;
            out.push(ch);
        } else if ch == '/' && c.get(i + 1) == Some(&'/') {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            continue;
        } else if ch == '/' && c.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < c.len() && !(c[i] == '*' && c[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            continue;
        } else if ch == '}' || ch == ']' {
            let end = out.trim_end().len();
            if out[..end].ends_with(',') {
                out.truncate(end - 1);
            }
            out.push(ch);
        } else {
            out.push(ch);
        }
        i += 1;
    }
    out
}

pub fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| "C:\\".into())
}

pub fn config_path() -> PathBuf {
    match std::env::var_os("MANIFOLD_CONFIG_PATH") {
        Some(p) if !p.is_empty() => p.into(),
        _ => home().join(".config").join("manifold").join("manifold.json"),
    }
}

/// The config, and what was wrong with the file if it could not be used.
pub fn load(path: &Path) -> (Config, Option<String>) {
    let mut base = Config::default();
    apply_ghostty(&mut base.terminal, &home().join(".config").join("ghostty"));
    let Ok(text) = std::fs::read_to_string(path) else { return (base, None) };
    let text = strip_jsonc(text.trim_start_matches('\u{feff}'));
    let user: serde_json::Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => return (base, Some(format!("{}: {e}", path.display()))),
    };
    let mut merged = serde_json::to_value(&base).unwrap_or_default();
    merge(&mut merged, user);
    match serde_json::from_value(merged) {
        Ok(c) => (c, None),
        Err(e) => (base, Some(format!("{}: {e}", path.display()))),
    }
}

fn merge(into: &mut serde_json::Value, from: serde_json::Value) {
    match (into, from) {
        (serde_json::Value::Object(a), serde_json::Value::Object(b)) => {
            for (k, v) in b {
                merge(a.entry(k).or_insert(serde_json::Value::Null), v);
            }
        }
        (a, b) => *a = b,
    }
}

const ANSI: [&str; 16] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white", "brightBlack",
    "brightRed", "brightGreen", "brightYellow", "brightBlue", "brightMagenta", "brightCyan",
    "brightWhite",
];

fn apply_ghostty(t: &mut TerminalConfig, dir: &Path) {
    for name in ["config", "config.ghostty"] {
        if let Ok(text) = std::fs::read_to_string(dir.join(name)) {
            apply_ghostty_text(t, &text, Some(dir));
        }
    }
}

fn apply_ghostty_text(t: &mut TerminalConfig, text: &str, dir: Option<&Path>) {
    let color = |v: &str| {
        if v.len() == 6 && v.chars().all(|c| c.is_ascii_hexdigit()) {
            format!("#{v}")
        } else {
            v.to_string()
        }
    };
    let pairs: Vec<(&str, &str)> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim().trim_matches('"')))
        .collect();
    // Colors set directly win over the theme, wherever the theme line is.
    if let (Some(dir), Some((_, name))) = (dir, pairs.iter().rev().find(|(k, _)| *k == "theme")) {
        let name = name.split(',').find_map(|p| p.trim().strip_prefix("dark:")).unwrap_or(name);
        if !name.contains(['/', '\\']) {
            if let Ok(theme) = std::fs::read_to_string(dir.join("themes").join(name)) {
                apply_ghostty_text(t, &theme, None);
            }
        }
    }
    for (k, v) in pairs {
        match k {
            "font-family" if !v.is_empty() => {
                t.font_family = format!("{v}, Cascadia Mono, Consolas, monospace")
            }
            "font-size" => t.font_size = v.parse().unwrap_or(t.font_size),
            "background" | "foreground" => {
                t.theme.insert(k.into(), color(v));
            }
            "cursor-color" => {
                t.theme.insert("cursor".into(), color(v));
            }
            "selection-background" => {
                t.theme.insert("selectionBackground".into(), color(v));
            }
            "cursor-style" if ["block", "bar", "underline"].contains(&v) => {
                t.cursor_style = v.into()
            }
            "palette" => {
                if let Some((n, c)) = v.split_once('=') {
                    if let Some(name) = n.trim().parse::<usize>().ok().and_then(|n| ANSI.get(n)) {
                        t.theme.insert(name.to_string(), color(c.trim()));
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonc() {
        let v: serde_json::Value = serde_json::from_str(&strip_jsonc(
            "{ // c\n \"a\": \"x // y, }\", /* z */ \"b\": [1,2,],\n}",
        ))
        .unwrap();
        assert_eq!(v["a"], "x // y, }");
        assert_eq!(v["b"][1], 2);
    }

    #[test]
    fn ghostty_values() {
        let mut t = TerminalConfig::default();
        apply_ghostty_text(
            &mut t,
            "# hi\nfont-family = JetBrains Mono\nfont-size=15\nbackground = 112233\npalette = 1=#ff0000\n",
            None,
        );
        assert!(t.font_family.starts_with("JetBrains Mono"));
        assert_eq!(t.font_size, 15.0);
        assert_eq!(t.theme["background"], "#112233");
        assert_eq!(t.theme["red"], "#ff0000");
    }

    #[test]
    fn partial_and_broken_files() {
        let dir = std::env::temp_dir().join(format!("manifold-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("manifold.json");
        std::fs::write(&f, "{\"terminal\":{\"fontSize\":20}}").unwrap();
        let (c, e) = load(&f);
        assert!(e.is_none());
        assert_eq!(c.terminal.font_size, 20.0);
        assert_eq!(c.terminal.scrollback, 10_000);
        std::fs::write(&f, "{nope").unwrap();
        assert!(load(&f).1.is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
