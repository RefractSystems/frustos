//! Safe `#![forbid(unsafe_code)]` queues, binary semaphores, priority-inheritance
//! mutexes, and compile-time `TaskToken` / `IsrToken` separation.

#![forbid(unsafe_code)]

use crate::kernel::{GenHandle, KernelError, KernelState};
use crate::list::IndexList;
use crate::types::TickType;

/// Maximum number of queues/semaphores/mutexes in the static kernel arena.
pub const MAX_QUEUES: usize = crate::config::MAX_QUEUES;

/// Inline byte storage budget per queue slot (`uxQueueLength * uxItemSize`).
pub const MAX_QUEUE_BYTES: usize = crate::config::MAX_QUEUE_BYTES;

/// Queue / semaphore / mutex variant matching `FreeRTOS` `queueQUEUE_TYPE_*`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum QueueKind {
    Base,
    Mutex,
    CountingSemaphore,
    BinarySemaphore,
    RecursiveMutex,
}

impl QueueKind {
    /// Converts a `FreeRTOS` C-ABI `ucQueueType` byte into [`QueueKind`].
    #[must_use]
    pub const fn from_c_type(uc_queue_type: u8) -> Option<Self> {
        match uc_queue_type {
            0 => Some(Self::Base),
            1 => Some(Self::Mutex),
            2 => Some(Self::CountingSemaphore),
            3 => Some(Self::BinarySemaphore),
            4 => Some(Self::RecursiveMutex),
            _ => None,
        }
    }
}

/// Outcome of a task-context queue or semaphore operation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum QueueOutcome {
    /// Operation completed immediately (item sent/received or mutex acquired).
    Completed,
    /// Calling task blocked on the queue/mutex wait list and yielded CPU.
    Blocked,
}

/// Arena-backed queue/semaphore/mutex slot.
#[derive(Copy, Clone, Debug)]
pub struct QueueSlot {
    pub occupied: bool,
    pub generation: u32,
    pub kind: QueueKind,
    pub capacity: usize,
    pub item_size: usize,
    pub len: usize,
    pub head: usize,
    pub tail: usize,
    pub buffer: [u8; MAX_QUEUE_BYTES],
    pub wait_send: IndexList,
    pub wait_recv: IndexList,
    pub mutex_holder: Option<usize>,
    pub recursive_count: u32,
}

impl QueueSlot {
    /// Creates an empty, unoccupied [`QueueSlot`].
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            occupied: false,
            generation: 1,
            kind: QueueKind::Base,
            capacity: 0,
            item_size: 0,
            len: 0,
            head: 0,
            tail: 0,
            buffer: [0; MAX_QUEUE_BYTES],
            wait_send: IndexList::new(),
            wait_recv: IndexList::new(),
            mutex_holder: None,
            recursive_count: 0,
        }
    }

    /// Pushes one `item_size`-byte item onto the ring buffer (back or front).
    ///
    /// Caller must ensure `self.len < self.capacity` and `item.len() == self.item_size`.
    pub fn push_item(&mut self, item: &[u8], send_to_front: bool) {
        if self.item_size > 0 {
            let idx = if send_to_front {
                self.head = if self.head == 0 {
                    self.capacity.saturating_sub(1)
                } else {
                    self.head.saturating_sub(1)
                };
                self.head
            } else {
                let pos = self.tail;
                let next = pos.saturating_add(1);
                self.tail = if next >= self.capacity { 0 } else { next };
                pos
            };
            let start = idx.saturating_mul(self.item_size);
            let end = start.saturating_add(self.item_size);
            if let Some(dst) = self.buffer.get_mut(start..end) {
                dst.copy_from_slice(item);
            }
        }
        self.len = self.len.saturating_add(1);
    }

    /// Pops one `item_size`-byte item from the front of the ring buffer into `buf`.
    ///
    /// Caller must ensure `self.len > 0` and `buf.len() == self.item_size`.
    pub fn pop_item(&mut self, buf: &mut [u8]) {
        if self.item_size > 0 {
            let start = self.head.saturating_mul(self.item_size);
            let end = start.saturating_add(self.item_size);
            if let Some(src) = self.buffer.get(start..end) {
                buf.copy_from_slice(src);
            }
            let next = self.head.saturating_add(1);
            self.head = if next >= self.capacity { 0 } else { next };
        }
        self.len = self.len.saturating_sub(1);
    }
}

/// Zero-sized capability token proving execution is in task context (may block).
#[derive(Copy, Clone, Debug)]
pub struct TaskToken {
    _private: (),
}

