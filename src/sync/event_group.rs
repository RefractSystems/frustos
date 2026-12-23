//! Safe event-group veneer over `freertos-rs` event groups.

use core::ffi::c_void;

use crate::event_groups::EVENT_BITS_MASK;
use crate::ffi::{
    event_group_handle_to_gen_pub, xEventGroupClearBits, xEventGroupCreate,
    xEventGroupCreateStatic, xEventGroupSetBits, xEventGroupSync, xEventGroupWaitBits,
};
use crate::kernel::GenHandle;
use crate::sync::{assert_can_block, assert_task_context, TaskContext};
use crate::types::{EventBits, EventGroupHandle, StaticEventGroup, TickType, PD_FALSE, PD_TRUE};

fn gen_to_raw(handle: GenHandle) -> EventGroupHandle {
    EventGroupHandle(handle.to_raw_u32() as usize as *mut c_void)
}

/// Safe wrapper for a `FreeRTOS` event group (24 user bits).
pub struct EventGroup {
    handle: GenHandle,
}

// SAFETY: Event-group operations synchronize via `KERNEL` critical-section lock.
unsafe impl Sync for EventGroup {}
// SAFETY: Event-group handles can be transferred across tasks.
unsafe impl Send for EventGroup {}

impl EventGroup {
    /// Creates a dynamically allocated event group.
    #[must_use]
    pub fn new(_ctx: &TaskContext) -> Option<Self> {
        assert_task_context("EventGroup::new");
        let raw = xEventGroupCreate();
        let handle = event_group_handle_to_gen_pub(raw)?;
        Some(Self { handle })
    }

    /// Creates an event group backed by `'static mut` storage.
    #[must_use]
    pub fn new_static(_ctx: &TaskContext, control: &'static mut StaticEventGroup) -> Option<Self> {
        assert_task_context("EventGroup::new_static");
        // SAFETY: `control` is `'static mut` and properly aligned.
        let raw = unsafe { xEventGroupCreateStatic(control) };
        let handle = event_group_handle_to_gen_pub(raw)?;
        Some(Self { handle })
    }

    /// Returns the underlying generational kernel handle.
    #[must_use]
    pub const fn raw_handle(&self) -> GenHandle {
        self.handle
    }

    /// Sets `bits` (masked to 24 user bits) and returns the resulting bits.
    ///
    /// # Panics
    /// Panics if called from an ISR or if reserved control bits (`bits & !EVENT_BITS_MASK`) are set.
    #[must_use]
    pub fn set(&self, _ctx: &TaskContext, bits: EventBits) -> EventBits {
        assert_task_context("EventGroup::set");
        assert_eq!(
            bits & !EVENT_BITS_MASK,
            0,
            "reserved event control bits set"
        );
        // SAFETY: Verified task context and valid handle.
        unsafe { xEventGroupSetBits(gen_to_raw(self.handle), bits) }
    }

    /// Clears `bits` and returns the value prior to clearing.
    ///
    /// # Panics
    /// Panics if called from an ISR or if reserved control bits (`bits & !EVENT_BITS_MASK`) are set.
    #[must_use]
    pub fn clear(&self, _ctx: &TaskContext, bits: EventBits) -> EventBits {
        assert_task_context("EventGroup::clear");
        assert_eq!(
            bits & !EVENT_BITS_MASK,
            0,
            "reserved event control bits set"
        );
        // SAFETY: Verified task context and valid handle.
        unsafe { xEventGroupClearBits(gen_to_raw(self.handle), bits) }
    }

    /// Waits for any or all of `bits_to_wait`, optionally clearing on exit.
    ///
    /// # Panics
    /// Panics if called from an ISR, if `bits_to_wait == 0`, or if reserved control bits are set.
    #[must_use]
    pub fn wait(
        &self,
        _ctx: &TaskContext,
        bits_to_wait: EventBits,
        clear_on_exit: bool,
        wait_for_all: bool,
        ticks: TickType,
    ) -> EventBits {
        assert_can_block("EventGroup::wait", ticks);
        assert_ne!(bits_to_wait, 0, "event wait bits must be non-zero");
        assert_eq!(
            bits_to_wait & !EVENT_BITS_MASK,
            0,
            "reserved event control bits set"
        );
        // SAFETY: Verified blocking context and valid handle.
        unsafe {
            xEventGroupWaitBits(
                gen_to_raw(self.handle),
                bits_to_wait,
                if clear_on_exit { PD_TRUE } else { PD_FALSE },
                if wait_for_all { PD_TRUE } else { PD_FALSE },
                ticks,
            )
        }
    }

    /// Atomically sets `bits_to_set` and waits for all `bits_to_wait` (clearing on exit).
    ///
    /// # Panics
    /// Panics if called from an ISR, if `bits_to_wait == 0`, or if reserved control bits are set.
    #[must_use]
    pub fn sync(
        &self,
        _ctx: &TaskContext,
        bits_to_set: EventBits,
        bits_to_wait: EventBits,
        ticks: TickType,
    ) -> EventBits {
        assert_can_block("EventGroup::sync", ticks);
        assert_ne!(bits_to_wait, 0, "event sync wait bits must be non-zero");
        assert_eq!(
            (bits_to_set | bits_to_wait) & !EVENT_BITS_MASK,
            0,
            "reserved event control bits set"
        );
        // SAFETY: Verified blocking context and valid handle.
        unsafe { xEventGroupSync(gen_to_raw(self.handle), bits_to_set, bits_to_wait, ticks) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::port::reset_test_port;

    struct TestStatic<T>(core::cell::UnsafeCell<T>);
    // SAFETY: Unit test owns exclusive access to static event group buffer.
    unsafe impl<T> Sync for TestStatic<T> {}

    static STATIC_EG_CTRL: TestStatic<StaticEventGroup> =
        TestStatic(core::cell::UnsafeCell::new(StaticEventGroup::new()));

    #[test]
    fn event_group_set_clear_wait_and_sync() {
        reset_test_port();
        crate::sync::ensure_test_task_running();
        // SAFETY: Unit test runs in a valid task context.
        let ctx = unsafe { TaskContext::assume() };
        let eg = EventGroup::new(&ctx).expect("event group");
        assert_ne!(eg.raw_handle().to_raw_u32(), 0);

        assert_eq!(eg.set(&ctx, 0b0101), 0b0101);
        assert_eq!(eg.wait(&ctx, 0b0001, true, false, 0), 0b0101);
        assert_eq!(eg.clear(&ctx, 0b0100), 0b0100);
        assert_eq!(eg.sync(&ctx, 0b0011, 0b0011, 0), 0b0011);

        // SAFETY: Unit test owns exclusive access to STATIC_EG_CTRL.
        let ctrl = unsafe { &mut *STATIC_EG_CTRL.0.get() };
        let seg = EventGroup::new_static(&ctx, ctrl).expect("static event group");
        assert_eq!(seg.set(&ctx, 0x0F), 0x0F);
    }

    #[test]
    #[should_panic(expected = "reserved event control bits set")]
    fn event_group_rejects_reserved_control_bits() {
        reset_test_port();
        // SAFETY: Unit test runs in a valid task context.
        let ctx = unsafe { TaskContext::assume() };
        let eg = EventGroup::new(&ctx).expect("event group");
        assert_eq!(eg.set(&ctx, 0x0100_0000), 0);
    }
}
