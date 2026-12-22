//! Deterministic, DI-friendly host test port for `freertos-rs`.
//!
//! Records observable port operations (`critical_nesting`, `interrupt_disable_count`,
//! `yield_count`, `isr_yield_request_count`, `inside_interrupt`, `scheduler_running`)
//! into [`TestPortSnapshot`]. Each [`TestPort`] instance is self-contained with zero
//! shared global state; the host C-ABI shim routes through a `thread_local!` instance
//! so parallel unit tests remain completely isolated without `--test-threads=1`.

extern crate std;

use core::cell::RefCell;

/// Complete observable state of [`TestPort`].
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct TestPortSnapshot {
    pub critical_nesting: usize,
    pub interrupt_disable_count: usize,
    pub interrupts_masked: bool,
    pub yield_count: usize,
    pub isr_yield_request_count: usize,
    pub inside_interrupt: bool,
    pub scheduler_running: bool,
    pub stack_init_count: usize,
    pub last_sp_ptr: usize,
    pub last_psplim: usize,
}

/// Injectable, resettable host port state for deterministic unit testing.
#[derive(Clone, Debug, Default)]
pub struct TestPort {
    state: TestPortSnapshot,
    on_yield: Option<fn()>,
}

impl TestPort {
    /// Creates a fresh [`TestPort`] with all counters zeroed.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: TestPortSnapshot {
                critical_nesting: 0,
                interrupt_disable_count: 0,
                interrupts_masked: false,
                yield_count: 0,
                isr_yield_request_count: 0,
                inside_interrupt: false,
                scheduler_running: false,
                stack_init_count: 0,
                last_sp_ptr: 0,
                last_psplim: 0,
            },
            on_yield: None,
        }
    }

    /// Sets a one-shot callback invoked (after releasing the port borrow) on the next `yield_port()`.
    pub fn set_on_yield(&mut self, hook: Option<fn()>) {
        self.on_yield = hook;
    }

    /// Takes the pending one-shot `on_yield` callback, if any.
    pub fn take_on_yield(&mut self) -> Option<fn()> {
        self.on_yield.take()
    }

    /// Resets all recorded port counters and flags.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Returns a point-in-time [`TestPortSnapshot`].
    #[must_use]
    pub const fn snapshot(&self) -> TestPortSnapshot {
        self.state
    }

    /// Initializes a task stack frame (records `stack_init_count` and returns `stack_top_addr`).
    pub fn init_task_stack(&mut self, stack_top_addr: usize, _entry: usize, _arg: usize) -> usize {
        self.state.stack_init_count = self.state.stack_init_count.saturating_add(1);
        stack_top_addr
    }

    /// Triggers a context switch (or records an ISR yield request if inside an interrupt).
    pub fn yield_port(&mut self) {
        if self.state.inside_interrupt {
            self.state.isr_yield_request_count =
                self.state.isr_yield_request_count.saturating_add(1);
        } else {
            self.state.yield_count = self.state.yield_count.saturating_add(1);
        }
    }

    /// Explicitly records a deferred ISR yield request.
    pub fn request_isr_yield(&mut self) {
        self.state.isr_yield_request_count = self.state.isr_yield_request_count.saturating_add(1);
    }

    /// Enters a hardware critical section.
    pub fn enter_critical_port(&mut self) {
        self.state.critical_nesting = self.state.critical_nesting.saturating_add(1);
        self.state.interrupt_disable_count = self.state.interrupt_disable_count.saturating_add(1);
        self.state.interrupts_masked = true;
    }

    /// Exits a hardware critical section.
    pub fn exit_critical_port(&mut self) {
        self.state.critical_nesting = self.state.critical_nesting.saturating_sub(1);
        if self.state.critical_nesting == 0 {
            self.state.interrupts_masked = false;
        }
    }

    /// Saves interrupt mask state (`1` = masked, `0` = unmasked) and masks interrupts.
    pub fn irq_save(&mut self) -> u32 {
        let prev = u32::from(self.state.interrupts_masked);
        self.state.interrupt_disable_count = self.state.interrupt_disable_count.saturating_add(1);
        self.state.interrupts_masked = true;
        prev
    }

    /// Restores interrupt mask state from a prior [`Self::irq_save`] call.
    pub fn irq_restore(&mut self, prev: u32) {
        self.state.interrupts_masked = prev != 0;
    }

    /// Starts the simulated scheduler.
    pub fn start_scheduler_port(&mut self, first_sp_ptr: *mut usize) {
        self.state.scheduler_running = true;
        self.state.last_sp_ptr = first_sp_ptr as usize;
    }

    /// Updates the active task stack-pointer slot address.
    pub fn set_current_sp_ptr(&mut self, sp_ptr: *mut usize) {
        self.state.last_sp_ptr = sp_ptr as usize;
    }

    /// Updates the hardware stack-limit register bound.
    pub fn set_current_psplim(&mut self, stack_base: usize) {
        self.state.last_psplim = stack_base;
    }

    /// Sets whether simulated execution is currently inside an ISR.
    pub fn set_inside_interrupt(&mut self, inside: bool) {
        self.state.inside_interrupt = inside;
    }

    /// Returns `true` if simulated execution is currently inside an ISR.
    #[must_use]
    pub const fn is_inside_interrupt(&self) -> bool {
        self.state.inside_interrupt
    }
}

