use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

pub type Res<T> = Result<T, String>;

pub struct Client {
    r: BufReader<File>,
    w: File,
    id: u64,
}

const ERROR_PIPE_BUSY: i32 = 231;

pub fn default_pipe() -> String {
    let user: String = std::env::var("USERNAME")
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    format!(r"\\.\pipe\manifold-{user}")
}

impl Client {
    pub fn open(path: &str) -> Res<Client> {
        if !path.starts_with(r"\\.\pipe\") {
            return Err(format!("not a pipe path: {path}"));
        }
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            match std::fs::OpenOptions::new().read(true).write(true).open(path) {
                Ok(f) => {
                    let w = f.try_clone().map_err(|e| e.to_string())?;
                    return Ok(Client { r: BufReader::new(f), w, id: 0 });
                }
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < end => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return Err(format!("Manifold is not running (no pipe at {path})")),
            }
        }
    }

    pub fn call(&mut self, method: &str, params: Value) -> Res<Value> {
        self.id += 1;
        let mut line = json!({ "id": self.id, "method": method, "params": params }).to_string();
        line.push('\n');
        self.w.write_all(line.as_bytes()).map_err(|e| format!("cannot reach Manifold: {e}"))?;
        let v = self.read()?.ok_or("Manifold closed the connection")?;
        if v["ok"] == true {
            return Ok(v["result"].clone());
        }
        Err(v["error"]["message"].as_str().unwrap_or("unknown error").to_string())
    }

    pub fn read(&mut self) -> Res<Option<Value>> {
        let mut s = String::new();
        match self.r.read_line(&mut s) {
            Ok(0) => Ok(None),
            Ok(_) => serde_json::from_str(&s).map(Some).map_err(|e| format!("bad reply: {e}")),
            Err(e) => Err(format!("cannot read from Manifold: {e}")),
        }
    }
}
