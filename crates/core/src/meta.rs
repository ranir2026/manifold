//! Sidebar facts gathered from outside: git branch, pull request, listening ports.

use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6TABLE_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
    TCP_TABLE_OWNER_PID_LISTENER,
};
use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
    TH32CS_SNAPPROCESS,
};

use crate::model::PullRequest;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Run a helper with no window and a deadline. None on any failure.
fn run(cmd: &str, args: &[&str], cwd: &Path, limit: Duration) -> Option<String> {
    let mut child = Command::new(cmd)
        .args(args)
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut out, &mut s);
        s
    });
    let end = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success().then(|| reader.join().ok()).flatten(),
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// The git directory that governs `cwd`, following worktree files.
pub fn git_dir(cwd: &Path) -> Option<PathBuf> {
    for d in cwd.ancestors() {
        let g = d.join(".git");
        if g.is_dir() {
            return Some(g);
        }
        if g.is_file() {
            let text = std::fs::read_to_string(&g).ok()?;
            return Some(d.join(text.trim().strip_prefix("gitdir:")?.trim()));
        }
    }
    None
}

pub fn branch(git_dir: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    Some(match head.strip_prefix("ref: refs/heads/") {
        Some(b) => b.to_string(),
        None => head.chars().take(7).collect(),
    })
}

pub fn dirty(cwd: &Path) -> Option<bool> {
    run("git", &["status", "--porcelain", "--untracked-files=normal"], cwd, Duration::from_secs(5))
        .map(|s| !s.trim().is_empty())
}

pub fn pull_request(cwd: &Path) -> Option<PullRequest> {
    let out =
        run("gh", &["pr", "view", "--json", "number,state,url"], cwd, Duration::from_secs(10))?;
    serde_json::from_str(&out).ok()
}

/// pid -> parent pid
pub fn process_parents() -> HashMap<u32, u32> {
    let mut map = HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return map };
        let mut e =
            PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            map.insert(e.th32ProcessID, e.th32ParentProcessID);
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    map
}

/// (port, pid) of every TCP listener.
pub fn listeners() -> Vec<(u16, u32)> {
    let mut out = vec![];
    for family in [AF_INET.0 as u32, AF_INET6.0 as u32] {
        unsafe {
            let mut size = 0u32;
            GetExtendedTcpTable(None, &mut size, false, family, TCP_TABLE_OWNER_PID_LISTENER, 0);
            // The table can grow between the two calls. u64 keeps it aligned.
            size += 4096;
            let mut buf = vec![0u64; size as usize / 8 + 1];
            let p = buf.as_mut_ptr() as *mut core::ffi::c_void;
            if GetExtendedTcpTable(Some(p), &mut size, false, family, TCP_TABLE_OWNER_PID_LISTENER, 0) != 0 {
                continue;
            }
            if family == AF_INET.0 as u32 {
                let t = &*(p as *const MIB_TCPTABLE_OWNER_PID);
                for r in std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize) {
                    out.push((u16::from_be(r.dwLocalPort as u16), r.dwOwningPid));
                }
            } else {
                let t = &*(p as *const MIB_TCP6TABLE_OWNER_PID);
                for r in std::slice::from_raw_parts(t.table.as_ptr(), t.dwNumEntries as usize) {
                    out.push((u16::from_be(r.dwLocalPort as u16), r.dwOwningPid));
                }
            }
        }
    }
    out
}

/// Ports opened by each root process or anything below it.
pub fn ports_by_root(roots: &[u32], listeners: &[(u16, u32)]) -> HashMap<u32, Vec<u16>> {
    let parents = process_parents();
    let set: HashSet<u32> = roots.iter().copied().collect();
    let mut out: HashMap<u32, Vec<u16>> = HashMap::new();
    for &(port, pid) in listeners {
        let mut p = pid;
        // Pids get reused, so the parent chain can loop.
        for _ in 0..32 {
            if set.contains(&p) {
                out.entry(p).or_default().push(port);
                break;
            }
            match parents.get(&p) {
                Some(&next) if next != 0 && next != p => p = next,
                _ => break,
            }
        }
    }
    for v in out.values_mut() {
        v.sort_unstable();
        v.dedup();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_our_own_listener() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let me = std::process::id();
        assert!(ports_by_root(&[me], &listeners())[&me].contains(&port));
    }

    #[test]
    fn reads_branch_and_worktree() {
        let d = std::env::temp_dir().join(format!("manifold-git-{}", std::process::id()));
        std::fs::create_dir_all(d.join("r/.git/worktrees/w")).unwrap();
        std::fs::create_dir_all(d.join("r/sub")).unwrap();
        std::fs::create_dir_all(d.join("w")).unwrap();
        std::fs::write(d.join("r/.git/HEAD"), "ref: refs/heads/feat/x\n").unwrap();
        std::fs::write(d.join("r/.git/worktrees/w/HEAD"), "0123456789abcdef\n").unwrap();
        let wt = d.join("r/.git/worktrees/w");
        std::fs::write(d.join("w/.git"), format!("gitdir: {}\n", wt.display())).unwrap();
        assert_eq!(branch(&git_dir(&d.join("r/sub")).unwrap()).unwrap(), "feat/x");
        assert_eq!(branch(&git_dir(&d.join("w")).unwrap()).unwrap(), "0123456");
        std::fs::remove_dir_all(d).unwrap();
    }
}
