//! Gives freed large picture buffers back to the system at once.
//!
//! On macOS the system allocator keeps freed large blocks mapped after they
//! are dropped, so a batch of scans or photos leaves hundreds of megabytes of
//! empty allocator memory in the app process. Large Rust allocations on macOS
//! are therefore mapped directly and unmapped as soon as they are freed, with
//! no cache and no lock. Smaller allocations keep using the system allocator.

use std::alloc::{GlobalAlloc, Layout, System};

/// Debug-only live and high-water heap counters for memory guards in tests.
#[cfg(debug_assertions)]
mod heap_stats {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);
    static PEAK_BYTES: AtomicUsize = AtomicUsize::new(0);

    pub(super) fn allocated(bytes: usize) {
        let live = LIVE_BYTES
            .fetch_add(bytes, Ordering::Relaxed)
            .wrapping_add(bytes);
        PEAK_BYTES.fetch_max(live, Ordering::Relaxed);
    }

    pub(super) fn freed(bytes: usize) {
        let _ = LIVE_BYTES.fetch_sub(bytes, Ordering::Relaxed);
    }

    pub(super) fn resized(old: usize, new: usize) {
        if new >= old {
            allocated(new - old);
        } else {
            freed(old - new);
        }
    }

    pub(super) fn live() -> usize {
        LIVE_BYTES.load(Ordering::Relaxed)
    }

    pub(super) fn peak() -> usize {
        PEAK_BYTES.load(Ordering::Relaxed)
    }

    pub(super) fn reset_peak() -> usize {
        let live = live();
        PEAK_BYTES.store(live, Ordering::Relaxed);
        live
    }
}

#[cfg(not(debug_assertions))]
mod heap_stats {
    #[inline]
    pub(super) fn allocated(_bytes: usize) {}

    #[inline]
    pub(super) fn freed(_bytes: usize) {}

    #[inline]
    pub(super) fn resized(_old: usize, _new: usize) {}
}

/// Allocations at least this large are picture buffers, not UI state.
#[cfg(target_os = "macos")]
const LARGE_ALLOCATION_BYTES: usize = 1024 * 1024;
/// macOS pages are 4 KiB on Intel and 16 KiB on Apple silicon.
#[cfg(target_os = "macos")]
const MAPPING_ALIGNMENT: usize = 16 * 1024;
/// An mmap result is only page aligned; larger alignments keep the system
/// allocator.
#[cfg(target_os = "macos")]
const MAX_MAPPED_ALIGN: usize = 4096;

pub struct PictureAllocator;

#[cfg(target_os = "macos")]
mod large {
    use super::{LARGE_ALLOCATION_BYTES, MAPPING_ALIGNMENT, MAX_MAPPED_ALIGN};
    use std::alloc::Layout;
    #[cfg(debug_assertions)]
    use std::cell::Cell;
    use std::ffi::c_void;

    const PROT_READ: i32 = 1;
    const PROT_WRITE: i32 = 2;
    const MAP_PRIVATE: i32 = 0x0002;
    const MAP_ANON: i32 = 0x1000;
    const MAP_FAILED: *mut c_void = usize::MAX as *mut c_void;

    extern "C" {
        fn mmap(
            address: *mut c_void,
            length: usize,
            protection: i32,
            flags: i32,
            descriptor: i32,
            offset: i64,
        ) -> *mut c_void;
        fn munmap(address: *mut c_void, length: usize) -> i32;
    }

    #[cfg(debug_assertions)]
    thread_local! {
        static MAPPED_BYTES: Cell<usize> = const { Cell::new(0) };
    }

    #[cfg(debug_assertions)]
    fn add_mapped_bytes(delta: usize, subtract: bool) {
        MAPPED_BYTES.with(|bytes| {
            let current = bytes.get();
            bytes.set(if subtract {
                current.saturating_sub(delta)
            } else {
                current.saturating_add(delta)
            });
        });
    }

    pub(super) fn applies(layout: Layout) -> bool {
        layout.size() >= LARGE_ALLOCATION_BYTES && layout.align() <= MAX_MAPPED_ALIGN
    }

    pub(super) fn mapped_len(size: usize) -> Option<usize> {
        let rounded = size.checked_add(MAPPING_ALIGNMENT - 1)?;
        Some(rounded & !(MAPPING_ALIGNMENT - 1))
    }

