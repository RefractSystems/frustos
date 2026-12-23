//! Safe binary and counting semaphore veneers over `freertos-rs`.

use core::ffi::c_void;

use crate::ffi::{
    queue_handle_to_gen_pub, queue_send_blocking, xQueueGenericCreate, xQueueGenericCreateStatic,
    xQueueGenericSendFromISR, xQueueSemaphoreTake,
};
use crate::kernel::GenHandle;
use crate::queue::QueueKind;
use crate::sync::{assert_can_block, assert_task_context, TaskContext};
use crate::types::{
    BaseType, QueueHandle, StaticQueue, TickType, UBaseType, PD_FALSE, PD_TRUE, PORT_MAX_DELAY,
};

fn gen_to_raw(handle: GenHandle) -> QueueHandle {
    QueueHandle(handle.to_raw_u32() as usize as *mut c_void)
}

/// Binary semaphore (initial count 0).
///
/// ```compile_fail
/// use freertos_rs::sync::BinarySemaphore;
///
/// fn requires_context(s: &BinarySemaphore) {
///     let _ = s.give();
/// }
/// ```
pub struct BinarySemaphore {
    handle: GenHandle,
}

// SAFETY: Semaphore operations synchronize via `KERNEL` critical-section lock.
unsafe impl Sync for BinarySemaphore {}
// SAFETY: Semaphore handles can be transferred across tasks.
unsafe impl Send for BinarySemaphore {}

impl BinarySemaphore {
    /// Creates a dynamically allocated binary semaphore.
    #[must_use]
    pub fn new(_ctx: &TaskContext) -> Option<Self> {
        assert_task_context("BinarySemaphore::new");
        // SAFETY: Validated task context above.
        let raw = unsafe { xQueueGenericCreate(1, 0, QueueKind::BinarySemaphore as u8) };
        let handle = queue_handle_to_gen_pub(raw)?;
        Some(Self { handle })
    }

    /// Creates a binary semaphore backed by `'static mut` storage.
    #[must_use]
    pub fn new_static(_ctx: &TaskContext, control: &'static mut StaticQueue) -> Option<Self> {
        assert_task_context("BinarySemaphore::new_static");
        // SAFETY: `control` is `'static mut` and properly aligned.
        let raw = unsafe {
            xQueueGenericCreateStatic(
                1,
                0,
                core::ptr::null_mut(),
                control,
                QueueKind::BinarySemaphore as u8,
            )
        };
        let handle = queue_handle_to_gen_pub(raw)?;
        Some(Self { handle })
    }

    /// Returns the underlying generational kernel handle.
    #[must_use]
    pub const fn raw_handle(&self) -> GenHandle {
        self.handle
    }

    /// Gives (signals) the semaphore without blocking.
    #[must_use]
    pub fn give(&self, _ctx: &TaskContext) -> bool {
        assert_task_context("BinarySemaphore::give");
        queue_send_blocking(self.handle, &[], 0, false)
    }

    /// Takes (waits for) the semaphore, blocking up to `PORT_MAX_DELAY`.
    #[must_use]
    pub fn take(&self, ctx: &TaskContext) -> bool {
        self.take_timeout(ctx, PORT_MAX_DELAY)
    }

    /// Attempts to take the semaphore without blocking.
    #[must_use]
    pub fn try_take(&self, ctx: &TaskContext) -> bool {
        self.take_timeout(ctx, 0)
    }

    /// Takes the semaphore, blocking up to `ticks`.
    #[must_use]
    pub fn take_timeout(&self, _ctx: &TaskContext, ticks: TickType) -> bool {
        assert_can_block("BinarySemaphore::take_timeout", ticks);
        // SAFETY: Verified blocking context above.
        unsafe { xQueueSemaphoreTake(gen_to_raw(self.handle), ticks) == PD_TRUE }
    }

    /// Gives the semaphore from an ISR, returning `(given, higher_priority_task_woken)`.
    ///
    /// # Safety
    /// Must only be called from an ISR within permitted interrupt priority bounds.
    #[must_use]
    pub unsafe fn give_from_isr(&self) -> (bool, bool) {
        let mut woken: BaseType = PD_FALSE;
        // SAFETY: Caller guarantees valid ISR context.
        let rc = unsafe {
            xQueueGenericSendFromISR(
                gen_to_raw(self.handle),
                core::ptr::null(),
                &raw mut woken,
                PD_FALSE,
            )
        };
        (rc == PD_TRUE, woken != PD_FALSE)
    }
}

/// Counting semaphore with bounded maximum count and initial count.
pub struct CountingSemaphore {
    handle: GenHandle,
}

// SAFETY: Semaphore operations synchronize via `KERNEL` critical-section lock.
unsafe impl Sync for CountingSemaphore {}
// SAFETY: Semaphore handles can be transferred across tasks.
unsafe impl Send for CountingSemaphore {}

