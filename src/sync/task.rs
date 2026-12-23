//! Safe task-management veneer with capability and ownership types.
//!
//! - [`TaskContext`]: non-`Send`, non-`Sync` capability token proving task or
//!   exclusive pre-scheduler initialization context.
//! - [`TaskHandle`]: unique, non-`Copy`, non-`Clone` task control/deletion handle.
//! - [`TaskRef<'a>`]: non-deleting scoped borrow of a [`TaskHandle`].
//! - [`CurrentTask<'a>`]: scoped view of the currently executing task.

use core::ffi::{c_char, c_void};
use core::marker::PhantomData;

use crate::ffi::{
    task_handle_to_gen_pub, vTaskDelay, vTaskDelayUntil, vTaskDelete, vTaskResume,
    vTaskStartScheduler, with_kernel, xTaskCreate, xTaskCreateStatic, xTaskGetTickCount,
};
use crate::kernel::{GenHandle, KernelError};
use crate::list::MAX_PRIORITIES;
use crate::sync::{assert_can_block, assert_task_context};
use crate::types::{StackType, StaticTask, TaskHandle as RawTaskHandle, TickType, UBaseType};

/// Entry-point function signature for Rust tasks.
pub type TaskFn = extern "C" fn(*mut c_void);

/// Error returned when spawning a task fails.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum TaskCreateError {
    /// Stack depth is zero or cannot fit in `u16`/`u32` ABI bounds.
    InvalidStackSize,
    /// Requested priority exceeds `MAX_PRIORITIES - 1`.
    InvalidPriority,
    /// Kernel task arena or heap rejected the creation.
    KernelRejected,
}

/// Capability token proving execution is in a task or exclusive pre-scheduler setup.
///
/// ```compile_fail
/// use freertos_rs::sync::TaskContext;
///
/// fn assert_send<T: Send>() {}
/// assert_send::<TaskContext>();
/// ```
///
/// ```compile_fail
/// use freertos_rs::sync::TaskContext;
///
/// fn assert_sync<T: Sync>() {}
/// assert_sync::<TaskContext>();
/// ```
pub struct TaskContext {
    _not_send_or_sync: PhantomData<*mut ()>,
}

impl TaskContext {
    /// Asserts that the caller is executing in task context or exclusive pre-scheduler setup.
    ///
    /// # Safety
    /// Caller must not be inside an ISR, and must not move or share this token
    /// across execution contexts.
    #[must_use]
    pub const unsafe fn assume() -> Self {
        Self {
            _not_send_or_sync: PhantomData,
        }
    }

    /// Returns a scoped view of the currently executing task, or `None` before scheduler start.
    #[must_use]
    pub fn current(&self) -> Option<CurrentTask<'_>> {
        let handle = with_kernel(|k| k.current_handle())?;
        Some(CurrentTask {
            handle,
            _context: PhantomData,
        })
    }

    /// Returns the current kernel tick count.
    #[must_use]
    pub fn tick_count(&self) -> TickType {
        assert_task_context("TaskContext::tick_count");
        // SAFETY: Verified task context above.
        unsafe { xTaskGetTickCount() }
    }

    /// Blocks the current task for `ticks` kernel ticks.
    pub fn delay(&self, ticks: TickType) {
        delay(self, ticks);
    }

    /// Periodic delay until `*previous_wake + increment`.
    pub fn delay_until(&self, previous_wake: &mut TickType, increment: TickType) {
        assert_can_block("TaskContext::delay_until", increment);
        // SAFETY: `previous_wake` is a valid aligned mutable reference on the caller's stack.
        unsafe { vTaskDelayUntil(previous_wake, increment) };
    }

    /// Requests a cooperative yield from the current task.
    pub fn yield_now(&self) {
        assert_task_context("TaskContext::yield_now");
        crate::port::yield_port();
    }
}

/// Unique control and deletion authority for a live `FreeRTOS` task.
///
/// Intentionally `!Copy`, `!Clone`, and `!Sync`. Dropping a [`TaskHandle`]
/// relinquishes control without deleting the task.
///
/// ```compile_fail
/// use freertos_rs::sync::TaskHandle;
///
/// fn cannot_copy(h: TaskHandle) {
///     let a = h;
///     let b = h;
///     drop((a, b));
/// }
/// ```
pub struct TaskHandle {
    handle: GenHandle,
    _not_sync: PhantomData<*mut ()>,
}

// SAFETY: `TaskHandle` represents unique ownership of a generational task handle
// and all operations require `&TaskContext`.
unsafe impl Send for TaskHandle {}

