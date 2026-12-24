//! Browser panes: child WebView2 views over the window, automated through the DevTools protocol.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use manifold_core::core::{fail, NewSurface};
use manifold_core::model::Kind;
use manifold_core::{Core, RpcError, RpcResult};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder};
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Rect, Url, Webview, WebviewUrl};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CallDevToolsProtocolMethodCompletedHandler,
    DevToolsProtocolEventReceivedEventHandler, FocusChangedEventHandler, SourceChangedEventHandler,
};
use windows::core::{HSTRING, PWSTR};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};

const LIB: &str = include_str!("automation.js");

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Place {
    pub surface: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Default)]
struct Page {
    place: Option<Place>,
    loading: bool,
    zoom: f64,
    /// Until then focus changes come from automation, not from the user.
    driven_until: Option<Instant>,
    console: VecDeque<Value>,
    errors: VecDeque<Value>,
}

pub struct Browsers {
    app: AppHandle,
    core: Arc<Core>,
    data_dir: PathBuf,
    pages: Mutex<HashMap<String, Page>>,
    /// One creation at a time, so a surface never gets two views.
    creating: Mutex<()>,
    pub shortcuts: Mutex<HashSet<String>>,
}

fn label(surface: &str) -> String {
    format!("browser-{surface}")
}

fn err(e: impl std::fmt::Display) -> RpcError {
    RpcError { code: "browser_error", message: e.to_string() }
}

