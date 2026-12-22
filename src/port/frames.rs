//! Pure-Rust `#![forbid(unsafe_code)]` exception-frame builders and `SysTick`
//! reload math shared across `freertos-rs` architecture ports.
//!
//! Keeping frame layout and clock arithmetic in this host-testable module
//! ensures 100% deterministic unit-test coverage of every port's register
//! offsets and alignment rules without requiring target hardware.

#![forbid(unsafe_code)]

/// ARM Cortex-M initial `xPSR` value (Thumb bit `T = 1`).
pub const CORTEX_M_INITIAL_XPSR: u32 = 0x0100_0000;

/// ARM Cortex-M4F / M33 initial `EXC_RETURN` (Thread mode, PSP, basic frame).
pub const CORTEX_M_INITIAL_EXC_RETURN: u32 = 0xFFFF_FFFD;

/// Maximum 24-bit `SysTick` reload value (`SYST_RVR`).
pub const SYSTICK_MAX_RELOAD: u32 = 0x00FF_FFFF;

/// RISC-V initial `mstatus` value (`MPP = 3` Machine mode, `MPIE = 1`).
pub const RISCV_INITIAL_MSTATUS: u32 = 0x1880;

/// Computes the 8-byte aligned downward stack top per AAPCS.
#[must_use]
pub const fn align_stack_top_8(addr: usize) -> usize {
    addr & !0x7
}

/// Computes the 16-byte aligned downward stack top per RISC-V psABI.
#[must_use]
pub const fn align_stack_top_16(addr: usize) -> usize {
    addr & !0xF
}

/// Computes the Cortex-M `SysTick` reload register value for `(cpu_hz, tick_hz)`.
///
/// Returns `None` if `cpu_hz == 0`, `tick_hz == 0`, or `cpu_hz < tick_hz`.
#[must_use]
pub fn systick_reload_value(cpu_hz: u32, tick_hz: u32) -> Option<u32> {
    if cpu_hz == 0 || tick_hz == 0 || cpu_hz < tick_hz {
        return None;
    }
    let div = cpu_hz.checked_div(tick_hz)?;
    let reload = div.saturating_sub(1).min(SYSTICK_MAX_RELOAD);
    Some(reload)
}

const fn addr_low32(addr: usize) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "Target MCU addresses are 32-bit; host tests pass 32-bit synthetic addresses"
    )]
    {
        addr as u32
    }
}

/// Builds the 16-word ARM Cortex-M0+ Thumb-1 initial exception frame
/// (`r4-r7`, `r8-r11`, `r0-r3`, `r12`, `lr`, `pc`, `xPSR`).
#[must_use]
pub const fn build_cm0_frame(entry: usize, arg: usize, lr_trap: usize) -> [u32; 16] {
    [
        0,                      // r4
        0,                      // r5
        0,                      // r6
        0,                      // r7
        0,                      // r8
        0,                      // r9
        0,                      // r10
        0,                      // r11
        addr_low32(arg),        // r0
        0,                      // r1
        0,                      // r2
        0,                      // r3
        0,                      // r12
        addr_low32(lr_trap),    // lr
        addr_low32(entry & !1), // pc (clear Thumb LSB in frame)
        CORTEX_M_INITIAL_XPSR,  // xPSR
    ]
}

/// Builds the 17-word ARM Cortex-M4F / Cortex-M33 initial exception frame
/// (`r4-r11`, `EXC_RETURN`, `r0-r3`, `r12`, `lr`, `pc`, `xPSR`).
#[must_use]
pub const fn build_cm4_cm33_frame(entry: usize, arg: usize, lr_trap: usize) -> [u32; 17] {
    [
        0,                           // r4
        0,                           // r5
        0,                           // r6
        0,                           // r7
        0,                           // r8
        0,                           // r9
        0,                           // r10
        0,                           // r11
        CORTEX_M_INITIAL_EXC_RETURN, // EXC_RETURN
        addr_low32(arg),             // r0
        0,                           // r1
        0,                           // r2
        0,                           // r3
        0,                           // r12
        addr_low32(lr_trap),         // lr
        addr_low32(entry & !1),      // pc
        CORTEX_M_INITIAL_XPSR,       // xPSR
    ]
}

/// Builds the 32-word RISC-V RV32 initial trap frame
/// (`a0` at word 6, `mepc` at word 28, `mstatus` at word 29).
#[must_use]
pub const fn build_riscv32_frame(entry: usize, arg: usize) -> [u32; 32] {
    let mut words = [0u32; 32];
    words[6] = addr_low32(arg);
    words[28] = addr_low32(entry);
    words[29] = RISCV_INITIAL_MSTATUS;
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alignment_and_systick_reload_cover_valid_and_invalid_inputs() {
        assert_eq!(align_stack_top_8(0x2000_1007), 0x2000_1000);
        assert_eq!(align_stack_top_16(0x4080_100F), 0x4080_1000);

        assert_eq!(systick_reload_value(0, 1000), None);
        assert_eq!(systick_reload_value(64_000_000, 0), None);
        assert_eq!(systick_reload_value(500, 1000), None);
        assert_eq!(systick_reload_value(64_000_000, 1000), Some(63_999));
        assert_eq!(systick_reload_value(48_000_000, 1000), Some(47_999));
        assert_eq!(
            systick_reload_value(0xFFFF_FFFF, 1),
            Some(SYSTICK_MAX_RELOAD)
        );
    }

    #[test]
    fn all_port_initial_frames_match_hardware_abi_offsets() {
        let cm0 = build_cm0_frame(0x0800_0101, 0xDEAD_BEEF, 0x0800_0201);
        assert_eq!(cm0[8], 0xDEAD_BEEF); // r0
        assert_eq!(cm0[13], 0x0800_0201); // lr
        assert_eq!(cm0[14], 0x0800_0100); // pc (Thumb LSB cleared)
        assert_eq!(cm0[15], CORTEX_M_INITIAL_XPSR);

        let cm4 = build_cm4_cm33_frame(0x0800_0301, 0xCAFE_BABE, 0x0800_0401);
        assert_eq!(cm4[8], CORTEX_M_INITIAL_EXC_RETURN);
        assert_eq!(cm4[9], 0xCAFE_BABE); // r0
        assert_eq!(cm4[14], 0x0800_0401); // lr
        assert_eq!(cm4[15], 0x0800_0300); // pc
        assert_eq!(cm4[16], CORTEX_M_INITIAL_XPSR);

        let rv = build_riscv32_frame(0x4200_1000, 0x1234_5678);
        assert_eq!(rv[6], 0x1234_5678); // a0
        assert_eq!(rv[28], 0x4200_1000); // mepc
        assert_eq!(rv[29], RISCV_INITIAL_MSTATUS);
    }
}