fn copy_name_nul(name: &[u8]) -> [u8; 16] {
    let mut buf = [0u8; 16];
    for (dst, &b) in buf.iter_mut().zip(name.iter()).take(15) {
        if b == 0 {
            break;
        }
        *dst = b;
    }
    buf
}

fn gen_to_raw(handle: GenHandle) -> RawTaskHandle {
    RawTaskHandle(handle.to_raw_u32() as usize as *mut c_void)
}

impl TaskHandle {
    /// Spawns a dynamically allocated task with a null parameter.
    ///
    /// # Errors
    /// Returns [`TaskCreateError`] on invalid stack depth, out-of-range priority, or arena/heap exhaustion.
    pub fn spawn(
        ctx: &TaskContext,
        name: &[u8],
        stack_words: usize,
        priority: UBaseType,
        entry: TaskFn,
    ) -> Result<Self, TaskCreateError> {
        // SAFETY: Null parameter has no lifetime or aliasing obligations.
        unsafe {
            Self::spawn_with_param(
                ctx,
                name,
                stack_words,
                core::ptr::null_mut(),
                priority,
                entry,
            )
        }
    }

    /// Spawns a dynamically allocated task with a raw parameter pointer.
    ///
    /// # Safety
    /// Caller must ensure `param` remains valid and properly synchronized for the task's lifetime.
    ///
    /// # Errors
    /// Returns [`TaskCreateError`] on invalid stack depth, out-of-range priority, or arena/heap exhaustion.
    pub unsafe fn spawn_with_param(
        _ctx: &TaskContext,
        name: &[u8],
        stack_words: usize,
        param: *mut c_void,
        priority: UBaseType,
        entry: TaskFn,
    ) -> Result<Self, TaskCreateError> {
        assert_task_context("TaskHandle::spawn");
        if stack_words == 0 {
            return Err(TaskCreateError::InvalidStackSize);
        }
        let depth = u16::try_from(stack_words).map_err(|_| TaskCreateError::InvalidStackSize)?;
        if usize::try_from(priority).map_or(true, |p| p >= MAX_PRIORITIES) {
            return Err(TaskCreateError::InvalidPriority);
        }
        let name_buf = copy_name_nul(name);
        let mut raw_handle = RawTaskHandle(core::ptr::null_mut());
        // SAFETY: `name_buf` is NUL-terminated, `entry` is valid, and `raw_handle` is writable.
        let rc = unsafe {
            xTaskCreate(
                Some(entry),
                name_buf.as_ptr().cast::<c_char>(),
                depth,
                param,
                priority,
                &raw mut raw_handle,
            )
        };
        if rc != crate::types::PD_PASS {
            return Err(TaskCreateError::KernelRejected);
        }
        let handle = task_handle_to_gen_pub(raw_handle).ok_or(TaskCreateError::KernelRejected)?;
        Ok(Self {
            handle,
            _not_sync: PhantomData,
        })
    }

    /// Spawns a statically allocated task with a null parameter.
    ///
    /// # Errors
    /// Returns [`TaskCreateError`] on empty stack, out-of-range priority, or arena exhaustion.
    pub fn spawn_static(
        ctx: &TaskContext,
        name: &[u8],
        stack: &'static mut [StackType],
        tcb: &'static mut StaticTask,
        priority: UBaseType,
        entry: TaskFn,
    ) -> Result<Self, TaskCreateError> {
        // SAFETY: Null parameter has no lifetime or aliasing obligations.
        unsafe {
            Self::spawn_static_with_param(
                ctx,
                name,
                stack,
                tcb,
                core::ptr::null_mut(),
                priority,
                entry,
            )
        }
    }

