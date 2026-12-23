//! Safe single-producer, single-consumer [`StreamBuffer`] and [`MessageBuffer`] veneers.
//!
//! Calling [`StreamBuffer::split`] or [`MessageBuffer::split`] partitions ownership
//! into one `!Clone + !Sync + Send` sender and one `!Clone + !Sync + Send` receiver.

use core::cell::Cell;
use core::ffi::c_void;
use core::marker::PhantomData;

use crate::ffi::{
    stream_buffer_handle_to_gen_pub, vStreamBufferDelete, xStreamBufferBytesAvailable,
    xStreamBufferGenericCreate, xStreamBufferGenericCreateStatic, xStreamBufferIsEmpty,
    xStreamBufferIsFull, xStreamBufferReceive, xStreamBufferReceiveFromISR, xStreamBufferReset,
    xStreamBufferSend, xStreamBufferSendFromISR, xStreamBufferSetTriggerLevel,
    xStreamBufferSpacesAvailable,
};
use crate::kernel::GenHandle;
use crate::sync::{assert_can_block, assert_task_context, TaskContext};
use crate::types::{
    BaseType, StaticStreamBuffer, StreamBufferHandle, TickType, PD_FALSE, PD_TRUE, PORT_MAX_DELAY,
};

fn gen_to_raw(handle: GenHandle) -> StreamBufferHandle {
    StreamBufferHandle(handle.to_raw_u32() as usize as *mut c_void)
}

/// Owned single-producer / single-consumer byte stream.
///
/// ```compile_fail
/// use freertos_rs::sync::StreamBuffer;
///
/// fn assert_sync<T: Sync>() {}
/// assert_sync::<StreamBuffer>();
/// ```
///
/// ```compile_fail
/// use freertos_rs::sync::StreamBuffer;
///
/// fn cannot_split_twice(sb: &mut StreamBuffer) {
///     let first = sb.split();
///     let second = sb.split();
///     drop((first, second));
/// }
/// ```
pub struct StreamBuffer {
    handle: GenHandle,
    _not_sync: PhantomData<Cell<()>>,
}

// SAFETY: Moving the sole owner between tasks does not create concurrent access.
unsafe impl Send for StreamBuffer {}

/// Sole producer endpoint of a [`StreamBuffer`].
pub struct StreamBufferSender<'a> {
    handle: GenHandle,
    _owner: PhantomData<&'a mut StreamBuffer>,
    _not_sync: PhantomData<Cell<()>>,
}

// SAFETY: Single producer may be moved to a producer task; `!Clone + !Sync`.
unsafe impl Send for StreamBufferSender<'_> {}

/// Sole consumer endpoint of a [`StreamBuffer`].
pub struct StreamBufferReceiver<'a> {
    handle: GenHandle,
    _owner: PhantomData<&'a mut StreamBuffer>,
    _not_sync: PhantomData<Cell<()>>,
}

// SAFETY: Single consumer may be moved to a consumer task; `!Clone + !Sync`.
unsafe impl Send for StreamBufferReceiver<'_> {}

impl StreamBuffer {
    /// Creates a dynamically allocated stream buffer with `capacity` bytes and `trigger_level`.
    #[must_use]
    pub fn new(_ctx: &TaskContext, capacity: usize, trigger_level: usize) -> Option<Self> {
        assert_task_context("StreamBuffer::new");
        // SAFETY: Validated task context.
        let raw = unsafe { xStreamBufferGenericCreate(capacity, trigger_level, PD_FALSE) };
        let handle = stream_buffer_handle_to_gen_pub(raw)?;
        Some(Self {
            handle,
            _not_sync: PhantomData,
        })
    }

