//! Optional Rust `#[global_allocator]` adapter backed by `pvPortMalloc`/`vPortFree`.
//!
//! Deliberately refuses ISR allocations (returns null) and skips ISR deallocations
//! so an interrupt can never corrupt an in-progress task-context heap operation.

use core::alloc::{GlobalAlloc, Layout};
use core::ptr::null_mut;

use crate::ffi::{pvPortMalloc, vPortFree};

/// Rust `GlobalAlloc` adapter delegating to `freertos-rs` heap primitives.
pub struct FreeRtosAllocator;

// SAFETY: `pvPortMalloc`/`vPortFree` are serialized by `HEAP_META` (`KernelLock`)
// and ISR calls are rejected before touching the heap.
unsafe impl GlobalAlloc for FreeRtosAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if crate::port::is_inside_interrupt() || layout.size() == 0 || layout.align() > 8 {
            return null_mut();
        }
        pvPortMalloc(layout.size()).cast::<u8>()
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        if crate::port::is_inside_interrupt() || ptr.is_null() {
            return;
        }
        // SAFETY: `ptr` was allocated by `pvPortMalloc` in task context.
        unsafe { vPortFree(ptr.cast()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::{reset_test_port, set_inside_interrupt};

    #[test]
    fn allocator_works_in_task_and_refuses_isr() {
        reset_test_port();
        let alloc = FreeRtosAllocator;
        let layout = Layout::from_size_align(32, 8).expect("layout");

        // SAFETY: Task context; layout is valid and non-zero.
        let ptr = unsafe { alloc.alloc(layout) };
        assert!(!ptr.is_null());
        // SAFETY: `ptr` was allocated by `alloc.alloc(layout)`.
        unsafe { alloc.dealloc(ptr, layout) };

        set_inside_interrupt(true);
        // SAFETY: ISR context safely returns null without touching heap.
        assert!(unsafe { alloc.alloc(layout) }.is_null());
        // SAFETY: ISR dealloc is a safe no-op.
        unsafe { alloc.dealloc(ptr, layout) };
        set_inside_interrupt(false);
        // SAFETY: Null pointer dealloc is a safe no-op.
        unsafe { alloc.dealloc(null_mut(), layout) };
        // SAFETY: Re-testing dealloc in task context.
        unsafe { alloc.dealloc(ptr, layout) };
    }
}
