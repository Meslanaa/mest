//! Mest's allocator for small blocks.
//!
//! Rust hands the size back when it frees memory, so blocks need no header: a block of 24 bytes
//! takes 24 bytes. Bigger requests, and those with an unusual alignment, go to the system.
//!
//! - Memory is reserved in arenas of 4 MB and handed out in pages of 16 KB. All blocks of a page
//!   have the same size, and the page of a block is found by rounding its address down.
//! - Every thread has a heap, which owns pages. Only the owner touches a page's free list, so the
//!   usual case needs no lock and no atomic operation.
//! - A block that another thread frees goes onto the page's `remote` list. The first one also puts
//!   the page onto the owner's `returned` list, where the owner looks before it takes a new page.
//! - The owner may sleep for long. If many pages wait for it, the thread that frees the last
//!   block of a page gives the memory of the blocks back to the system itself.
//! - When the process ends, Windows stops all other threads wherever they are, also while they
//!   hold the lock. The last thread then goes on without it, see `Lock::lock`.
//! - When a thread ends, its heap waits as a whole for the next new thread. Heaps are never freed,
//!   so a page's owner always stays valid.

use super::huge;
use super::os::{self, Lock};
use core::alloc::Layout;
use core::cell::UnsafeCell;
use core::mem::size_of;
use core::ptr::{self, null_mut};
use core::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, Ordering};

const PAGE: usize = 16 << 10;
const ARENA_PAGES: usize = 256;
/// Pages that are committed in one go.
const RUN: usize = 8;
/// Free pages that stay committed for the next use, at first and at most. The limit grows when
/// a program needs again what it gave back, and is never more than half of what it has.
const KEEP: usize = 64;
const KEEP_MOST: usize = 4096;
/// The largest block that is handled here.
const SMALL: usize = 2048;
const CLASSES: usize = 28;
/// So many pages may wait for their owner before other threads give memory back.
const WAITING: u32 = 64;
/// The smallest unit of memory that can be given back.
const MEMORY_PAGE: usize = 4 << 10;
const FIRST: usize = size_of::<Page>().next_multiple_of(16);

/// The blocks of a page that other threads freed, in one word: the place of the first one in the
/// page, how many there are, and with how many the whole page is free. The last number is 0 as
/// long as the owner uses the page.
#[derive(Clone, Copy, PartialEq)]
struct Remote {
    first: u16,
    count: u16,
    all: u16,
}

impl Remote {
    const NONE: Remote = Remote { first: 0, count: 0, all: 0 };
    /// Values of `first`: another thread is giving the memory of the blocks back, or has done so.
    const GIVING: u16 = 1;
    const GIVEN: u16 = 2;

    fn pack(self) -> u64 {
        self.first as u64 | (self.count as u64) << 16 | (self.all as u64) << 32
    }
    fn unpack(v: u64) -> Remote {
        Remote { first: v as u16, count: (v >> 16) as u16, all: (v >> 32) as u16 }
    }
}

/// A free block holds the pointer to the next one.
struct Block {
    next: *mut Block,
}

#[repr(C)]
struct Page {
    // Used only by the owner.
    free: *mut Block,
    /// Start of the part that was never used.
    fresh: usize,
    end: usize,
    /// Blocks handed out, including those on `remote`. One more for a current page.
    used: u32,
    class: u16,
    /// Size of the blocks.
    size: u16,
    /// Neighbors in the list of pages with free blocks.
    next: *mut Page,
    prev: *mut Page,
    listed: bool,
    // Set when the page gets its owner.
    owner: *mut Heap,
    arena: *mut Arena,
    // Used by other threads.
    remote: AtomicU64,
    /// Next page on the owner's `returned` list.
    returned: *mut Page,
}

pub struct Heap {
    /// The page that allocations of a class come from. It is not in the list below.
    current: [*mut Page; CLASSES],
    /// Other pages with free blocks.
    partial: [*mut Page; CLASSES],
    /// Pages with blocks that other threads freed.
    returned: AtomicPtr<Page>,
    /// About how many those are.
    waiting: AtomicU32,
    /// Next heap without a thread.
    idle: *mut Heap,
}