    /// Creates a stream buffer backed by `'static mut` storage.
    #[must_use]
    pub fn new_static(
        _ctx: &TaskContext,
        storage: &'static mut [u8],
        trigger_level: usize,
        control: &'static mut StaticStreamBuffer,
    ) -> Option<Self> {
        assert_task_context("StreamBuffer::new_static");
        // SAFETY: `storage` and `control` are `'static mut`.
        let raw = unsafe {
            xStreamBufferGenericCreateStatic(
                storage.len(),
                trigger_level,
                PD_FALSE,
                storage.as_mut_ptr(),
                control,
            )
        };
        let handle = stream_buffer_handle_to_gen_pub(raw)?;
        Some(Self {
            handle,
            _not_sync: PhantomData,
        })
    }

    /// Splits into exclusive `(StreamBufferSender, StreamBufferReceiver)` endpoints.
    #[must_use]
    pub fn split(&mut self) -> (StreamBufferSender<'_>, StreamBufferReceiver<'_>) {
        (
            StreamBufferSender {
                handle: self.handle,
                _owner: PhantomData,
                _not_sync: PhantomData,
            },
            StreamBufferReceiver {
                handle: self.handle,
                _owner: PhantomData,
                _not_sync: PhantomData,
            },
        )
    }

    /// Returns readable bytes currently in the stream.
    #[must_use]
    pub fn bytes_available(&self) -> usize {
        xStreamBufferBytesAvailable(gen_to_raw(self.handle))
    }

    /// Returns free bytes remaining in the stream.
    #[must_use]
    pub fn spaces_available(&self) -> usize {
        xStreamBufferSpacesAvailable(gen_to_raw(self.handle))
    }

    /// Returns `true` if the stream is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        xStreamBufferIsEmpty(gen_to_raw(self.handle)) == PD_TRUE
    }

    /// Returns `true` if the stream is full.
    #[must_use]
    pub fn is_full(&self) -> bool {
        xStreamBufferIsFull(gen_to_raw(self.handle)) == PD_TRUE
    }

    /// Resets the stream to empty (fails if a task is blocked on it).
    #[must_use]
    pub fn reset(&mut self, _ctx: &TaskContext) -> bool {
        assert_task_context("StreamBuffer::reset");
        xStreamBufferReset(gen_to_raw(self.handle)) == PD_TRUE
    }

    /// Updates the trigger level (`1..=capacity`).
    #[must_use]
    pub fn set_trigger_level(&mut self, _ctx: &TaskContext, level: usize) -> bool {
        assert_task_context("StreamBuffer::set_trigger_level");
        xStreamBufferSetTriggerLevel(gen_to_raw(self.handle), level) == PD_TRUE
    }
}

impl Drop for StreamBuffer {
    fn drop(&mut self) {
        vStreamBufferDelete(gen_to_raw(self.handle));
    }
}

impl StreamBufferSender<'_> {
    /// Sends bytes without blocking.
    #[must_use]
    pub fn try_send(&mut self, ctx: &TaskContext, data: &[u8]) -> usize {
        self.send_timeout(ctx, data, 0)
    }

    /// Sends bytes, blocking up to `PORT_MAX_DELAY`.
    #[must_use]
    pub fn send(&mut self, ctx: &TaskContext, data: &[u8]) -> usize {
        self.send_timeout(ctx, data, PORT_MAX_DELAY)
    }

    /// Sends bytes, blocking up to `ticks`.
    #[must_use]
    pub fn send_timeout(&mut self, _ctx: &TaskContext, data: &[u8], ticks: TickType) -> usize {
        assert_can_block("StreamBufferSender::send_timeout", ticks);
        // SAFETY: `data` is readable for `data.len()` bytes.
        unsafe {
            xStreamBufferSend(
                gen_to_raw(self.handle),
                data.as_ptr().cast::<c_void>(),
                data.len(),
                ticks,
            )
        }
    }

    /// Sends bytes from an ISR, returning `(bytes_written, higher_priority_task_woken)`.
    ///
    /// # Safety
    /// Must only be called from an ISR within permitted interrupt priority bounds.
    #[must_use]
    pub unsafe fn send_from_isr(&mut self, data: &[u8]) -> (usize, bool) {
        let mut woken: BaseType = PD_FALSE;
        // SAFETY: Caller guarantees valid ISR context; `data` is readable.
        let n = unsafe {
            xStreamBufferSendFromISR(
                gen_to_raw(self.handle),
                data.as_ptr().cast::<c_void>(),
                data.len(),
                &raw mut woken,
            )
        };
        (n, woken != PD_FALSE)
    }
}

