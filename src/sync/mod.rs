//! Safe, typed Rust veneer over the `freertos-rs` kernel.
//!
//! Provides capability-checked task context ([`TaskContext`]), owned task handles
//! ([`TaskHandle`]), typed lifetime-invariant queues ([`Queue<T>`]), RAII
//! priority-inheritance mutexes ([`Mutex<T>`] / [`MutexGuard`]), semaphores,
//! event groups, and software timers.

pub mod event_group;
pub mod mutex;
pub mod queue;
pub mod semaphore;
pub mod stream_buffer;
pub mod task;
pub mod timer;

pub use crate::lock::{KernelLock, KernelLockGuard};
pub use event_group::EventGroup;
pub use mutex::{Mutex, MutexGuard};
pub use queue::Queue;
pub use semaphore::{BinarySemaphore, CountingSemaphore};
pub use stream_buffer::{
    MessageBuffer, MessageBufferReceiver, MessageBufferSender, StreamBuffer, StreamBufferReceiver,
    StreamBufferSender,
};
pub use task::{
    delay, start_scheduler, CurrentTask, TaskContext, TaskCreateError, TaskFn, TaskHandle, TaskRef,
};
pub use timer::{Timer, TimerCallback};

use crate::ffi::with_kernel;
use crate::types::TickType;

/// Panics if called from an interrupt handler.
#[inline]
pub(crate) fn assert_task_context(operation: &str) {
    assert!(
        !crate::port::is_inside_interrupt(),
        "{operation} is a task-context API and cannot be called from an ISR"
    );
}

/// Panics if blocking (`ticks != 0`) is unsafe in the current execution context.
#[inline]
pub(crate) fn assert_can_block(operation: &str, ticks: TickType) {
    assert_task_context(operation);
    if ticks != 0 {
        let (started, is_daemon) =
            with_kernel(|k| (k.is_scheduler_started(), k.is_current_task_timer_daemon()));
        assert!(
            started,
            "{operation} cannot block before the scheduler has started"
        );
        assert!(
            !is_daemon,
            "{operation} cannot block inside the timer service daemon task"
        );
    }
}

#[cfg(test)]
pub(crate) fn ensure_test_task_running() {
    with_kernel(|k| {
        if !k.is_scheduler_started()
            && k.create_task(b"test\0\0\0\0\0\0\0\0\0\0\0\0", 1, 0, 0, 0, 0)
                .is_ok()
            && k.start_scheduler().is_err()
        {}
    });
}