std::thread_local! {
    static HOST_PORT: RefCell<TestPort> = const { RefCell::new(TestPort::new()) };
}

/// Runs `f` against the current thread's isolated [`TestPort`].
pub fn with_test_port<R>(f: impl FnOnce(&mut TestPort) -> R) -> R {
    HOST_PORT.with(|cell| f(&mut cell.borrow_mut()))
}

/// Resets the current thread's [`TestPort`] state.
pub fn reset_test_port() {
    with_test_port(TestPort::reset);
}

/// Returns a [`TestPortSnapshot`] for the current thread's [`TestPort`].
#[must_use]
pub fn test_port_snapshot() -> TestPortSnapshot {
    with_test_port(|p| p.snapshot())
}

/// Sets the current thread's simulated ISR flag.
pub fn set_inside_interrupt(inside: bool) {
    with_test_port(|p| p.set_inside_interrupt(inside));
}

/// Returns `true` if the current thread's [`TestPort`] is inside an interrupt.
#[must_use]
pub fn is_inside_interrupt() -> bool {
    with_test_port(|p| p.is_inside_interrupt())
}

/// Records an explicit ISR yield request on the current thread's [`TestPort`].
pub fn request_isr_yield() {
    with_test_port(TestPort::request_isr_yield);
}

/// Sets a one-shot callback invoked on the current thread's next `yield_port()`.
pub fn set_on_yield(hook: Option<fn()>) {
    with_test_port(|p| p.set_on_yield(hook));
}

#[must_use]
pub fn init_task_stack(stack_top_addr: usize, entry: usize, arg: usize) -> usize {
    with_test_port(|p| p.init_task_stack(stack_top_addr, entry, arg))
}

pub fn yield_port() {
    let hook = with_test_port(|p| {
        p.yield_port();
        p.take_on_yield()
    });
    if let Some(cb) = hook {
        cb();
    }
}

pub fn enter_critical_port() {
    with_test_port(TestPort::enter_critical_port);
}

pub fn exit_critical_port() {
    with_test_port(TestPort::exit_critical_port);
}

#[must_use]
pub fn irq_save() -> u32 {
    with_test_port(TestPort::irq_save)
}

pub fn irq_restore(prev: u32) {
    with_test_port(|p| p.irq_restore(prev));
}

pub fn start_scheduler_port(first_sp_ptr: *mut usize) {
    with_test_port(|p| p.start_scheduler_port(first_sp_ptr));
}

