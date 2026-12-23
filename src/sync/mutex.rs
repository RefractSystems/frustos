//! RAII priority-inheritance mutex veneer over `freertos-rs` mutexes.

use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};

use crate::ffi::{
    queue_handle_to_gen_pub, queue_send_blocking, xQueueCreateMutex, xQueueGenericCreateStatic,
    xQueueSemaphoreTake,
};
use crate::kernel::GenHandle;
use crate::queue::QueueKind;
use crate::sync::{assert_can_block, assert_task_context, TaskContext};
use crate::types::{QueueHandle, StaticQueue, TickType, PD_TRUE, PORT_MAX_DELAY};

/// Mutual exclusion primitive with priority inheritance and RAII guard release.
///
/// ```compile_fail
/// use freertos_rs::sync::Mutex;
///
/// fn requires_context(m: &Mutex<u32>) {
///     let _ = m.try_lock();
/// }
/// ```
///
/// ```compile_fail
/// use freertos_rs::sync::MutexGuard;
///
/// fn guard_not_send<T: Send>() {}
/// guard_not_send::<MutexGuard<'_, u32>>();
/// ```
pub struct Mutex<T> {
    handle: GenHandle,
    data: UnsafeCell<T>,
}

// SAFETY: `Mutex<T>` serializes access to `T` via the kernel mutex.
unsafe impl<T: Send> Sync for Mutex<T> {}
// SAFETY: `Mutex<T>` can be moved between tasks when `T: Send`.
unsafe impl<T: Send> Send for Mutex<T> {}

fn gen_to_raw(handle: GenHandle) -> QueueHandle {
    QueueHandle(handle.to_raw_u32() as usize as *mut c_void)
}

impl<T> Mutex<T> {
    /// Creates a new dynamically allocated mutex protecting `value`.
    #[must_use]
    pub fn new(_ctx: &TaskContext, value: T) -> Option<Self> {
        assert_task_context("Mutex::new");
        // SAFETY: Verified task context above.
        let raw = unsafe { xQueueCreateMutex(QueueKind::Mutex as u8) };
        let handle = queue_handle_to_gen_pub(raw)?;
        Some(Self {
            handle,
            data: UnsafeCell::new(value),
        })
    }

    /// Creates a mutex backed by caller-owned `'static mut` storage.
    #[must_use]
    pub fn new_static(
        _ctx: &TaskContext,
        value: T,
        control: &'static mut StaticQueue,
    ) -> Option<Self> {
        assert_task_context("Mutex::new_static");
        // SAFETY: `control` is `'static mut` and properly aligned.
        let raw = unsafe {
            xQueueGenericCreateStatic(1, 0, core::ptr::null_mut(), control, QueueKind::Mutex as u8)
        };
        let handle = queue_handle_to_gen_pub(raw)?;
        Some(Self {
            handle,
            data: UnsafeCell::new(value),
        })
    }

    /// Returns the underlying generational kernel handle.
    #[must_use]
    pub const fn raw_handle(&self) -> GenHandle {
        self.handle
    }

    /// Acquires the mutex, blocking up to `PORT_MAX_DELAY`.
    #[must_use]
    pub fn lock(&self, ctx: &TaskContext) -> Option<MutexGuard<'_, T>> {
        self.lock_timeout(ctx, PORT_MAX_DELAY)
    }

    /// Attempts to acquire the mutex without blocking.
    #[must_use]
    pub fn try_lock(&self, ctx: &TaskContext) -> Option<MutexGuard<'_, T>> {
        self.lock_timeout(ctx, 0)
    }

    /// Acquires the mutex, blocking up to `ticks`.
    #[must_use]
    pub fn lock_timeout(&self, _ctx: &TaskContext, ticks: TickType) -> Option<MutexGuard<'_, T>> {
        assert_can_block("Mutex::lock_timeout", ticks);
        // SAFETY: Verified blocking context above; handle is a valid kernel mutex.
        let ok = unsafe { xQueueSemaphoreTake(gen_to_raw(self.handle), ticks) } == PD_TRUE;
        if ok {
            Some(MutexGuard {
                mutex: self,
                _not_send: PhantomData,
            })
        } else {
            None
        }
    }
}

/// RAII lock guard for [`Mutex<T>`]. Releases the kernel mutex on [`Drop`].
///
/// Intentionally `!Send` so priority inheritance unwinds on the acquiring task.
pub struct MutexGuard<'a, T> {
    mutex: &'a Mutex<T>,
    _not_send: PhantomData<*mut ()>,
}

impl<T> Deref for MutexGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        // SAFETY: `MutexGuard` holds the kernel mutex exclusively.
        unsafe { &*self.mutex.data.get() }
    }
}

impl<T> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: `MutexGuard` holds the kernel mutex exclusively.
        unsafe { &mut *self.mutex.data.get() }
    }
}

impl<T> Drop for MutexGuard<'_, T> {
    fn drop(&mut self) {
        let released = queue_send_blocking(self.mutex.handle, &[], 0, false);
        assert!(released, "MutexGuard::drop failed to release mutex");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::reset_test_port;

    struct TestStatic<T>(core::cell::UnsafeCell<T>);
    // SAFETY: Unit test owns exclusive access to static mutex buffer.
    unsafe impl<T> Sync for TestStatic<T> {}

    static STATIC_MTX_CTRL: TestStatic<StaticQueue> =
        TestStatic(core::cell::UnsafeCell::new(StaticQueue::new()));

    #[test]
    fn mutex_lock_unlock_and_try_lock() {
        reset_test_port();
        crate::sync::ensure_test_task_running();
        // SAFETY: Unit test runs in a valid task context.
        let ctx = unsafe { TaskContext::assume() };
        let m = Mutex::new(&ctx, 10_u32).expect("mutex created");
        assert_ne!(m.raw_handle().to_raw_u32(), 0);

        {
            let mut g = m.try_lock(&ctx).expect("first lock succeeds");
            assert_eq!(*g, 10);
            *g = 25;
            assert!(m.try_lock(&ctx).is_none());
        }

        let g2 = m.try_lock(&ctx).expect("re-lock after drop succeeds");
        assert_eq!(*g2, 25);
    }

    #[test]
    fn static_mutex_works() {
        reset_test_port();
        crate::sync::ensure_test_task_running();
        // SAFETY: Unit test runs in a valid task context.
        let ctx = unsafe { TaskContext::assume() };
        // SAFETY: Unit test owns exclusive access to STATIC_MTX_CTRL.
        let ctrl = unsafe { &mut *STATIC_MTX_CTRL.0.get() };
        let m = Mutex::new_static(&ctx, 5_u32, ctrl).expect("static mutex created");
        assert_eq!(*m.try_lock(&ctx).expect("lock"), 5);
    }
}
