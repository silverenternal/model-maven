//! Windows Console UTF-8 codepage, Virtual Terminal processing, and QuickEdit guard.
//!
//! References:
//! - https://learn.microsoft.com/en-us/windows/console/console-virtual-terminal-sequences
//! - https://learn.microsoft.com/en-us/windows/console/setconsolemode
//! - https://learn.microsoft.com/en-us/windows/console/setconsoleoutputcp

use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE},
    System::Console::{
        ENABLE_EXTENDED_FLAGS, ENABLE_PROCESSED_OUTPUT, ENABLE_QUICK_EDIT_MODE,
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleCP, GetConsoleMode, GetConsoleOutputCP,
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleCP,
        SetConsoleMode, SetConsoleOutputCP,
    },
};

const CP_UTF8: u32 = 65001;

pub(crate) struct ConsoleSessionGuard {
    input_cp: u32,
    output_cp: u32,
    stdin_mode: Option<(HANDLE, u32)>,
    stdout_mode: Option<(HANDLE, u32)>,
    stderr_mode: Option<(HANDLE, u32)>,
}

fn query_mode(std_id: u32) -> Option<(HANDLE, u32)> {
    // SAFETY: GetStdHandle and GetConsoleMode only inspect process console handles.
    unsafe {
        let handle = GetStdHandle(std_id);
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut mode: u32 = 0;
        if GetConsoleMode(handle, &mut mode) == 0 {
            return None;
        }
        Some((handle, mode))
    }
}

impl ConsoleSessionGuard {
    pub(crate) fn install() -> Self {
        // SAFETY: Save active codepages and console modes so they are restored on exit.
        let (input_cp, output_cp) = unsafe { (GetConsoleCP(), GetConsoleOutputCP()) };
        unsafe {
            if input_cp != 0 && input_cp != CP_UTF8 {
                let _ = SetConsoleCP(CP_UTF8);
            }
            if output_cp != 0 && output_cp != CP_UTF8 {
                let _ = SetConsoleOutputCP(CP_UTF8);
            }
        }

        let stdin_mode = query_mode(STD_INPUT_HANDLE);
        if let Some((handle, mode)) = stdin_mode {
            // Clear ENABLE_QUICK_EDIT_MODE (requires ENABLE_EXTENDED_FLAGS) so clicking in
            // legacy conhost does not freeze console writes before raw mouse capture starts.
            let updated = (mode & !ENABLE_QUICK_EDIT_MODE) | ENABLE_EXTENDED_FLAGS;
            unsafe {
                let _ = SetConsoleMode(handle, updated);
            }
        }

        let stdout_mode = query_mode(STD_OUTPUT_HANDLE);
        if let Some((handle, mode)) = stdout_mode {
            let updated = mode | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
            unsafe {
                let _ = SetConsoleMode(handle, updated);
            }
        }

        let stderr_mode = query_mode(STD_ERROR_HANDLE);
        if let Some((handle, mode)) = stderr_mode {
            let updated = mode | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
            unsafe {
                let _ = SetConsoleMode(handle, updated);
            }
        }

        Self {
            input_cp,
            output_cp,
            stdin_mode,
            stdout_mode,
            stderr_mode,
        }
    }
}

impl Drop for ConsoleSessionGuard {
    fn drop(&mut self) {
        unsafe {
            if let Some((handle, mode)) = self.stdin_mode {
                let _ = SetConsoleMode(handle, mode);
            }
            if let Some((handle, mode)) = self.stdout_mode {
                let _ = SetConsoleMode(handle, mode);
            }
            if let Some((handle, mode)) = self.stderr_mode {
                let _ = SetConsoleMode(handle, mode);
            }
            if self.input_cp != 0 && self.input_cp != CP_UTF8 {
                let _ = SetConsoleCP(self.input_cp);
            }
            if self.output_cp != 0 && self.output_cp != CP_UTF8 {
                let _ = SetConsoleOutputCP(self.output_cp);
            }
        }
    }
}
