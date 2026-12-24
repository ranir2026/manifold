#![windows_subsystem = "windows"]

mod browser;
mod toast;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use manifold_core::model::{now_ms, Notification};
use manifold_core::{config, server, Core, Host, RpcResult};
use serde_json::{json, Value};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, State, Webview, WebviewUrl, WebviewWindowBuilder};

use browser::Browsers;

pub const MAIN: &str = "main";

struct Window {
    app: AppHandle,
    draw: SyncSender<()>,
    browsers: Arc<Browsers>,
}

impl Host for Window {
    fn changed(&self) {
        // A full queue already means "draw soon".
        let _ = self.draw.try_send(());
    }
    fn emit(&self, event: &str, payload: Value) {
        let _ = self.app.emit_to(MAIN, event, payload);
    }
    fn browser(&self, method: &str, surface: &str, params: &Value) -> RpcResult {
        self.browsers.call(method, surface, params)
    }
    fn toast(&self, n: &Notification, sound: bool) {
        toast::show(&self.app, n, sound);
        if let Some(w) = self.app.get_window(MAIN) {
            let _ = w.request_user_attention(Some(tauri::UserAttentionType::Informational));
        }
    }
    fn focus_window(&self) {
        focus_window(&self.app);
    }
}

pub fn focus_window(app: &AppHandle) {
    if let Some(w) = app.get_window(MAIN) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

type Res<T> = Result<T, String>;

/// Browser panes load arbitrary pages. The capability file already denies them; this is the
/// second lock on the same door.
fn own(w: &Webview) -> Res<()> {
    if w.label() == MAIN { Ok(()) } else { Err("not allowed".into()) }
}

#[tauri::command]
async fn rpc(webview: Webview, core: State<'_, Arc<Core>>, method: String, params: Value) -> Res<Value> {
    own(&webview)?;
    let core = core.inner().clone();
    tauri::async_runtime::spawn_blocking(move || core.call(&method, &params).map_err(|e| e.message))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn snapshot(webview: Webview, core: State<'_, Arc<Core>>) -> Res<Value> {
    own(&webview)?;
    let v = core.state.lock().snapshot();
    Ok(v)
}

#[tauri::command]
fn attach(
    webview: Webview,
    core: State<'_, Arc<Core>>,
    surface: String,
    channel: Channel<InvokeResponseBody>,
) -> Res<Value> {
    own(&webview)?;
    let t = core.term(&surface).ok_or("not running")?;
    let r = t.attach(Box::new(move |b| {
        let _ = channel.send(InvokeResponseBody::Raw(b.to_vec()));
    }));
    Ok(json!({
        "cols": r.cols, "rows": r.rows, "attach_id": r.attach_id,
        "data": base64::engine::general_purpose::STANDARD.encode(r.data),
    }))
}

#[tauri::command]
fn detach(webview: Webview, core: State<'_, Arc<Core>>, surface: String, attach_id: u64) -> Res<()> {
    own(&webview)?;
    if let Some(t) = core.term(&surface) {
        t.detach(attach_id);
    }
    Ok(())
}

#[tauri::command]
fn ack(webview: Webview, core: State<'_, Arc<Core>>, surface: String, bytes: usize) -> Res<()> {
    own(&webview)?;
    if let Some(t) = core.term(&surface) {
        t.ack(bytes);
    }
    Ok(())
}

/// Async so a program that stopped reading its input cannot freeze the window; one writer per
/// terminal keeps keystrokes in order.
#[tauri::command]
fn input(webview: Webview, writers: State<'_, Writers>, core: State<'_, Arc<Core>>, surface: String, data: String) -> Res<()> {
    own(&webview)?;
    let mut map = writers.0.lock();
    let mut data = data.into_bytes();
    if let Some(tx) = map.get(&surface) {
        match tx.send(data) {
            Ok(()) => return Ok(()),
            Err(e) => data = e.0,
        }
    }
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let (c, s) = (core.inner().clone(), surface.clone());
    std::thread::spawn(move || {
        while let Ok(d) = rx.recv() {
            match c.term(&s) {
                Some(t) => drop(t.write(&d)),
                None => return,
            }
        }
    });
    let _ = tx.send(data);
    map.insert(surface, tx);
    Ok(())
}

#[derive(Default)]
struct Writers(parking_lot::Mutex<std::collections::HashMap<String, std::sync::mpsc::Sender<Vec<u8>>>>);

#[tauri::command]
fn resize(webview: Webview, core: State<'_, Arc<Core>>, surface: String, cols: u16, rows: u16) -> Res<()> {
    own(&webview)?;
    if let Some(t) = core.term(&surface) {
        t.resize(cols, rows);
        core.set_size_hint(cols, rows);
    }
    Ok(())
}

#[tauri::command]
fn set_ratio(webview: Webview, core: State<'_, Arc<Core>>, workspace: String, split: String, ratio: f64) -> Res<()> {
    own(&webview)?;
    if let Some(w) = core.state.lock().ws_mut(&workspace) {
        w.layout.set_ratio(&split, ratio);
    }
    core.changed();
    Ok(())
}

#[tauri::command]
async fn place_browsers(webview: Webview, b: State<'_, Arc<Browsers>>, places: Vec<browser::Place>) -> Res<()> {
    own(&webview)?;
    let b = b.inner().clone();
    tauri::async_runtime::spawn_blocking(move || b.place(places)).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn focus_browser(webview: Webview, b: State<'_, Arc<Browsers>>, surface: Option<String>) -> Res<()> {
    own(&webview)?;
    match surface {
        Some(s) => b.focus(&s),
        None => drop(webview.set_focus()),
    }
    Ok(())
}

/// Key combinations the app keeps for itself even while a web page has focus.
#[tauri::command]
fn set_shortcuts(webview: Webview, b: State<'_, Arc<Browsers>>, keys: Vec<String>) -> Res<()> {
    own(&webview)?;
    *b.shortcuts.lock() = keys.into_iter().collect();
    Ok(())
}

#[tauri::command]
fn open_external(webview: Webview, url: String) -> Res<()> {
    own(&webview)?;
    let l = url.to_ascii_lowercase();
    if !(l.starts_with("http://") || l.starts_with("https://")) {
        return Err("only web links can be opened".into());
    }
    shell_open(&url);
    Ok(())
}

#[tauri::command]
fn open_config(webview: Webview) -> Res<()> {
    own(&webview)?;
    let path = config::config_path();
    if !path.exists() {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, include_str!("../default-config.jsonc")).map_err(|e| e.to_string())?;
    }
    std::process::Command::new("notepad.exe").arg(&path).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

fn shell_open(target: &str) {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let t = HSTRING::from(target);
    unsafe { ShellExecuteW(None, w!("open"), &t, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
}

#[tauri::command]
fn quit(webview: Webview, app: AppHandle) -> Res<()> {
    own(&webview)?;
    finish(&app);
    Ok(())
}

fn finish(app: &AppHandle) {
    let core = app.state::<Arc<Core>>().inner().clone();
    if core.closing.load(Ordering::SeqCst) {
        return;
    }
    if let Some(w) = app.get_window(MAIN) {
        save_frame(&w, &core.data_dir);
        let _ = w.hide();
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let _ = core.save_session();
        core.shutdown();
        app.exit(0);
    });
}

fn save_frame(w: &tauri::Window, dir: &Path) {
    let (Ok(max), Ok(min), Ok(p), Ok(s)) = (w.is_maximized(), w.is_minimized(), w.outer_position(), w.inner_size()) else {
        return;
    };
    // A minimized window reports a position far off screen.
    if min {
        return;
    }
    let file = dir.join("window.json");
    let old: Value = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let v = if max && old["w"].is_number() {
        // Keep the size to go back to when it is un-maximized.
        json!({ "x": old["x"], "y": old["y"], "w": old["w"], "h": old["h"], "max": true })
    } else {
        json!({ "x": p.x, "y": p.y, "w": s.width, "h": s.height, "max": max })
    };
    let _ = std::fs::write(file, v.to_string());
}

fn restore_frame(w: &tauri::Window, dir: &Path) {
    let Some(v) = std::fs::read(dir.join("window.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else {
        return;
    };
    let n = |k: &str| v[k].as_i64().unwrap_or(0) as i32;
    let (x, y, wd, ht) = (n("x"), n("y"), n("w"), n("h"));
    // The monitor it was on may be gone; the title bar has to stay reachable.
    let reachable = w.available_monitors().unwrap_or_default().iter().any(|m| {
        let (p, s) = (m.position(), m.size());
        x + wd / 2 >= p.x && x + wd / 2 < p.x + s.width as i32 && y >= p.y - 8 && y < p.y + s.height as i32 - 60
    });
    if reachable && wd >= 300 && ht >= 200 {
        let _ = w.set_size(tauri::PhysicalSize::new(wd as u32, ht as u32));
        let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
    }
    if v["max"] == true {
        let _ = w.maximize();
    }
}

const TOOLS: [&str; 3] = ["mfld.exe", "manifold.exe", "claude.exe"];

/// Put the command line and its claude alias where terminals look first.
fn install_tools(bin: &Path) {
    let Some(src) = std::env::current_exe().ok().map(|e| e.with_file_name("mfld.exe")) else { return };
    let _ = std::fs::create_dir_all(bin);
    let Ok(new) = std::fs::read(&src) else { return };
    for name in TOOLS {
        let to = bin.join(name);
        if std::fs::read(&to).is_ok_and(|old| old == new) {
            continue;
        }
        // A running program cannot be overwritten, but it can be renamed out of the way.
        let old = bin.join(format!("{name}.old"));
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::rename(&to, &old);
        let _ = std::fs::copy(&src, &to);
        let _ = std::fs::remove_file(&old);
    }
    // Commands an earlier version put here.
    for f in std::fs::read_dir(bin).into_iter().flatten().flatten() {
        if !TOOLS.iter().any(|t| f.file_name().eq_ignore_ascii_case(t)) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// The installer can leave a note naming the folder of an earlier version. Its sessions and
/// settings move over once, before anything opens them.
fn adopt(note: &Path, to: &Path) -> std::io::Result<()> {
    let Ok(from) = std::fs::read_to_string(note) else { return Ok(()) };
    let from = Path::new(from.trim());
    if from.is_dir() && !to.exists() {
        std::fs::rename(from, to)?;
    }
    std::fs::remove_file(note)
}

fn tell(text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION};
    unsafe { MessageBoxW(None, &windows::core::HSTRING::from(text), windows::core::w!("Manifold"), MB_ICONINFORMATION) };
}

fn open_path(core: &Arc<Core>, args: &[String], cwd: &str) {
    let Some(p) = args.iter().skip(1).find(|a| !a.starts_with('-')) else { return };
    let p = Path::new(cwd).join(p);
    if p.is_dir() {
        let _ = core.call("workspace.create", &json!({ "cwd": p.to_string_lossy(), "focus": true }));
    }
}

fn set_focused(core: &Core, on: bool) {
    {
        let mut st = core.state.lock();
        if st.app_focused == on {
            return;
        }
        st.app_focused = on;
        if on {
            st.mark_focused_read();
        }
    }
    core.changed();
}

/// Whether one of our windows is the one the user is in, a page inside it included.
fn in_front() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    pid == std::process::id()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // Lets the build script check that Windows is willing to start this file.
    if args.get(1).is_some_and(|a| a == "--version") {
        return;
    }
    // Set together by the tests, so they never touch the real session.
    let test_dir = std::env::var_os("MANIFOLD_DATA_DIR").map(PathBuf::from);
    let isolated = test_dir.is_some();
    let data_dir = test_dir.unwrap_or_else(|| {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(config::home).join("Manifold")
    });
    let note = std::env::current_exe().map(|e| e.with_file_name("move-data-from.txt")).unwrap_or_default();
    if !isolated && adopt(&note, &data_dir).is_err() {
        tell("An earlier Manifold window is still open. Close it, then start Manifold again to bring your sessions over.");
        return;
    }
    let pipe = match std::env::var("MANIFOLD_APP_PIPE") {
        Ok(p) if isolated => p,
        _ => server::default_pipe(),
    };
    let webview_args = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").ok().filter(|_| isolated);
    manifold_core::core::scrub_environment();
    for k in ["MANIFOLD_DATA_DIR", "MANIFOLD_APP_PIPE"] {
        std::env::remove_var(k);
    }

    let (cfg, cfg_error) = config::load(&config::config_path());
    let bin_dir = data_dir.join("bin");
    install_tools(&bin_dir);
    let core = Core::new(data_dir.clone(), bin_dir, pipe, cfg);
    *core.config_error.lock() = cfg_error;

    let mut builder = tauri::Builder::default();
    if !isolated {
        let c = core.clone();
        builder = builder.plugin(tauri_plugin_single_instance::init(move |app, args, cwd| {
            focus_window(app);
            open_path(&c, &args, &cwd);
        }));
    }
    let last_close = AtomicU64::new(0);
    builder
        .manage(core.clone())
        .manage(Writers::default())
        .invoke_handler(tauri::generate_handler![
            rpc, snapshot, attach, detach, ack, input, resize, set_ratio, place_browsers,
            focus_browser, set_shortcuts, open_external, open_config, quit
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            toast::register();
            let browsers = Browsers::new(handle.clone(), core.clone(), data_dir.join("browser"));
            app.manage(browsers.clone());

            let (draw, wake) = sync_channel(1);
            core.set_host(Arc::new(Window { app: handle.clone(), draw, browsers: browsers.clone() }));
            let (c, h, b) = (core.clone(), handle.clone(), browsers);
            std::thread::spawn(move || {
                while wake.recv().is_ok() {
                    // Gather bursts into one frame.
                    std::thread::sleep(Duration::from_millis(12));
                    let _ = wake.try_recv();
                    let snap = c.state.lock().snapshot();
                    let _ = h.emit_to(MAIN, "state", snap);
                    b.sweep();
                }
            });

            if !core.restore_session() {
                core.ensure_workspace().map_err(|e| e.message)?;
            }
            let here = std::env::current_dir().unwrap_or_default();
            open_path(&core, &args, &here.to_string_lossy());
            if core.config.read().automation.socket_control_mode != "off" {
                if let Err(e) = server::serve(core.clone()) {
                    *core.config_error.lock() = Some(format!("The mfld command is unavailable: {e}"));
                }
            }
            core.watch_sidebar();
            core.watch_idle_panes();
            core.watch_subagents();

            // The focus event can get lost while the window opens, so also ask Windows.
            let c = core.clone();
            std::thread::spawn(move || {
                while !c.closing.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_secs(1));
                    set_focused(&c, in_front());
                }
            });

            let c = core.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(30));
                if c.closing.load(Ordering::SeqCst) {
                    return;
                }
                let _ = c.save_session();
            });

            let mut w = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App("index.html".into()))
                .title("Manifold")
                .inner_size(1280.0, 800.0)
                .min_inner_size(560.0, 320.0)
                .decorations(false)
                .shadow(true)
                .enable_clipboard_access()
                .background_color(tauri::window::Color(30, 30, 30, 255))
                .disable_drag_drop_handler()
                .data_directory(data_dir.join("ui"));
            if let Some(a) = &webview_args {
                w = w.additional_browser_args(a);
            }
            w.build()?;
            if let Some(w) = app.get_window(MAIN) {
                restore_frame(&w, &data_dir);
            }
            Ok(())
        })
        .on_window_event(move |w, e| match e {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                // The page may ask first. Closing twice means the page is not answering.
                let now = now_ms();
                if now - last_close.swap(now, Ordering::SeqCst) < 4000 {
                    finish(w.app_handle());
                } else {
                    let _ = w.app_handle().emit_to(MAIN, "close-requested", ());
                }
            }
            tauri::WindowEvent::Focused(on) => {
                set_focused(&w.state::<Arc<Core>>(), *on);
            }
            _ => {}
        })
        .run(tauri::generate_context!())
        .expect("Manifold could not start");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_moves_once() {
        let d = std::env::temp_dir().join(format!("manifold-adopt-{}", std::process::id()));
        let (note, old, new) = (d.join("note.txt"), d.join("old"), d.join("new"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("a"), "x").unwrap();
        adopt(&note, &new).unwrap();
        assert!(!new.exists(), "no note, no move");
        std::fs::write(&note, format!("{}\r\n", old.display())).unwrap();
        // Still in use: nothing changes and the note stays for the next start.
        let held = std::fs::File::open(old.join("a")).unwrap();
        assert!(adopt(&note, &new).is_err());
        assert!(note.exists() && old.join("a").exists());
        drop(held);
        adopt(&note, &new).unwrap();
        assert!(new.join("a").exists() && !old.exists() && !note.exists());
        let _ = std::fs::remove_dir_all(d);
    }
}
