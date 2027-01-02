//! Safe `#![forbid(unsafe_code)]` byte-stream and length-framed message buffers.

#![forbid(unsafe_code)]

use crate::types::TickType;

/// Maximum number of stream/message buffers in the static kernel arena.
pub const MAX_STREAM_BUFFERS: usize = crate::config::MAX_STREAM_BUFFERS;

/// Inline byte storage budget per stream/message buffer slot.
pub const MAX_STREAM_BYTES: usize = crate::config::MAX_STREAM_BYTES;

/// Size of the message-length prefix for `MessageBuffer` (`uint32_t`).
pub const MESSAGE_LENGTH_BYTES: usize = 4;

/// Arena-backed stream or message buffer slot.
#[derive(Copy, Clone, Debug)]
pub struct StreamBufferSlot {
    pub occupied: bool,
    pub generation: u32,
    pub is_message_buffer: bool,
    pub capacity: usize,
    pub trigger_level: usize,
    pub len: usize,
    pub head: usize,
    pub tail: usize,
    pub buffer: [u8; MAX_STREAM_BYTES],
    pub wait_send: Option<usize>,
    pub wait_recv: Option<usize>,
}

impl StreamBufferSlot {
    /// Creates an empty, unoccupied [`StreamBufferSlot`].
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            occupied: false,
            generation: 1,
            is_message_buffer: false,
            capacity: 0,
            trigger_level: 1,
            len: 0,
            head: 0,
            tail: 0,
            buffer: [0; MAX_STREAM_BYTES],
            wait_send: None,
            wait_recv: None,
        }
    }

    /// Returns the number of readable bytes currently in the buffer.
    #[must_use]
    pub const fn bytes_available(&self) -> usize {
        self.len
    }

    /// Returns the number of free bytes remaining in the buffer.
    #[must_use]
    pub const fn spaces_available(&self) -> usize {
        self.capacity.saturating_sub(self.len)
    }

    /// Returns `true` when no bytes are stored.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns `true` when the buffer cannot accept any more bytes.
    #[must_use]
    pub const fn is_full(&self) -> bool {
        if self.is_message_buffer {
            self.spaces_available() <= MESSAGE_LENGTH_BYTES
        } else {
            self.len >= self.capacity
        }
    }

    /// Pushes up to `data.len()` bytes into the ring, returning the count written.
    pub fn push_bytes(&mut self, data: &[u8]) -> usize {
        if self.capacity == 0 || data.is_empty() {
            return 0;
        }
        let avail = self.spaces_available();
        let count = data.len().min(avail);
        for &byte in data.iter().take(count) {
            if let Some(slot) = self.buffer.get_mut(self.tail) {
                *slot = byte;
            }
            self.tail = self.tail.saturating_add(1);
            if self.tail >= self.capacity {
                self.tail = 0;
            }
            self.len = self.len.saturating_add(1);
        }
        count
    }

    /// Pops up to `out.len()` bytes from the ring, returning the count read.
    pub fn pop_bytes(&mut self, out: &mut [u8]) -> usize {
        if self.capacity == 0 || out.is_empty() {
            return 0;
        }
        let count = out.len().min(self.len);
        for dst in out.iter_mut().take(count) {
            if let Some(&b) = self.buffer.get(self.head) {
                *dst = b;
            }
            self.head = self.head.saturating_add(1);
            if self.head >= self.capacity {
                self.head = 0;
            }
            self.len = self.len.saturating_sub(1);
        }
        count
    }

    /// Writes a length-prefixed discrete message atomically, returning `true` on success.
    pub fn send_message(&mut self, msg: &[u8]) -> bool {
        let Ok(msg_len_u32) = u32::try_from(msg.len()) else {
            return false;
        };
        let total = MESSAGE_LENGTH_BYTES.saturating_add(msg.len());
        if total > self.spaces_available() {
            return false;
        }
        let hdr = msg_len_u32.to_le_bytes();
        let w1 = self.push_bytes(&hdr);
        let w2 = self.push_bytes(msg);
        w1 == MESSAGE_LENGTH_BYTES && w2 == msg.len()
    }

    /// Reads the next discrete message into `out`, returning `Some(msg_len)` on success.
    ///
    /// If `out.len()` is smaller than the queued message length, returns `None` without
    /// consuming the message (matching `FreeRTOS` `xMessageBufferReceive`).
    pub fn receive_message(&mut self, out: &mut [u8]) -> Option<usize> {
        if self.len < MESSAGE_LENGTH_BYTES || self.capacity == 0 {
            return None;
        }
        let mut hdr = [0u8; MESSAGE_LENGTH_BYTES];
        let mut idx = self.head;
        for b in &mut hdr {
            *b = *self.buffer.get(idx)?;
            idx = idx.saturating_add(1);
            if idx >= self.capacity {
                idx = 0;
            }
        }
        let msg_len = u32::from_le_bytes(hdr) as usize;
        if self.len < MESSAGE_LENGTH_BYTES.saturating_add(msg_len) || out.len() < msg_len {
            return None;
        }
        let mut discard = [0u8; MESSAGE_LENGTH_BYTES];
        let discarded = self.pop_bytes(&mut discard);
        if discarded != MESSAGE_LENGTH_BYTES {
            return None;
        }
        let read = out.get_mut(..msg_len).map_or(0, |dst| self.pop_bytes(dst));
        Some(read)
    }

    /// Resets the buffer to empty if no task is currently blocked on it.
    pub fn reset(&mut self) -> bool {
        if self.wait_send.is_some() || self.wait_recv.is_some() {
            return false;
        }
        self.head = 0;
        self.tail = 0;
        self.len = 0;
        true
    }
}

