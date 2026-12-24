//! Which program a terminal runs, and how it reports its directory to us.

use std::path::{Path, PathBuf};

use crate::config::Shell;

/// Wraps the user's prompt so each prompt also reports the directory (OSC 9;9).
/// Passed inline because script files do not run under the default execution policy.
const POWERSHELL_INIT: &str = "$global:__manifoldPrompt = $function:prompt; \
function global:prompt { \
$p = & $global:__manifoldPrompt; \
$l = $executionContext.SessionState.Path.CurrentLocation; \
$o = ''; \
if ($l.Provider.Name -eq 'FileSystem') { $e = [string][char]27; $o = $e + ']9;9;' + $l.ProviderPath + $e + '\\' }; \
$o + $p }";

const BASH_INIT: &str = r#"# Written by Manifold. Loads your own files, then reports the directory at each prompt.
[ -r /etc/profile ] && . /etc/profile
if [ -r ~/.bash_profile ]; then . ~/.bash_profile
elif [ -r ~/.bash_login ]; then . ~/.bash_login
elif [ -r ~/.profile ]; then . ~/.profile
elif [ -r ~/.bashrc ]; then . ~/.bashrc
fi
# Startup files rebuild PATH; its tools go first again.
[ -n "$MANIFOLD_BIN_DIR" ] && PATH="$(cygpath -u "$MANIFOLD_BIN_DIR"):$PATH"
__manifold_prompt() { printf '\033]9;9;%s\033\\' "$(cygpath -w "$PWD")"; }
PROMPT_COMMAND="__manifold_prompt${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
"#;

pub fn find_on_path(name: &str, skip: Option<&Path>) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|d| skip.is_none_or(|s| d != s))
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

fn git_bash() -> Option<PathBuf> {
    // git.exe lives in <root>\cmd or <root>\mingw64\bin; System32\bash.exe is WSL, not this.
    let git = find_on_path("git.exe", None)?;
    git.ancestors().skip(1).take(4).map(|d| d.join("bin").join("bash.exe")).find(|p| p.is_file())
}

pub struct Resolved {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub name: String,
}

pub fn resolve(shell: &Shell, data_dir: &Path) -> Resolved {
    let name = match shell {
        Shell::Argv(a) if !a.is_empty() => {
            let name = Path::new(&a[0]).file_stem().map(|s| s.to_string_lossy().into_owned());
            return Resolved { argv: a.clone(), env: vec![], name: name.unwrap_or_default() };
        }
        Shell::Argv(_) => "powershell".to_string(),
        Shell::Named(n) => n.trim().to_ascii_lowercase(),
    };
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    match name.as_str() {
        "cmd" | "cmd.exe" => Resolved {
            argv: s(&["cmd.exe"]),
            env: vec![("PROMPT".into(), "$E]9;9;$P$E\\$P$G".into())],
            name: "cmd".into(),
        },
        "wsl" | "wsl.exe" => Resolved { argv: s(&["wsl.exe"]), env: vec![], name: "wsl".into() },
        "bash" | "git-bash" | "gitbash" if git_bash().is_some() => {
            let bash = git_bash().unwrap().to_string_lossy().into_owned();
            let init = data_dir.join("bash-init.sh");
            let argv = match std::fs::write(&init, BASH_INIT) {
                Ok(()) => vec![
                    bash,
                    "--init-file".into(),
                    init.to_string_lossy().replace('\\', "/"),
                    "-i".into(),
                ],
                Err(_) => vec![bash, "--login".into(), "-i".into()],
            };
            Resolved { argv, env: vec![], name: "bash".into() }
        }
        other => {
            let pwsh = other == "pwsh" && find_on_path("pwsh.exe", None).is_some();
            let exe = if pwsh { "pwsh.exe" } else { "powershell.exe" };
            Resolved {
                argv: s(&[exe, "-NoLogo", "-NoExit", "-Command", POWERSHELL_INIT]),
                env: vec![],
                name: exe.trim_end_matches(".exe").into(),
            }
        }
    }
}

/// Shells that exist on this machine, for menus.
pub fn available() -> Vec<String> {
    let mut v = vec!["powershell".to_string()];
    if find_on_path("pwsh.exe", None).is_some() {
        v.push("pwsh".into());
    }
    v.push("cmd".into());
    if git_bash().is_some() {
        v.push("bash".into());
    }
    if find_on_path("wsl.exe", None).is_some() {
        v.push("wsl".into());
    }
    v
}
