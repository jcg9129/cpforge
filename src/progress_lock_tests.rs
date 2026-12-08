//! Thread-local observations keep unrelated parallel tests out of the counters.
use super::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

#[derive(Clone, Copy, Default)]
struct Counts {
    enabled: bool,
    held: bool,
    allocations: usize,
    renders: usize,
    wakes: usize,
    violations: usize,
}
thread_local! {
    static COUNTS: Cell<Counts> = const { Cell::new(Counts {
        enabled: false, held: false, allocations: 0, renders: 0, wakes: 0, violations: 0,
    }) };
}
fn observe(change: impl FnOnce(&mut Counts)) {
    let _ = COUNTS.try_with(|cell| {
        let mut counts = cell.get();
        if counts.enabled {
            if counts.held {
                counts.violations += 1;
            }
            change(&mut counts);
            cell.set(counts);
        }
    });
}
pub(super) fn render() {
    observe(|counts| counts.renders += 1);
}
pub(super) fn wake() {
    observe(|counts| counts.wakes += 1);
}
fn allocation() {
    observe(|counts| counts.allocations += 1);
}

struct ObservedAllocator;
// SAFETY: all allocations and frees are forwarded unchanged to System. The
// observer uses only Cell counters and never allocates, formats or takes a lock.
unsafe impl GlobalAlloc for ObservedAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        allocation();
        // SAFETY: the caller supplies GlobalAlloc's valid layout.
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        allocation();
        // SAFETY: the caller supplies GlobalAlloc's valid layout.
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        allocation();
        // SAFETY: pointer and layout come unchanged from the caller.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        allocation();
        // SAFETY: pointer, layout and new size come unchanged from the caller.
        unsafe { System.realloc(ptr, layout, size) }
    }
}
#[global_allocator]
static ALLOCATOR: ObservedAllocator = ObservedAllocator;

#[derive(Debug)]
struct Critical;
impl Critical {
    fn enter() -> Self {
        COUNTS.with(|cell| {
            let mut c = cell.get();
            c.held = true;
            cell.set(c);
        });
        Self
    }
}
impl Drop for Critical {
    fn drop(&mut self) {
        COUNTS.with(|cell| {
            let mut c = cell.get();
            c.held = false;
            cell.set(c);
        });
    }
}

// Field destruction releases the real mutex before clearing the marker.
// This also covers early returns and every explicit drop of the guard.
#[derive(Debug)]
pub(super) struct ObservedGuard<'a> {
    guard: std::sync::MutexGuard<'a, State>,
    _critical: Critical,
}
pub(super) fn track(guard: std::sync::MutexGuard<'_, State>) -> ObservedGuard<'_> {
    ObservedGuard {
        guard,
        _critical: Critical::enter(),
    }
}
impl std::ops::Deref for ObservedGuard<'_> {
    type Target = State;
    fn deref(&self) -> &State {
        &self.guard
    }
}
impl std::ops::DerefMut for ObservedGuard<'_> {
    fn deref_mut(&mut self) -> &mut State {
        &mut self.guard
    }
}

fn exercise(final_count: usize) {
    let queue = ProgressQueue::new(MAX_TESTS);
    queue.planned_tests(MAX_TESTS);
    let line = "x".repeat(LINE_BYTES - 1);
    let finals = vec![line.clone(); final_count];
    COUNTS.with(|cell| {
        cell.set(Counts {
            enabled: true,
            ..Counts::default()
        })
    });
    for _ in 0..PROGRESS_ENTRIES {
        assert!(queue.offer("progress"));
    }
    assert!(!queue.offer("full"));
    for i in 0..MAX_TESTS {
        assert_eq!(queue.result(&line), i as u64);
    }
    assert_eq!(queue.close(), (PROGRESS_ENTRIES + 1) as u32);
    assert!(!queue.offer("closed"));
    queue.enqueue_final(&finals, Duration::from_secs(10));
    let counts = COUNTS.with(|cell| {
        let c = cell.get();
        cell.set(Counts::default());
        c
    });
    assert_eq!(counts.violations, 0);
    assert!(counts.allocations > 0);
    assert_eq!(
        counts.renders,
        PROGRESS_ENTRIES + 2 + MAX_TESTS + final_count
    );
    assert_eq!(counts.wakes, PROGRESS_ENTRIES + MAX_TESTS + 1);

    struct CheckedSink {
        queue: ProgressQueue,
        bytes: Arc<std::sync::atomic::AtomicUsize>,
    }
    impl Write for CheckedSink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            assert!(self.queue.0.state.try_lock().is_ok());
            self.bytes.fetch_add(bytes.len(), Ordering::Relaxed);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            assert!(self.queue.0.state.try_lock().is_ok());
            Ok(())
        }
    }
    let bytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut writer = ProgressWriter::with_queue(
        CheckedSink {
            queue: queue.clone(),
            bytes: bytes.clone(),
        },
        queue,
    )
    .unwrap();
    writer.wait().unwrap();
    assert_eq!(
        bytes.load(Ordering::Relaxed),
        (MAX_TESTS + final_count) * LINE_BYTES
    );
}
#[test]
fn prepared_offers_allocate_and_notify_outside_the_queue_lock() {
    exercise(1);
}
#[test]
fn final_batch_preparation_is_outside_the_lock() {
    exercise(237);
}
