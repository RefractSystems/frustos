//! Type-safe FIFO queue veneer over `freertos-rs` queues.
//!
//! [`Queue<T>`] transfers initialized `T: Copy` values and is invariant in `T`
//! so a reference inside `T` cannot be shortened between send and receive.

use core::ffi::c_void;
use core::marker::PhantomData;
use core::mem::{size_of, MaybeUninit};

use crate::ffi::{
    queue_handle_to_gen_pub, queue_receive_blocking, queue_send_blocking, xQueueGenericCreate,
    xQueueGenericCreateStatic, xQueueGenericSendFromISR, xQueueReceiveFromISR,
};
use crate::kernel::GenHandle;
use crate::queue::QueueKind;
use crate::sync::{assert_can_block, assert_task_context, TaskContext};
use crate::types::{
    BaseType, QueueHandle, StaticQueue, TickType, UBaseType, PD_FALSE, PD_TRUE, PORT_MAX_DELAY,
};

/// A type-safe FIFO queue for `T: Copy` items.
///
/// ```compile_fail
/// use freertos_rs::sync::Queue;
///
/// fn requires_context(q: &Queue<u32>) {
///     let _ = q.try_send(&42);
/// }
/// ```
///
/// ```compile_fail
/// use freertos_rs::sync::{Queue, TaskContext};
///
/// fn cannot_outlive_referent(q: &Queue<&u32>, ctx: &TaskContext) {
///     {
///         let local = 42_u32;
///         assert!(q.try_send(ctx, &local));
///     }
///     let _dangling = q.try_receive(ctx);
/// }
/// ```
pub struct Queue<T: Copy> {
    handle: GenHandle,
    _marker: PhantomData<fn(T) -> T>,
}

// SAFETY: Queue operations synchronize via `KERNEL` critical-section lock.
unsafe impl<T: Copy + Send> Sync for Queue<T> {}
// SAFETY: Queue handles can be transferred across tasks when `T: Send`.
unsafe impl<T: Copy + Send> Send for Queue<T> {}

fn gen_to_raw(handle: GenHandle) -> QueueHandle {
    QueueHandle(handle.to_raw_u32() as usize as *mut c_void)
}

impl<T: Copy> Queue<T> {
    /// Creates a new dynamically allocated queue holding up to `capacity` items of `T`.
    #[must_use]
    pub fn new(_ctx: &TaskContext, capacity: usize) -> Option<Self> {
        assert_task_context("Queue::new");
        let cap = UBaseType::try_from(capacity).ok()?;
        let item_size = UBaseType::try_from(size_of::<T>()).ok()?;
        if cap == 0 {
            return None;
        }
        // SAFETY: Validated non-zero capacity and task context.
        let raw = unsafe { xQueueGenericCreate(cap, item_size, QueueKind::Base as u8) };
        let handle = queue_handle_to_gen_pub(raw)?;
        Some(Self {
            handle,
            _marker: PhantomData,
        })
    }

    /// Creates a queue backed by caller-owned `'static mut` storage.
    #[must_use]
    pub fn new_static(
        _ctx: &TaskContext,
        storage: &'static mut [T],
        control: &'static mut StaticQueue,
    ) -> Option<Self> {
        assert_task_context("Queue::new_static");
        let cap = UBaseType::try_from(storage.len()).ok()?;
        let item_size = UBaseType::try_from(size_of::<T>()).ok()?;
        if cap == 0 {
            return None;
        }
        // SAFETY: `storage` and `control` are `'static mut` and properly aligned.
        let raw = unsafe {
            xQueueGenericCreateStatic(
                cap,
                item_size,
                storage.as_mut_ptr().cast::<u8>(),
                control,
                QueueKind::Base as u8,
            )
        };
        let handle = queue_handle_to_gen_pub(raw)?;
        Some(Self {
            handle,
            _marker: PhantomData,
        })
    }

    /// Returns the underlying generational kernel handle.
    #[must_use]
    pub const fn raw_handle(&self) -> GenHandle {
        self.handle
    }

