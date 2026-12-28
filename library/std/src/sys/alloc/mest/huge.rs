//! Mest's allocator for big blocks, such as the buffer of a long list.
//!
//! A list that grows gets a new buffer of twice the size again and again. Here a growing block
//! reserves far more addresses than it needs, which costs nothing, and then memory is added at
//! its end. Nothing is copied, and old and new buffer do not exist at the same time.

use super::os;
use core::alloc::Layout;
use core::ptr::{self, null_mut};
use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// The smallest block that is handled here. The system also maps blocks of this size one by one.
const HUGE: usize = 512 << 10;
/// How many times its size a growing block reserves.
const ROOM: usize = 32;
/// What a block reserves that has already grown to `LONG`. It then hardly ever has to move.
const LONG: usize = 16 << 20;
const LONG_ROOM: usize = 256 << 30;
/// No extra addresses for new blocks once the program has reserved this many.
const MOST: usize = 16 << 40;
const MEMORY_PAGE: usize = 4 << 10;
/// Moving a block gives the old memory back in steps of this size.
const STEP: usize = 4 << 20;

static RESERVED: AtomicUsize = AtomicUsize::new(0);

/// Lies in front of the block.
#[repr(C, align(64))]
struct Head {
    reserved: usize,
    committed: usize,
}
const HEAD: usize = size_of::<Head>();

#[inline]
pub fn huge(layout: Layout) -> bool {
    layout.size() >= HUGE && layout.align() <= HEAD
}

/// The memory a block of this size takes. Sizes are at most `isize::MAX`, so this cannot overflow.
fn memory(size: usize) -> usize {
    (HEAD + size).next_multiple_of(MEMORY_PAGE)
}

/// The block is zeroed.
#[optimize(size)]
pub unsafe fn alloc(size: usize, grows: bool) -> *mut u8 {
    unsafe {
        let committed = memory(size);
        let mut reserved = committed;
        let mut base = null_mut::<u8>();
        if grows {
            let least = if committed >= LONG { LONG_ROOM } else { 0 };
            let room = committed.saturating_mul(ROOM).max(least);
            if RESERVED.load(Relaxed).saturating_add(room) <= MOST {
                reserved = room;
                base = os::reserve(room);
            }
        }
        if base.is_null() {
            reserved = committed;
            base = os::reserve(committed);
        }
        if base.is_null() {
            return base;
        }
        if !os::commit(base, committed) {
            os::unreserve(base);
            return null_mut();
        }
        RESERVED.fetch_add(reserved, Relaxed);
        base.cast::<Head>().write(Head { reserved, committed });
        base.add(HEAD)
    }
}

#[optimize(size)]
pub unsafe fn dealloc(p: *mut u8) {
    unsafe {
        let base = p.sub(HEAD);
        RESERVED.fetch_sub((*base.cast::<Head>()).reserved, Relaxed);
        os::unreserve(base);
    }
}

/// Both sizes must be huge.
#[optimize(size)]
pub unsafe fn realloc(p: *mut u8, old: usize, new: usize) -> *mut u8 {
    unsafe {
        let base = p.sub(HEAD);
        let head: *mut Head = base.cast();
        let (had, need) = ((*head).committed, memory(new));
        if need < had {
            os::decommit(base.add(need), had - need);
            (*head).committed = need;
            return p;
        }
        if need <= (*head).reserved {
            if need > had {
                if !os::commit(base.add(had), need - had) {
                    return null_mut();
                }
                (*head).committed = need;
            }
            return p;
        }
        let q = alloc(new, true);
        if q.is_null() {
            return q;
        }
        // Both blocks start at the same place in a memory page. Copy step by step and give the
        // old memory back meanwhile, so that the program never holds the content twice.
        let mut done = 0;
        while old - done > STEP {
            ptr::copy_nonoverlapping(p.add(done), q.add(done), STEP);
            // The first memory page stays, because the head is in it.
            let from = if done == 0 { MEMORY_PAGE } else { done };
            os::decommit(base.add(from), done + STEP - from);
            done += STEP;
        }
        ptr::copy_nonoverlapping(p.add(done), q.add(done), old - done);
        dealloc(p);
        q
    }
}
