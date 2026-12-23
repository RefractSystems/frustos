//! Pure-Rust `#![no_std]` FreeRTOS sync (mutex/semaphore) demo using the safe `sync` veneer.

#![no_std]

use core::cell::UnsafeCell;
use core::ffi::{c_char, c_void};
use core::mem::MaybeUninit;

use freertos_rs::sync::{start_scheduler, BinarySemaphore, Mutex, TaskContext, TaskHandle};
use freertos_rs::types::PORT_MAX_DELAY;

unsafe extern "C" {
    fn board_init();
    fn board_uart_puts(s: *const c_char);
}

fn uart_puts(s: &[u8]) {
    // SAFETY: Caller passes NUL-terminated static byte strings.
    unsafe { board_uart_puts(s.as_ptr().cast::<c_char>()) };
}

struct InitOnce<T>(UnsafeCell<MaybeUninit<T>>);

// SAFETY: Initialized once in `main` before `start_scheduler` starts any tasks.
unsafe impl<T: Sync> Sync for InitOnce<T> {}

impl<T> InitOnce<T> {
    const fn uninit() -> Self {
        Self(UnsafeCell::new(MaybeUninit::uninit()))
    }

    unsafe fn init(&self, val: T) {
        // SAFETY: Exclusive pre-scheduler initialization in `main`.
        unsafe { (*self.0.get()).write(val) };
    }

    unsafe fn get(&self) -> &T {
        // SAFETY: Initialized in `main` before any task runs.
        unsafe { (*self.0.get()).assume_init_ref() }
    }
}

static SEM: InitOnce<BinarySemaphore> = InitOnce::uninit();
static MTX: InitOnce<Mutex<()>> = InitOnce::uninit();

extern "C" fn high_task(_arg: *mut c_void) {
    // SAFETY: Task entry point.
    let ctx = unsafe { TaskContext::assume() };
    // SAFETY: Initialized before `start_scheduler`.
    let sem = unsafe { SEM.get() };
    // SAFETY: Initialized before `start_scheduler`.
    let mtx = unsafe { MTX.get() };

    uart_puts(b"HIGH_WAIT_SEM\n\0");
    if sem.take(&ctx) {
        uart_puts(b"HIGH_GOT_SEM\n\0");
    }
    if let Some(_guard) = mtx.lock_timeout(&ctx, PORT_MAX_DELAY) {
        uart_puts(b"HIGH_GOT_MTX\n\0");
        uart_puts(b"SYNC_DONE\n\0");
    }
    loop {
        ctx.delay(100);
    }
}

extern "C" fn low_task(_arg: *mut c_void) {
    // SAFETY: Task entry point.
    let ctx = unsafe { TaskContext::assume() };
    // SAFETY: Initialized before `start_scheduler`.
    let sem = unsafe { SEM.get() };
    // SAFETY: Initialized before `start_scheduler`.
    let mtx = unsafe { MTX.get() };

    if let Some(_guard) = mtx.lock_timeout(&ctx, PORT_MAX_DELAY) {
        uart_puts(b"LOW_LOCK\n\0");
        let _ = sem.give(&ctx);
        uart_puts(b"LOW_UNLOCK\n\0");
    }
    loop {
        ctx.delay(100);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn main() -> ! {
    // SAFETY: Hardware init runs once before scheduler startup.
    unsafe { board_init() };

    // SAFETY: Exclusive pre-scheduler initialization context.
    let ctx = unsafe { TaskContext::assume() };
    let sem = BinarySemaphore::new(&ctx).expect("create binary sem");
    let mtx = Mutex::new(&ctx, ()).expect("create mutex");

    if sem.give(&ctx) && sem.try_take(&ctx) {
        uart_puts(b"SEM_OK\n\0");
    }

    // SAFETY: Initialized once before `start_scheduler` launches tasks.
    unsafe {
        SEM.init(sem);
        MTX.init(mtx);
    }

    let _ = TaskHandle::spawn(&ctx, b"HIGH", 256, 2, high_task).expect("spawn high");
    let _ = TaskHandle::spawn(&ctx, b"LOW", 256, 1, low_task).expect("spawn low");
    start_scheduler(ctx);
}