struct Arena {
    base: *mut u8,
    /// One bit per page that is not committed.
    unused: [u64; ARENA_PAGES / 64],
    /// Next arena with such pages.
    next: *mut Arena,
    listed: bool,
}

/// What the threads share.
struct Shared {
    /// Pages that were committed but never used.
    fresh: [(*mut Page, *mut Arena); RUN],
    fresh_count: usize,
    /// Free pages that were used before, linked by `next`.
    free: *mut Page,
    free_count: usize,
    /// How many of those to keep.
    keep: usize,
    /// Pages that belong to the program, and those given back since the last commit.
    committed: usize,
    given_back: usize,
    arenas: *mut Arena,
    idle: *mut Heap,
}

struct Global {
    lock: Lock,
    shared: UnsafeCell<Shared>,
}
unsafe impl Sync for Global {}

static GLOBAL: Global = Global {
    lock: Lock::new(),
    shared: UnsafeCell::new(Shared {
        fresh: [NONE; RUN],
        fresh_count: 0,
        free: null_mut(),
        free_count: 0,
        keep: KEEP,
        committed: 0,
        given_back: 0,
        arenas: null_mut(),
        idle: null_mut(),
    }),
};

/// A page that is always full, so that a new heap needs no special case.
struct Full(UnsafeCell<Page>);
unsafe impl Sync for Full {}
static FULL: Full = Full(UnsafeCell::new(Page {
    free: null_mut(),
    fresh: 0,
    end: 0,
    used: 1,
    class: 0,
    size: 1,
    next: null_mut(),
    prev: null_mut(),
    listed: false,
    owner: null_mut(),
    arena: null_mut(),
    remote: AtomicU64::new(0),
    returned: null_mut(),
}));

#[inline]
fn small(layout: Layout) -> bool {
    layout.size() <= SMALL && layout.align() <= 16
}

/// Sizes up to 64 go in steps of 8, larger ones in four steps per doubling.
#[inline]
fn class_of(layout: Layout) -> usize {
    // With an alignment of 16 the size has to be a multiple of 16. All sizes above 64 are.
    let size = if layout.align() > 8 { (layout.size() + 15) & !15 } else { layout.size() };
    if size <= 64 {
        size.saturating_sub(1) >> 3
    } else {
        let top = (size - 1).ilog2() as usize;
        8 + (top - 6) * 4 + (((size - 1) >> (top - 2)) & 3)
    }
}

const fn size_of_class(class: usize) -> usize {
    if class < 8 { (class + 1) * 8 } else { (5 + class % 4) << (4 + (class - 8) / 4) }
}

#[inline]
pub unsafe fn alloc(layout: Layout) -> *mut u8 {
    if !small(layout) {
        return unsafe { if huge::huge(layout) && os::in_program() { huge::alloc(layout.size(), false) } else { os::alloc(layout) } };
    }
    let class = class_of(layout);
    let heap = os::heap();
    if !heap.is_null() {
        unsafe {
            let page = *at(&raw mut (*heap).current, class);
            let block = (*page).free;
            if !block.is_null() {
                (*page).free = (*block).next;
                (*page).used += 1;
                return block.cast();
            }
        }
    }
    if heap.is_null() && !os::in_program() {
        return unsafe { os::alloc(layout) };
    }
    unsafe { alloc_slow(heap, class) }
}

#[inline(never)]
pub unsafe fn alloc_zeroed(layout: Layout) -> *mut u8 {
    if !small(layout) || !os::in_program() {
        return unsafe { if huge::huge(layout) && os::in_program() { huge::alloc(layout.size(), false) } else { os::alloc_zeroed(layout) } };
    }
    unsafe {
        let p = alloc(layout);
        if !p.is_null() {
            p.write_bytes(0, layout.size());
        }
        p
    }
}

#[inline]
pub unsafe fn dealloc(p: *mut u8, layout: Layout) {
    if !small(layout) {
        return unsafe { if huge::huge(layout) && os::in_program() { huge::dealloc(p) } else { os::dealloc(p, layout) } };
    }
    unsafe {
        let page = page_of(p);
        let block: *mut Block = p.cast();
        let heap = os::heap();
        if heap.is_null() && !os::in_program() {
            return os::dealloc(p, layout);
        }
        if (*page).owner != heap {
            return dealloc_remote(page, block);
        }
        (*block).next = (*page).free;
        (*page).free = block;
        (*page).used -= 1;
        // The page has to join the list again, or it may have become empty.
        if !(*page).listed || (*page).used == 0 {
            changed(heap, page);
        }
    }
}