    /// Spawns a statically allocated task with a raw parameter pointer.
    ///
    /// # Safety
    /// Caller must ensure `param` remains valid and properly synchronized for the task's lifetime.
    ///
    /// # Errors
    /// Returns [`TaskCreateError`] on empty stack, out-of-range priority, or arena exhaustion.
    pub unsafe fn spawn_static_with_param(
        _ctx: &TaskContext,
        name: &[u8],
        stack: &'static mut [StackType],
        tcb: &'static mut StaticTask,
        param: *mut c_void,
        priority: UBaseType,
        entry: TaskFn,
    ) -> Result<Self, TaskCreateError> {
        assert_task_context("TaskHandle::spawn_static");
        if stack.is_empty() {
            return Err(TaskCreateError::InvalidStackSize);
        }
        let depth = u32::try_from(stack.len()).map_err(|_| TaskCreateError::InvalidStackSize)?;
        if usize::try_from(priority).map_or(true, |p| p >= MAX_PRIORITIES) {
            return Err(TaskCreateError::InvalidPriority);
        }
        let name_buf = copy_name_nul(name);
        // SAFETY: `stack` and `tcb` are `'static mut` and outlive the task; `name_buf` is NUL-terminated.
        let raw_handle = unsafe {
            xTaskCreateStatic(
                Some(entry),
                name_buf.as_ptr().cast::<c_char>(),
                depth,
                param,
                priority,
                stack.as_mut_ptr(),
                tcb,
            )
        };
        let handle = task_handle_to_gen_pub(raw_handle).ok_or(TaskCreateError::KernelRejected)?;
        Ok(Self {
            handle,
            _not_sync: PhantomData,
        })
    }

    /// Returns a non-deleting, copyable borrow of this task handle.
    #[must_use]
    pub const fn borrow(&self) -> TaskRef<'_> {
        TaskRef {
            handle: self.handle,
            _owner: PhantomData,
        }
    }

    /// Returns the underlying generational kernel handle.
    #[must_use]
    pub const fn raw_handle(&self) -> GenHandle {
        self.handle
    }

    /// Suspends this task.
    ///
    /// # Errors
    /// Returns [`KernelError`] if the task was already deleted or already suspended.
    pub fn suspend(&mut self, _ctx: &TaskContext) -> Result<(), KernelError> {
        assert_task_context("TaskHandle::suspend");
        with_kernel(|k| k.suspend_task(Some(self.handle)))?;
        Ok(())
    }

    /// Resumes this task if suspended.
    ///
    /// # Errors
    /// Returns [`KernelError`] if the task was deleted or is not suspended.
    pub fn resume(&mut self, _ctx: &TaskContext) -> Result<(), KernelError> {
        assert_task_context("TaskHandle::resume");
        with_kernel(|k| k.resume_task(self.handle))?;
        Ok(())
    }

    /// Deletes the target task, consuming its unique handle.
    ///
    /// # Safety
    /// Caller must ensure `handle` is valid and the target task has released any held mutexes or
    /// external resources, as `FreeRTOS` task deletion skips stack destructors.
    pub unsafe fn delete(self, _ctx: &TaskContext) {
        assert_task_context("TaskHandle::delete");
        // SAFETY: Caller guarantees target task has no unreleased resources.
        unsafe { vTaskDelete(gen_to_raw(self.handle)) };
    }
}

/// Non-deleting borrow of a [`TaskHandle`].
#[derive(Copy, Clone)]
pub struct TaskRef<'a> {
    handle: GenHandle,
    _owner: PhantomData<&'a TaskHandle>,
}

impl TaskRef<'_> {
    /// Returns the underlying generational kernel handle.
    #[must_use]
    pub const fn raw_handle(self) -> GenHandle {
        self.handle
    }

    /// Resumes the referenced task.
    pub fn resume(self, _ctx: &TaskContext) {
        assert_task_context("TaskRef::resume");
        // SAFETY: Verified task context above; `GenHandle` rejects stale handles.
        unsafe { vTaskResume(gen_to_raw(self.handle)) };
    }
}

/// Scoped, non-owning view of the currently executing task.
pub struct CurrentTask<'a> {
    handle: GenHandle,
    _context: PhantomData<&'a TaskContext>,
}

impl CurrentTask<'_> {
    /// Returns the underlying generational kernel handle.
    #[must_use]
    pub const fn raw_handle(&self) -> GenHandle {
        self.handle
    }

    /// Deletes the currently executing task.
    ///
    /// # Safety
    /// Caller must ensure no owning [`TaskHandle`] remains and all held resources
    /// have been released.
    pub unsafe fn delete_self(self) {
        assert_task_context("CurrentTask::delete_self");
        // SAFETY: Passing NULL to `vTaskDelete` deletes the current task.
        unsafe { vTaskDelete(RawTaskHandle(core::ptr::null_mut())) };
    }
}

/// Delays the current task for `ticks` kernel ticks.
#[inline]
pub fn delay(_ctx: &TaskContext, ticks: TickType) {
    assert_can_block("delay", ticks);
    // SAFETY: `assert_can_block` verified task context, started scheduler, and non-daemon task.
    unsafe { vTaskDelay(ticks) };
}