impl StreamBufferReceiver<'_> {
    /// Receives bytes without blocking.
    #[must_use]
    pub fn try_receive(&mut self, ctx: &TaskContext, out: &mut [u8]) -> usize {
        self.receive_timeout(ctx, out, 0)
    }

    /// Receives bytes, blocking up to `PORT_MAX_DELAY`.
    #[must_use]
    pub fn receive(&mut self, ctx: &TaskContext, out: &mut [u8]) -> usize {
        self.receive_timeout(ctx, out, PORT_MAX_DELAY)
    }

    /// Receives bytes, blocking up to `ticks`.
    #[must_use]
    pub fn receive_timeout(
        &mut self,
        _ctx: &TaskContext,
        out: &mut [u8],
        ticks: TickType,
    ) -> usize {
        assert_can_block("StreamBufferReceiver::receive_timeout", ticks);
        // SAFETY: `out` is writable for `out.len()` bytes.
        unsafe {
            xStreamBufferReceive(
                gen_to_raw(self.handle),
                out.as_mut_ptr().cast::<c_void>(),
                out.len(),
                ticks,
            )
        }
    }

    /// Receives bytes from an ISR, returning `(bytes_read, higher_priority_task_woken)`.
    ///
    /// # Safety
    /// Must only be called from an ISR within permitted interrupt priority bounds.
    #[must_use]
    pub unsafe fn receive_from_isr(&mut self, out: &mut [u8]) -> (usize, bool) {
        let mut woken: BaseType = PD_FALSE;
        // SAFETY: Caller guarantees valid ISR context; `out` is writable.
        let n = unsafe {
            xStreamBufferReceiveFromISR(
                gen_to_raw(self.handle),
                out.as_mut_ptr().cast::<c_void>(),
                out.len(),
                &raw mut woken,
            )
        };
        (n, woken != PD_FALSE)
    }
}

/// Owned single-producer / single-consumer discrete message buffer.
pub struct MessageBuffer {
    handle: GenHandle,
    _not_sync: PhantomData<Cell<()>>,
}

// SAFETY: Moving the sole owner between tasks does not create concurrent access.
unsafe impl Send for MessageBuffer {}

/// Sole producer endpoint of a [`MessageBuffer`].
pub struct MessageBufferSender<'a> {
    handle: GenHandle,
    _owner: PhantomData<&'a mut MessageBuffer>,
    _not_sync: PhantomData<Cell<()>>,
}

// SAFETY: Single producer may be moved to a producer task; `!Clone + !Sync`.
unsafe impl Send for MessageBufferSender<'_> {}

/// Sole consumer endpoint of a [`MessageBuffer`].
pub struct MessageBufferReceiver<'a> {
    handle: GenHandle,
    _owner: PhantomData<&'a mut MessageBuffer>,
    _not_sync: PhantomData<Cell<()>>,
}

// SAFETY: Single consumer may be moved to a consumer task; `!Clone + !Sync`.
unsafe impl Send for MessageBufferReceiver<'_> {}

impl MessageBuffer {
    /// Creates a dynamically allocated message buffer with `capacity` bytes.
    #[must_use]
    pub fn new(_ctx: &TaskContext, capacity: usize) -> Option<Self> {
        assert_task_context("MessageBuffer::new");
        // SAFETY: Validated task context.
        let raw = unsafe { xStreamBufferGenericCreate(capacity, 1, PD_TRUE) };
        let handle = stream_buffer_handle_to_gen_pub(raw)?;
        Some(Self {
            handle,
            _not_sync: PhantomData,
        })
    }

