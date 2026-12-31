//! Shared ARM Cortex-M4F / Cortex-M33 (`FPU` + `BASEPRI`) `FreeRTOS` port core.
//!
//! Cortex-M33 (`#[cfg(freertos_rs_cm33)]`) additionally enables `UsageFault`
//! (`STKOF`), programs hardware `PSPLIM`, and uses `.fpu fpv5-sp-d16`; Cortex-M4F
//! omits `PSPLIM` and uses `.fpu fpv4-sp-d16`.

use core::arch::naked_asm;
use core::ptr::null_mut;
#[cfg(freertos_rs_cm33)]
use core::sync::atomic::AtomicUsize;
use core::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

use crate::types::PD_TRUE;

const NVIC_ICSR: *mut u32 = 0xE000_ED04 as *mut u32;
const NVIC_SHPR3: *mut u32 = 0xE000_ED20 as *mut u32;
#[cfg(freertos_rs_cm33)]
const SCB_SHCSR: *mut u32 = 0xE000_ED24 as *mut u32;
const SCB_CPACR: *mut u32 = 0xE000_ED88 as *mut u32;
const FPU_FPCCR: *mut u32 = 0xE000_EF34 as *mut u32;
const SYST_CSR: *mut u32 = 0xE000_E010 as *mut u32;
const SYST_RVR: *mut u32 = 0xE000_E014 as *mut u32;
const SYST_CVR: *mut u32 = 0xE000_E018 as *mut u32;

const PENDSVSET_BIT: u32 = 1 << 28;
#[cfg(freertos_rs_cm33)]
const USGFAULTENA_BIT: u32 = 1 << 18;
/// `configMAX_SYSCALL_INTERRUPT_PRIORITY` (`5 << (8 - 3)` = `0xA0`).
const MAX_SYSCALL_BASEPRI: u32 = 0xA0;
/// 64 MHz / 1000 Hz - 1 = 63999 (default when `vPortConfigureSysTick` is not called).
const SYSTICK_RELOAD_1MS: u32 = 63_999;

static SYSTICK_RELOAD: AtomicU32 = AtomicU32::new(SYSTICK_RELOAD_1MS);

/// Configures the Cortex-M `SysTick` reload value for `cpu_hz` and `tick_hz`.
#[unsafe(no_mangle)]
pub extern "C" fn vPortConfigureSysTick(cpu_hz: u32, tick_hz: u32) {
    if let Some(reload) = super::frames::systick_reload_value(cpu_hz, tick_hz) {
        SYSTICK_RELOAD.store(reload, Ordering::Release);
    }
}

/// Returns `true` when executing inside an ARM exception/interrupt handler (`IPSR != 0`).
#[must_use]
pub fn is_inside_interrupt() -> bool {
    let ipsr: u32;
    // SAFETY: Reading IPSR is a side-effect-free register read.
    unsafe {
        core::arch::asm!("mrs {}, ipsr", out(reg) ipsr, options(nomem, nostack, preserves_flags));
    }
    (ipsr & 0x1FF) != 0
}

/// Pointer to the current task's `TaskControlBlock::stack_ptr` field.
#[unsafe(no_mangle)]
pub static CURRENT_TCB_SP_PTR: AtomicPtr<usize> = AtomicPtr::new(null_mut());

/// Hardware `PSPLIM` value (8-byte aligned stack base) for the current task.
#[cfg(freertos_rs_cm33)]
#[unsafe(no_mangle)]
pub static CURRENT_TCB_PSPLIM: AtomicUsize = AtomicUsize::new(0);

static CRITICAL_NESTING: AtomicU32 = AtomicU32::new(0);

unsafe extern "C" {
    fn xTaskIncrementTick() -> i32;
}

extern "C" fn task_exit_trap() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

/// Initializes a Cortex-M4F/M33 task stack with the 17-word initial exception frame.
///
/// Returns the initial `pxTopOfStack` address (pointing to `r4`).
#[must_use]
pub fn init_task_stack(stack_top_addr: usize, entry: usize, arg: usize) -> usize {
    let mut sp = super::frames::align_stack_top_8(stack_top_addr);
    let words =
        super::frames::build_cm4_cm33_frame(entry, arg, task_exit_trap as *const () as usize);

    sp = sp.saturating_sub(words.len() * 4);
    let dst = sp as *mut u32;
    for (i, &w) in words.iter().enumerate() {
        // SAFETY: `sp` lies within the caller-allocated task stack buffer.
        unsafe { dst.add(i).write_volatile(w) };
    }
    sp
}

/// Updates `CURRENT_TCB_SP_PTR` to point to the active task's `stack_ptr` field.
pub fn set_current_sp_ptr(sp_ptr: *mut usize) {
    CURRENT_TCB_SP_PTR.store(sp_ptr, Ordering::Release);
}

/// Updates `CURRENT_TCB_PSPLIM` to the 8-byte aligned hardware `PSPLIM` bound.
#[cfg(freertos_rs_cm33)]
pub fn set_current_psplim(stack_base: usize) {
    let limit = if stack_base == 0 {
        0
    } else {
        stack_base.saturating_add(7) & !0x7
    };
    CURRENT_TCB_PSPLIM.store(limit, Ordering::Release);
}