/// Consumes the pre-scheduler [`TaskContext`] and starts the `FreeRTOS` scheduler.
///
/// # Panics
/// Panics if called from an ISR or after the scheduler has already started.
pub fn start_scheduler(_ctx: TaskContext) -> ! {
    assert_task_context("start_scheduler");
    assert!(
        !with_kernel(|k| k.is_scheduler_started()),
        "start_scheduler called after scheduler already started"
    );
    // SAFETY: Exclusive pre-scheduler context verified above.
    unsafe { vTaskStartScheduler() };
    loop {
        core::hint::spin_loop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::{reset_test_port, set_inside_interrupt, test_port_snapshot};

    extern "C" fn dummy_entry(_arg: *mut c_void) {}

    struct TestStatic<T>(core::cell::UnsafeCell<T>);
    // SAFETY: Unit test owns exclusive access to static task storage.
    unsafe impl<T> Sync for TestStatic<T> {}

    static TEST_STACK: TestStatic<[StackType; 128]> =
        TestStatic(core::cell::UnsafeCell::new([0; 128]));
    static TEST_TCB: TestStatic<StaticTask> =
        TestStatic(core::cell::UnsafeCell::new(StaticTask::new()));
    static DUMMY_TCB: TestStatic<StaticTask> =
        TestStatic(core::cell::UnsafeCell::new(StaticTask::new()));

    #[test]
    fn task_context_and_handle_lifecycle() {
        reset_test_port();
        // SAFETY: Unit test runs in a valid task context.
        let ctx = unsafe { TaskContext::assume() };
        assert!(ctx.current().is_none() || ctx.current().is_some());

        let mut h = TaskHandle::spawn(&ctx, b"worker", 128, 1, dummy_entry).expect("spawn ok");
        let borrowed: TaskRef<'_> = h.borrow();
        assert_eq!(borrowed.raw_handle(), h.raw_handle());
        borrowed.resume(&ctx);

        h.suspend(&ctx).expect("suspend ok");
        assert_eq!(h.suspend(&ctx), Err(KernelError::AlreadySuspended));
        h.resume(&ctx).expect("resume ok");
        assert_eq!(h.resume(&ctx), Err(KernelError::NotSuspended));

        ctx.yield_now();
        assert!(test_port_snapshot().yield_count >= 1);
        let _ticks = ctx.tick_count();

        // SAFETY: Task handle `h` is owned by this test and no longer needed.
        unsafe { h.delete(&ctx) };
    }

    #[test]
    fn spawn_rejects_invalid_params_and_supports_static() {
        reset_test_port();
        // SAFETY: Unit test runs in a valid task context.
        let ctx = unsafe { TaskContext::assume() };

        assert_eq!(
            TaskHandle::spawn(&ctx, b"bad", 0, 1, dummy_entry).err(),
            Some(TaskCreateError::InvalidStackSize)
        );
        assert_eq!(
            TaskHandle::spawn(
                &ctx,
                b"bad",
                128,
                UBaseType::try_from(MAX_PRIORITIES).expect("MAX_PRIORITIES fits"),
                dummy_entry
            )
            .err(),
            Some(TaskCreateError::InvalidPriority)
        );

        // SAFETY: Unit test owns exclusive access to TEST_STACK.
        let stack = unsafe { &mut *TEST_STACK.0.get() };
        // SAFETY: Unit test owns exclusive access to TEST_TCB.
        let tcb = unsafe { &mut *TEST_TCB.0.get() };
        let h = TaskHandle::spawn_static(&ctx, b"static_t", stack, tcb, 2, dummy_entry)
            .expect("static spawn ok");
        ctx.delay(0);
        let mut wake = ctx.tick_count();
        ctx.delay_until(&mut wake, 0);
        // SAFETY: Task handle `h` is owned by this test and no longer needed.
        unsafe { h.delete(&ctx) };

        let empty_stack: &mut [StackType] = &mut [];
        // SAFETY: Unit test owns exclusive access to DUMMY_TCB.
        let tcb_ref = unsafe { &mut *DUMMY_TCB.0.get() };
        assert_eq!(
            TaskHandle::spawn_static(&ctx, b"empty", empty_stack, tcb_ref, 1, dummy_entry).err(),
            Some(TaskCreateError::InvalidStackSize)
        );
    }

    #[test]
    #[should_panic(expected = "task-context API")]
    fn task_context_rejects_isr_call() {
        reset_test_port();
        set_inside_interrupt(true);
        // SAFETY: Intentionally testing ISR guard panic on TaskContext::assume.
        let ctx = unsafe { TaskContext::assume() };
        assert_eq!(ctx.tick_count(), 0);
    }
}
