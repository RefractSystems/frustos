//! Pure-Rust `#![no_std]` FreeRTOS task/scheduler demo using the safe `sync` veneer.

#![no_std]

use core::cell::UnsafeCell;
use core::ffi::{c_char, c_void};
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicU32, Ordering};

use freertos_rs::ffi::{vTaskEnterCritical, vTaskExitCritical};
use freertos_rs::sync::{start_scheduler, TaskContext, TaskHandle};
use freertos_rs::types::{StackType, StaticTask, TickType};

unsafe extern "C" {
    fn board_init();
    fn board_timer_init();
    fn board_uart_puts(s: *const c_char);
}

fn uart_puts(s: &[u8]) {
    // SAFETY: Caller passes NUL-terminated static byte strings.
    unsafe { board_uart_puts(s.as_ptr().cast::<c_char>()) };
}

const STATIC_TASK_STACK_WORDS: usize = 256;

static mut STATIC_STACK: [StackType; STATIC_TASK_STACK_WORDS] = [0; STATIC_TASK_STACK_WORDS];
static mut STATIC_TCB: StaticTask = StaticTask::new();
static CRIT_COUNT: AtomicU32 = AtomicU32::new(0);
static WORKER_READY: AtomicU32 = AtomicU32::new(0);

struct WorkerSlot(UnsafeCell<MaybeUninit<TaskHandle>>);

// SAFETY: Written once in `main` before `start_scheduler`; read/mutated only by `ctrl_task`.
unsafe impl Sync for WorkerSlot {}

static WORKER_HANDLE: WorkerSlot = WorkerSlot(UnsafeCell::new(MaybeUninit::uninit()));

extern "C" fn static_task(_arg: *mut c_void) {
    // SAFETY: Task entry point.
    let ctx = unsafe { TaskContext::assume() };
    // SAFETY: Critical section balanced before exit.
    unsafe {
        vTaskEnterCritical();
        let next = CRIT_COUNT.load(Ordering::Relaxed) + 1;
        CRIT_COUNT.store(next, Ordering::Relaxed);
        vTaskExitCritical();
    }
    if CRIT_COUNT.load(Ordering::Acquire) == 1 {
        uart_puts(b"CRIT_OK\n\0");
    }
    uart_puts(b"STATIC_OK\n\0");
    if let Some(cur) = ctx.current() {
        // SAFETY: Task holds no external resources or mutexes.
        unsafe { cur.delete_self() };
    }
    loop {
        ctx.delay(100);
    }
}

extern "C" fn worker_task(_arg: *mut c_void) {
    // SAFETY: Task entry point.
    let ctx = unsafe { TaskContext::assume() };
    WORKER_READY.store(1, Ordering::Release);
    ctx.delay(1);
    uart_puts(b"WORKER_RESUMED\n\0");
    let mut last_wake: TickType = ctx.tick_count();
    ctx.delay_until(&mut last_wake, 2);
    uart_puts(b"WORKER_DELAY_UNTIL\n\0");
    if ctx.tick_count() > 0 {
        uart_puts(b"TICK_OK\n\0");
    }
    uart_puts(b"WORKER_DELETE\n\0");
    if let Some(cur) = ctx.current() {
        // SAFETY: Task holds no external resources or mutexes.
        unsafe { cur.delete_self() };
    }
    loop {
        ctx.delay(100);
    }
}

extern "C" fn ctrl_task(_arg: *mut c_void) {
    // SAFETY: Task entry point.
    let ctx = unsafe { TaskContext::assume() };
    while WORKER_READY.load(Ordering::Acquire) == 0 {
        ctx.delay(1);
    }
    // SAFETY: `WORKER_HANDLE` was initialized in `main` and is owned solely by `ctrl_task`.
    let worker = unsafe { (*WORKER_HANDLE.0.get()).assume_init_mut() };
    uart_puts(b"CTRL_SUSPEND_WORKER\n\0");
    let _ = worker.suspend(&ctx);
    ctx.delay(3);
    uart_puts(b"CTRL_RESUME_WORKER\n\0");
    let _ = worker.resume(&ctx);
    ctx.delay(5);
    uart_puts(b"TASK_DONE\n\0");
    loop {
        ctx.delay(100);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn main() -> ! {
    // SAFETY: Hardware init runs once before scheduler startup.
    unsafe {
        board_init();
        board_timer_init();
    }

    // SAFETY: Exclusive pre-scheduler initialization context.
    let ctx = unsafe { TaskContext::assume() };

    // SAFETY: `STATIC_STACK` and `STATIC_TCB` are `'static mut` and dedicated solely to `STAT`.
    #[allow(static_mut_refs)]
    let _ = unsafe {
        TaskHandle::spawn_static(
            &ctx,
            b"STAT",
            &mut STATIC_STACK,
            &mut STATIC_TCB,
            3,
            static_task,
        )
    }
    .expect("spawn static");

    let worker = TaskHandle::spawn(&ctx, b"WORK", 256, 2, worker_task).expect("spawn worker");
    // SAFETY: Exclusive pre-scheduler write before `ctrl_task` starts.
    unsafe { (*WORKER_HANDLE.0.get()).write(worker) };

    let _ = TaskHandle::spawn(&ctx, b"CTRL", 256, 1, ctrl_task).expect("spawn ctrl");
    start_scheduler(ctx);
}
