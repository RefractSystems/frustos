//! Safe software timer veneer over `freertos-rs` timers.

use core::ffi::{c_char, c_void};

use crate::ffi::{
    pvTimerGetTimerID, timer_handle_to_gen_pub, xTimerCreate, xTimerCreateStatic, xTimerDelete,
    xTimerReset, xTimerStart, xTimerStop, StaticTimer as FfiStaticTimer, TimerHandle,
};
use crate::kernel::GenHandle;
use crate::sync::{assert_task_context, TaskContext};
use crate::types::{TickType, PD_FALSE, PD_TRUE};

/// Software timer callback signature.
pub type TimerCallback = unsafe extern "C" fn(TimerHandle);

fn gen_to_raw(handle: GenHandle) -> TimerHandle {
    TimerHandle(handle.to_raw_u32() as usize as *mut c_void)
}

/// Safe wrapper for a `FreeRTOS` software timer.
pub struct Timer {
    handle: GenHandle,
}

// SAFETY: Timer operations synchronize via `KERNEL` critical-section lock.
unsafe impl Sync for Timer {}
// SAFETY: Timer handles can be transferred across tasks.
unsafe impl Send for Timer {}

impl Timer {
    /// Creates a dynamically allocated software timer.
    ///
    /// # Safety
    /// Caller must ensure `timer_id` (if dereferenced by `callback`) remains valid
    /// for the timer's active lifetime.
    #[must_use]
    pub unsafe fn new(
        _ctx: &TaskContext,
        name: &[u8],
        period_ticks: TickType,
        auto_reload: bool,
        timer_id: *mut c_void,
        callback: TimerCallback,
    ) -> Option<Self> {
        assert_task_context("Timer::new");
        if period_ticks == 0 {
            return None;
        }
        let mut name_buf = [0u8; 16];
        for (dst, &b) in name_buf.iter_mut().zip(name.iter()).take(15) {
            *dst = b;
        }
        // SAFETY: `name_buf` is NUL-terminated and `callback` is valid.
        let raw = unsafe {
            xTimerCreate(
                name_buf.as_ptr().cast::<c_char>(),
                period_ticks,
                if auto_reload { PD_TRUE } else { PD_FALSE },
                timer_id,
                Some(callback),
            )
        };
        let handle = timer_handle_to_gen_pub(raw)?;
        Some(Self { handle })
    }

    /// Creates a statically allocated software timer.
    ///
    /// # Safety
    /// Caller must ensure `timer_id` (if dereferenced by `callback`) remains valid.
    #[must_use]
    pub unsafe fn new_static(
        _ctx: &TaskContext,
        name: &[u8],
        period_ticks: TickType,
        auto_reload: bool,
        timer_id: *mut c_void,
        callback: TimerCallback,
        control: &'static mut FfiStaticTimer,
    ) -> Option<Self> {
        assert_task_context("Timer::new_static");
        if period_ticks == 0 {
            return None;
        }
        let mut name_buf = [0u8; 16];
        for (dst, &b) in name_buf.iter_mut().zip(name.iter()).take(15) {
            *dst = b;
        }
        // SAFETY: `name_buf` is NUL-terminated and `control` is `'static mut`.
        let raw = unsafe {
            xTimerCreateStatic(
                name_buf.as_ptr().cast::<c_char>(),
                period_ticks,
                if auto_reload { PD_TRUE } else { PD_FALSE },
                timer_id,
                Some(callback),
                control,
            )
        };
        let handle = timer_handle_to_gen_pub(raw)?;
        Some(Self { handle })
    }

    /// Returns the underlying generational kernel handle.
    #[must_use]
    pub const fn raw_handle(&self) -> GenHandle {
        self.handle
    }

    /// Starts or restarts the timer.
    #[must_use]
    pub fn start(&self, _ctx: &TaskContext, ticks_to_wait: TickType) -> bool {
        assert_task_context("Timer::start");
        // SAFETY: Verified task context and valid handle.
        unsafe { xTimerStart(gen_to_raw(self.handle), ticks_to_wait) == PD_TRUE }
    }

