#![cfg(windows)]

use std::{
    ffi::OsStr,
    fs::File,
    io::{Read, Write},
    os::windows::{
        ffi::OsStrExt,
        io::{FromRawHandle, RawHandle},
    },
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON},
        Pipes::CreatePipe,
        Threading::{
            CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
            GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
            LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESTDHANDLES, STARTUPINFOEXW,
            TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

struct ConPtyChild {
    hpc: HPCON,
    process: HANDLE,
    input: Option<File>,
    output_buf: Arc<Mutex<Vec<u8>>>,
    reader_thread: Option<thread::JoinHandle<()>>,
}

impl ConPtyChild {
    fn spawn(cmdline: &str, cwd: &Path, env_overrides: &[(&str, &str)], cols: i16, rows: i16) -> Self {
        let mut pty_in_read: HANDLE = INVALID_HANDLE_VALUE;
        let mut pty_in_write: HANDLE = INVALID_HANDLE_VALUE;
        let mut pty_out_read: HANDLE = INVALID_HANDLE_VALUE;
        let mut pty_out_write: HANDLE = INVALID_HANDLE_VALUE;

        unsafe {
            assert_ne!(
                CreatePipe(&mut pty_in_read, &mut pty_in_write, std::ptr::null(), 0),
                0,
                "CreatePipe stdin failed"
            );
            assert_ne!(
                CreatePipe(&mut pty_out_read, &mut pty_out_write, std::ptr::null(), 0),
                0,
                "CreatePipe stdout failed"
            );
        }

        let mut hpc: HPCON = 0;
        let hr = unsafe {
            CreatePseudoConsole(
                COORD { X: cols, Y: rows },
                pty_in_read,
                pty_out_write,
                0,
                &mut hpc,
            )
        };
        unsafe {
            let _ = CloseHandle(pty_in_read);
            let _ = CloseHandle(pty_out_write);
        }
        assert_eq!(hr, 0, "CreatePseudoConsole failed with HRESULT {hr:#x}");

        let mut attr_size: usize = 0;
        unsafe {
            let _ = InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut attr_size);
        }
        let mut attr_storage = vec![0u8; attr_size];
        let attr_list = attr_storage.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        unsafe {
            assert_ne!(
                InitializeProcThreadAttributeList(attr_list, 1, 0, &mut attr_size),
                0,
                "InitializeProcThreadAttributeList failed"
            );
            assert_ne!(
                UpdateProcThreadAttribute(
                    attr_list,
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                    hpc as *const _,
                    std::mem::size_of::<HPCON>(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                ),
                0,
                "UpdateProcThreadAttribute PSEUDOCONSOLE failed"
            );
        }

        let mut env_map: Vec<(String, String)> = std::env::vars()
            .filter(|(k, _)| {
                !k.eq_ignore_ascii_case("TERM") && !k.eq_ignore_ascii_case("MODEL_MAVEN_NVIM")
            })
            .collect();
        for (k, v) in env_overrides {
            env_map.retain(|(ek, _)| !ek.eq_ignore_ascii_case(k));
            env_map.push(((*k).to_owned(), (*v).to_owned()));
        }
        env_map.sort_by(|a, b| a.0.to_ascii_uppercase().cmp(&b.0.to_ascii_uppercase()));
        let mut env_block: Vec<u16> = Vec::new();
        for (k, v) in &env_map {
            if k.is_empty() || k.contains('=') || k.contains('\0') || v.contains('\0') {
                continue;
            }
            env_block.extend(OsStr::new(&format!("{k}={v}")).encode_wide());
            env_block.push(0);
        }
        env_block.push(0);

        let mut cmd_wide: Vec<u16> = OsStr::new(cmdline).encode_wide().collect();
        cmd_wide.push(0);
        let mut cwd_wide: Vec<u16> = cwd.as_os_str().encode_wide().collect();
        cwd_wide.push(0);

        let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        // Per microsoft/terminal#262: when parent (`cargo test`) has piped stdio handles,
        // `STARTF_USESTDHANDLES` with null handles ensures the child binds to the ConPTY
        // console handles instead of inheriting the parent's non-TTY pipes.
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.lpAttributeList = attr_list;
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

        let created = unsafe {
            CreateProcessW(
                std::ptr::null(),
                cmd_wide.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | 0x00000400, // CREATE_UNICODE_ENVIRONMENT
                env_block.as_ptr() as *const _,
                cwd_wide.as_ptr(),
                &si.StartupInfo,
                &mut pi,
            )
        };
        unsafe {
            DeleteProcThreadAttributeList(attr_list);
        }
        assert_ne!(
            created,
            0,
            "CreateProcessW under ConPTY failed: {}",
            std::io::Error::last_os_error()
        );
        unsafe {
            let _ = CloseHandle(pi.hThread);
        }

        let input = unsafe { File::from_raw_handle(pty_in_write as RawHandle) };
        let mut output_reader = unsafe { File::from_raw_handle(pty_out_read as RawHandle) };
        let output_buf = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&output_buf);
        let reader_thread = thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            while let Ok(n) = output_reader.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                sink.lock().unwrap().extend_from_slice(&chunk[..n]);
            }
        });

        Self {
            hpc,
            process: pi.hProcess,
            input: Some(input),
            output_buf,
            reader_thread: Some(reader_thread),
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        if let Some(input) = &mut self.input {
            input.write_all(bytes).unwrap();
            input.flush().unwrap();
        }
    }

    fn snapshot(&self) -> String {
        String::from_utf8_lossy(&self.output_buf.lock().unwrap()).into_owned()
    }

    fn wait_for(&self, needle: &str, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        loop {
            let text = self.snapshot();
            if text.contains(needle) {
                return text;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {needle:?} in ConPTY output (captured {} bytes): {:?}",
                text.len(),
                &text[text.len().saturating_sub(600)..]
            );
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn wait_exit(&mut self, timeout: Duration) -> u32 {
        let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
        let wait_rc = unsafe { WaitForSingleObject(self.process, ms) };
        assert_eq!(
            wait_rc,
            0,
            "ConPTY child did not exit in time; output tail: {:?}",
            self.snapshot()
        );
        let mut exit_code: u32 = 1;
        unsafe {
            assert_ne!(GetExitCodeProcess(self.process, &mut exit_code), 0);
        }
        // Close pseudo-console so reader_thread hits EOF cleanly.
        if self.hpc != 0 {
            unsafe {
                ClosePseudoConsole(self.hpc);
            }
            self.hpc = 0;
        }
        self.input.take();
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
        exit_code
    }
}

impl Drop for ConPtyChild {
    fn drop(&mut self) {
        if !self.process.is_null() && self.process != INVALID_HANDLE_VALUE {
            unsafe {
                let _ = TerminateProcess(self.process, 1);
                let _ = WaitForSingleObject(self.process, INFINITE);
                let _ = CloseHandle(self.process);
            }
            self.process = std::ptr::null_mut();
        }
        if self.hpc != 0 {
            unsafe {
                ClosePseudoConsole(self.hpc);
            }
            self.hpc = 0;
        }
    }
}

#[test]
fn windows_conpty_renders_fullscreen_3d_demo_graph_and_exits_cleanly() {
    let project = tempfile::tempdir().unwrap();
    let bin = env!("CARGO_BIN_EXE_m-model-tui");
    let cmd = format!("\"{bin}\" --demo-graph --lang zh-cn");
    let mut session = ConPtyChild::spawn(
        &cmd,
        project.path(),
        &[
            ("MODEL_MAVEN_REDUCE_MOTION", "1"),
            ("NO_COLOR", "1"),
        ],
        100,
        32,
    );

    let rendered = session.wait_for("LightningDiT", Duration::from_secs(10));
    assert!(
        rendered.contains("DitGen") && rendered.contains("[-][+]"),
        "expected fullscreen 3D graph canvas and toolbar over ConPTY, got: {:?}",
        &rendered[..rendered.len().min(600)]
    );
    session.send(b"q");
    let code = session.wait_exit(Duration::from_secs(10));
    assert_eq!(code, 0);
}

#[test]
fn windows_conpty_falls_back_to_native_fullscreen_welcome_without_neovim() {
    let project = tempfile::tempdir().unwrap();
    let fake_cli = project.path().join("fake-cli.cmd");
    std::fs::write(
        &fake_cli,
        "@echo off\r\necho {\"protocol_version\":1,\"operation\":\"config_history\",\"status\":\"error\",\"diagnostics\":[{\"code\":\"PROJECT_NOT_INITIALIZED\",\"message\":\"fixture\"}]}\r\nexit /b 2\r\n",
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_m-model-tui");
    let cmd = format!(
        "\"{bin}\" --cli \"{}\" --lang zh-cn",
        fake_cli.display()
    );
    let mut session = ConPtyChild::spawn(
        &cmd,
        project.path(),
        &[
            ("MODEL_MAVEN_NO_NVIM", "1"),
            ("MODEL_MAVEN_REDUCE_MOTION", "1"),
            ("NO_COLOR", "1"),
        ],
        100,
        30,
    );

    session.wait_for("进入工作台", Duration::from_secs(10));
    thread::sleep(Duration::from_millis(120));
    let welcome = session.snapshot();
    assert!(
        welcome.chars().any(|ch| ('\u{2801}'..='\u{28FF}').contains(&ch)),
        "expected UTF-8 Braille Penrose frame on Windows ConPTY welcome screen, got: {:?}",
        &welcome[..welcome.len().min(600)]
    );
    // Enter workbench, then press 'q' to exit cleanly.
    session.send(b"\r");
    let workbench = session.wait_for("设置项目入口", Duration::from_secs(10));
    assert!(
        workbench.contains("↑/↓ 移动"),
        "expected fullscreen interactive workbench menu on Windows ConPTY"
    );
    session.send(b"q");
    let code = session.wait_exit(Duration::from_secs(10));
    assert_eq!(code, 0);
}