impl Default for TaskToken {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskToken {
    /// Constructs a [`TaskToken`] for task-context operations.
    #[must_use]
    pub const fn new() -> Self {
        Self { _private: () }
    }
}

/// Zero-sized capability token proving execution is in ISR context (cannot block).
#[derive(Copy, Clone, Debug)]
pub struct IsrToken {
    _private: (),
}

impl Default for IsrToken {
    fn default() -> Self {
        Self::new()
    }
}

impl IsrToken {
    /// Constructs an [`IsrToken`] for ISR-context operations.
    #[must_use]
    pub const fn new() -> Self {
        Self { _private: () }
    }
}

/// Safe native Rust handle wrapper enforcing compile-time `TaskToken` vs `IsrToken` separation.
///
/// Blocking operations require `&TaskToken` and are rejected at compile time if
/// called with `&IsrToken`:
///
/// ```compile_fail
/// use freertos_rs::kernel::KernelState;
/// use freertos_rs::queue::{IsrToken, QueueRef};
/// use freertos_rs::types::PORT_MAX_DELAY;
///
/// let mut k = KernelState::new();
/// let h = k.create_queue(4, 4).expect("queue");
/// let isr_token = IsrToken::new();
/// let mut queue = QueueRef::new(&mut k, h);
/// let mut buf = [0u8; 4];
/// let _ = queue.receive(&isr_token, &mut buf, PORT_MAX_DELAY);
/// ```
pub struct QueueRef<'a> {
    kernel: &'a mut KernelState,
    handle: GenHandle,
}

impl<'a> QueueRef<'a> {
    /// Wraps a [`KernelState`] and queue [`GenHandle`] for safe Rust operations.
    pub fn new(kernel: &'a mut KernelState, handle: GenHandle) -> Self {
        Self { kernel, handle }
    }

    /// Sends an item from task context, optionally blocking up to `timeout` ticks.
    ///
    /// # Errors
    /// Returns [`KernelError`] if the handle is invalid/stale, `item` length mismatches,
    /// or the queue is full with `timeout == 0`.
    pub fn send(
        &mut self,
        _task: &TaskToken,
        item: &[u8],
        timeout: TickType,
    ) -> Result<QueueOutcome, KernelError> {
        self.kernel.queue_send(self.handle, item, timeout, false)
    }

    /// Receives an item from task context, optionally blocking up to `timeout` ticks.
    ///
    /// # Errors
    /// Returns [`KernelError`] if the handle is invalid/stale, `buf` length mismatches,
    /// or the queue is empty with `timeout == 0`.
    pub fn receive(
        &mut self,
        _task: &TaskToken,
        buf: &mut [u8],
        timeout: TickType,
    ) -> Result<QueueOutcome, KernelError> {
        self.kernel.queue_receive(self.handle, buf, timeout)
    }

    /// Non-blocking ISR send; returns `true` if a higher-priority task was woken.
    ///
    /// # Errors
    /// Returns [`KernelError`] if the handle is invalid/stale, `item` length mismatches,
    /// or the queue is full.
    pub fn send_from_isr(&mut self, _isr: &IsrToken, item: &[u8]) -> Result<bool, KernelError> {
        self.kernel.queue_send_from_isr(self.handle, item, false)
    }

    /// Non-blocking ISR receive; returns `true` if a higher-priority task was woken.
    ///
    /// # Errors
    /// Returns [`KernelError`] if the handle is invalid/stale, `buf` length mismatches,
    /// or the queue is empty.
    pub fn receive_from_isr(
        &mut self,
        _isr: &IsrToken,
        buf: &mut [u8],
    ) -> Result<bool, KernelError> {
        self.kernel.queue_receive_from_isr(self.handle, buf)
    }
}

/// RAII guard for a priority-inheritance mutex that releases on `Drop`.
pub struct MutexGuard<'a> {
    kernel: &'a mut KernelState,
    handle: GenHandle,
    holder_slot: usize,
}

impl<'a> MutexGuard<'a> {
    /// Acquires a mutex for the current task and returns an RAII guard.
    ///
    /// # Errors
    /// Returns [`KernelError`] if the handle is invalid/stale, not a mutex, or
    /// would block (or if the task is not running).
    pub fn lock(
        kernel: &'a mut KernelState,
        handle: GenHandle,
        _task: &TaskToken,
        timeout: TickType,
    ) -> Result<Self, KernelError> {
        let outcome = kernel.take_mutex(handle, timeout)?;
        if outcome == QueueOutcome::Blocked {
            return Err(KernelError::QueueEmpty);
        }
        let holder_slot = kernel
            .current_slot()
            .ok_or(KernelError::SchedulerNotStarted)?;
        Ok(Self {
            kernel,
            handle,
            holder_slot,
        })
    }
}

impl Drop for MutexGuard<'_> {
    fn drop(&mut self) {
        let _released: bool = self
            .kernel
            .give_mutex_for_slot(self.handle, self.holder_slot)
            .is_ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_slot_push_pop_wraps_and_preserves_fifo() {
        let mut q = QueueSlot::empty();
        q.occupied = true;
        q.capacity = 3;
        q.item_size = 1;

        q.push_item(&[0x11], false);
        q.push_item(&[0x22], false);
        let mut out = [0u8; 1];
        q.pop_item(&mut out);
        assert_eq!(out, [0x11]);

        q.push_item(&[0x33], false);
        q.push_item(&[0x44], false);
        assert_eq!(q.len, 3);
        assert!(q.tail < q.capacity);
        assert!(q.head < q.capacity);

        q.pop_item(&mut out);
        assert_eq!(out, [0x22]);
        q.pop_item(&mut out);
        assert_eq!(out, [0x33]);
        q.pop_item(&mut out);
        assert_eq!(out, [0x44]);
        assert_eq!(q.len, 0);
        assert_eq!(q.head, q.tail);
    }
}
