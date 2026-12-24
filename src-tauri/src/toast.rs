//! Windows notifications that lead back to the pane they came from.

use std::sync::Arc;

use manifold_core::model::Notification;
use manifold_core::Core;
use serde_json::json;
use tauri::{AppHandle, Manager};
use tauri_winrt_notification::{Sound, Toast};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

const APP_ID: PCWSTR = w!("Manifold.App");

/// Windows drops notifications from ids it does not know; this gives ours a name.
pub fn register() {
    let name = HSTRING::from("Manifold");
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(APP_ID);
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Classes\\AppUserModelId\\Manifold.App"),
            w!("DisplayName"),
            REG_SZ.0,
            Some(name.as_ptr() as *const _),
            (name.len() as u32 + 1) * 2,
        );
    }
}

pub fn show(app: &AppHandle, n: &Notification, sound: bool) {
    let (app, n) = (app.clone(), n.clone());
    std::thread::spawn(move || {
        let id = n.id.clone();
        let mut t = Toast::new("Manifold.App")
            .title(&n.title)
            .sound(sound.then_some(Sound::Default))
            .on_activated(move |_| {
                crate::focus_window(&app);
                let core = app.state::<Arc<Core>>().inner().clone();
                let _ = core.call("notification.open", &json!({ "id": id }));
                Ok(())
            });
        if !n.subtitle.is_empty() {
            t = t.text1(&n.subtitle);
        }
        if !n.body.is_empty() {
            t = t.text2(&n.body);
        }
        let _ = t.show();
    });
}
