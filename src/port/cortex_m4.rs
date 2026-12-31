//! ARM Cortex-M4F (`thumbv7em-none-eabihf`) `FreeRTOS` port.
//!
//! Delegates to [`super::cortex_m_fpu`] with `fpv4-sp-d16` and no `PSPLIM`.

pub use super::cortex_m_fpu::{
    vPortConfigureSysTick, vPortEnableVFP, vPortYield, PendSV_Handler, SVC_Handler,
    SysTick_Handler, CURRENT_TCB_SP_PTR,
};

/// Returns `true` when executing inside an ARM exception/interrupt handler.
#[must_use]
pub fn is_inside_interrupt() -> bool {
    super::cortex_m_fpu::is_inside_interrupt()
}
/// Initializes a Cortex-M4F task stack with the 17-word frame.
#[must_use]
pub fn init_task_stack(t: usize, e: usize, a: usize) -> usize {
    super::cortex_m_fpu::init_task_stack(t, e, a)
}
/// Updates `CURRENT_TCB_SP_PTR` for Cortex-M4F.
pub fn set_current_sp_ptr(sp_ptr: *mut usize) {
    super::cortex_m_fpu::set_current_sp_ptr(sp_ptr);
}
/// Triggers `PendSV` on Cortex-M4F.
pub fn yield_port() {
    super::cortex_m_fpu::yield_port();
}
/// Enters a `BASEPRI`-masked critical section on Cortex-M4F.
pub fn enter_critical_port() {
    super::cortex_m_fpu::enter_critical_port();
}
/// Exits a `BASEPRI`-masked critical section on Cortex-M4F.
pub fn exit_critical_port() {
    super::cortex_m_fpu::exit_critical_port();
}
/// Saves `BASEPRI` on Cortex-M4F.
#[must_use]
pub fn irq_save() -> u32 {
    super::cortex_m_fpu::irq_save()
}
/// Restores `BASEPRI` on Cortex-M4F.
pub fn irq_restore(prev: u32) {
    super::cortex_m_fpu::irq_restore(prev);
}
/// Configures `NVIC_SHPR3`, VFP, and `SysTick` for Cortex-M4F and starts the first task.
pub fn start_scheduler_port(p: *mut usize) {
    super::cortex_m_fpu::start_scheduler_port(p);
}
