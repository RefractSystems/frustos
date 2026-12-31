//! ARM Cortex-M33 (`thumbv8m.main-none-eabihf`) `FreeRTOS` port.
//!
//! Delegates to [`super::cortex_m_fpu`] with `PSPLIM`/`UsageFault` enabled.

pub use super::cortex_m_fpu::{
    vPortConfigureSysTick, vPortEnableVFP, vPortYield, PendSV_Handler, SVC_Handler,
    SysTick_Handler, CURRENT_TCB_PSPLIM, CURRENT_TCB_SP_PTR,
};

/// Returns `true` when executing inside an ARM exception/interrupt handler (`IPSR != 0`).
#[must_use]
pub fn is_inside_interrupt() -> bool {
    super::cortex_m_fpu::is_inside_interrupt()
}

/// Initializes a Cortex-M33 task stack with the 17-word initial exception frame.
#[must_use]
pub fn init_task_stack(stack_top_addr: usize, entry: usize, arg: usize) -> usize {
    super::cortex_m_fpu::init_task_stack(stack_top_addr, entry, arg)
}

/// Updates `CURRENT_TCB_SP_PTR` to point to the active Cortex-M33 task's `stack_ptr`.
pub fn set_current_sp_ptr(sp_ptr: *mut usize) {
    super::cortex_m_fpu::set_current_sp_ptr(sp_ptr);
}

/// Updates `CURRENT_TCB_PSPLIM` to the 8-byte aligned hardware `PSPLIM` bound.
pub fn set_current_psplim(stack_base: usize) {
    super::cortex_m_fpu::set_current_psplim(stack_base);
}

/// Triggers `PendSV` via `ICSR.PENDSVSET`.
pub fn yield_port() {
    super::cortex_m_fpu::yield_port();
}

/// Enters a `BASEPRI`-masked critical section on Cortex-M33.
pub fn enter_critical_port() {
    super::cortex_m_fpu::enter_critical_port();
}

/// Exits a `BASEPRI`-masked critical section on Cortex-M33.
pub fn exit_critical_port() {
    super::cortex_m_fpu::exit_critical_port();
}

/// Saves `BASEPRI` and masks RTOS-safe interrupts on Cortex-M33.
#[must_use]
pub fn irq_save() -> u32 {
    super::cortex_m_fpu::irq_save()
}

/// Restores `BASEPRI` on Cortex-M33.
pub fn irq_restore(prev: u32) {
    super::cortex_m_fpu::irq_restore(prev);
}

/// Configures `NVIC_SHPR3`, `UsageFault`, VFP, and `SysTick`, then launches the first task.
pub fn start_scheduler_port(first_sp_ptr: *mut usize) {
    super::cortex_m_fpu::start_scheduler_port(first_sp_ptr);
}
