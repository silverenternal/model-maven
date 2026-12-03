use crate::ports::RunSupervisor;
use serde_json::Value;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub struct NativeRunSupervisor;

#[cfg(target_os = "linux")]
fn process_identity(pid: u32) -> Option<(String, bool)> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, fields) = stat.rsplit_once(')')?;
    let fields = fields.split_whitespace().collect::<Vec<_>>();
    let state = *fields.first()?;
    let start_ticks = *fields.get(19)?;
    let boot_id = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    Some((
        format!("{}:{}", boot_id.trim(), start_ticks),
        !matches!(state, "Z" | "X"),
    ))
}

#[cfg(windows)]
struct WinHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for WinHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn handle_identity(handle: windows_sys::Win32::Foundation::HANDLE) -> Option<(String, bool)> {
    use windows_sys::Win32::{
        Foundation::{FILETIME, STILL_ACTIVE},
        System::Threading::{GetExitCodeProcess, GetProcessTimes},
    };
    let mut creation = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exit = creation;
    let mut kernel = creation;
    let mut user = creation;
    // SAFETY: handle is an open process handle with query-limited access and pointers are valid.
    if unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let mut exit_code: u32 = 0;
    if unsafe { GetExitCodeProcess(handle, &mut exit_code) } == 0 {
        return None;
    }
    let ticks = (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime);
    Some((format!("win32-{ticks}"), exit_code == STILL_ACTIVE as u32))
}

#[cfg(windows)]
fn process_identity(pid: u32) -> Option<(String, bool)> {
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: OpenProcess returns null on failure and does not dereference pointers.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return None;
    }
    let guard = WinHandle(raw);
    handle_identity(guard.0)
}

#[cfg(windows)]
pub(crate) fn windows_interrupt_event_name(pid: u32, token: &str) -> Vec<u16> {
    let clean: String = token
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect();
    format!("Local\\model-maven-interrupt-{pid}-{clean}\0")
        .encode_utf16()
        .collect()
}

impl RunSupervisor for NativeRunSupervisor {
    fn take_user_interrupt(&self) -> bool {
        crate::adapters::python::PythonBackend::take_interrupted()
    }

    fn identify(&self, pid: u32) -> Option<String> {
        #[cfg(any(target_os = "linux", windows))]
        {
            process_identity(pid).and_then(|(token, alive)| alive.then_some(token))
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = pid;
            None
        }
    }

    fn launch(
        &self,
        executable: &Path,
        project_root: &Path,
        run_id: &str,
        request: &Value,
        log_path: &Path,
        register_identity: &mut dyn FnMut(u32, &str) -> Result<(), String>,
    ) -> Result<(), String> {
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (
                executable,
                project_root,
                run_id,
                request,
                log_path,
                register_identity,
            );
            return Err("当前构建只在 Linux 与 Windows 提供可验证的脱离终端运行监督。".into());
        }