    pub(super) unsafe fn map(size: usize) -> *mut u8 {
        let Some(len) = mapped_len(size) else {
            return std::ptr::null_mut();
        };
        let pointer = unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_ANON,
                -1,
                0,
            )
        };
        if pointer == MAP_FAILED || pointer.is_null() {
            if pointer != MAP_FAILED {
                unsafe {
                    let _ = munmap(pointer, len);
                }
            }
            return std::ptr::null_mut();
        }
        #[cfg(debug_assertions)]
        add_mapped_bytes(len, false);
        pointer.cast()
    }

    pub(super) unsafe fn unmap(pointer: *mut u8, size: usize) -> bool {
        let Some(len) = mapped_len(size) else {
            return false;
        };
        let result = unsafe { munmap(pointer.cast::<c_void>(), len) };
        if result != 0 {
            return false;
        }
        #[cfg(debug_assertions)]
        add_mapped_bytes(len, true);
        true
    }

    pub(super) unsafe fn allocate(layout: Layout) -> *mut u8 {
        unsafe { map(layout.size()) }
    }

    pub(super) unsafe fn deallocate(pointer: *mut u8, layout: Layout) {
        let unmapped = unsafe { unmap(pointer, layout.size()) };
        debug_assert!(unmapped, "munmap failed for {} bytes", layout.size());
    }

    #[cfg(all(test, debug_assertions))]
    pub(super) fn mapped_bytes() -> usize {
        MAPPED_BYTES.with(Cell::get)
    }
}

unsafe impl GlobalAlloc for PictureAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        #[cfg(target_os = "macos")]
        if large::applies(layout) {
            let pointer = unsafe { large::allocate(layout) };
            if !pointer.is_null() {
                heap_stats::allocated(layout.size());
            }
            return pointer;
        }
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            heap_stats::allocated(layout.size());
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        #[cfg(target_os = "macos")]
        if large::applies(layout) {
            // A fresh anonymous mmap is already zero, so touching every page
            // here would only add faults to buffers that are partly filled.
            let pointer = unsafe { large::allocate(layout) };
            if !pointer.is_null() {
                heap_stats::allocated(layout.size());
            }
            return pointer;
        }
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            heap_stats::allocated(layout.size());
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        #[cfg(target_os = "macos")]
        if large::applies(layout) {
            unsafe { large::deallocate(pointer, layout) };
            heap_stats::freed(layout.size());
            return;
        }
        unsafe { System.dealloc(pointer, layout) };
        heap_stats::freed(layout.size());
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        #[cfg(target_os = "macos")]
        {
            let Ok(new_layout) = Layout::from_size_align(new_size, layout.align()) else {
                return std::ptr::null_mut();
            };
            let was_large = large::applies(layout);
            let now_large = large::applies(new_layout);
            match (was_large, now_large) {
                (false, false) => {
                    let new_pointer = unsafe { System.realloc(pointer, layout, new_size) };
                    if !new_pointer.is_null() {
                        heap_stats::resized(layout.size(), new_size);
                    }
                    new_pointer
                }
                (false, true) => {
                    let new_pointer = unsafe { large::allocate(new_layout) };
                    if new_pointer.is_null() {
                        return new_pointer;
                    }
                    let copy = layout.size().min(new_size);
                    unsafe {
                        std::ptr::copy_nonoverlapping(pointer, new_pointer, copy);
                        System.dealloc(pointer, layout);
                    }
                    heap_stats::resized(layout.size(), new_size);
                    new_pointer
                }
                (true, false) => {
                    let new_pointer = unsafe { System.alloc(new_layout) };
                    if new_pointer.is_null() {
                        return new_pointer;
                    }
                    let copy = layout.size().min(new_size);
                    unsafe {
                        std::ptr::copy_nonoverlapping(pointer, new_pointer, copy);
                        large::deallocate(pointer, layout);
                    }
                    heap_stats::resized(layout.size(), new_size);
                    new_pointer
                }
                (true, true) => {
                    let new_pointer = unsafe { large::allocate(new_layout) };
                    if new_pointer.is_null() {
                        return new_pointer;
                    }
                    let copy = layout.size().min(new_size);
                    unsafe {
                        std::ptr::copy_nonoverlapping(pointer, new_pointer, copy);
                        large::deallocate(pointer, layout);
                    }
                    heap_stats::resized(layout.size(), new_size);
                    new_pointer
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let new_pointer = unsafe { System.realloc(pointer, layout, new_size) };
            if !new_pointer.is_null() {
                heap_stats::resized(layout.size(), new_size);
            }
            new_pointer
        }
    }
}

