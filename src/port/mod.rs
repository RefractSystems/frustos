//! Architecture-specific context-switch ports for `freertos-rs`.

pub mod frames;

#[cfg(all(target_arch = "arm", target_os = "none", not(freertos_rs_cm0p)))]
mod cortex_m_fpu;

#[cfg(all(
    target_arch = "arm",
    target_os = "none",
    not(freertos_rs_cm33),
    not(freertos_rs_cm0p)
))]
pub mod cortex_m4;

#[cfg(all(target_arch = "arm", target_os = "none", freertos_rs_cm33))]
pub mod cortex_m33;

#[cfg(all(target_arch = "arm", target_os = "none", freertos_rs_cm0p))]
pub mod cortex_m0;

#[cfg(all(target_arch = "riscv32", target_os = "none"))]
pub mod riscv32;

#[cfg(not(any(
    all(target_arch = "arm", target_os = "none"),
    all(target_arch = "riscv32", target_os = "none")
)))]
pub mod test_port;

#[cfg(all(
    target_arch = "arm",
    target_os = "none",
    not(freertos_rs_cm33),
    not(freertos_rs_cm0p)
))]
pub use cortex_m4::{
    enter_critical_port, exit_critical_port, init_task_stack, irq_restore, irq_save,
    is_inside_interrupt, set_current_sp_ptr, start_scheduler_port, yield_port,
};

#[cfg(all(
    target_arch = "arm",
    target_os = "none",
    not(freertos_rs_cm33),
    not(freertos_rs_cm0p)
))]
/// Updates the hardware stack-limit register bound (no-op on Cortex-M4).
pub fn set_current_psplim(_stack_base: usize) {}

#[cfg(all(target_arch = "arm", target_os = "none", freertos_rs_cm0p))]
pub use cortex_m0::{
    enter_critical_port, exit_critical_port, init_task_stack, irq_restore, irq_save,
    is_inside_interrupt, set_current_sp_ptr, start_scheduler_port, yield_port,
};

#[cfg(all(target_arch = "arm", target_os = "none", freertos_rs_cm0p))]
/// Updates the hardware stack-limit register bound (no-op on Cortex-M0+).
pub fn set_current_psplim(_stack_base: usize) {}

#[cfg(all(target_arch = "arm", target_os = "none", freertos_rs_cm33))]
pub use cortex_m33::{
    enter_critical_port, exit_critical_port, init_task_stack, irq_restore, irq_save,
    is_inside_interrupt, set_current_psplim, set_current_sp_ptr, start_scheduler_port, yield_port,
};

#[cfg(all(target_arch = "riscv32", target_os = "none"))]
pub use riscv32::{
    enter_critical_port, exit_critical_port, init_task_stack, irq_restore, irq_save,
    is_inside_interrupt, set_current_sp_ptr, start_scheduler_port, yield_port,
};

#[cfg(all(target_arch = "riscv32", target_os = "none"))]
/// Updates the hardware stack-limit register bound (no-op on RISC-V).
pub fn set_current_psplim(_stack_base: usize) {}

#[cfg(not(any(
    all(target_arch = "arm", target_os = "none"),
    all(target_arch = "riscv32", target_os = "none")
)))]
pub use test_port::{
    enter_critical_port, exit_critical_port, init_task_stack, irq_restore, irq_save,
    is_inside_interrupt, request_isr_yield, reset_test_port, set_current_psplim,
    set_current_sp_ptr, set_inside_interrupt, set_on_yield, start_scheduler_port,
    test_port_snapshot, yield_port, TestPort, TestPortSnapshot,
};