#[inline(never)]
pub unsafe fn realloc(p: *mut u8, old: Layout, size: usize) -> *mut u8 {
    unsafe {
        if !os::in_program() {
            return os::realloc(p, old, size);
        }
        let new = Layout::from_size_align_unchecked(size, old.align());
        if small(old) && small(new) && class_of(old) == class_of(new) {
            return p;
        }
        let to_huge = huge::huge(new);
        if !small(old) && !small(new) {
            match (huge::huge(old), to_huge) {
                (false, false) => return os::realloc(p, old, size),
                (true, true) => return huge::realloc(p, old.size(), size),
                _ => {}
            }
        }
        // The block moves to another kind of memory. One that grew will probably grow again.
        let q = if to_huge { huge::alloc(size, true) } else { alloc(new) };
        if !q.is_null() {
            ptr::copy_nonoverlapping(p, q, old.size().min(size));
            dealloc(p, old);
        }
        q
    }
}

#[inline]
fn page_of(p: *mut u8) -> *mut Page {
    p.map_addr(|a| a & !(PAGE - 1)).cast()
}

/// Takes a block from the part of the page that was never used.
#[inline]
unsafe fn take_fresh(page: *mut Page) -> *mut u8 {
    unsafe {
        let size = (*page).size as usize;
        let at = (*page).fresh;
        if at + size > (*page).end {
            return null_mut();
        }
        (*page).fresh = at + size;
        (*page).used += 1;
        page.cast::<u8>().add(at)
    }
}

#[cold]
#[inline(never)]
unsafe fn alloc_slow(mut heap: *mut Heap, class: usize) -> *mut u8 {
    unsafe {
        if heap.is_null() {
            heap = start_thread();
            if heap.is_null() {
                return null_mut();
            }
        }
        let mut page = *at(&raw mut (*heap).current, class);
        if (*page).free.is_null() {
            let p = take_fresh(page);
            if !p.is_null() {
                return p;
            }
            // The page is full. It is in no list until one of its blocks is freed.
            if page != full() {
                (*page).listed = false;
                (*page).used -= 1;
                retire(page);
                *at(&raw mut (*heap).current, class) = full();
            }
            collect(heap);
            page = *at(&raw mut (*heap).partial, class);
            if page.is_null() {
                page = new_page(heap, class);
                if page.is_null() {
                    return null_mut();
                }
            } else {
                unlink(heap, page);
            }
            // The current page counts as listed and holds one extra use, so that freeing its
            // blocks never leaves the quick path.
            (*page).listed = true;
            (*page).used += 1;
            *at(&raw mut (*heap).current, class) = page;
        }
        let block = (*page).free;
        if block.is_null() {
            return take_fresh(page);
        }
        (*page).free = (*block).next;
        (*page).used += 1;
        block.cast()
    }
}

/// The entry for a class. Classes come from `class_of` or a page and are always in range.
#[inline]
unsafe fn at(list: *mut [*mut Page; CLASSES], class: usize) -> *mut *mut Page {
    unsafe { list.cast::<*mut Page>().add(class) }
}

fn full() -> *mut Page {
    FULL.0.get()
}

/// Puts a page where it belongs after blocks were freed.
#[cold]
#[inline(never)]
unsafe fn changed(heap: *mut Heap, page: *mut Page) {
    unsafe {
        let class = (*page).class as usize;
        if *at(&raw mut (*heap).current, class) == page {
            return;
        }
        if (*page).used == 0 {
            if (*page).listed {
                unlink(heap, page);
            }
            release(page);
        } else if !(*page).listed {
            let next = *at(&raw mut (*heap).partial, class);
            (*page).prev = null_mut();
            (*page).next = next;
            if !next.is_null() {
                (*next).prev = page;
            }
            *at(&raw mut (*heap).partial, class) = page;
            (*page).listed = true;
            // The owner uses the page again. A block of it was in use until now, so no other
            // thread can be giving it back.
            (*page).remote.fetch_and(u32::MAX as u64, Ordering::AcqRel);
        }
    }
}