/// Debug-only heap counters used by tests with a per-file memory guard.
#[cfg(debug_assertions)]
pub mod testing {
    pub fn heap_live_bytes() -> usize {
        super::heap_stats::live()
    }

    pub fn reset_heap_peak() -> usize {
        super::heap_stats::reset_peak()
    }

    pub fn heap_peak_bytes() -> usize {
        super::heap_stats::peak()
    }
}

#[global_allocator]
static PICTURE_ALLOCATOR: PictureAllocator = PictureAllocator;

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::large;
    use super::*;
    use std::sync::{Mutex, MutexGuard};

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn lock() -> MutexGuard<'static, ()> {
        TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn layout(size: usize, align: usize) -> Layout {
        Layout::from_size_align(size, align).expect("valid layout")
    }

    unsafe fn write_pattern(pointer: *mut u8, len: usize, seed: u8) {
        for index in 0..len {
            unsafe {
                pointer
                    .add(index)
                    .write(seed.wrapping_add((index % 251) as u8));
            }
        }
    }

    unsafe fn check_pattern(pointer: *const u8, len: usize, seed: u8) {
        for index in 0..len {
            let value = unsafe { pointer.add(index).read() };
            assert_eq!(
                value,
                seed.wrapping_add((index % 251) as u8),
                "byte {index} changed"
            );
        }
    }

    #[test]
    fn large_buffers_freed_without_reading_do_not_stay_mapped() {
        let _guard = lock();
        let before = large::mapped_bytes();
        for index in 0..200usize {
            let mut buffer = vec![0u8; 1024 * 1024 + index * 4096];
            buffer[0] = 1;
            drop(buffer);
        }
        let remaining = large::mapped_bytes().saturating_sub(before);
        eprintln!("{remaining} bytes of freed large buffers still mapped with no reading");
        assert_eq!(
            remaining, 0,
            "freed buffers must not stay mapped without a reading"
        );
    }

    #[test]
    fn realloc_handles_every_size_class_and_keeps_contents() {
        let _guard = lock();
        let baseline = large::mapped_bytes();

        // Small to small goes through System.realloc.
        let small = layout(64, 8);
        let pointer = unsafe { PICTURE_ALLOCATOR.alloc(small) };
        assert!(!pointer.is_null());
        unsafe { write_pattern(pointer, 64, 3) };
        let grown = unsafe { PICTURE_ALLOCATOR.realloc(pointer, small, 128) };
        assert!(!grown.is_null());
        unsafe { check_pattern(grown, 64, 3) };
        let small_bigger = layout(128, 8);
        unsafe {
            grown.add(64).write_bytes(0xab, 128 - 64);
            assert_eq!(grown.add(127).read(), 0xab);
            PICTURE_ALLOCATOR.dealloc(grown, small_bigger);
        }
        assert_eq!(large::mapped_bytes(), baseline);

        // Small to large maps a buffer and keeps the old bytes.
        let pointer = unsafe { PICTURE_ALLOCATOR.alloc(small) };
        assert!(!pointer.is_null());
        unsafe { write_pattern(pointer, 64, 5) };
        let large_size = 2 * 1024 * 1024 + 123;
        let large_layout = layout(large_size, 8);
        let mapped = unsafe { PICTURE_ALLOCATOR.realloc(pointer, small, large_size) };
        assert!(!mapped.is_null());
        assert!(large::mapped_bytes() >= baseline + large_size);
        unsafe { check_pattern(mapped, 64, 5) };
        unsafe {
            mapped.add(large_size - 1).write(0x5a);
            assert_eq!(mapped.add(large_size - 1).read(), 0x5a);
            PICTURE_ALLOCATOR.dealloc(mapped, large_layout);
        }
        assert_eq!(large::mapped_bytes(), baseline);

        // Large to small copies back into the system allocator.
        let small_size = 333;
        let small_layout = layout(small_size, 16);
        let large_layout = layout(large_size, 16);
        let mapped = unsafe { PICTURE_ALLOCATOR.alloc(large_layout) };
        assert!(!mapped.is_null());
        assert_eq!(mapped as usize % 16, 0);
        unsafe { write_pattern(mapped, large_size, 7) };
        let shrunk = unsafe { PICTURE_ALLOCATOR.realloc(mapped, large_layout, small_size) };
        assert!(!shrunk.is_null());
        assert_eq!(large::mapped_bytes(), baseline);
        unsafe { check_pattern(shrunk, small_size, 7) };
        unsafe { PICTURE_ALLOCATOR.dealloc(shrunk, small_layout) };

        // Large to large maps the new size and keeps the old bytes.
        let bigger_size = 3 * 1024 * 1024 + 77;
        let bigger_layout = layout(bigger_size, 16);
        let mapped = unsafe { PICTURE_ALLOCATOR.alloc(large_layout) };
        assert!(!mapped.is_null());
        unsafe { write_pattern(mapped, large_size, 9) };
        let grown = unsafe { PICTURE_ALLOCATOR.realloc(mapped, large_layout, bigger_size) };
        assert!(!grown.is_null());
        assert!(large::mapped_bytes() >= baseline + bigger_size);
        unsafe { check_pattern(grown, large_size, 9) };
        unsafe {
            grown.add(bigger_size - 1).write(0x11);
            PICTURE_ALLOCATOR.dealloc(grown, bigger_layout);
        }
        assert_eq!(large::mapped_bytes(), baseline);
    }

    #[test]
    fn large_allocations_are_zeroed_and_aligned() {
        let _guard = lock();
        let baseline = large::mapped_bytes();
        let size = 2 * 1024 * 1024 + 1;
        let block = layout(size, 4096);
        let pointer = unsafe { PICTURE_ALLOCATOR.alloc_zeroed(block) };
        assert!(!pointer.is_null());
        assert_eq!(pointer as usize % 4096, 0);
        let bytes = unsafe { std::slice::from_raw_parts(pointer, size) };
        assert!(bytes.iter().all(|&byte| byte == 0));
        assert!(large::mapped_bytes() >= baseline + size);
        unsafe { PICTURE_ALLOCATOR.dealloc(pointer, block) };
        assert_eq!(large::mapped_bytes(), baseline);

        let small = layout(128, 32);
        let pointer = unsafe { PICTURE_ALLOCATOR.alloc_zeroed(small) };
        assert!(!pointer.is_null());
        assert_eq!(pointer as usize % 32, 0);
        let bytes = unsafe { std::slice::from_raw_parts(pointer, 128) };
        assert!(bytes.iter().all(|&byte| byte == 0));
        unsafe { PICTURE_ALLOCATOR.dealloc(pointer, small) };
    }

    #[test]
    fn mapping_length_rounds_up_and_rejects_overflow() {
        let _guard = lock();
        const ALIGN: usize = 16 * 1024;
        assert_eq!(large::mapped_len(0), Some(0));
        assert_eq!(large::mapped_len(1), Some(ALIGN));
        assert_eq!(large::mapped_len(ALIGN - 1), Some(ALIGN));
        assert_eq!(large::mapped_len(ALIGN), Some(ALIGN));
        assert_eq!(large::mapped_len(ALIGN + 1), Some(2 * ALIGN));
        assert_eq!(large::mapped_len(1024 * 1024), Some(1024 * 1024));
        assert_eq!(large::mapped_len(usize::MAX - ALIGN + 2), None);
        assert_eq!(large::mapped_len(usize::MAX), None);
    }

    #[test]
    fn mmap_and_munmap_failures_are_reported() {
        let _guard = lock();
        let baseline = large::mapped_bytes();
        let impossible = unsafe { large::map(isize::MAX as usize) };
        assert!(impossible.is_null());
        assert_eq!(large::mapped_bytes(), baseline);
        assert!(unsafe { large::map(usize::MAX) }.is_null());
        assert!(!unsafe { large::unmap(std::ptr::dangling_mut::<u8>(), 1024 * 1024) });
        assert_eq!(large::mapped_bytes(), baseline);

        let size = 1024 * 1024;
        let pointer = unsafe { large::map(size) };
        assert!(!pointer.is_null());
        assert!(large::mapped_bytes() >= baseline + size);
        assert!(unsafe { large::unmap(pointer, size) });
        assert_eq!(large::mapped_bytes(), baseline);
    }
}