    /// Stops the timer.
    #[must_use]
    pub fn stop(&self, _ctx: &TaskContext, ticks_to_wait: TickType) -> bool {
        assert_task_context("Timer::stop");
        // SAFETY: Verified task context and valid handle.
        unsafe { xTimerStop(gen_to_raw(self.handle), ticks_to_wait) == PD_TRUE }
    }

    /// Resets the timer's expiry relative to the current tick.
    #[must_use]
    pub fn reset(&self, _ctx: &TaskContext, ticks_to_wait: TickType) -> bool {
        assert_task_context("Timer::reset");
        // SAFETY: Verified task context and valid handle.
        unsafe { xTimerReset(gen_to_raw(self.handle), ticks_to_wait) == PD_TRUE }
    }

    /// Deletes the timer, consuming the wrapper.
    #[must_use]
    pub fn delete(self, _ctx: &TaskContext, ticks_to_wait: TickType) -> bool {
        assert_task_context("Timer::delete");
        // SAFETY: Verified task context and valid handle.
        unsafe { xTimerDelete(gen_to_raw(self.handle), ticks_to_wait) == PD_TRUE }
    }

    /// Returns the opaque timer ID pointer.
    #[must_use]
    pub fn id(&self) -> *mut c_void {
        // SAFETY: Valid handle.
        unsafe { pvTimerGetTimerID(gen_to_raw(self.handle)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::reset_test_port;

    struct TestStatic<T>(core::cell::UnsafeCell<T>);
    // SAFETY: Unit tests run sequentially per static buffer and only take mutable access once.
    unsafe impl<T> Sync for TestStatic<T> {}

    unsafe extern "C" fn dummy_cb(_t: TimerHandle) {}

    static STATIC_TMR_CTRL: TestStatic<FfiStaticTimer> =
        TestStatic(core::cell::UnsafeCell::new(FfiStaticTimer::new()));

    #[test]
    fn timer_lifecycle_works() {
        reset_test_port();
        // SAFETY: Unit test runs in a valid task context after reset_test_port.
        let ctx = unsafe { TaskContext::assume() };
        assert!(
            // SAFETY: Valid task context and non-null callback.
            unsafe { Timer::new(&ctx, b"bad", 0, false, core::ptr::null_mut(), dummy_cb) }
                .is_none()
        );

        // SAFETY: Valid task context, non-zero period, and dummy callback.
        let t = unsafe { Timer::new(&ctx, b"tmr", 10, true, 0x1234usize as *mut c_void, dummy_cb) }
            .expect("timer created");
        let _raw = t.raw_handle();
        assert_eq!(t.id() as usize, 0x1234);
        assert!(t.start(&ctx, 0));
        assert!(t.reset(&ctx, 0));
        assert!(t.stop(&ctx, 0));
        assert!(t.delete(&ctx, 0));

        // SAFETY: Unit test owns exclusive access to STATIC_TMR_CTRL.
        let ctrl_empty = unsafe { &mut *STATIC_TMR_CTRL.0.get() };
        // SAFETY: Valid task context and exclusive static timer buffer.
        let empty_tmr = unsafe {
            Timer::new_static(
                &ctx,
                b"bad",
                0,
                false,
                core::ptr::null_mut(),
                dummy_cb,
                ctrl_empty,
            )
        };
        assert!(empty_tmr.is_none());

        // SAFETY: Unit test owns exclusive access to STATIC_TMR_CTRL.
        let ctrl = unsafe { &mut *STATIC_TMR_CTRL.0.get() };
        // SAFETY: Valid task context and exclusive static timer buffer.
        let st = unsafe {
            Timer::new_static(
                &ctx,
                b"stmr",
                20,
                false,
                core::ptr::null_mut(),
                dummy_cb,
                ctrl,
            )
        }
        .expect("static timer");
        assert!(st.start(&ctx, 0));
        assert!(st.delete(&ctx, 0));
    }
}