unsafe fn unlink(heap: *mut Heap, page: *mut Page) {
    unsafe {
        let (prev, next) = ((*page).prev, (*page).next);
        if prev.is_null() {
            *at(&raw mut (*heap).partial, (*page).class as usize) = next;
        } else {
            (*prev).next = next;
        }
        if !next.is_null() {
            (*next).prev = prev;
        }
        (*page).listed = false;
    }
}

/// Tells other threads how many blocks are in use, now that the owner leaves the page alone.
unsafe fn retire(page: *mut Page) {
    unsafe {
        let mut now = (*page).remote.load(Ordering::Relaxed);
        loop {
            let mut remote = Remote::unpack(now);
            // If all blocks are free already, the owner is about to find the page.
            if remote.count as u32 == (*page).used {
                return;
            }
            remote.all = (*page).used as u16;
            match (*page).remote.compare_exchange_weak(now, remote.pack(), Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => return,
                Err(other) => now = other,
            }
        }
    }
}

#[inline(never)]
unsafe fn dealloc_remote(page: *mut Page, block: *mut Block) {
    unsafe {
        // Read first: once the block is on the list, the page may be gone at any time.
        let owner = (*page).owner;
        let mut now = (*page).remote.load(Ordering::Relaxed);
        let (before, give) = loop {
            let before = Remote::unpack(now);
            let mut after = before;
            after.count += 1;
            let give = after.count == before.all && (*owner).waiting.load(Ordering::Relaxed) >= WAITING;
            if give {
                after.first = Remote::GIVING;
            } else {
                (*block).next = if before.first == 0 { null_mut() } else { page.byte_add(before.first as usize).cast() };
                after.first = (block.addr() - page.addr()) as u16;
            }
            match (*page).remote.compare_exchange_weak(now, after.pack(), Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => break (before, give),
                Err(other) => now = other,
            }
        };
        if give {
            // No block is in use, and the owner waits for `GIVEN`, so the page is ours for now.
            // Its head stays, because it may be on the owner's list.
            os::decommit(page.byte_add(MEMORY_PAGE).cast(), PAGE - MEMORY_PAGE);
            (*page).remote.store(Remote { first: Remote::GIVEN, ..Remote::NONE }.pack(), Ordering::Release);
        }
        if before.first != 0 {
            return;
        }
        // This was the first block, so tell the owner. The page stays until the owner has seen
        // it, because the owner takes blocks only from pages on this list.
        (*owner).waiting.fetch_add(1, Ordering::Relaxed);
        let mut first = (*owner).returned.load(Ordering::Relaxed);
        loop {
            (*page).returned = first;
            match (*owner).returned.compare_exchange_weak(first, page, Ordering::Release, Ordering::Relaxed) {
                Ok(_) => return,
                Err(now) => first = now,
            }
        }
    }
}

/// Takes back the blocks that other threads freed.
unsafe fn collect(heap: *mut Heap) {
    unsafe {
        if (*heap).returned.load(Ordering::Relaxed).is_null() {
            return;
        }
        (*heap).waiting.store(0, Ordering::Relaxed);
        let mut page = (*heap).returned.swap(null_mut(), Ordering::Acquire);
        while !page.is_null() {
            // Taking the blocks allows other threads to put the page onto the list again.
            let next = (*page).returned;
            let mut now = (*page).remote.load(Ordering::Acquire);
            let remote = loop {
                if Remote::unpack(now).first == Remote::GIVING {
                    if os::ending() {
                        // The other thread was stopped and will never finish.
                        break Remote::NONE;
                    }
                    // This takes one system call. The other thread may have lost its core.
                    os::pause();
                    now = (*page).remote.load(Ordering::Acquire);
                    continue;
                }
                match (*page).remote.compare_exchange_weak(now, 0, Ordering::AcqRel, Ordering::Acquire) {
                    Ok(_) => break Remote::unpack(now),
                    Err(other) => now = other,
                }
            };
            if remote == Remote::NONE {
                // Left alone, the process is ending.
            } else if remote.first == Remote::GIVEN {
                give_back(page);
            } else {
                let first: *mut Block = page.byte_add(remote.first as usize).cast();
                let mut last = first;
                while !(*last).next.is_null() {
                    last = (*last).next;
                }
                (*last).next = (*page).free;
                (*page).free = first;
                (*page).used -= remote.count as u32;
                changed(heap, page);
            }
            page = next;
        }
    }
}