/// Enables the Cortex-M FPU (`CPACR`) and automatic lazy stacking (`FPCCR`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vPortEnableVFP() {
    // SAFETY: `SCB_CPACR` and `FPU_FPCCR` are standard Cortex-M SCS registers.
    unsafe {
        let cpacr = SCB_CPACR.read_volatile();
        SCB_CPACR.write_volatile(cpacr | 0x00F0_0000);
        let fpccr = FPU_FPCCR.read_volatile();
        FPU_FPCCR.write_volatile(fpccr | 0xC000_0000);
    }
}

/// Triggers `PendSV` for a deferred context switch.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vPortYield() {
    yield_port();
}

/// Triggers `PendSV` via `ICSR.PENDSVSET`.
pub fn yield_port() {
    // SAFETY: Writing `PENDSVSET` to `NVIC_ICSR` requests a PendSV exception.
    unsafe {
        NVIC_ICSR.write_volatile(PENDSVSET_BIT);
        core::arch::asm!("dsb", "isb", options(nostack, preserves_flags));
    }
}

/// Enters a `BASEPRI`-masked critical section with nesting tracking.
pub fn enter_critical_port() {
    // SAFETY: Sets `BASEPRI` to `MAX_SYSCALL_BASEPRI` to mask RTOS-safe IRQs.
    unsafe {
        core::arch::asm!(
            "msr basepri, {val}",
            "dsb",
            "isb",
            val = in(reg) MAX_SYSCALL_BASEPRI,
            options(nostack, preserves_flags),
        );
    }
    CRITICAL_NESTING.fetch_add(1, Ordering::Relaxed);
}

/// Exits a `BASEPRI`-masked critical section, unmasking when nesting hits `0`.
pub fn exit_critical_port() {
    let prev = CRITICAL_NESTING.fetch_sub(1, Ordering::Relaxed);
    if prev <= 1 {
        // SAFETY: Clears `BASEPRI` when outermost critical section exits.
        unsafe {
            core::arch::asm!(
                "msr basepri, {zero}",
                zero = in(reg) 0u32,
                options(nostack, preserves_flags),
            );
        }
    }
}

/// Saves `BASEPRI` and masks RTOS-safe interrupts to `MAX_SYSCALL_BASEPRI`.
#[must_use]
pub fn irq_save() -> u32 {
    let prev: u32;
    // SAFETY: Reads `BASEPRI` and raises it to `MAX_SYSCALL_BASEPRI` if needed.
    unsafe {
        core::arch::asm!(
            "mrs {prev}, basepri",
            prev = out(reg) prev,
            options(nostack, preserves_flags),
        );
        if prev == 0 || prev > MAX_SYSCALL_BASEPRI {
            core::arch::asm!(
                "msr basepri, {val}",
                "dsb",
                "isb",
                val = in(reg) MAX_SYSCALL_BASEPRI,
                options(nostack, preserves_flags),
            );
        }
    }
    prev
}

/// Restores `BASEPRI` to `prev`.
pub fn irq_restore(prev: u32) {
    // SAFETY: Restores the caller's saved `BASEPRI`.
    unsafe {
        core::arch::asm!(
            "msr basepri, {prev}",
            prev = in(reg) prev,
            options(nostack, preserves_flags),
        );
    }
}

/// Configures `NVIC_SHPR3`, enables `UsageFault` (on Cortex-M33), enables VFP,
/// starts `SysTick`, and launches the first task via `svc 0`.
pub fn start_scheduler_port(first_sp_ptr: *mut usize) {
    set_current_sp_ptr(first_sp_ptr);

    // SAFETY: Configures standard Cortex-M SCS/SysTick registers and executes `svc 0`.
    unsafe {
        let shpr3 = NVIC_SHPR3.read_volatile();
        NVIC_SHPR3.write_volatile(shpr3 | 0xFFFF_0000);

        #[cfg(freertos_rs_cm33)]
        {
            let shcsr = SCB_SHCSR.read_volatile();
            SCB_SHCSR.write_volatile(shcsr | USGFAULTENA_BIT);
        }

        vPortEnableVFP();

        SYST_CSR.write_volatile(0);
        SYST_CVR.write_volatile(0);
        SYST_RVR.write_volatile(SYSTICK_RELOAD.load(Ordering::Acquire));
        SYST_CSR.write_volatile(0x07); // CLKSOURCE | TICKINT | ENABLE

        core::arch::asm!(
            "cpsie i",
            "cpsie f",
            "dsb",
            "isb",
            "svc 0",
            options(noreturn),
        );
    }
}