    /// Creates a message buffer backed by `'static mut` storage.
    #[must_use]
    pub fn new_static(
        _ctx: &TaskContext,
        storage: &'static mut [u8],
        control: &'static mut StaticStreamBuffer,
    ) -> Option<Self> {
        assert_task_context("MessageBuffer::new_static");
        // SAFETY: `storage` and `control` are `'static mut`.
        let raw = unsafe {
            xStreamBufferGenericCreateStatic(
                storage.len(),
                1,
                PD_TRUE,
                storage.as_mut_ptr(),
                control,
            )
        };
        let handle = stream_buffer_handle_to_gen_pub(raw)?;
        Some(Self {
            handle,
            _not_sync: PhantomData,
        })
    }

    /// Splits into exclusive `(MessageBufferSender, MessageBufferReceiver)` endpoints.
    #[must_use]
    pub fn split(&mut self) -> (MessageBufferSender<'_>, MessageBufferReceiver<'_>) {
        (
            MessageBufferSender {
                handle: self.handle,
                _owner: PhantomData,
                _not_sync: PhantomData,
            },
            MessageBufferReceiver {
                handle: self.handle,
                _owner: PhantomData,
                _not_sync: PhantomData,
            },
        )
    }

    /// Returns free bytes remaining in the message buffer.
    #[must_use]
    pub fn spaces_available(&self) -> usize {
        xStreamBufferSpacesAvailable(gen_to_raw(self.handle))
    }

    /// Returns `true` if the message buffer is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        xStreamBufferIsEmpty(gen_to_raw(self.handle)) == PD_TRUE
    }
}

impl Drop for MessageBuffer {
    fn drop(&mut self) {
        vStreamBufferDelete(gen_to_raw(self.handle));
    }
}

impl MessageBufferSender<'_> {
    /// Sends a discrete message without blocking, returning `true` if sent.
    #[must_use]
    pub fn try_send(&mut self, ctx: &TaskContext, msg: &[u8]) -> bool {
        self.send_timeout(ctx, msg, 0)
    }

    /// Sends a discrete message, blocking up to `ticks`.
    #[must_use]
    pub fn send_timeout(&mut self, _ctx: &TaskContext, msg: &[u8], ticks: TickType) -> bool {
        assert_can_block("MessageBufferSender::send_timeout", ticks);
        // SAFETY: `msg` is readable for `msg.len()` bytes.
        let n = unsafe {
            xStreamBufferSend(
                gen_to_raw(self.handle),
                msg.as_ptr().cast::<c_void>(),
                msg.len(),
                ticks,
            )
        };
        n == msg.len()
    }
}