unsafe fn new_page(heap: *mut Heap, class: usize) -> *mut Page {
    unsafe {
        let (page, arena) = take_page();
        if !page.is_null() {
            let size = size_of_class(class);
            page.write(Page {
                free: null_mut(),
                fresh: FIRST,
                end: PAGE - (PAGE - FIRST) % size,
                used: 0,
                class: class as u16,
                size: size as u16,
                next: null_mut(),
                prev: null_mut(),
                listed: false,
                owner: heap,
                arena,
                remote: AtomicU64::new(0),
                returned: null_mut(),
            });
        }
        page
    }
}

const NONE: (*mut Page, *mut Arena) = (null_mut(), null_mut());

#[optimize(size)]
#[inline(never)]
unsafe fn take_page() -> (*mut Page, *mut Arena) {
    unsafe {
        let Some(guard) = GLOBAL.lock.lock() else {
            // Nothing that the threads share can be used any more, but what runs now may still
            // need memory. The system starts every reservation at a multiple of 64 KB.
            let page = os::reserve(PAGE);
            return if !page.is_null() && os::commit(page, PAGE) { (page.cast(), null_mut()) } else { NONE };
        };
        let shared = GLOBAL.shared.get();
        if (*shared).free.is_null() && (*shared).fresh_count == 0 {
            // Before the program grows, look for memory that ended threads left behind.
            let heap = left_behind(shared);
            if !heap.is_null() {
                drop(guard);
                trim(heap);
                let Some(guard) = GLOBAL.lock.lock() else { return NONE };
                (*heap).idle = (*shared).idle;
                (*shared).idle = heap;
                let page = free_page(shared);
                drop(guard);
                return page;
            }
        }
        let page = free_page(shared);
        drop(guard);
        page
    }
}

#[optimize(size)]
unsafe fn free_page(shared: *mut Shared) -> (*mut Page, *mut Arena) {
    unsafe {
        let page = (*shared).free;
        if !page.is_null() {
            (*shared).free = (*page).next;
            (*shared).free_count -= 1;
            return (page, (*page).arena);
        }
        if (*shared).fresh_count == 0 && !commit(shared) {
            return NONE;
        }
        (*shared).fresh_count -= 1;
        *(&raw mut (*shared).fresh).cast::<(*mut Page, *mut Arena)>().add((*shared).fresh_count)
    }
}

/// Finds a heap without a thread in which other threads freed something.
#[optimize(size)]
unsafe fn left_behind(shared: *mut Shared) -> *mut Heap {
    unsafe {
        let mut link = &raw mut (*shared).idle;
        for _ in 0..16 {
            let heap = *link;
            if heap.is_null() {
                break;
            }
            if !(*heap).returned.load(Ordering::Relaxed).is_null() {
                *link = (*heap).idle;
                return heap;
            }
            link = &raw mut (*heap).idle;
        }
        null_mut()
    }
}