/// Cortex-M33 `SVCall` handler: programs `PSPLIM`, restores the first task's context,
/// and starts execution.
///
/// # Safety
/// Must only be invoked by hardware `svc 0` exception entry after `CURRENT_TCB_SP_PTR`
/// and `CURRENT_TCB_PSPLIM` are initialized.
#[cfg(freertos_rs_cm33)]
#[unsafe(no_mangle)]
#[unsafe(naked)]
pub unsafe extern "C" fn SVC_Handler() {
    naked_asm!(
        "ldr r3, =CURRENT_TCB_SP_PTR",
        "ldr r1, [r3]",
        "ldr r0, [r1]",
        "ldmia r0!, {{r4-r11, r14}}",
        "ldr r2, =CURRENT_TCB_PSPLIM",
        "ldr r2, [r2]",
        "msr psplim, r2",
        "msr psp, r0",
        "isb",
        "mov r0, #0",
        "msr basepri, r0",
        "bx r14",
    );
}

/// Cortex-M4F `SVCall` handler: restores the first task's context and starts execution.
///
/// # Safety
/// Must only be invoked by hardware `svc 0` exception entry after `CURRENT_TCB_SP_PTR`
/// is initialized.
#[cfg(not(freertos_rs_cm33))]
#[unsafe(no_mangle)]
#[unsafe(naked)]
pub unsafe extern "C" fn SVC_Handler() {
    naked_asm!(
        "ldr r3, =CURRENT_TCB_SP_PTR",
        "ldr r1, [r3]",
        "ldr r0, [r1]",
        "ldmia r0!, {{r4-r11, r14}}",
        "msr psp, r0",
        "isb",
        "mov r0, #0",
        "msr basepri, r0",
        "bx r14",
    );
}

core::arch::global_asm!(
    ".syntax unified",
    ".thumb",
    ".weak vApplicationStackOverflowHook",
    ".thumb_func",
    "vApplicationStackOverflowHook:",
    "bx lr",
    ".weak vApplicationMallocFailedHook",
    ".thumb_func",
    "vApplicationMallocFailedHook:",
    "bx lr",
);

macro_rules! define_pendsv_handler {
    ($fpu:literal $(, $psplim_asm:literal)* $(,)?) => {
        /// Cortex-M `PendSV` handler: checks stack bounds/canary before pushing context
        /// (including conditional `s16-s31` VFP registers when `EXC_RETURN` bit 4 is 0),
        /// calls `vTaskSwitchContext`, optionally programs `PSPLIM`, and restores context.
        ///
        /// # Safety
        /// Must only be invoked by hardware `PendSV` exception entry.
        #[unsafe(no_mangle)]
        #[unsafe(naked)]
        pub unsafe extern "C" fn PendSV_Handler() {
            naked_asm!(
                $fpu,
                "mrs r0, psp",
                "isb",
                "ldr r3, =CURRENT_TCB_SP_PTR",
                "ldr r2, [r3]",
                "cbz r2, 1f",
                "stmdb sp!, {{r0, r2, r3, r14}}",
                "mov r1, #0xA0",
                "msr basepri, r1",
                "dsb",
                "isb",
                "mov r1, r2",
                "bl vPortCheckStackBeforeSwitch",
                "mov r1, #0",
                "msr basepri, r1",
                "ldmia sp!, {{r0, r2, r3, r14}}",
                "tst r14, #0x10",
                "it eq",
                "vstmdbeq r0!, {{s16-s31}}",
                "stmdb r0!, {{r4-r11, r14}}",
                "str r0, [r2]",
                "1:",
                "stmdb sp!, {{r3, r14}}",
                "mov r0, #0xA0",
                "msr basepri, r0",
                "dsb",
                "isb",
                "bl vTaskSwitchContext",
                "mov r0, #0",
                "msr basepri, r0",
                "ldmia sp!, {{r3, r14}}",
                $($psplim_asm,)*
                "ldr r1, [r3]",
                "ldr r0, [r1]",
                "ldmia r0!, {{r4-r11, r14}}",
                "tst r14, #0x10",
                "it eq",
                "vldmiaeq r0!, {{s16-s31}}",
                "msr psp, r0",
                "isb",
                "bx r14",
            );
        }
    };
}

#[cfg(freertos_rs_cm33)]
define_pendsv_handler!(
    ".fpu fpv5-sp-d16",
    "ldr r2, =CURRENT_TCB_PSPLIM",
    "ldr r2, [r2]",
    "msr psplim, r2",
);

#[cfg(not(freertos_rs_cm33))]
define_pendsv_handler!(".fpu fpv4-sp-d16");

/// Cortex-M `SysTick` handler: advances the kernel tick and pends `PendSV` if
/// a context switch is required.
///
/// # Safety
/// Must only be invoked by hardware `SysTick` exception entry.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn SysTick_Handler() {
    // SAFETY: Masks RTOS-safe interrupts via `BASEPRI` around `xTaskIncrementTick`.
    unsafe {
        core::arch::asm!(
            "msr basepri, {val}",
            "dsb",
            "isb",
            val = in(reg) MAX_SYSCALL_BASEPRI,
            options(nostack, preserves_flags),
        );
        if xTaskIncrementTick() == PD_TRUE {
            NVIC_ICSR.write_volatile(PENDSVSET_BIT);
        }
        core::arch::asm!(
            "msr basepri, {zero}",
            zero = in(reg) 0u32,
            options(nostack, preserves_flags),
        );
    }
}