pub fn set_current_sp_ptr(sp_ptr: *mut usize) {
    with_test_port(|p| p.set_current_sp_ptr(sp_ptr));
}

pub fn set_current_psplim(stack_base: usize) {
    with_test_port(|p| p.set_current_psplim(stack_base));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn di_test_port_tracks_all_observables_and_resets() {
        let mut port = TestPort::new();
        assert_eq!(port.snapshot(), TestPortSnapshot::default());

        let sp = port.init_task_stack(0x2000_4000, 0x0800_0100, 42);
        assert_eq!(sp, 0x2000_4000);

        port.enter_critical_port();
        port.enter_critical_port();
        assert_eq!(port.snapshot().critical_nesting, 2);
        assert_eq!(port.snapshot().interrupt_disable_count, 2);
        assert!(port.snapshot().interrupts_masked);

        port.exit_critical_port();
        assert_eq!(port.snapshot().critical_nesting, 1);
        assert!(port.snapshot().interrupts_masked);

        port.exit_critical_port();
        assert_eq!(port.snapshot().critical_nesting, 0);
        assert!(!port.snapshot().interrupts_masked);
        // Saturating underflow protection.
        port.exit_critical_port();
        assert_eq!(port.snapshot().critical_nesting, 0);

        let prev = port.irq_save();
        assert_eq!(prev, 0);
        assert!(port.snapshot().interrupts_masked);
        let nested = port.irq_save();
        assert_eq!(nested, 1);
        port.irq_restore(nested);
        assert!(port.snapshot().interrupts_masked);
        port.irq_restore(prev);
        assert!(!port.snapshot().interrupts_masked);

        port.yield_port();
        assert_eq!(port.snapshot().yield_count, 1);
        assert_eq!(port.snapshot().isr_yield_request_count, 0);

        port.set_inside_interrupt(true);
        assert!(port.is_inside_interrupt());
        port.yield_port();
        port.request_isr_yield();
        assert_eq!(port.snapshot().isr_yield_request_count, 2);
        assert_eq!(port.snapshot().yield_count, 1);

        port.set_inside_interrupt(false);
        assert!(!port.is_inside_interrupt());

        let mut dummy_sp: usize = 0x2000_1000;
        port.start_scheduler_port(&raw mut dummy_sp);
        port.set_current_sp_ptr(&raw mut dummy_sp);
        port.set_current_psplim(0x2000_0800);

        let snap = port.snapshot();
        assert!(snap.scheduler_running);
        assert_eq!(snap.stack_init_count, 1);
        assert_eq!(snap.last_sp_ptr, (&raw mut dummy_sp) as usize);
        assert_eq!(snap.last_psplim, 0x2000_0800);

        port.reset();
        assert_eq!(port.snapshot(), TestPortSnapshot::default());
    }

    #[test]
    fn thread_local_host_port_forwards_all_hooks() {
        reset_test_port();
        assert_eq!(test_port_snapshot(), TestPortSnapshot::default());

        assert_eq!(init_task_stack(0x1000, 1, 2), 0x1000);
        enter_critical_port();
        exit_critical_port();
        let saved = irq_save();
        irq_restore(saved);
        yield_port();
        set_inside_interrupt(true);
        assert!(is_inside_interrupt());
        request_isr_yield();
        set_inside_interrupt(false);

        let mut sp = 0usize;
        start_scheduler_port(&raw mut sp);
        set_current_sp_ptr(&raw mut sp);
        set_current_psplim(0x800);

        let snap = test_port_snapshot();
        assert_eq!(snap.stack_init_count, 1);
        assert_eq!(snap.interrupt_disable_count, 2);
        assert_eq!(snap.yield_count, 1);
        assert_eq!(snap.isr_yield_request_count, 1);
        assert!(snap.scheduler_running);
        assert_eq!(snap.last_psplim, 0x800);

        reset_test_port();
        assert_eq!(test_port_snapshot(), TestPortSnapshot::default());
    }
}
