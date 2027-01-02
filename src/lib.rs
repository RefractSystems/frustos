//! `freertos-rs`: Safe, `#![no_std]` Rust implementation of the `FreeRTOS` kernel
//! with 1:1 C-ABI parity for ARM Cortex-M4 (`thumbv7em-none-eabihf`) and
//! RISC-V RV32IMAC (`riscv32imac-unknown-none-elf`).

#![cfg_attr(all(not(test), target_os = "none"), no_std)]

pub mod allocator;
pub mod config;
pub mod event_groups;
pub mod ffi;
pub mod heap;
pub mod kernel;
pub mod list;
pub mod lock;
pub mod port;
pub mod queue;
pub mod stream_buffer;
pub mod sync;
pub mod timers;
pub mod types;
#[cfg(kani)]
pub mod verify;

/// Returns the configured CPU clock frequency in Hz (`FREERTOS_CONFIG_CPU_CLOCK_HZ`
/// when `freertos_rs_user_config` is enabled, otherwise 64 MHz default).
#[must_use]
pub fn configured_cpu_clock_hz() -> u32 {
    #[cfg(freertos_rs_user_config)]
    {
        unsafe extern "C" {
            static FREERTOS_CONFIG_CPU_CLOCK_HZ: u32;
        }
        // SAFETY: Application provides `FREERTOS_CONFIG_CPU_CLOCK_HZ` when `freertos_rs_user_config` is set.
        unsafe { FREERTOS_CONFIG_CPU_CLOCK_HZ }
    }
    #[cfg(not(freertos_rs_user_config))]
    {
        64_000_000
    }
}

/// Returns the configured RISC-V `mtime` clock frequency in Hz (`FREERTOS_CONFIG_MTIME_HZ`
/// when `freertos_rs_user_config` is enabled, otherwise 32.768 kHz default).
#[must_use]
pub fn configured_mtime_hz() -> u32 {
    #[cfg(freertos_rs_user_config)]
    {
        unsafe extern "C" {
            static FREERTOS_CONFIG_MTIME_HZ: u32;
        }
        // SAFETY: Application provides `FREERTOS_CONFIG_MTIME_HZ` when `freertos_rs_user_config` is set.
        unsafe { FREERTOS_CONFIG_MTIME_HZ }
    }
    #[cfg(not(freertos_rs_user_config))]
    {
        32_768
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_clock_frequencies_match_expected() {
        assert_eq!(configured_cpu_clock_hz(), 64_000_000);
        assert_eq!(configured_mtime_hz(), 32_768);
    }
}

#[cfg(all(not(test), target_os = "none", freertos_rs_panic_handler))]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}