/// Take ownership of a string WebView2 allocated.
fn take(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// The app's own origin must never load inside a pane.
fn allowed(url: &Url) -> bool {
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    matches!(url.scheme(), "http" | "https" | "about" | "file" | "data" | "blob")
        && host != "tauri.localhost"
        && host != "ipc.localhost"
}

impl Browsers {
    pub fn new(app: AppHandle, core: Arc<Core>, data_dir: PathBuf) -> Arc<Browsers> {
        Arc::new(Browsers {
            app,
            core,
            data_dir,
            pages: Default::default(),
            creating: Default::default(),
            shortcuts: Default::default(),
        })
    }

    fn view(&self, surface: &str) -> Option<Webview> {
        self.app.get_webview(&label(surface))
    }

    fn update(&self, surface: &str, f: impl FnOnce(&mut manifold_core::model::Surface)) {
        if let Some(s) = self.core.state.lock().surface_mut(surface) {
            f(s);
        }
        self.core.changed();
    }

    fn set_loading(&self, surface: &str, on: bool) {
        if let Some(p) = self.pages.lock().get_mut(surface) {
            p.loading = on;
        }
        self.update(surface, |s| s.loading = on);
    }

    fn ensure(self: &Arc<Self>, surface: &str) -> Result<Webview, RpcError> {
        let _one = self.creating.lock();
        if let Some(v) = self.view(surface) {
            return Ok(v);
        }
        let url = match self.core.state.lock().surface(surface) {
            Some(s) if s.kind == Kind::Browser => s.url.clone(),
            _ => return fail("not_found", "browser is gone"),
        };
        let window = self.app.get_window(crate::MAIN).ok_or_else(|| err("the window is not ready"))?;
        let url = Url::parse(&url).ok().filter(allowed).unwrap_or(Url::parse("about:blank").unwrap());
        self.pages
            .lock()
            .insert(surface.into(), Page { zoom: 1.0, loading: true, ..Default::default() });

        let id = surface.to_string();
        let (b1, b2, b3) = (Arc::downgrade(self), Arc::downgrade(self), Arc::downgrade(self));
        let (i1, i2, i3) = (id.clone(), id.clone(), id.clone());
        let builder = WebviewBuilder::new(label(surface), WebviewUrl::External(url))
            .data_directory(self.data_dir.clone())
            .devtools(true)
            .disable_drag_drop_handler()
            .on_navigation(allowed)
            .on_document_title_changed(move |_, t| {
                if let Some(b) = b1.upgrade() {
                    b.update(&i1, |s| s.title = t.chars().take(300).collect());
                }
            })
            .on_page_load(move |_, p| {
                if let Some(b) = b2.upgrade() {
                    b.set_loading(&i2, p.event() == PageLoadEvent::Started);
                }
            })
            .on_new_window(move |url, _| {
                if let Some(b) = b3.upgrade().filter(|_| allowed(&url)) {
                    // Off the UI thread: creating a view needs that thread to be free.
                    std::thread::spawn({
                        let i3 = i3.clone();
                        move || b.open_beside(&i3, url)
                    });
                }
                NewWindowResponse::Deny
            });
        let v = window
            .add_child(builder, LogicalPosition::new(-20000.0, 0.0), LogicalSize::new(1024.0, 768.0))
            .map_err(err)?;
        self.hook_up(&v, surface);
        let _ = v.hide();
        Ok(v)
    }

    fn open_beside(self: &Arc<Self>, surface: &str, url: Url) {
        let at = {
            let st = self.core.state.lock();
            st.find_surface(surface)
                .map(|a| (st.workspaces[a.ws].id.clone(), st.workspaces[a.ws].panes[a.pane].id.clone()))
        };
        if let Some((ws, pane)) = at {
            let n = NewSurface { kind: Kind::Browser, url: Some(url.into()), ..Default::default() };
            let _ = self.core.add_surface(&ws, &pane, n, true);
        }
    }

    /// Native events Tauri does not surface: address changes, focus, shortcuts and the console.
    fn hook_up(self: &Arc<Self>, v: &Webview, surface: &str) {
        let me = Arc::downgrade(self);
        let id = surface.to_string();
        let _ = v.with_webview(move |w| unsafe {
            let c = w.controller();
            let Ok(core) = c.CoreWebView2() else { return };
            let mut token = 0i64;

            let (b, i) = (me.clone(), id.clone());
            let _ = core.add_SourceChanged(
                &SourceChangedEventHandler::create(Box::new(move |v, _| {
                    if let (Some(b), Some(v)) = (b.upgrade(), v) {
                        let mut p = PWSTR::null();
                        v.Source(&mut p)?;
                        let url = take(p);
                        b.update(&i, |s| s.url = url);
                    }
                    Ok(())
                })),
                &mut token,
            );

            let (b, i) = (me.clone(), id.clone());
            let _ = c.add_GotFocus(
                &FocusChangedEventHandler::create(Box::new(move |_, _| {
                    if let Some(b) = b.upgrade().filter(|b| b.user_is_here(&i)) {
                        let changed = {
                            let mut st = b.core.state.lock();
                            st.focused_surface_id().as_deref() != Some(&i)
                                && b.core.focus_surface_in(&mut st, &i)
                        };
                        if changed {
                            b.core.changed();
                        }
                    }
                    Ok(())
                })),
                &mut token,
            );

            let b = me.clone();
            let _ = c.add_AcceleratorKeyPressed(
                &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, a| {
                    let (Some(b), Some(a)) = (b.upgrade(), a) else { return Ok(()) };
                    let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                    a.KeyEventKind(&mut kind)?;
                    if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                        && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                    {
                        return Ok(());
                    }
                    let mut vk = 0u32;
                    a.VirtualKey(&mut vk)?;
                    let down = |k: u16| GetKeyState(k as i32) < 0;
                    if let Some(combo) =
                        combo(vk, down(VK_CONTROL.0), down(VK_MENU.0), down(VK_SHIFT.0))
                    {
                        if b.shortcuts.lock().contains(&combo) {
                            a.SetHandled(true)?;
                            let _ = b.app.emit_to(crate::MAIN, "shortcut", combo);
                        }
                    }
                    Ok(())
                })),
                &mut token,
            );

            for (event, error) in [("Runtime.consoleAPICalled", false), ("Runtime.exceptionThrown", true)] {
                let Ok(r) = core.GetDevToolsProtocolEventReceiver(&HSTRING::from(event)) else { continue };
                let (b, i) = (me.clone(), id.clone());
                let _ = r.add_DevToolsProtocolEventReceived(
                    &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, a| {
                        let (Some(b), Some(a)) = (b.upgrade(), a) else { return Ok(()) };
                        let mut p = PWSTR::null();
                        a.ParameterObjectAsJson(&mut p)?;
                        let v: Value = serde_json::from_str(&take(p)).unwrap_or_default();
                        b.record(&i, error, &v);
                        Ok(())
                    })),
                    &mut token,
                );
            }
            let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
            let _ = core.CallDevToolsProtocolMethod(&HSTRING::from("Runtime.enable"), &HSTRING::from("{}"), &done);
        });
    }

    fn record(&self, surface: &str, error: bool, v: &Value) {
        let entry = if error {
            let d = &v["exceptionDetails"];
            let text = d["exception"]["description"].as_str().or(d["text"].as_str()).unwrap_or("error");
            json!({ "level": "error", "text": text })
        } else {
            let text = v["args"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| match &a["value"] {
                    Value::Null => a["description"].as_str().unwrap_or("null").to_string(),
                    Value::String(s) => s.clone(),
                    o => o.to_string(),
                })
                .collect::<Vec<_>>()
                .join(" ");
            json!({ "level": v["type"], "text": text.chars().take(4000).collect::<String>() })
        };
        if let Some(p) = self.pages.lock().get_mut(surface) {
            let q = if error { &mut p.errors } else { &mut p.console };
            q.push_back(entry);
            if q.len() > 500 {
                q.pop_front();
            }
        }
    }

    /// Close views whose surface is gone.
    pub fn sweep(&self) {
        let gone: Vec<String> = {
            let st = self.core.state.lock();
            self.pages.lock().keys().filter(|k| st.surface(k).is_none()).cloned().collect()
        };
        for id in gone {
            self.pages.lock().remove(&id);
            if let Some(v) = self.view(&id) {
                let _ = v.close();
            }
        }
    }

    /// Show exactly these panes, in window coordinates; hide the others.
    pub fn place(self: &Arc<Self>, places: Vec<Place>) {
        for p in &places {
            let Ok(v) = self.ensure(&p.surface) else { continue };
            let old = self.pages.lock().get(&p.surface).and_then(|x| x.place.clone());
            if old.as_ref() == Some(p) {
                continue;
            }
            let _ = v.set_bounds(Rect {
                position: LogicalPosition::new(p.x, p.y).into(),
                size: LogicalSize::new(p.w.max(1.0), p.h.max(1.0)).into(),
            });
            if old.is_none() {
                let _ = v.show();
            }
            if let Some(x) = self.pages.lock().get_mut(&p.surface) {
                x.place = Some(p.clone());
            }
        }
        let hide: Vec<String> = self
            .pages
            .lock()
            .iter_mut()
            .filter(|(k, x)| x.place.is_some() && !places.iter().any(|p| p.surface == **k))
            .map(|(k, x)| {
                x.place = None;
                k.clone()
            })
            .collect();
        for id in hide {
            if let Some(v) = self.view(&id) {
                let _ = v.hide();
            }
        }
    }

    pub fn focus(&self, surface: &str) {
        if let Some(v) = self.view(surface) {
            let _ = v.set_focus();
        }
    }

    // ---- automation ----

    fn cdp(&self, v: &Webview, method: &str, params: Value) -> RpcResult {
        let (tx, rx) = channel();
        let (m, p) = (HSTRING::from(method), HSTRING::from(params.to_string()));
        v.with_webview(move |w| unsafe {
            let tx2 = tx.clone();
            let h = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |code, json| {
                let _ = tx.send(match code {
                    Ok(()) => Ok(json),
                    // The details are in the JSON when there is any.
                    Err(e) => Err(if json.is_empty() { e.message() } else { json }),
                });
                Ok(())
            }));
            let r = w.controller().CoreWebView2().and_then(|c| c.CallDevToolsProtocolMethod(&m, &p, &h));
            if let Err(e) = r {
                let _ = tx2.send(Err(e.message()));
            }
        })
        .map_err(err)?;
        match rx.recv_timeout(Duration::from_secs(20)) {
            Ok(Ok(s)) => Ok(serde_json::from_str(&s).unwrap_or_default()),
            Ok(Err(e)) => fail("browser_error", format!("{method}: {e}")),
            Err(RecvTimeoutError::Timeout) => fail("timeout", format!("the page did not answer {method}")),
            Err(_) => fail("browser_error", "the page was closed"),
        }
    }

    fn eval(&self, v: &Webview, expression: String) -> RpcResult {
        let r = self.cdp(v, "Runtime.evaluate", json!({
            "expression": expression, "returnByValue": true, "awaitPromise": true, "userGesture": true,
        }))?;
        let x = &r["exceptionDetails"];
        if x.is_object() {
            let m = x["exception"]["description"].as_str().or(x["text"].as_str()).unwrap_or("script failed");
            return fail("script_error", m.lines().next().unwrap_or(m).trim_start_matches("Error: "));
        }
        Ok(match &r["result"] {
            o if !o["value"].is_null() => o["value"].clone(),
            o if o["type"] == "undefined" || o["subtype"] == "null" => Value::Null,
            // Values JSON cannot carry, such as NaN or a function.
            o => o["unserializableValue"].as_str().or(o["description"].as_str()).map_or(Value::Null, |s| json!(s)),
        })
    }

    /// Call one function of automation.js.
    fn js(&self, v: &Webview, func: &str, args: Value) -> RpcResult {
        self.eval(v, format!("(() => {{ {LIB}\n return manifold.{func}(...{args}); }})()"))
    }

    fn user_is_here(&self, surface: &str) -> bool {
        self.pages.lock().get(surface).is_some_and(|p| {
            p.place.is_some() && p.driven_until.is_none_or(|t| Instant::now() > t)
        })
    }

    fn driven(&self, surface: &str, ms: u64) {
        if let Some(p) = self.pages.lock().get_mut(surface) {
            p.driven_until = Some(Instant::now() + Duration::from_millis(ms));
        }
    }

    /// Hidden views neither paint nor take input, so park them off screen while working.
    fn awake<T>(&self, v: &Webview, surface: &str, f: impl FnOnce() -> Result<T, RpcError>) -> Result<T, RpcError> {
        let hidden = self.pages.lock().get(surface).is_none_or(|p| p.place.is_none());
        if hidden {
            let _ = v.set_bounds(Rect {
                position: LogicalPosition::new(-20000.0, 0.0).into(),
                size: LogicalSize::new(1024.0, 768.0).into(),
            });
            let _ = v.show();
        }
        self.driven(surface, 25_000);
        let r = f();
        self.driven(surface, 300);
        // It may have been brought on screen in the meantime.
        if hidden && self.pages.lock().get(surface).is_none_or(|p| p.place.is_none()) {
            let _ = v.hide();
        }
        r
    }

    fn mouse(&self, v: &Webview, kind: &str, x: f64, y: f64, clicks: u32) -> Result<(), RpcError> {
        let pressed = kind != "mouseMoved";
        self.cdp(v, "Input.dispatchMouseEvent", json!({
            "type": kind, "x": x, "y": y, "clickCount": clicks,
            "button": if pressed { "left" } else { "none" },
            "buttons": (kind == "mousePressed") as u8,
        }))
        .map(|_| ())
    }

    pub fn call(self: &Arc<Self>, method: &str, surface: &str, p: &Value) -> RpcResult {
        let v = self.ensure(surface)?;
        let verb = method.trim_start_matches("browser.");
        let s = |k: &str| p[k].as_str().unwrap_or("").to_string();
        let ok = || Ok(json!({ "ok": true }));
        match verb {
            "navigate" => {
                let url = Url::parse(&s("url")).map_err(|e| err(format!("bad URL: {e}")))?;
                if !allowed(&url) {
                    return fail("invalid_params", "that address cannot be opened here");
                }
                self.set_loading(surface, true);
                v.navigate(url.clone()).map_err(err)?;
                Ok(json!({ "url": url.as_str() }))
            }
            "back" | "forward" | "reload" => {
                let w = match verb {
                    "back" => "history.back()",
                    "forward" => "history.forward()",
                    _ => {
                        self.set_loading(surface, true);
                        v.reload().map_err(err)?;
                        return ok();
                    }
                };
                self.eval(&v, format!("void {w}"))?;
                ok()
            }
            "snapshot" => {
                let t = self.js(&v, "snapshot", json!([p["interactive"].as_bool().unwrap_or(false)]))?;
                Ok(json!({ "snapshot": t }))
            }
            "eval" => {
                let r = self.eval(&v, s("script"))?;
                Ok(json!({ "value": r }))
            }
            "get" => match s("property").as_str() {
                "url" => Ok(json!({ "value": self.eval(&v, "location.href".into())? })),
                "title" => Ok(json!({ "value": self.eval(&v, "document.title".into())? })),
                what => Ok(json!({ "value": self.js(&v, "get", json!([what, s("selector"), s("attr")]))? })),
            },
            "is" => Ok(json!({ "value": self.js(&v, "is", json!([s("property"), s("selector")]))? })),
            "click" | "dblclick" | "hover" => self.awake(&v, surface, || {
                let at = self.js(&v, "point", json!([s("selector")]))?;
                let (x, y) = (at["x"].as_f64().unwrap_or(0.0), at["y"].as_f64().unwrap_or(0.0));
                self.mouse(&v, "mouseMoved", x, y, 0)?;
                let times = match verb {
                    "click" => 1,
                    "dblclick" => 2,
                    _ => 0,
                };
                for n in 1..=times {
                    self.mouse(&v, "mousePressed", x, y, n)?;
                    self.mouse(&v, "mouseReleased", x, y, n)?;
                }
                ok()
            }),
            "focus" | "scroll_into_view" | "select" => {
                self.js(&v, verb, json!([s("selector"), s("value")]))?;
                ok()
            }
            "check" | "uncheck" => {
                let on = verb == "check";
                if self.js(&v, "is", json!(["checked", s("selector")]))? != json!(on) {
                    self.call("browser.click", surface, p)?;
                    if self.js(&v, "is", json!(["checked", s("selector")]))? != json!(on) {
                        return fail("browser_error", "clicking it did not change it");
                    }
                }
                ok()
            }
            "fill" => self.awake(&v, surface, || {
                self.js(&v, "clear", json!([s("selector")]))?;
                if !s("text").is_empty() {
                    self.cdp(&v, "Input.insertText", json!({ "text": s("text") }))?;
                }
                self.js(&v, "changed", json!([s("selector")]))?;
                ok()
            }),
            "type" => self.awake(&v, surface, || {
                self.cdp(&v, "Input.insertText", json!({ "text": s("text") }))?;
                ok()
            }),
            "press" => self.awake(&v, surface, || {
                let k = Key::parse(&s("key")).ok_or_else(|| err(format!("unknown key '{}'", s("key"))))?;
                self.cdp(&v, "Input.dispatchKeyEvent", k.event(true))?;
                self.cdp(&v, "Input.dispatchKeyEvent", k.event(false))?;
                ok()
            }),
            "scroll" => {
                let dy = p["dy"].as_f64().or(p["dx"].is_null().then_some(500.0)).unwrap_or(0.0);
                self.eval(&v, format!("window.scrollBy({}, {dy})", p["dx"].as_f64().unwrap_or(0.0)))?;
                ok()
            }
            "wait" => self.wait(&v, surface, p),
            "screenshot" => self.awake(&v, surface, || {
                let r = self.cdp(&v, "Page.captureScreenshot", json!({ "format": "png" }))?;
                Ok(json!({ "png_base64": r["data"] }))
            }),
            "console" | "errors" => {
                let mut g = self.pages.lock();
                let page = g.get_mut(surface).ok_or_else(|| err("the page was closed"))?;
                let q = if verb == "errors" { &mut page.errors } else { &mut page.console };
                let all: Vec<Value> = q.iter().cloned().collect();
                if p["clear"] == true {
                    q.clear();
                }
                Ok(json!({ "entries": all }))
            }
            "devtools" => {
                v.open_devtools();
                ok()
            }
            "zoom" => {
                let mut g = self.pages.lock();
                let page = g.get_mut(surface).ok_or_else(|| err("the page was closed"))?;
                let z = match p["zoom"].as_f64().map(|n| n.to_string()).unwrap_or(s("zoom")).as_str() {
                    "in" => page.zoom * 1.1,
                    "out" => page.zoom / 1.1,
                    "reset" => 1.0,
                    n => n.parse().map_err(|_| err("zoom is in, out, reset or a number"))?,
                };
                page.zoom = z.clamp(0.25, 5.0);
                let z = page.zoom;
                drop(g);
                v.set_zoom(z).map_err(err)?;
                Ok(json!({ "zoom": z }))
            }
            _ => fail("method_not_found", format!("unknown method '{method}'")),
        }
    }

    fn wait(&self, v: &Webview, surface: &str, p: &Value) -> RpcResult {
        let limit = Duration::from_millis(p["timeout_ms"].as_u64().unwrap_or(10_000).min(600_000));
        let end = Instant::now() + limit;
        let load = p["load"] == true;
        let nothing = ["selector", "text", "url_contains", "function"].iter().all(|k| p[*k].is_null());
        if nothing && !load {
            return fail("invalid_params", "nothing to wait for");
        }
        loop {
            // A page in the middle of navigating may refuse to answer; that is just "not yet".
            let loading = self.pages.lock().get(surface).is_some_and(|x| x.loading);
            let ready = !(load && loading)
                && match self.js(v, "ready", json!([p])) {
                    Ok(r) => r == true,
                    Err(e) if e.code == "script_error" && !p["function"].is_null() => return Err(e),
                    Err(_) => false,
                };
            if ready {
                return Ok(json!({ "ok": true }));
            }
            if Instant::now() > end {
                return fail("timeout", format!("still waiting after {} ms", limit.as_millis()));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// The spelling the page uses for a shortcut: `ctrl+shift+n`.
fn combo(vk: u32, ctrl: bool, alt: bool, shift: bool) -> Option<String> {
    let key = match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_ascii_lowercase().to_string(),
        0x09 => "tab".into(),
        0x0D => "enter".into(),
        0x1B => "escape".into(),
        0x21 => "pageup".into(),
        0x22 => "pagedown".into(),
        0x25 => "arrowleft".into(),
        0x26 => "arrowup".into(),
        0x27 => "arrowright".into(),
        0x28 => "arrowdown".into(),
        0x70..=0x7B => format!("f{}", vk - 0x6F),
        0xBB => "=".into(),
        0xBC => ",".into(),
        0xBD => "-".into(),
        0xDB => "[".into(),
        0xDD => "]".into(),
        _ => return None,
    };
    let mut out = String::new();
    for (on, name) in [(ctrl, "ctrl+"), (alt, "alt+"), (shift, "shift+")] {
        if on {
            out.push_str(name);
        }
    }
    Some(out + &key)
}

struct Key {
    key: String,
    code: String,
    vk: u32,
    text: Option<String>,
    modifiers: u32,
}

impl Key {
    fn parse(s: &str) -> Option<Key> {
        let mut parts: Vec<&str> = s.split('+').collect();
        let name = if s.ends_with('+') { "+" } else { parts.pop()? };
        let mut modifiers = 0;
        for m in parts.iter().filter(|m| !m.is_empty()) {
            modifiers |= match m.to_ascii_lowercase().as_str() {
                "alt" => 1,
                "control" | "ctrl" => 2,
                "meta" | "cmd" => 4,
                "shift" => 8,
                _ => return None,
            };
        }
        let named = |key: &str, vk: u32, text: Option<&str>| Key {
            key: key.into(),
            code: key.into(),
            vk,
            text: text.map(String::from),
            modifiers,
        };
        Some(match name.to_ascii_lowercase().as_str() {
            "enter" | "return" => named("Enter", 13, Some("\r")),
            "tab" => named("Tab", 9, None),
            "escape" | "esc" => named("Escape", 27, None),
            "backspace" => named("Backspace", 8, None),
            "delete" => named("Delete", 46, None),
            "arrowup" | "up" => named("ArrowUp", 38, None),
            "arrowdown" | "down" => named("ArrowDown", 40, None),
            "arrowleft" | "left" => named("ArrowLeft", 37, None),
            "arrowright" | "right" => named("ArrowRight", 39, None),
            "home" => named("Home", 36, None),
            "end" => named("End", 35, None),
            "pageup" => named("PageUp", 33, None),
            "pagedown" => named("PageDown", 34, None),
            "space" => Key { key: " ".into(), code: "Space".into(), vk: 32, text: Some(" ".into()), modifiers },
            _ if name.chars().count() == 1 => {
                let c = name.chars().next()?;
                let up = c.to_ascii_uppercase();
                Key {
                    key: name.into(),
                    code: if up.is_ascii_alphabetic() { format!("Key{up}") } else { String::new() },
                    vk: if up.is_ascii_alphanumeric() { up as u32 } else { 0 },
                    // With Ctrl held a letter is a command, not text.
                    text: (modifiers & 7 == 0).then(|| name.to_string()),
                    modifiers,
                }
            }
            _ => return None,
        })
    }

    fn event(&self, down: bool) -> Value {
        let mut v = json!({
            "type": if !down { "keyUp" } else if self.text.is_some() { "keyDown" } else { "rawKeyDown" },
            "key": self.key, "code": self.code, "windowsVirtualKeyCode": self.vk, "modifiers": self.modifiers,
        });
        if let Some(t) = self.text.as_ref().filter(|_| down) {
            v["text"] = json!(t);
        }
        // Editing keys reach a page as commands, which DevTools input does not derive by itself.
        if down && self.modifiers == 2 && self.key.eq_ignore_ascii_case("a") {
            v["commands"] = json!(["selectAll"]);
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_origin_is_refused() {
        let ok = |s: &str| allowed(&Url::parse(s).unwrap());
        assert!(ok("https://example.com") && ok("http://localhost:3000") && ok("about:blank"));
        assert!(!ok("http://tauri.localhost/index.html"));
        assert!(!ok("http://ipc.localhost/rpc"));
        assert!(!ok("tauri://localhost") && !ok("javascript:alert(1)") && !ok("ms-settings:privacy"));
    }

    #[test]
    fn keys() {
        let k = Key::parse("Control+a").unwrap();
        assert_eq!((k.modifiers, k.vk, k.text.clone()), (2, 65, None));
        assert_eq!(Key::parse("Enter").unwrap().text.as_deref(), Some("\r"));
        assert_eq!(Key::parse("+").unwrap().key, "+");
        assert!(Key::parse("Hyper+a").is_none());
    }

    #[test]
    fn combos() {
        assert_eq!(combo(0x4E, true, false, true).as_deref(), Some("ctrl+shift+n"));
        assert_eq!(combo(0x25, true, true, false).as_deref(), Some("ctrl+alt+arrowleft"));
    }
}