    /// Sends an item to the back of the queue without blocking.
    #[must_use]
    pub fn try_send(&self, ctx: &TaskContext, item: &T) -> bool {
        self.send_timeout(ctx, item, 0)
    }

    /// Sends an item to the back of the queue, blocking up to `PORT_MAX_DELAY`.
    #[must_use]
    pub fn send(&self, ctx: &TaskContext, item: &T) -> bool {
        self.send_timeout(ctx, item, PORT_MAX_DELAY)
    }

    /// Sends an item to the back of the queue, blocking up to `ticks`.
    #[must_use]
    pub fn send_timeout(&self, _ctx: &TaskContext, item: &T, ticks: TickType) -> bool {
        assert_can_block("Queue::send_timeout", ticks);
        // SAFETY: `item` is an initialized `T: Copy` value of `size_of::<T>()` bytes.
        let bytes =
            unsafe { core::slice::from_raw_parts((&raw const *item).cast::<u8>(), size_of::<T>()) };
        queue_send_blocking(self.handle, bytes, ticks, false)
    }

    /// Sends an item to the front of the queue, blocking up to `ticks`.
    #[must_use]
    pub fn send_front_timeout(&self, _ctx: &TaskContext, item: &T, ticks: TickType) -> bool {
        assert_can_block("Queue::send_front_timeout", ticks);
        // SAFETY: `item` is an initialized `T: Copy` value of `size_of::<T>()` bytes.
        let bytes =
            unsafe { core::slice::from_raw_parts((&raw const *item).cast::<u8>(), size_of::<T>()) };
        queue_send_blocking(self.handle, bytes, ticks, true)
    }

    /// Receives an item from the front of the queue without blocking.
    #[must_use]
    pub fn try_receive(&self, ctx: &TaskContext) -> Option<T> {
        self.receive_timeout(ctx, 0)
    }

    /// Receives an item from the front of the queue, blocking up to `PORT_MAX_DELAY`.
    #[must_use]
    pub fn receive(&self, ctx: &TaskContext) -> Option<T> {
        self.receive_timeout(ctx, PORT_MAX_DELAY)
    }

    /// Receives an item from the front of the queue, blocking up to `ticks`.
    #[must_use]
    pub fn receive_timeout(&self, _ctx: &TaskContext, ticks: TickType) -> Option<T> {
        assert_can_block("Queue::receive_timeout", ticks);
        let mut slot = MaybeUninit::<T>::uninit();
        // SAFETY: `slot` is writable for `size_of::<T>()` bytes.
        let buf = unsafe {
            core::slice::from_raw_parts_mut(slot.as_mut_ptr().cast::<u8>(), size_of::<T>())
        };
        if queue_receive_blocking(self.handle, buf, ticks) {
            // SAFETY: `queue_receive_blocking` copied a complete initialized `T` on `true`.
            Some(unsafe { slot.assume_init() })
        } else {
            None
        }
    }

    /// Sends an item to the back of the queue from an ISR.
    ///
    /// Returns `(sent, higher_priority_task_woken)`.
    ///
    /// # Safety
    /// Must only be called from an ISR within permitted interrupt priority bounds.
    #[must_use]
    pub unsafe fn send_from_isr(&self, item: &T) -> (bool, bool) {
        let mut woken: BaseType = PD_FALSE;
        // SAFETY: Caller guarantees valid ISR context; `item` is valid for `size_of::<T>()` bytes.
        let rc = unsafe {
            xQueueGenericSendFromISR(
                gen_to_raw(self.handle),
                (&raw const *item).cast::<c_void>(),
                &raw mut woken,
                crate::types::PD_FALSE,
            )
        };
        (rc == PD_TRUE, woken != PD_FALSE)
    }

