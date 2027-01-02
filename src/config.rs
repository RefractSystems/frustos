//! Compile-time arena sizing configuration for `freertos-rs` (`#![forbid(unsafe_code)]`).
//!
//! Because `rustc` cannot `#include` C's `FreeRTOSConfig.h`, applications override
//! static arena dimensions via `FREERTOS_RS_*` compile-time environment variables
//! (Bazel `rustc_env` or Cargo env). Unset variables keep the default sizes.

#![forbid(unsafe_code)]

/// Parses an optional base-10 positive `usize` environment variable at compile time.
#[must_use]
pub const fn env_usize(raw: Option<&str>, default: usize) -> usize {
    let Some(s) = raw else {
        return default;
    };
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return default;
    }
    let mut i = 0;
    let mut acc: usize = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b < b'0' || b > b'9' {
            panic!("FREERTOS_RS_* arena size env var must be a base-10 integer");
        }
        let digit = (b - b'0') as usize;
        let Some(mul) = acc.checked_mul(10) else {
            panic!("FREERTOS_RS_* arena size env var overflowed usize");
        };
        let Some(next) = mul.checked_add(digit) else {
            panic!("FREERTOS_RS_* arena size env var overflowed usize");
        };
        acc = next;
        i += 1;
    }
    if acc == 0 {
        panic!("FREERTOS_RS_* arena size env var must be >= 1");
    }
    acc
}

/// Configured maximum number of tasks (`FREERTOS_RS_MAX_TASKS`, default `64`, max `255`).
pub const MAX_TASKS: usize = env_usize(option_env!("FREERTOS_RS_MAX_TASKS"), 64);

/// Configured maximum number of queues/semaphores/mutexes (`FREERTOS_RS_MAX_QUEUES`, default `16`).
pub const MAX_QUEUES: usize = env_usize(option_env!("FREERTOS_RS_MAX_QUEUES"), 16);

/// Configured inline byte storage per queue (`FREERTOS_RS_MAX_QUEUE_BYTES`, default `256`).
pub const MAX_QUEUE_BYTES: usize = env_usize(option_env!("FREERTOS_RS_MAX_QUEUE_BYTES"), 256);

/// Configured maximum number of software timers (`FREERTOS_RS_MAX_TIMERS`, default `16`).
pub const MAX_TIMERS: usize = env_usize(option_env!("FREERTOS_RS_MAX_TIMERS"), 16);

/// Configured maximum number of event groups (`FREERTOS_RS_MAX_EVENT_GROUPS`, default `16`).
pub const MAX_EVENT_GROUPS: usize = env_usize(option_env!("FREERTOS_RS_MAX_EVENT_GROUPS"), 16);

/// Configured maximum number of stream/message buffers (`FREERTOS_RS_MAX_STREAM_BUFFERS`, default `8`).
pub const MAX_STREAM_BUFFERS: usize = env_usize(option_env!("FREERTOS_RS_MAX_STREAM_BUFFERS"), 8);

/// Configured inline byte storage per stream/message buffer (`FREERTOS_RS_MAX_STREAM_BYTES`, default `256`).
pub const MAX_STREAM_BYTES: usize = env_usize(option_env!("FREERTOS_RS_MAX_STREAM_BYTES"), 256);

/// Configured heap capacity in 8-byte words (`FREERTOS_RS_HEAP_U64_WORDS`, default `1536` = 12 KiB).
pub const HEAP_U64_WORDS: usize = env_usize(option_env!("FREERTOS_RS_HEAP_U64_WORDS"), 1536);

// 1-based 8-bit slot index in `GenHandle` limits every arena to at most 255 slots.
const _: () = {
    assert!(MAX_TASKS <= 255, "FREERTOS_RS_MAX_TASKS must be <= 255");
    assert!(MAX_QUEUES <= 255, "FREERTOS_RS_MAX_QUEUES must be <= 255");
    assert!(MAX_TIMERS <= 255, "FREERTOS_RS_MAX_TIMERS must be <= 255");
    assert!(
        MAX_EVENT_GROUPS <= 255,
        "FREERTOS_RS_MAX_EVENT_GROUPS must be <= 255"
    );
    assert!(
        MAX_STREAM_BUFFERS <= 255,
        "FREERTOS_RS_MAX_STREAM_BUFFERS must be <= 255"
    );
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_usize_parses_defaults_and_overrides() {
        assert_eq!(env_usize(None, 64), 64);
        assert_eq!(env_usize(Some(""), 64), 64);
        assert_eq!(env_usize(Some("128"), 64), 128);
        assert_eq!(env_usize(Some("1"), 16), 1);
    }
}
