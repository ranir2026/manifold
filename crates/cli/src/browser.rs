//! `mfld browser ...`

use base64::Engine;
use serde_json::{json, Value};

use crate::client::{Client, Res};
use crate::commands::{summary, Args};

pub const HELP: &str = "\
mfld browser [surface] <command>

  open <url>                 Open a browser split (--direction, --focus)
  goto <url>                 Navigate
  back | forward | reload
  url                        Print the current URL
  snapshot [-i]              Page outline with element refs (@e1); -i lists only controls
  click|dblclick|hover|focus|check|uncheck|scroll-into-view <target>
  fill <target> <text>       Replace a field's text
  type <text>                Type into the focused element
  press <key>                Enter, Tab, Control+a ...
  select <target> <value>
  scroll [--dx n] [--dy n]
  get <text|html|value|title|url|count|box|styles|attr> [target] [--attr name]
  is <visible|enabled|checked> <target>
  wait [--selector s] [--text t] [--url-contains u] [--load] [--function js] [--timeout ms]
  eval <javascript>
  screenshot [--out file.png]
  console | errors           What the page logged (clear to empty)
  devtools | zoom <in|out|reset|factor>

A target is a ref from the last snapshot (@e3) or a CSS selector.";

pub fn run(c: &mut Client, mut a: Args) -> Res<()> {
    let mut p = json!({});
    if let Some(s) = a.opt("--surface")? {
        p["surface_id"] = json!(s);
    } else if a.rest.first().is_some_and(|s| s.starts_with("surface:")) {
        p["surface_id"] = json!(a.rest.remove(0));
    } else if let Some(w) = a.workspace()? {
        p["workspace_id"] = json!(w);
    }
    let after = a.flag("--snapshot-after");
    let verb = a.next().ok_or(HELP)?;
    let selector = a.opt("--selector")?;
    let target = |a: &mut Args, p: &mut Value| -> Res<()> {
        let t = selector.clone().or_else(|| a.next()).ok_or("missing a target (@ref or CSS selector)")?;
        p["selector"] = json!(t);
        Ok(())
    };
    let (method, field): (String, Option<&str>) = match verb.as_str() {
        "open" | "open-split" | "new" => {
            if let Some(u) = a.next() {
                p["url"] = json!(u);
            }
            if let Some(d) = a.opt("--direction")? {
                p["direction"] = json!(d);
            }
            if let Some(f) = a.focus()? {
                p["focus"] = json!(f);
            }
            // Split from the caller's terminal, not from whatever has focus.
            if p["surface_id"].is_null() {
                if let Ok(s) = std::env::var("MANIFOLD_SURFACE_ID") {
                    p["surface_id"] = json!(s);
                }
            }
            ("browser.open_split".into(), None)
        }
        "goto" | "navigate" => {
            p["url"] = json!(a.next().ok_or("missing URL")?);
            ("browser.navigate".into(), None)
        }
        "back" | "forward" | "reload" | "devtools" => (format!("browser.{verb}"), None),
        "url" | "get-url" => ("browser.url.get".into(), Some("url")),
        "snapshot" => {
            p["interactive"] = json!(a.flag("-i") | a.flag("--interactive"));
            ("browser.snapshot".into(), Some("snapshot"))
        }
        "click" | "dblclick" | "hover" | "focus" | "check" | "uncheck" | "scroll-into-view" | "scrollintoview" => {
            target(&mut a, &mut p)?;
            let v = if verb.starts_with("scroll") { "scroll_into_view" } else { &verb };
            (format!("browser.{v}"), None)
        }
        "fill" => {
            target(&mut a, &mut p)?;
            p["text"] = json!(a.opt("--text")?.or_else(|| a.next()).unwrap_or_default());
            ("browser.fill".into(), None)
        }
        "type" => {
            p["text"] = json!(a.opt("--text")?.or_else(|| a.next()).ok_or("missing text")?);
            ("browser.type".into(), None)
        }
        "press" | "key" => {
            p["key"] = json!(a.opt("--key")?.or_else(|| a.next()).ok_or("missing key")?);
            ("browser.press".into(), None)
        }
        "select" => {
            target(&mut a, &mut p)?;
            p["value"] = json!(a.opt("--value")?.or_else(|| a.next()).ok_or("missing value")?);
            ("browser.select".into(), None)
        }
        "scroll" => {
            for k in ["dx", "dy"] {
                if let Some(v) = a.opt(&format!("--{k}"))? {
                    p[k] = json!(v.parse::<f64>().map_err(|_| format!("bad --{k}"))?);
                }
            }
            ("browser.scroll".into(), None)
        }
        "get" | "is" => {
            let what = a.next().ok_or("missing property")?;
            if !matches!(what.as_str(), "title" | "url") {
                target(&mut a, &mut p)?;
            }
            if let Some(n) = a.opt("--attr")?.or_else(|| a.next()) {
                p["attr"] = json!(n);
            }
            p["property"] = json!(what);
            (format!("browser.{verb}"), Some("value"))
        }
        "wait" => {
            for (flag, key) in [("--text", "text"), ("--url-contains", "url_contains"), ("--function", "function")] {
                if let Some(v) = a.opt(flag)? {
                    p[key] = json!(v);
                }
            }
            p["load"] = json!(a.flag("--load"));
            if let Some(s) = selector.clone().or_else(|| a.next()) {
                p["selector"] = json!(s);
            }
            if let Some(t) = a.opt("--timeout")?.or(a.opt("--timeout-ms")?) {
                p["timeout_ms"] = json!(t.parse::<u64>().map_err(|_| "bad --timeout")?);
            }
            ("browser.wait".into(), None)
        }
        "eval" => {
            p["script"] = json!(a.opt("--script")?.unwrap_or_else(|| a.take_rest()));
            ("browser.eval".into(), Some("value"))
        }
        "screenshot" => ("browser.screenshot".into(), None),
        "console" | "errors" => {
            p["clear"] = json!(a.next().as_deref() == Some("clear"));
            (format!("browser.{verb}"), Some("entries"))
        }
        "zoom" => {
            p["zoom"] = json!(a.next().ok_or("missing zoom")?);
            ("browser.zoom".into(), None)
        }
        "help" => {
            println!("{HELP}");
            return Ok(());
        }
        other => return Err(format!("unknown browser command '{other}'\n\n{HELP}")),
    };
    let out = a.opt("--out")?.or(a.opt("--path")?);
    a.finish()?;
    let r = c.call(&method, p.clone())?;

    if verb == "screenshot" {
        let png = base64::engine::general_purpose::STANDARD
            .decode(r["png_base64"].as_str().unwrap_or(""))
            .map_err(|e| e.to_string())?;
        let path = match out {
            Some(o) => std::path::PathBuf::from(o),
            None => std::env::temp_dir().join(format!("mfld-shot-{}.png", std::process::id())),
        };
        std::fs::write(&path, png).map_err(|e| format!("{}: {e}", path.display()))?;
        println!("{}", path.display());
        return Ok(());
    }
    if a.json {
        println!("{}", serde_json::to_string_pretty(&r).unwrap());
    } else {
        match field.map(|f| &r[f]) {
            Some(Value::String(s)) => println!("{s}"),
            Some(Value::Array(v)) => {
                for e in v {
                    println!("[{}] {}", e["level"].as_str().unwrap_or("error"), e["text"].as_str().unwrap_or(""));
                }
            }
            Some(v) => println!("{v}"),
            None => println!("{}", summary(&r, &a.ids)),
        }
    }
    if after {
        let mut q = json!({ "interactive": true });
        q["surface_id"] = r["surface_id"].clone();
        println!("{}", c.call("browser.snapshot", q)?["snapshot"].as_str().unwrap_or(""));
    }
    Ok(())
}
