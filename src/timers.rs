//! Safe `#![forbid(unsafe_code)]` software timer arena for `freertos-rs`.

#![forbid(unsafe_code)]

use crate::types::TickType;

/// Maximum number of software timers in the static kernel arena.
pub const MAX_TIMERS: usize = crate::config::MAX_TIMERS;

/// Maximum number of deferred pended function calls queued for the timer daemon.
pub const MAX_PENDED_CALLS: usize = 16;

/// Maximum number of asynchronous timer commands queued for the `Tmr Svc` daemon.
pub const MAX_TIMER_COMMANDS: usize = 16;

/// Asynchronous command sent to the `Tmr Svc` daemon queue.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum TimerCommandKind {
    Start,
    Stop,
    Reset,
    Delete,
}

/// Entry in the `Tmr Svc` asynchronous command queue.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct TimerCommand {
    pub kind: TimerCommandKind,
    pub handle_raw: u32,
}

/// Deferred function call queued via `xTimerPendFunctionCall*`.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct PendedFunctionCall {
    pub callback_addr: usize,
    pub param1: usize,
    pub param2: u32,
}

/// Arena-backed software timer slot.
#[derive(Copy, Clone, Debug)]
pub struct TimerSlot {
    pub occupied: bool,
    pub generation: u32,
    pub active: bool,
    pub auto_reload: bool,
    pub period_ticks: TickType,
    pub expiry_tick: TickType,
    pub timer_id: usize,
    pub callback_addr: usize,
    pub name: [u8; 16],
}

impl TimerSlot {
    /// Creates an empty, unoccupied [`TimerSlot`].
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            occupied: false,
            generation: 1,
            active: false,
            auto_reload: false,
            period_ticks: 0,
            expiry_tick: 0,
            timer_id: 0,
            callback_addr: 0,
            name: [0; 16],
        }
    }
}