/// Outcome of a stream/message buffer operation in [`crate::kernel::KernelState`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum StreamOutcome {
    /// Completed immediately with `bytes` transferred.
    Completed(usize),
    /// Calling task blocked and yielded CPU; retry on wakeup.
    Blocked,
}

/// Unused helper type alias keeping `TickType` referenced for symmetry.
pub type StreamTimeout = TickType;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_ring_push_pop_wraparound_and_reset() {
        let mut sb = StreamBufferSlot::empty();
        sb.occupied = true;
        sb.capacity = 8;
        sb.trigger_level = 2;

        assert!(sb.is_empty());
        assert!(!sb.is_full());
        assert_eq!(sb.spaces_available(), 8);
        assert_eq!(sb.push_bytes(&[]), 0);
        assert_eq!(sb.pop_bytes(&mut []), 0);

        assert_eq!(sb.push_bytes(b"abcde"), 5);
        assert_eq!(sb.bytes_available(), 5);
        let mut out = [0u8; 3];
        assert_eq!(sb.pop_bytes(&mut out), 3);
        assert_eq!(&out, b"abc");

        // Wrap around tail.
        assert_eq!(sb.push_bytes(b"123456"), 6);
        assert!(sb.is_full());
        let mut all = [0u8; 8];
        assert_eq!(sb.pop_bytes(&mut all), 8);
        assert_eq!(&all, b"de123456");
        assert!(sb.is_empty());

        assert!(sb.reset());
        sb.wait_recv = Some(0);
        assert!(!sb.reset());
    }

    #[test]
    fn message_buffer_framing_and_short_output_guard() {
        let mut mb = StreamBufferSlot::empty();
        mb.occupied = true;
        mb.is_message_buffer = true;
        mb.capacity = 16;

        assert!(mb.send_message(b"hello"));
        assert!(!mb.send_message(b"way_too_long_payload"));

        let mut tiny = [0u8; 2];
        assert_eq!(mb.receive_message(&mut tiny), None);
        // Message was preserved intact after short-buffer rejection.
        let mut buf = [0u8; 16];
        assert_eq!(mb.receive_message(&mut buf), Some(5));
        assert_eq!(&buf[..5], b"hello");
        assert!(mb.is_empty());
    }
}