impl MessageBufferReceiver<'_> {
    /// Receives a discrete message without blocking, returning `Some(len)` on success.
    #[must_use]
    pub fn try_receive(&mut self, ctx: &TaskContext, out: &mut [u8]) -> Option<usize> {
        self.receive_timeout(ctx, out, 0)
    }

    /// Receives a discrete message, blocking up to `ticks`.
    #[must_use]
    pub fn receive_timeout(
        &mut self,
        _ctx: &TaskContext,
        out: &mut [u8],
        ticks: TickType,
    ) -> Option<usize> {
        assert_can_block("MessageBufferReceiver::receive_timeout", ticks);
        // SAFETY: `out` is writable for `out.len()` bytes.
        let n = unsafe {
            xStreamBufferReceive(
                gen_to_raw(self.handle),
                out.as_mut_ptr().cast::<c_void>(),
                out.len(),
                ticks,
            )
        };
        if n > 0 {
            Some(n)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::reset_test_port;

    struct TestStatic<T>(core::cell::UnsafeCell<T>);
    // SAFETY: Unit test owns exclusive access to static stream buffer storage.
    unsafe impl<T> Sync for TestStatic<T> {}

    static STATIC_SB_BUF: TestStatic<[u8; 32]> = TestStatic(core::cell::UnsafeCell::new([0; 32]));
    static STATIC_SB_CTRL: TestStatic<StaticStreamBuffer> =
        TestStatic(core::cell::UnsafeCell::new(StaticStreamBuffer::new()));
    static STATIC_MB_BUF: TestStatic<[u8; 32]> = TestStatic(core::cell::UnsafeCell::new([0; 32]));
    static STATIC_MB_CTRL: TestStatic<StaticStreamBuffer> =
        TestStatic(core::cell::UnsafeCell::new(StaticStreamBuffer::new()));

    #[test]
    fn stream_buffer_split_send_receive_and_isr() {
        reset_test_port();
        // SAFETY: Unit test runs in a valid task context.
        let ctx = unsafe { TaskContext::assume() };
        let mut sb = StreamBuffer::new(&ctx, 16, 2).expect("stream buffer");
        assert!(sb.is_empty());
        assert!(!sb.is_full());
        assert_eq!(sb.spaces_available(), 16);
        assert!(sb.set_trigger_level(&ctx, 1));
        assert!(!sb.set_trigger_level(&ctx, 0));

        {
            let (mut tx, mut rx) = sb.split();
            assert_eq!(tx.try_send(&ctx, b"abcde"), 5);
            let mut out = [0u8; 3];
            assert_eq!(rx.try_receive(&ctx, &mut out), 3);
            assert_eq!(&out, b"abc");

            // SAFETY: Valid stream buffer handle in ISR test path.
            let (n_tx, _) = unsafe { tx.send_from_isr(b"!") };
            assert_eq!(n_tx, 1);
            let mut out2 = [0u8; 4];
            // SAFETY: Valid stream buffer handle in ISR test path.
            let (n_rx, _) = unsafe { rx.receive_from_isr(&mut out2) };
            assert_eq!(n_rx, 3);
            assert_eq!(&out2[..3], b"de!");
        }

        assert_eq!(sb.bytes_available(), 0);
        assert!(sb.reset(&ctx));

        // SAFETY: Unit test owns exclusive access to STATIC_SB_BUF.
        let buf = unsafe { &mut *STATIC_SB_BUF.0.get() };
        // SAFETY: Unit test owns exclusive access to STATIC_SB_CTRL.
        let ctrl = unsafe { &mut *STATIC_SB_CTRL.0.get() };
        let ssb = StreamBuffer::new_static(&ctx, buf, 1, ctrl).expect("static stream buffer");
        assert_eq!(ssb.spaces_available(), 32);
    }

    #[test]
    fn message_buffer_split_preserves_boundaries() {
        reset_test_port();
        // SAFETY: Unit test runs in a valid task context.
        let ctx = unsafe { TaskContext::assume() };
        let mut mb = MessageBuffer::new(&ctx, 32).expect("message buffer");
        assert!(mb.is_empty());

        {
            let (mut tx, mut rx) = mb.split();
            assert!(tx.try_send(&ctx, b"ping"));
            assert!(tx.try_send(&ctx, b"pong12"));
            let mut out = [0u8; 16];
            assert_eq!(rx.try_receive(&ctx, &mut out), Some(4));
            assert_eq!(&out[..4], b"ping");
            assert_eq!(rx.try_receive(&ctx, &mut out), Some(6));
            assert_eq!(&out[..6], b"pong12");
            assert_eq!(rx.try_receive(&ctx, &mut out), None);
        }

        // SAFETY: Unit test owns exclusive access to STATIC_MB_BUF.
        let buf = unsafe { &mut *STATIC_MB_BUF.0.get() };
        // SAFETY: Unit test owns exclusive access to STATIC_MB_CTRL.
        let ctrl = unsafe { &mut *STATIC_MB_CTRL.0.get() };
        let smb = MessageBuffer::new_static(&ctx, buf, ctrl).expect("static message buffer");
        assert_eq!(smb.spaces_available(), 32);
    }
}
