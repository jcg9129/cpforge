//! Isolated Win32 clipboard and inherited Job Object accounting fixtures.
use super::*;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Barrier, mpsc};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JobObjectBasicAccountingInformation, QueryInformationJobObject,
};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

struct Job(HANDLE);
impl Job {
    fn new() -> Self {
        let handle = unsafe { CreateJobObjectW(null(), null()) };
        assert!(!handle.is_null(), "{}", std::io::Error::last_os_error());
        let job = Self(handle);
        assert_ne!(
            unsafe { AssignProcessToJobObject(job.0, GetCurrentProcess()) },
            0,
            "{}",
            std::io::Error::last_os_error()
        );
        job
    }
    fn total(&self) -> u32 {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        assert_ne!(
            unsafe {
                QueryInformationJobObject(
                    self.0,
                    JobObjectBasicAccountingInformation,
                    (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                    size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                    null_mut(),
                )
            },
            0
        );
        info.TotalProcesses
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct ClipboardOpen;
impl ClipboardOpen {
    fn open() -> Self {
        let deadline = Instant::now() + Duration::from_secs(3);
        while unsafe { OpenClipboard(null_mut()) } == 0 {
            assert!(Instant::now() < deadline, "could not open test clipboard");
            std::thread::sleep(Duration::from_millis(10));
        }
        Self
    }
}
impl Drop for ClipboardOpen {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}
fn read_clipboard() -> String {
    let _open = ClipboardOpen::open();
    let memory = unsafe { GetClipboardData(u32::from(CF_UNICODETEXT)) };
    assert!(!memory.is_null());
    let bytes = unsafe { GlobalSize(memory) };
    let text = unsafe { GlobalLock(memory) }.cast::<u16>();
    assert!(!text.is_null());
    let units = unsafe { std::slice::from_raw_parts(text, bytes / size_of::<u16>()) };
    let end = units.iter().position(|unit| *unit == 0).unwrap();
    let value = String::from_utf16(&units[..end]).unwrap();
    unsafe {
        GlobalUnlock(memory);
    }
    value
}

#[test]
fn clipboard_and_process_count_are_checked_in_an_isolated_runner() {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args([
        "--ignored",
        "--exact",
        "clipboard::windows::windows_clipboard_child",
        "--test-threads=1",
    ]);
    let out = Running::start(&mut command).finish(Duration::from_secs(20));
    assert!(out.status.success(), "{out:?}");
}

#[test]
#[ignore = "launched by the isolated clipboard runner"]
fn windows_clipboard_child() {
    // Only this test runner joins the job. Each cpf inherits it; the delta is
    // its TotalProcesses (cpf alone), independent of earlier invocations.
    let job = Job::new();
    let f = Fixture::new("sources=['main.cpp']\n");
    for stage in [false, true] {
        if stage {
            f.write(
                "cpforge.toml",
                "schema=1\ndefault_language='cpp'\n[languages.cpp.submit]\nargv=['missing-tool']\n",
            );
        }
        let before = job.total();
        let out = f.run(&["submit-prep", "--source-copy", "--json"], 0);
        assert_eq!(
            document(&out, 0)["submission"]["clipboard"]["kind"],
            "not_requested"
        );
        assert_eq!(job.total() - before, 1);
    }
    for text in ["ASCII\n", "Ελληνικά 日本語 🦀\n"] {
        f.write("problems/p/main.cpp", text);
        let before = job.total();
        let out = f.run(&["submit-prep", "--source-copy", "--copy", "--json"], 0);
        let doc = document(&out, 0);
        assert_eq!(doc["submission"]["clipboard"]["kind"], "copied", "{out:?}");
        assert_eq!(read_clipboard(), text);
        assert_eq!(job.total() - before, 1);
    }
    let previous = read_clipboard();
    f.write("problems/p/main.cpp", b"a\0b");
    let before = job.total();
    let out = f.run(&["submit-prep", "--source-copy", "--copy", "--json"], 0);
    let doc = document(&out, 0);
    assert_eq!(doc["submission"]["clipboard"]["kind"], "failed", "{out:?}");
    assert_eq!(doc["submission"]["clipboard"]["reason"], "win32", "{out:?}");
    assert!(
        doc["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning["kind"] == "clipboard")
    );
    assert!(f.version(id(&doc)).exists());
    assert_eq!(
        read_clipboard(),
        previous,
        "NUL rejection cleared the clipboard"
    );
    assert_eq!(job.total() - before, 1);
    f.write("problems/p/main.cpp", "contention\n");
    let barrier = Arc::new(Barrier::new(2));
    let ready = barrier.clone();
    let (release, released) = mpsc::channel();
    let holder = std::thread::spawn(move || {
        let _open = ClipboardOpen::open();
        ready.wait();
        // Publication may take arbitrarily long. Only completion of cpf's
        // attempt (or teardown of this sender on failure) releases the lock.
        let _ = released.recv();
    });
    barrier.wait();
    let before = job.total();
    let mut command = f.command();
    command.args(["submit-prep", "--source-copy", "--copy", "--json"]);
    let out = Running::start(&mut command).finish(Duration::from_secs(5));
    release.send(()).unwrap();
    holder.join().unwrap();
    let doc = document(&out, 0);
    assert_eq!(doc["submission"]["clipboard"]["reason"], "win32", "{out:?}");
    assert!(f.version(id(&doc)).exists());
    assert_eq!(job.total() - before, 1);
    f.write("problems/p/main.cpp", b"\xff\xfe");
    let before = job.total();
    let out = f.run(&["submit-prep", "--source-copy", "--copy", "--json"], 0);
    let doc = document(&out, 0);
    assert_eq!(
        doc["submission"]["clipboard"],
        serde_json::json!({"kind":"skipped", "reason":"not_text"})
    );
    assert!(f.version(id(&doc)).exists());
    assert_eq!(job.total() - before, 1);
}
