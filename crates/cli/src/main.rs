//! `mfld.exe`: the command line for a running Manifold window. `manifold` and `cmux` are the same program.
//!
//! The same program copied to `claude.exe` is the Claude shim: it adds the cmux hooks to one
//! launch with `--settings` and never edits the user's Claude configuration.

mod browser;
mod claude;
mod client;
mod commands;

use std::path::Path;

fn main() {
    let argv0 = std::env::args_os().next().unwrap_or_default();
    let stem = Path::new(&argv0).file_stem().map(|s| s.to_string_lossy().to_lowercase());
    if stem.as_deref() == Some("claude") {
        std::process::exit(claude::run_shim(std::env::args_os().skip(1).collect()));
    }
    let args: Vec<String> =
        std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    match commands::run(args) {
        Ok(()) => {}
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::exit(1);
        }
    }
}
