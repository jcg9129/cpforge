//! Per-thread allocation accounting includes the output and inflater, while
//! response wire bytes stand in for the transport's fixed read buffer.
use cpforge::http::body::{BodyDecoder, BodyError, DECODED_CAP, Encoding, WIRE_STEP};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    io::Write,
};

struct CountingAllocator;

thread_local! {
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

fn allocated(size: usize) {
    if TRACKING.try_with(Cell::get).unwrap_or(false) {
        LIVE.with(|live| {
            live.set(live.get() + size);
            PEAK.with(|peak| peak.set(peak.get().max(live.get())));
        });
        ALLOCATIONS.with(|count| count.set(count.get() + 1));
    }
}

fn deallocated(size: usize) {
    if TRACKING.try_with(Cell::get).unwrap_or(false) {
        LIVE.with(|live| live.set(live.get().saturating_sub(size)));
    }
}

// SAFETY: Every allocation delegates unchanged to System; accounting never
// allocates and uses only the calling thread's const-initialized cells.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            allocated(layout.size());
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            allocated(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        deallocated(layout.size());
        unsafe { System.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let new_pointer = unsafe { System.realloc(pointer, layout, size) };
        if !new_pointer.is_null() {
            // realloc replaces the allocator-visible live allocation.
            deallocated(layout.size());
            allocated(size);
        }
        new_pointer
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

fn measure(wire: &[u8]) -> (Result<usize, BodyError>, usize, usize) {
    LIVE.with(|live| live.set(0));
    PEAK.with(|peak| peak.set(0));
    ALLOCATIONS.with(|count| count.set(0));
    TRACKING.with(|tracking| tracking.set(true));
    let result = decode_measured(wire);
    TRACKING.with(|tracking| tracking.set(false));
    (result, PEAK.with(Cell::get), ALLOCATIONS.with(Cell::get))
}

fn decode_measured(wire: &[u8]) -> Result<usize, BodyError> {
    // Include the transport read buffer in the measured response overhead.
    let mut buffer = vec![0; WIRE_STEP].into_boxed_slice();
    let mut decoder = BodyDecoder::new(Encoding::Gzip, None)?;
    for chunk in wire.chunks(WIRE_STEP) {
        buffer[..chunk.len()].copy_from_slice(chunk);
        decoder.push(&buffer[..chunk.len()], || Ok(()))?;
    }
    decoder.finish().map(|body| body.len())
}

#[test]
fn response_heap_is_bounded_for_headers_members_and_bombs() {
    let plain = gzip(b"x");
    let mut maximal_headers = plain[..10].to_vec();
    maximal_headers[3] = 4 | 8 | 16 | 2;
    maximal_headers.extend_from_slice(&u16::MAX.to_le_bytes());
    maximal_headers.resize(maximal_headers.len() + usize::from(u16::MAX), b'e');
    maximal_headers.resize(maximal_headers.len() + 1024, b'n');
    maximal_headers.push(0);
    maximal_headers.resize(maximal_headers.len() + 1024, b'c');
    maximal_headers.push(0);
    let mut crc = flate2::Crc::new();
    crc.update(&maximal_headers);
    maximal_headers.extend_from_slice(&(crc.sum() as u16).to_le_bytes());
    maximal_headers.extend_from_slice(&plain[10..]);
    let mut many_members = gzip(b"").repeat(100_000);
    many_members.extend_from_slice(&plain);
    let mut expanded = vec![b'x'; DECODED_CAP];
    let exact_cap = gzip(&expanded);
    expanded.push(b'x');
    let bomb = gzip(&expanded);
    let (_, _, single_allocations) = measure(&plain);
    for (wire, expected, limit, same_allocations) in [
        (&maximal_headers, Ok(1), 256 * 1024, true),
        (&many_members, Ok(1), 256 * 1024, true),
        (&exact_cap, Ok(DECODED_CAP), DECODED_CAP + 256 * 1024, false),
        (
            &bomb,
            Err(BodyError::TooLargeDecoded),
            DECODED_CAP + 256 * 1024,
            false,
        ),
    ] {
        let (result, peak, allocations) = measure(wire);
        assert_eq!(result, expected);
        assert!(peak <= limit, "response peak: {peak}");
        if same_allocations {
            assert_eq!(
                allocations, single_allocations,
                "members must reuse the inflater"
            );
        }
    }
}