/// Gets new pages from the system.
#[optimize(size)]
#[inline(never)]
unsafe fn commit(shared: *mut Shared) -> bool {
    unsafe {
        if (*shared).given_back > 0 {
            (*shared).given_back = 0;
            (*shared).keep = ((*shared).keep * 4).min(KEEP_MOST);
        }
        let mut arena = (*shared).arenas;
        if arena.is_null() {
            arena = os::alloc(Layout::new::<Arena>()).cast();
            if arena.is_null() {
                return false;
            }
            let base = os::reserve(PAGE * ARENA_PAGES);
            if base.is_null() {
                os::dealloc(arena.cast(), Layout::new::<Arena>());
                return false;
            }
            arena.write(Arena { base, unused: [u64::MAX; ARENA_PAGES / 64], next: null_mut(), listed: true });
            (*shared).arenas = arena;
        }
        // An arena on the list has at least one unused page.
        let mut word = (&raw mut (*arena).unused).cast::<u64>();
        let mut index = 0;
        while *word == 0 {
            word = word.add(1);
            index += 64;
        }
        let bits = *word;
        let bit = bits.trailing_zeros() as usize;
        let run = ((bits >> bit).trailing_ones() as usize).min(RUN);
        let base = (*arena).base.add((index + bit) * PAGE);
        if !os::commit(base, run * PAGE) {
            return false;
        }
        *word &= !(((1 << run) - 1) << bit);
        if (*arena).unused == [0; ARENA_PAGES / 64] {
            (*shared).arenas = (*arena).next;
            (*arena).listed = false;
        }
        // The lowest page is used first.
        for i in 0..run {
            *(&raw mut (*shared).fresh).cast::<(*mut Page, *mut Arena)>().add(i) = (base.add((run - 1 - i) * PAGE).cast(), arena);
        }
        (*shared).fresh_count = run;
        (*shared).committed += run;
        true
    }
}

#[optimize(size)]
unsafe fn release(page: *mut Page) {
    unsafe {
        let Some(_guard) = GLOBAL.lock.lock() else { return };
        if (*page).arena.is_null() {
            return;
        }
        let shared = GLOBAL.shared.get();
        let keep = (*shared).keep.min(((*shared).committed / 2).max(KEEP));
        if (*shared).free_count < keep {
            (*page).next = (*shared).free;
            (*shared).free = page;
            (*shared).free_count += 1;
            return;
        }
        uncommit(page);
    }
}

/// Like `release`, for a page whose blocks have no memory any more.
#[optimize(size)]
unsafe fn give_back(page: *mut Page) {
    let Some(_guard) = GLOBAL.lock.lock() else { return };
    unsafe { uncommit(page) };
}

#[optimize(size)]
unsafe fn uncommit(page: *mut Page) {
    unsafe {
        let arena = (*page).arena;
        let shared = GLOBAL.shared.get();
        (*shared).committed -= 1;
        (*shared).given_back += 1;
        os::decommit(page.cast(), PAGE);
        let index = (page.addr() - (*arena).base.addr()) / PAGE;
        *(&raw mut (*arena).unused).cast::<u64>().add(index / 64) |= 1 << (index % 64);
        if !(*arena).listed {
            (*arena).listed = true;
            (*arena).next = (*shared).arenas;
            (*shared).arenas = arena;
        }
    }
}

/// Gives back every page without blocks.
#[optimize(size)]
unsafe fn trim(heap: *mut Heap) {
    unsafe {
        collect(heap);
        for class in 0..CLASSES {
            let page = *at(&raw mut (*heap).current, class);
            if page != full() && (*page).used == 1 {
                *at(&raw mut (*heap).current, class) = full();
                release(page);
            }
        }
    }
}

#[optimize(size)]
#[inline(never)]
unsafe fn start_thread() -> *mut Heap {
    unsafe {
        let mut heap = null_mut();
        if let Some(_guard) = GLOBAL.lock.lock() {
            let shared = GLOBAL.shared.get();
            heap = (*shared).idle;
            if !heap.is_null() {
                (*shared).idle = (*heap).idle;
            }
        }
        if heap.is_null() {
            heap = os::alloc(Layout::new::<Heap>()).cast();
            if heap.is_null() {
                return heap;
            }
            heap.write(Heap {
                current: [full(); CLASSES],
                partial: [null_mut(); CLASSES],
                returned: AtomicPtr::new(null_mut()),
                waiting: AtomicU32::new(0),
                idle: null_mut(),
            });
        }
        os::set_heap(heap);
        heap
    }
}

/// Called when a thread ends. The next new thread goes on with its heap.
#[optimize(size)]
pub unsafe fn end_thread(heap: *mut Heap) {
    unsafe {
        trim(heap);
        let Some(_guard) = GLOBAL.lock.lock() else { return };
        let shared = GLOBAL.shared.get();
        (*heap).idle = (*shared).idle;
        (*shared).idle = heap;
    }
}
