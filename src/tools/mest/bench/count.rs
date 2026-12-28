//! Counts every allocation and prints the totals to stderr when the program ends.
//! Used by the `count` feature of the test programs; a normal build does not contain it.
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

struct Counting;
#[global_allocator]
static COUNTING: Counting = Counting;

static CALLS: AtomicU64 = AtomicU64::new(0);
static GROWS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE: AtomicU64 = AtomicU64::new(0);
static PEAK: AtomicU64 = AtomicU64::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    fn atexit(callback: extern "C" fn()) -> i32;
}

extern "C" fn print() {
    let v = [&CALLS, &GROWS, &BYTES, &PEAK].map(|n| n.load(Relaxed));
    let mut text = [0; 200];
    let mut rest = &mut text[..];
    let _ = writeln!(rest, "allocations={} grows={} bytes={} peak={}", v[0], v[1], v[2], v[3]);
    let used = 200 - rest.len();
    let _ = std::io::stderr().write_all(&text[..used]);
}

fn add(size: usize) {
    BYTES.fetch_add(size as u64, Relaxed);
    PEAK.fetch_max(LIVE.fetch_add(size as u64, Relaxed) + size as u64, Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !STARTED.swap(true, Relaxed) {
            unsafe { atexit(print) };
        }
        CALLS.fetch_add(1, Relaxed);
        add(layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        CALLS.fetch_add(1, Relaxed);
        add(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as u64, Relaxed);
        unsafe { System.dealloc(p, layout) }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        GROWS.fetch_add(1, Relaxed);
        LIVE.fetch_sub(layout.size() as u64, Relaxed);
        add(size);
        unsafe { System.realloc(p, layout, size) }
    }
}
