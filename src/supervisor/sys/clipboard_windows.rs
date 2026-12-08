//! Win32 clipboard ownership: one message-only owner, no child process.
use std::io;
use std::ptr::{null, null_mut};
use std::time::Duration;

use windows_sys::Win32::Foundation::{GetLastError, GlobalFree, HGLOBAL, HWND, SetLastError};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE};

struct Owner {
    window: HWND,
    open: bool,
    memory: HGLOBAL,
}
impl Drop for Owner {
    fn drop(&mut self) {
        // SAFETY: all resources are exclusively owned on this thread. A
        // successful SetClipboardData clears memory, transferring it to Windows.
        unsafe {
            if !self.memory.is_null() {
                GlobalFree(self.memory);
            }
            if self.open {
                CloseClipboard();
            }
            if !self.window.is_null() {
                DestroyWindow(self.window);
            }
        }
    }
}

/// False is cancellation; every failure retains a Win32 error code.
pub(crate) fn copy_text(text: &str, cancel: &crate::supervisor::CancelToken) -> io::Result<bool> {
    if text.as_bytes().contains(&0) {
        // CF_UNICODETEXT ends at the first NUL. Reject unrepresentable text
        // before opening or clearing the clipboard, preserving its old value.
        return Err(io::Error::from_raw_os_error(
            windows_sys::Win32::Foundation::ERROR_INVALID_DATA as i32,
        ));
    }
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let class: Vec<u16> = "STATIC".encode_utf16().chain([0]).collect();
    // SAFETY: the built-in STATIC class needs no registration; class is
    // NUL-terminated and every optional handle/pointer is null. All calls and
    // owner destruction stay on this thread, without a message loop.
    let window = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            null_mut(),
            null(),
        )
    };
    if window.is_null() {
        return Err(io::Error::last_os_error());
    }
    let mut owner = Owner {
        window,
        open: false,
        memory: null_mut(),
    };
    for attempt in 0..10 {
        if cancel.is_cancelled() {
            return Ok(false);
        }
        // SAFETY: window is a live message-only window owned by this thread.
        if unsafe { OpenClipboard(window) } != 0 {
            owner.open = true;
            break;
        }
        let error = io::Error::last_os_error();
        crate::storage::crash::clipboard_trace("clipboard.open_retry");
        if attempt == 9 {
            return Err(error);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // SAFETY: clipboard is open with our non-null owner. Movable global memory
    // has the exact UTF-16 length including NUL; it is unlocked before transfer.
    unsafe {
        if EmptyClipboard() == 0 {
            return Err(io::Error::last_os_error());
        }
        owner.memory = GlobalAlloc(GMEM_MOVEABLE, wide.len() * size_of::<u16>());
        if owner.memory.is_null() {
            return Err(io::Error::last_os_error());
        }
        let destination = GlobalLock(owner.memory);
        if destination.is_null() {
            return Err(io::Error::last_os_error());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), destination.cast::<u16>(), wide.len());
        // A zero result is normal when the lock count reaches zero.
        SetLastError(0);
        if GlobalUnlock(owner.memory) == 0 && GetLastError() != 0 {
            return Err(io::Error::last_os_error());
        }
        if SetClipboardData(u32::from(CF_UNICODETEXT), owner.memory).is_null() {
            return Err(io::Error::last_os_error());
        }
        owner.memory = null_mut();
        if CloseClipboard() == 0 {
            return Err(io::Error::last_os_error());
        }
        owner.open = false;
        if DestroyWindow(owner.window) == 0 {
            return Err(io::Error::last_os_error());
        }
        owner.window = null_mut();
    }
    Ok(true)
}