        #[cfg(any(target_os = "linux", windows))]
        {
            let encoded = serde_json::to_vec(request).map_err(|error| error.to_string())?;
            if encoded.len() > 1024 * 1024 {
                return Err("后台运行请求超过 1 MiB 限制。".into());
            }
            let mut log_options = OpenOptions::new();
            // The supervisor and worker can both write this file. Append on
            // every descriptor prevents supervisor output from overwriting
            // worker output after the worker has extended the log.
            log_options.create_new(true).append(true);
            #[cfg(unix)]
            log_options.mode(0o600);
            let log = log_options
                .open(log_path)
                .map_err(|error| error.to_string())?;
            let stdout = log.try_clone().map_err(|error| error.to_string())?;
            let mut command = Command::new(executable);
            command
                .args([
                    "internal-run",
                    "--project-root",
                    project_root.to_str().ok_or("项目路径不是有效 UTF-8。")?,
                    "--run-id",
                    run_id,
                ])
                .current_dir(project_root)
                .stdin(Stdio::piped())
                .stdout(Stdio::from(stdout))
                .stderr(Stdio::from(log));
            #[cfg(unix)]
            unsafe {
                command.pre_exec(|| {
                    if libc::setsid() == -1 {
                        Err(std::io::Error::last_os_error())
                    } else {
                        Ok(())
                    }
                });
            }
            #[cfg(windows)]
            let std_inherit_guard = {
                use windows_sys::Win32::{
                    Foundation::{
                        GetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE,
                        SetHandleInformation,
                    },
                    System::Console::{
                        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
                    },
                };
                struct StdInheritGuard(Vec<(HANDLE, u32)>);
                impl Drop for StdInheritGuard {
                    fn drop(&mut self) {
                        for &(handle, flags) in &self.0 {
                            unsafe {
                                let _ = SetHandleInformation(
                                    handle,
                                    HANDLE_FLAG_INHERIT,
                                    flags & HANDLE_FLAG_INHERIT,
                                );
                            }
                        }
                    }
                }
                // Prevent the detached child from inheriting the caller's piped stdout/stderr,
                // which would otherwise block Command::output() / TUI pipes until training ends.
                let mut saved = Vec::new();
                for kind in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                    unsafe {
                        let handle = GetStdHandle(kind);
                        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                            let mut flags = 0;
                            if GetHandleInformation(handle, &mut flags) != 0
                                && (flags & HANDLE_FLAG_INHERIT) != 0
                            {
                                let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
                                saved.push((handle, flags));
                            }
                        }
                    }
                }
                StdInheritGuard(saved)
            };
            #[cfg(windows)]
            {
                use windows_sys::Win32::System::Threading::{
                    CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, DETACHED_PROCESS,
                };
                command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
            }
            let mut child = command.spawn().map_err(|error| error.to_string())?;
            #[cfg(windows)]
            drop(std_inherit_guard);
            let pid = child.id();
            let Some((token, alive)) = process_identity(pid) else {
                let _ = child.kill();
                let _ = child.wait();
                return Err("无法读取后台运行进程身份，未启动训练。".into());
            };
            if !alive {
                let _ = child.wait();
                return Err("后台运行进程在登记前已退出。".into());
            }
            if let Err(error) = register_identity(pid, &token) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
            let Some(mut input) = child.stdin.take() else {
                let _ = child.kill();
                let _ = child.wait();
                return Err("后台运行进程未提供请求输入管道。".into());
            };
            if let Err(error) = input.write_all(&encoded) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("无法传递后台运行请求：{error}"));
            }
            drop(input);
            let ready_path = project_root
                .join(".model-maven")
                .join("runs")
                .join(run_id)
                .join("supervisor.ready");
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                match fs::symlink_metadata(&ready_path) {
                    Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {
                        let ready = match fs::read_to_string(&ready_path) {
                            Ok(ready) => ready,
                            Err(error) => {
                                let _ = child.kill();
                                let _ = child.wait();
                                let _ = fs::remove_file(&ready_path);
                                return Err(error.to_string());
                            }
                        };
                        if ready.trim() != format!("{pid}:{token}") {
                            let _ = child.kill();
                            let _ = child.wait();
                            let _ = fs::remove_file(&ready_path);
                            return Err("后台监督进程就绪身份不匹配。".into());
                        }
                        let _ = fs::remove_file(&ready_path);
                        return Ok(());
                    }
                    Ok(_) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("后台监督就绪标记不是普通文件。".into());
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(error.to_string());
                    }
                }
                match child.try_wait() {
                    Ok(Some(status)) => return Err(format!("后台监督进程在就绪前退出：{status}")),
                    Ok(None) => {}
                    Err(error) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(error.to_string());
                    }
                }
                if Instant::now() >= deadline || !self.is_alive(pid, &token) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("后台监督进程未能在 10 秒内完成身份验证和启动握手。".into());
                }
                thread::sleep(Duration::from_millis(25));
            }
        }
    }

    fn is_alive(&self, pid: u32, token: &str) -> bool {
        #[cfg(any(target_os = "linux", windows))]
        {
            process_identity(pid).is_some_and(|(actual, alive)| alive && actual == token)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (pid, token);
            false
        }
    }

    fn interrupt(&self, pid: u32, token: &str) -> Result<(), String> {
        if !self.is_alive(pid, token) {
            return Err("运行进程已退出或 PID 身份已变化；未发送信号。".into());
        }
        #[cfg(unix)]
        {
            let result = unsafe { libc::kill(pid as libc::pid_t, libc::SIGINT) };
            if result == -1 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            Ok(())
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Threading::{
                EVENT_MODIFY_STATE, OpenEventW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
                PROCESS_TERMINATE, SetEvent, TerminateProcess,
            };
            let name = windows_interrupt_event_name(pid, token);
            // First try cooperative supervisor event signaling so internal-run
            // records USER_INTERRUPTED cleanly in the run store.
            let event = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
            if !event.is_null() {
                let _event_guard = WinHandle(event);
                if unsafe { SetEvent(event) } != 0 {
                    return Ok(());
                }
            }
            // Fallback: verify creation timestamp on the opened handle before termination
            // so PID reuse cannot hit an unrelated process.
            let proc_handle = unsafe {
                OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid)
            };
            if proc_handle.is_null() {
                return Err(std::io::Error::last_os_error().to_string());
            }
            let guard = WinHandle(proc_handle);
            let Some((actual, alive)) = handle_identity(guard.0) else {
                return Err("无法核验目标进程身份；未终止进程。".into());
            };
            if !alive || actual != token {
                return Err("运行进程已退出或 PID 身份已变化；未终止进程。".into());
            }
            if unsafe { TerminateProcess(guard.0, 1) } == 0 {
                return Err(std::io::Error::last_os_error().to_string());
            }
            Ok(())
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (pid, token);
            Err("当前平台不支持受监督运行的信号停止。".into())
        }
    }
}