impl CountingSemaphore {
    /// Creates a dynamically allocated counting semaphore.
    #[must_use]
    pub fn new(_ctx: &TaskContext, max_count: UBaseType, initial_count: UBaseType) -> Option<Self> {
        assert_task_context("CountingSemaphore::new");
        if max_count == 0 || initial_count > max_count {
            return None;
        }
        // SAFETY: Validated non-zero max_count and task context.
        let raw = unsafe { xQueueGenericCreate(max_count, 0, QueueKind::CountingSemaphore as u8) };
        let handle = queue_handle_to_gen_pub(raw)?;
        let sem = Self { handle };
        for _ in 0..initial_count {
            if !queue_send_blocking(sem.handle, &[], 0, false) {
                break;
            }
        }
        Some(sem)
    }

    /// Returns the underlying generational kernel handle.
    #[must_use]
    pub const fn raw_handle(&self) -> GenHandle {
        self.handle
    }

    /// Gives (increments) the semaphore.
    #[must_use]
    pub fn give(&self, _ctx: &TaskContext) -> bool {
        assert_task_context("CountingSemaphore::give");
        queue_send_blocking(self.handle, &[], 0, false)
    }

    /// Takes (decrements) the semaphore, blocking up to `PORT_MAX_DELAY`.
    #[must_use]
    pub fn take(&self, ctx: &TaskContext) -> bool {
        self.take_timeout(ctx, PORT_MAX_DELAY)
    }

    /// Attempts to take the semaphore without blocking.
    #[must_use]
    pub fn try_take(&self, ctx: &TaskContext) -> bool {
        self.take_timeout(ctx, 0)
    }

    /// Takes the semaphore, blocking up to `ticks`.
    #[must_use]
    pub fn take_timeout(&self, _ctx: &TaskContext, ticks: TickType) -> bool {
        assert_can_block("CountingSemaphore::take_timeout", ticks);
        // SAFETY: Verified blocking context above.
        unsafe { xQueueSemaphoreTake(gen_to_raw(self.handle), ticks) == PD_TRUE }
    }

    /// Gives the semaphore from an ISR, returning `(given, higher_priority_task_woken)`.
    ///
    /// # Safety
    /// Must only be called from an ISR within permitted interrupt priority bounds.
    #[must_use]
    pub unsafe fn give_from_isr(&self) -> (bool, bool) {
        let mut woken: BaseType = PD_FALSE;
        // SAFETY: Caller guarantees valid ISR context.
        let rc = unsafe {
            xQueueGenericSendFromISR(
                gen_to_raw(self.handle),
                core::ptr::null(),
                &raw mut woken,
                PD_FALSE,
            )
        };
        (rc == PD_TRUE, woken != PD_FALSE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::reset_test_port;

    struct TestStatic<T>(core::cell::UnsafeCell<T>);
    // SAFETY: Unit test owns exclusive access to static semaphore buffer.
    unsafe impl<T> Sync for TestStatic<T> {}

    static STATIC_BIN_CTRL: TestStatic<StaticQueue> =
        TestStatic(core::cell::UnsafeCell::new(StaticQueue::new()));

    #[test]
    fn binary_and_counting_semaphores_work() {
        reset_test_port();
        // SAFETY: Unit test runs in a valid task context.
        let ctx = unsafe { TaskContext::assume() };

        let bin = BinarySemaphore::new(&ctx).expect("binary sem");
        assert_ne!(bin.raw_handle().to_raw_u32(), 0);
        assert!(!bin.try_take(&ctx));
        assert!(bin.give(&ctx));
        assert!(!bin.give(&ctx));
        assert!(bin.try_take(&ctx));
        assert!(!bin.try_take(&ctx));

        // SAFETY: Valid semaphore handle in ISR test path.
        let (given, _) = unsafe { bin.give_from_isr() };
        assert!(given);
        assert!(bin.try_take(&ctx));

        // SAFETY: Unit test owns exclusive access to STATIC_BIN_CTRL.
        let ctrl = unsafe { &mut *STATIC_BIN_CTRL.0.get() };
        let sbin = BinarySemaphore::new_static(&ctx, ctrl).expect("static binary sem");
        assert!(sbin.give(&ctx));
        assert!(sbin.try_take(&ctx));

        assert!(CountingSemaphore::new(&ctx, 0, 0).is_none());
        assert!(CountingSemaphore::new(&ctx, 2, 3).is_none());
        let cnt = CountingSemaphore::new(&ctx, 2, 1).expect("counting sem");
        assert_ne!(cnt.raw_handle().to_raw_u32(), 0);
        assert!(cnt.try_take(&ctx));
        assert!(!cnt.try_take(&ctx));
        assert!(cnt.give(&ctx));
        // SAFETY: Valid counting semaphore handle in ISR test path.
        let (g2, _) = unsafe { cnt.give_from_isr() };
        assert!(g2);
        assert!(!cnt.give(&ctx));
        assert!(cnt.try_take(&ctx));
        assert!(cnt.try_take(&ctx));
    }
}