    /// Receives an item from the front of the queue from an ISR.
    ///
    /// Returns `(Option<T>, higher_priority_task_woken)`.
    ///
    /// # Safety
    /// Must only be called from an ISR within permitted interrupt priority bounds.
    #[must_use]
    pub unsafe fn receive_from_isr(&self) -> (Option<T>, bool) {
        let mut woken: BaseType = PD_FALSE;
        let mut slot = MaybeUninit::<T>::uninit();
        // SAFETY: Caller guarantees valid ISR context; `slot` is writable for `size_of::<T>()` bytes.
        let rc = unsafe {
            xQueueReceiveFromISR(
                gen_to_raw(self.handle),
                slot.as_mut_ptr().cast::<c_void>(),
                &raw mut woken,
            )
        };
        if rc == PD_TRUE {
            // SAFETY: `xQueueReceiveFromISR` wrote a full `T` on `PD_TRUE`.
            (Some(unsafe { slot.assume_init() }), woken != PD_FALSE)
        } else {
            (None, woken != PD_FALSE)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::reset_test_port;

    #[derive(Copy, Clone, Debug, Eq, PartialEq)]
    struct Msg {
        id: u16,
        val: u32,
    }

    struct TestStatic<T>(core::cell::UnsafeCell<T>);
    // SAFETY: Unit test owns exclusive access to static queue buffers.
    unsafe impl<T> Sync for TestStatic<T> {}

    static STATIC_Q_ITEMS: TestStatic<[u32; 4]> = TestStatic(core::cell::UnsafeCell::new([0; 4]));
    static STATIC_Q_CTRL: TestStatic<StaticQueue> =
        TestStatic(core::cell::UnsafeCell::new(StaticQueue::new()));

    #[test]
    fn typed_queue_send_receive_front_and_isr() {
        reset_test_port();
        // SAFETY: Unit test runs in a valid task context.
        let ctx = unsafe { TaskContext::assume() };
        let q = Queue::<Msg>::new(&ctx, 2).expect("queue created");
        assert_ne!(q.raw_handle().to_raw_u32(), 0);
        assert!(q.try_receive(&ctx).is_none());

        assert!(q.try_send(&ctx, &Msg { id: 1, val: 10 }));
        assert!(q.send_front_timeout(&ctx, &Msg { id: 2, val: 20 }, 0));
        assert!(!q.try_send(&ctx, &Msg { id: 3, val: 30 }));

        assert_eq!(q.try_receive(&ctx), Some(Msg { id: 2, val: 20 }));
        assert_eq!(q.try_receive(&ctx), Some(Msg { id: 1, val: 10 }));
        assert_eq!(q.try_receive(&ctx), None);

        // SAFETY: Valid queue handle in ISR test path.
        let (sent, _woken) = unsafe { q.send_from_isr(&Msg { id: 9, val: 99 }) };
        assert!(sent);
        // SAFETY: Valid queue handle in ISR test path.
        let (rx, _woken) = unsafe { q.receive_from_isr() };
        assert_eq!(rx, Some(Msg { id: 9, val: 99 }));
        // SAFETY: Valid queue handle in ISR test path.
        let (empty, _) = unsafe { q.receive_from_isr() };
        assert_eq!(empty, None);
    }

    #[test]
    fn static_queue_creation_and_zero_capacity_rejected() {
        reset_test_port();
        // SAFETY: Unit test runs in a valid task context.
        let ctx = unsafe { TaskContext::assume() };
        assert!(Queue::<u32>::new(&ctx, 0).is_none());

        // SAFETY: Unit test owns exclusive access to STATIC_Q_CTRL.
        let ctrl_empty = unsafe { &mut *STATIC_Q_CTRL.0.get() };
        let empty_q = Queue::<u32>::new_static(&ctx, &mut [], ctrl_empty);
        assert!(empty_q.is_none());

        // SAFETY: Unit test owns exclusive access to STATIC_Q_ITEMS.
        let items = unsafe { &mut *STATIC_Q_ITEMS.0.get() };
        // SAFETY: Unit test owns exclusive access to STATIC_Q_CTRL.
        let ctrl = unsafe { &mut *STATIC_Q_CTRL.0.get() };
        let q = Queue::new_static(&ctx, items, ctrl).expect("static queue created");
        assert!(q.try_send(&ctx, &77));
        assert_eq!(q.try_receive(&ctx), Some(77));
    }
}
