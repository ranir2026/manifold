//! The control pipe: one JSON object per line in, one per line out.

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::sync::Arc;

use serde_json::{json, Value};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

use crate::core::Core;

const MAX_REQUEST: u64 = 16 * 1024 * 1024;

pub fn default_pipe() -> String {
    let user: String = std::env::var("USERNAME")
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    format!(r"\\.\pipe\manifold-{user}")
}

/// The default security of a named pipe lets only this user, SYSTEM and administrators write.
fn instance(name: &[u16], first: bool) -> windows::core::Result<std::fs::File> {
    let mut mode = PIPE_ACCESS_DUPLEX;
    if first {
        // Fails when someone else already owns the name, instead of joining them.
        mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let h = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            64 * 1024,
            64 * 1024,
            0,
            None,
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(windows::core::Error::from_thread());
    }
    Ok(unsafe { std::fs::File::from_raw_handle(h.0 as RawHandle) })
}

/// Start listening. Returns once the pipe exists.
pub fn serve(core: Arc<Core>) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    let name: Vec<u16> = OsStr::new(&core.pipe).encode_wide().chain(Some(0)).collect();
    let mut next = instance(&name, true).map_err(std::io::Error::other)?;
    std::thread::Builder::new().name("pipe".into()).spawn(move || loop {
        let h = windows::Win32::Foundation::HANDLE(next.as_raw_handle());
        let connected = match unsafe { ConnectNamedPipe(h, None) } {
            Ok(()) => true,
            Err(e) => e.code() == ERROR_PIPE_CONNECTED.to_hresult(),
        };
        // Replace the instance before serving this one, so callers never find the name missing.
        let fresh = loop {
            match instance(&name, false) {
                Ok(f) => break f,
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
            }
        };
        let conn = std::mem::replace(&mut next, fresh);
        if connected {
            let core = core.clone();
            let _ = std::thread::Builder::new().name("pipe-client".into()).spawn(move || {
                let _ = client(&core, conn);
            });
        }
    })?;
    Ok(())
}

fn client(core: &Arc<Core>, conn: std::fs::File) -> std::io::Result<()> {
    let mut out = conn.try_clone()?;
    let mut input = BufReader::new(conn);
    loop {
        let mut line = String::new();
        if input.by_ref().take(MAX_REQUEST).read_line(&mut line)? == 0 {
            return Ok(());
        }
        if line.trim().is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                reply(&mut out, json!({ "id": null, "ok": false,
                    "error": { "code": "parse_error", "message": e.to_string() } }))?;
                // Past a bad or oversized line there is no telling where the next one starts.
                return Ok(());
            }
        };
        let method = req["method"].as_str().unwrap_or("");
        if method == "events.stream" {
            let rx = core.subscribe();
            reply(&mut out, json!({ "id": req["id"], "ok": true, "result": { "streaming": true } }))?;
            for e in rx {
                out.write_all(e.as_bytes())?;
                out.write_all(b"\n")?;
            }
            return Ok(());
        }
        let empty = json!({});
        let params = if req["params"].is_object() { &req["params"] } else { &empty };
        reply(&mut out, match core.call(method, params) {
            Ok(r) => json!({ "id": req["id"], "ok": true, "result": r }),
            Err(e) => json!({ "id": req["id"], "ok": false,
                "error": { "code": e.code, "message": e.message } }),
        })?;
    }
}

fn reply(out: &mut std::fs::File, v: Value) -> std::io::Result<()> {
    let mut s = v.to_string();
    s.push('\n');
    out.write_all(s.as_bytes())
}
