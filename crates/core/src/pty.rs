//! A small ConPTY wrapper.
//!
//! `portable-pty` always asks for PSEUDOCONSOLE_INHERIT_CURSOR, which makes the console host block
//! until something answers a cursor query. Terminals created from the CLI have no renderer yet, so
//! we own the pseudoconsole instead and create it with no flags.

use std::collections::BTreeMap;
use std::ffi::{c_void, OsStr};
use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use parking_lot::Mutex;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::Console::{
    ClosePseudoConsole, CreatePseudoConsole, ResizePseudoConsole, COORD, HPCON,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, ResumeThread, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
    EXTENDED_STARTUPINFO_PRESENT, INFINITE, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

struct Handle(HANDLE);
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn err(e: windows::core::Error) -> io::Error {
    io::Error::other(e)
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

pub struct Pty {
    con: Mutex<Option<HPCON>>,
    input: Mutex<Option<Handle>>,
    process: Handle,
    /// Closing the job kills everything the shell started.
    job: Mutex<Option<Handle>>,
    pub pid: u32,
}
unsafe impl Send for Pty {}
unsafe impl Sync for Pty {}

pub struct PtyReader(Handle);

impl io::Read for PtyReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut n = 0u32;
        // A broken pipe is how the console host says it is gone.
        match unsafe { ReadFile(self.0 .0, Some(buf), Some(&mut n), None) } {
            Ok(()) => Ok(n as usize),
            Err(_) => Ok(0),
        }
    }
}

fn env_block(extra: &BTreeMap<String, String>) -> Vec<u16> {
    // Windows treats names case-insensitively and wants the block sorted that way.
    let mut vars: BTreeMap<String, (String, String)> = BTreeMap::new();
    for (k, v) in std::env::vars_os() {
        let (k, v) = (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned());
        vars.insert(k.to_uppercase(), (k, v));
    }
    for (k, v) in extra {
        if k.is_empty() || k.contains(['=', '\0']) || v.contains('\0') {
            continue;
        }
        vars.insert(k.to_uppercase(), (k.clone(), v.clone()));
    }
    let mut out = Vec::new();
    for (k, v) in vars.values() {
        out.extend(OsStr::new(&format!("{k}={v}")).encode_wide());
        out.push(0);
    }
    out.push(0);
    out
}

/// Quote one argument the way `CommandLineToArgvW` undoes it.
pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"', '\n']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', slashes));
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
    out
}

pub fn spawn(
    argv: &[String],
    cwd: Option<&Path>,
    env: &BTreeMap<String, String>,
    cols: u16,
    rows: u16,
) -> io::Result<(Pty, PtyReader)> {
    let command = argv.iter().map(|a| quote_arg(a)).collect::<Vec<_>>().join(" ");
    let mut command = wide(command);
    let env = env_block(env);
    let cwd = cwd.filter(|p| p.is_dir()).map(wide);

    unsafe {
        let (mut in_r, mut in_w, mut out_r, mut out_w) =
            (HANDLE::default(), HANDLE::default(), HANDLE::default(), HANDLE::default());
        CreatePipe(&mut in_r, &mut in_w, None, 0).map_err(err)?;
        let (in_r, in_w) = (Handle(in_r), Handle(in_w));
        CreatePipe(&mut out_r, &mut out_w, None, 128 * 1024).map_err(err)?;
        let (out_r, out_w) = (Handle(out_r), Handle(out_w));

        let size = COORD { X: cols.max(2) as i16, Y: rows.max(1) as i16 };
        let con = CreatePseudoConsole(size, in_r.0, out_w.0, 0).map_err(err)?;
        // The console host has its own copies now.
        drop(in_r);
        drop(out_w);

        let fail = |e: io::Error| {
            ClosePseudoConsole(con);
            e
        };

        let mut len = 0usize;
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut len);
        let mut attrs = vec![0u8; len];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(attrs.as_mut_ptr() as *mut c_void);
        InitializeProcThreadAttributeList(Some(list), 1, None, &mut len).map_err(|e| fail(err(e)))?;
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            Some(con.0 as *const c_void),
            size_of::<HPCON>(),
            None,
            None,
        )
        .map_err(|e| fail(err(e)))?;

        let mut si: STARTUPINFOEXW = zeroed();
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // Null std handles, so a redirected parent does not leak its own into the child.
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.lpAttributeList = list;
        let mut pi = PROCESS_INFORMATION::default();
        let created = CreateProcessW(
            None,
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
            Some(env.as_ptr() as *const c_void),
            cwd.as_ref().map_or(PCWSTR::null(), |c| PCWSTR(c.as_ptr())),
            &si.StartupInfo,
            &mut pi,
        );
        DeleteProcThreadAttributeList(list);
        created.map_err(|e| fail(err(e)))?;
        let (process, thread) = (Handle(pi.hProcess), Handle(pi.hThread));

        // Suspended until it is in the job, so no grandchild can escape it.
        let job = CreateJobObjectW(None, PCWSTR::null()).ok().map(Handle);
        if let Some(job) = &job {
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let _ = SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            let _ = AssignProcessToJobObject(job.0, process.0);
        }
        ResumeThread(thread.0);

        Ok((
            Pty {
                con: Mutex::new(Some(con)),
                input: Mutex::new(Some(in_w)),
                process,
                job: Mutex::new(job),
                pid: pi.dwProcessId,
            },
            PtyReader(out_r),
        ))
    }
}

impl Pty {
    pub fn write(&self, mut data: &[u8]) -> io::Result<()> {
        let guard = self.input.lock();
        let Some(h) = guard.as_ref() else {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "terminal has exited"));
        };
        while !data.is_empty() {
            let mut n = 0u32;
            unsafe { WriteFile(h.0, Some(data), Some(&mut n), None) }.map_err(err)?;
            data = &data[n as usize..];
        }
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        if let Some(con) = *self.con.lock() {
            let size = COORD { X: cols.max(2) as i16, Y: rows.max(1) as i16 };
            unsafe {
                let _ = ResizePseudoConsole(con, size);
            }
        }
    }

    /// Block until the shell exits, then close the console so the reader sees the end.
    pub fn wait(&self) -> u32 {
        let mut code = 0u32;
        unsafe {
            WaitForSingleObject(self.process.0, INFINITE);
            let _ = GetExitCodeProcess(self.process.0, &mut code);
        }
        self.close_console();
        code
    }

    fn close_console(&self) {
        let con = self.con.lock().take();
        if let Some(con) = con {
            unsafe { ClosePseudoConsole(con) };
        }
    }

    pub fn kill(&self) {
        self.input.lock().take();
        unsafe {
            let _ = TerminateProcess(self.process.0, 1);
        }
        self.job.lock().take();
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.kill();
        self.close_console();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(quote_arg("abc"), "abc");
        assert_eq!(quote_arg("a b"), "\"a b\"");
        assert_eq!(quote_arg("a\"b"), "\"a\\\"b\"");
        assert_eq!(quote_arg("C:\\a b\\"), "\"C:\\a b\\\\\"");
        assert_eq!(quote_arg(""), "\"\"");
    }
}
