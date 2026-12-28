//! The default global allocator of Mest on 64-bit Windows.
//!
//! `System` is still the Windows heap, and this allocator uses it for medium blocks. A program
//! can go back to it with `#[global_allocator] static HEAP: System = System;`.

mod heap;
mod huge;

pub use heap::{alloc, alloc_zeroed, dealloc, realloc};
pub use os::end_thread;

/// What the allocator needs from the system and the runtime.
mod os {
    use super::heap::{self, Heap};
    use crate::cell::Cell;
    use crate::ffi::c_void;
    use crate::ptr::null_mut;
    pub use crate::sys::alloc::{alloc, alloc_zeroed, dealloc, realloc};
    use crate::sys::sync::Mutex;
    use crate::sys::thread_local::guard;

    const MEM_COMMIT: u32 = 0x1000;
    const MEM_RESERVE: u32 = 0x2000;
    const MEM_DECOMMIT: u32 = 0x4000;
    const MEM_RELEASE: u32 = 0x8000;
    const PAGE_NOACCESS: u32 = 1;
    const PAGE_READWRITE: u32 = 4;

    windows_link::link!("kernel32.dll" "system" fn VirtualAlloc(address: *const c_void, size: usize, kind: u32, access: u32) -> *mut c_void);
    windows_link::link!("kernel32.dll" "system" fn VirtualFree(address: *mut c_void, size: usize, kind: u32) -> i32);

    /// The library's own lock, because `std::sync::Mutex` also keeps track of panics.
    pub struct Lock(Mutex);
    pub struct Guard<'a>(&'a Mutex);

    impl Lock {
        pub const fn new() -> Lock {
            Lock(Mutex::new())
        }
        pub fn lock(&self) -> Guard<'_> {
            self.0.lock();
            Guard(&self.0)
        }
    }

    impl Drop for Guard<'_> {
        fn drop(&mut self) {
            // SAFETY: the guard exists only while the lock is held.
            unsafe { self.0.unlock() };
        }
    }

    #[thread_local]
    static HEAP: Cell<*mut Heap> = Cell::new(null_mut());

    /// The heap of this thread, or null if it has none yet.
    #[inline]
    pub fn heap() -> *mut Heap {
        HEAP.get()
    }

    pub fn set_heap(heap: *mut Heap) {
        HEAP.set(heap);
        guard::enable();
    }

    /// Called when a thread is over, after the destructors of its variables.
    pub fn end_thread() {
        let heap = HEAP.replace(null_mut());
        if !heap.is_null() {
            // SAFETY: the thread no longer knows its heap.
            unsafe { heap::end_thread(heap) };
        }
    }

    /// Lets another thread run for a moment.
    pub fn pause() {
        crate::thread::yield_now();
    }

    pub unsafe fn reserve(size: usize) -> *mut u8 {
        unsafe { VirtualAlloc(null_mut(), size, MEM_RESERVE, PAGE_NOACCESS).cast() }
    }

    pub unsafe fn unreserve(p: *mut u8) {
        unsafe { VirtualFree(p.cast(), 0, MEM_RELEASE) };
    }

    pub unsafe fn commit(p: *mut u8, size: usize) -> bool {
        unsafe { !VirtualAlloc(p.cast(), size, MEM_COMMIT, PAGE_READWRITE).is_null() }
    }

    pub unsafe fn decommit(p: *mut u8, size: usize) {
        unsafe { VirtualFree(p.cast(), size, MEM_DECOMMIT) };
    }
}
