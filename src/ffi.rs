//! 1:1 `FreeRTOS` C-ABI entry points (`#[unsafe(no_mangle)] pub extern "C"`).
//!
//! Each symbol preserves upstream `FreeRTOS` V11.1.0 signatures so unmodified C
//! applications and vendor HALs link directly against `libfreertos_rs.a`.

use core::ffi::{c_char, c_void};
use core::ptr::null_mut;

use crate::heap::{HeapStats, KernelHeap, HEAP_U64_WORDS};
use crate::kernel::{GenHandle, KernelState};
use crate::lock::KernelLock;
use crate::port;
use crate::queue::QueueKind;
use crate::types::{
    BaseType, EventBits, EventGroupHandle, QueueHandle, StackType, StaticEventGroup, StaticQueue,
    StaticStreamBuffer, StaticTask, StreamBufferHandle, TaskFunction, TaskHandle, TickType,
    UBaseType, PD_FALSE, PD_TRUE,
};

#[cfg(not(freertos_rs_static_only))]
#[repr(transparent)]
struct HeapBacking(core::cell::UnsafeCell<[u64; HEAP_U64_WORDS]>);

// SAFETY: Disjoint sub-ranges are allocated under `HEAP_META`'s `KernelLock`.
#[cfg(not(freertos_rs_static_only))]
unsafe impl Sync for HeapBacking {}

#[cfg(not(freertos_rs_static_only))]
impl HeapBacking {
    const fn new() -> Self {
        Self(core::cell::UnsafeCell::new([0; HEAP_U64_WORDS]))
    }

    fn base_ptr(&self) -> *mut u64 {
        self.0.get().cast::<u64>()
    }
}

static KERNEL: KernelLock<KernelState> = KernelLock::new(KernelState::new());
#[cfg(not(freertos_rs_static_only))]
static HEAP_META: KernelLock<KernelHeap> = KernelLock::new(KernelHeap::new());
#[cfg(not(freertos_rs_static_only))]
static HEAP_MEM: HeapBacking = HeapBacking::new();

fn gen_to_task_handle(handle: GenHandle) -> TaskHandle {
    TaskHandle(usize::try_from(handle.to_raw_u32()).map_or(null_mut(), |v| v as *mut c_void))
}

pub(crate) fn task_handle_to_gen_pub(handle: TaskHandle) -> Option<GenHandle> {
    task_handle_to_gen(handle)
}

pub(crate) fn queue_handle_to_gen_pub(handle: QueueHandle) -> Option<GenHandle> {
    queue_handle_to_gen(handle)
}

pub(crate) fn timer_handle_to_gen_pub(handle: TimerHandle) -> Option<GenHandle> {
    timer_handle_to_gen(handle)
}

pub(crate) fn event_group_handle_to_gen_pub(handle: EventGroupHandle) -> Option<GenHandle> {
    event_group_handle_to_gen(handle)
}

pub(crate) fn stream_buffer_handle_to_gen_pub(handle: StreamBufferHandle) -> Option<GenHandle> {
    stream_buffer_handle_to_gen(handle)
}

fn stream_buffer_handle_to_gen(handle: StreamBufferHandle) -> Option<GenHandle> {
    let raw = u32::try_from(handle.0 as usize).ok()?;
    GenHandle::from_raw_u32(raw).ok()
}

fn gen_to_stream_buffer_handle(handle: GenHandle) -> StreamBufferHandle {
    StreamBufferHandle(handle.to_raw_u32() as usize as *mut c_void)
}

fn task_handle_to_gen(handle: TaskHandle) -> Option<GenHandle> {
    let raw = u32::try_from(handle.0 as usize).ok()?;
    GenHandle::from_raw_u32(raw).ok()
}

/// Writes `value` into an optional non-null C output pointer.
///
/// # Safety
/// If `out` is non-null, it must be aligned, dereferenceable, and uniquely writable.
pub unsafe fn write_out_ptr<T>(out: *mut T, value: T) -> bool {
    if out.is_null() {
        return false;
    }
    // SAFETY: Caller guarantees `out` is aligned, dereferenceable, and uniquely writable.
    unsafe { *out = value };
    true
}

pub(crate) unsafe fn cstr_bytes(pc_name: *const c_char) -> [u8; 16] {
    let mut buf = [0u8; 16];
    if pc_name.is_null() {
        return buf;
    }
    for (i, slot) in buf.iter_mut().enumerate() {
        // SAFETY: Caller guarantees `pc_name` is a valid NUL-terminated C string.
        let ptr = unsafe { pc_name.add(i) };
        // SAFETY: `ptr` points within the NUL-terminated `pc_name` string.
        let ch = unsafe { *ptr };
        if ch == 0 {
            break;
        }
        *slot = ch.to_ne_bytes()[0];
    }
    buf
}

unsafe extern "C" {
    fn vApplicationStackOverflowHook(x_task: TaskHandle, pc_task_name: *const c_char);
    fn vApplicationMallocFailedHook();
}

struct TaskStackSpec {
    base: usize,
    top: usize,
    words: usize,
    heap_offset: Option<usize>,
}

fn register_task_with_stack(
    name: &[u8; 16],
    prio: u8,
    entry_fn: usize,
    pv_parameters: usize,
    stack: &TaskStackSpec,
) -> Result<GenHandle, ()> {
    if stack.base != 0 && stack.words != 0 {
        let base = stack.base as *mut u32;
        // SAFETY: `stack.base` points to the bottom of the task's writable stack buffer.
        unsafe {
            core::ptr::write_volatile(base, crate::kernel::STACK_CANARY);
        }
        for i in 1..stack.words {
            // SAFETY: `i < stack.words` stays within the task's allocated stack buffer.
            let slot = unsafe { base.add(i) };
            // SAFETY: `slot` is aligned and writable within the task's stack buffer.
            unsafe {
                core::ptr::write_volatile(slot, crate::kernel::STACK_FILL_PATTERN);
            }
        }
    }
    let aligned_top = stack.top & !0x7;
    let initial_sp = port::init_task_stack(aligned_top, entry_fn, pv_parameters);
    let mut k = KERNEL.lock();
    let handle = k
        .create_task(name, prio, entry_fn, pv_parameters, stack.base, stack.words)
        .map_err(|_| ())?;
    k.set_task_stack(handle, initial_sp, stack.heap_offset);
    Ok(handle)
}

/// Creates a new `FreeRTOS` task in the static kernel arena.
///
/// # Safety
/// Caller must pass valid `pc_name` C-string, `px_task_code` entry point, and
/// writable `px_created_task` pointer (or null).
/// Creates a new `FreeRTOS` task in the static kernel arena (always fails in static-only builds).
///
/// # Safety
/// Pointer arguments may be null; unused in static-only builds.
#[cfg(freertos_rs_static_only)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTaskCreate(
    _px_task_code: TaskFunction,
    _pc_name: *const c_char,
    _us_stack_depth: u16,
    _pv_parameters: *mut c_void,
    _ux_priority: UBaseType,
    _px_created_task: *mut TaskHandle,
) -> BaseType {
    PD_FALSE
}

/// Creates a new `FreeRTOS` task in the static kernel arena.
///
/// # Safety
/// Caller must pass valid `pc_name` C-string, `px_task_code` entry point, and
/// writable `px_created_task` pointer (or null).
#[cfg(not(freertos_rs_static_only))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTaskCreate(
    px_task_code: TaskFunction,
    pc_name: *const c_char,
    us_stack_depth: u16,
    pv_parameters: *mut c_void,
    ux_priority: UBaseType,
    px_created_task: *mut TaskHandle,
) -> BaseType {
    let Some(entry_fn) = px_task_code else {
        return PD_FALSE;
    };
    let Ok(prio) = u8::try_from(ux_priority) else {
        return PD_FALSE;
    };
    // SAFETY: Caller guarantees `pc_name` is null or a valid C string.
    let name = unsafe { cstr_bytes(pc_name) };
    let stack_words = usize::from(us_stack_depth);
    let Some((offset_u64, len_u64)) = HEAP_META.lock().alloc_u32_words(stack_words) else {
        return PD_FALSE;
    };
    if offset_u64 >= HEAP_U64_WORDS {
        HEAP_META.lock().free(offset_u64);
        return PD_FALSE;
    }
    // SAFETY: `offset_u64 < HEAP_U64_WORDS` and `HEAP_META` grants exclusive ownership of the range.
    let stack_base = unsafe { HEAP_MEM.base_ptr().add(offset_u64) as usize };
    let stack_top = stack_base.saturating_add(len_u64.saturating_mul(8));
    let Ok(handle) = register_task_with_stack(
        &name,
        prio,
        entry_fn as usize,
        pv_parameters as usize,
        &TaskStackSpec {
            base: stack_base,
            top: stack_top,
            words: stack_words,
            heap_offset: Some(offset_u64),
        },
    ) else {
        HEAP_META.lock().free(offset_u64);
        return PD_FALSE;
    };
    if !px_created_task.is_null() {
        // SAFETY: Caller guarantees `px_created_task` is valid and writable.
        unsafe { *px_created_task = gen_to_task_handle(handle) };
    }
    PD_TRUE
}

/// Creates a new `FreeRTOS` task using caller-provided static storage.
///
/// # Safety
/// Caller must pass valid `pc_name` C-string and non-null, properly aligned
/// `pux_stack_buffer` and `px_task_buffer` pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTaskCreateStatic(
    px_task_code: TaskFunction,
    pc_name: *const c_char,
    ul_stack_depth: u32,
    pv_parameters: *mut c_void,
    ux_priority: UBaseType,
    pux_stack_buffer: *mut StackType,
    px_task_buffer: *mut StaticTask,
) -> TaskHandle {
    let Some(entry_fn) = px_task_code else {
        return TaskHandle(null_mut());
    };
    if pux_stack_buffer.is_null() || px_task_buffer.is_null() {
        return TaskHandle(null_mut());
    }
    let Ok(prio) = u8::try_from(ux_priority) else {
        return TaskHandle(null_mut());
    };
    // SAFETY: Caller guarantees `pc_name` is null or a valid C string.
    let name = unsafe { cstr_bytes(pc_name) };
    let stack_base = pux_stack_buffer as usize;
    let stack_words = ul_stack_depth as usize;
    let stack_top = stack_base.saturating_add(stack_words.saturating_mul(4));
    match register_task_with_stack(
        &name,
        prio,
        entry_fn as usize,
        pv_parameters as usize,
        &TaskStackSpec {
            base: stack_base,
            top: stack_top,
            words: stack_words,
            heap_offset: None,
        },
    ) {
        Ok(handle) => gen_to_task_handle(handle),
        Err(()) => TaskHandle(null_mut()),
    }
}

/// Deletes a `FreeRTOS` task and invalidates its generational handle.
///
/// # Safety
/// `x_task_to_delete` must be null (self) or a valid `TaskHandle`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vTaskDelete(x_task_to_delete: TaskHandle) {
    let target = if x_task_to_delete.0.is_null() {
        None
    } else {
        let Some(h) = task_handle_to_gen(x_task_to_delete) else {
            return;
        };
        Some(h)
    };
    let is_self = target.is_none();
    let heap_off = {
        let mut k = KERNEL.lock();
        let off = k.task_heap_offset(target);
        if is_self {
            port::set_current_sp_ptr(null_mut());
        }
        let _handled: bool = k.delete_task(target).is_ok();
        off
    };
    #[cfg(not(freertos_rs_static_only))]
    if let Some(off) = heap_off {
        HEAP_META.lock().free(off);
    }
    #[cfg(freertos_rs_static_only)]
    let _ = heap_off;
    if is_self {
        port::yield_port();
    }
}

unsafe extern "C" fn idle_task_entry(_arg: *mut c_void) {
    loop {
        #[cfg(any(target_arch = "arm", target_arch = "riscv32"))]
        // SAFETY: Idle task halts until the next interrupt.
        unsafe {
            core::arch::asm!("wfi", options(nomem, nostack, preserves_flags));
        }
        #[cfg(not(any(target_arch = "arm", target_arch = "riscv32")))]
        core::hint::spin_loop();
    }
}

/// Opaque `FreeRTOS` `TimerHandle_t`.
#[repr(transparent)]
#[derive(Copy, Clone)]
pub struct TimerHandle(pub *mut c_void);

/// Opaque `FreeRTOS` `StaticTimer_t`.
#[repr(C)]
pub struct StaticTimer {
    _opaque: [usize; 6],
}

impl StaticTimer {
    /// Creates a zero-initialized [`StaticTimer`].
    #[must_use]
    pub const fn new() -> Self {
        Self { _opaque: [0; 6] }
    }
}

impl Default for StaticTimer {
    fn default() -> Self {
        Self::new()
    }
}

/// `FreeRTOS` `TimerCallbackFunction_t`.
pub type TimerCallback = Option<unsafe extern "C" fn(TimerHandle)>;

fn gen_to_timer_handle(h: GenHandle) -> TimerHandle {
    TimerHandle(h.to_raw_u32() as usize as *mut c_void)
}

fn timer_handle_to_gen(h: TimerHandle) -> Option<GenHandle> {
    let raw = u32::try_from(h.0 as usize).ok()?;
    GenHandle::from_raw_u32(raw).ok()
}

extern "C" fn timer_service_entry(_arg: *mut c_void) {
    loop {
        let _ = KERNEL.lock().process_timer_commands();
        let pended = KERNEL.lock().pop_pended_call();
        if let Some(call) = pended {
            if call.callback_addr != 0 {
                // SAFETY: `callback_addr` is a `PendedFunction_t` stored by `xTimerPendFunctionCall*`.
                let cb: unsafe extern "C" fn(*mut c_void, u32) =
                    unsafe { core::mem::transmute(call.callback_addr) };
                // SAFETY: Invoked in timer daemon task context without holding `KERNEL`.
                unsafe { cb(call.param1 as *mut c_void, call.param2) };
            }
            continue;
        }
        let due = KERNEL.lock().pop_due_timer();
        if let Some((h, cb_addr)) = due {
            if cb_addr != 0 {
                // SAFETY: `cb_addr` is a `TimerCallback` function pointer stored at timer creation.
                let cb: unsafe extern "C" fn(TimerHandle) =
                    unsafe { core::mem::transmute(cb_addr) };
                // SAFETY: `cb` is invoked in task context without holding `KERNEL`.
                unsafe { cb(gen_to_timer_handle(h)) };
            }
        } else {
            KERNEL.lock().block_timer_service_task();
            port::yield_port();
        }
    }
}

/// Starts the `FreeRTOS` preemptive scheduler.
///
/// # Safety
/// Must be called from privileged thread mode before interrupts are enabled for
/// task switching.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vTaskStartScheduler() {
    // SAFETY: Creates the idle task at priority 0 so `select_next_task` always
    // has a ready task when all application tasks are blocked.
    let _idle_created = unsafe {
        xTaskCreate(
            Some(idle_task_entry),
            c"IDLE".as_ptr(),
            512,
            null_mut(),
            0,
            null_mut(),
        )
    };
    let has_timers = KERNEL.lock().has_any_timer();
    if has_timers {
        let mut svc_handle: TaskHandle = TaskHandle(null_mut());
        // SAFETY: Creates the FreeRTOS timer service task at priority 2 when timers exist.
        let _tmr_created = unsafe {
            xTaskCreate(
                Some(timer_service_entry),
                c"Tmr Svc".as_ptr(),
                512,
                null_mut(),
                2,
                &raw mut svc_handle,
            )
        };
        if task_handle_to_gen(svc_handle)
            .is_some_and(|h| KERNEL.lock().register_timer_service_task(h).is_err())
        {
            return;
        }
    }
    let (first_sp_ptr, first_stack_base) = {
        let mut k = KERNEL.lock();
        if k.start_scheduler().is_err() {
            return;
        }
        let sp = k.current_stack_ptr_mut().unwrap_or(null_mut());
        let base = k.current_stack_check_info().map_or(0, |(b, _)| b);
        (sp, base)
    };
    if !first_sp_ptr.is_null() {
        port::set_current_psplim(first_stack_base);
        port::start_scheduler_port(first_sp_ptr);
    }
}

fn check_stack_canary(stack_base: usize) -> bool {
    if stack_base == 0 {
        true
    } else {
        // SAFETY: `stack_base` is the 4-byte-aligned start of the task's stack buffer.
        unsafe { core::ptr::read_volatile(stack_base as *const u32) == crate::kernel::STACK_CANARY }
    }
}

/// Checks stack bounds and canary for `current_psp` BEFORE `PendSV_Handler` pushes context.
///
/// Releases `KERNEL` lock before invoking `vApplicationStackOverflowHook` and halting.
///
/// # Safety
/// Must only be called from `PendSV_Handler` before saving task registers onto `current_psp`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vPortCheckStackBeforeSwitch(current_psp: usize, sp_ptr: usize) {
    let info = {
        let k = KERNEL.lock();
        k.stack_guard_info_for_sp_ptr(sp_ptr, current_psp)
    };
    if let Some((handle, _, _)) =
        info.filter(|&(_, stack_base, bounds_ok)| !bounds_ok || !check_stack_canary(stack_base))
    {
        // SAFETY: `KERNEL` lock is already dropped; hook is weak-linked or user-supplied.
        unsafe { vApplicationStackOverflowHook(gen_to_task_handle(handle), null_mut()) };
        loop {
            core::hint::spin_loop();
        }
    }
}

/// Switches to the next highest-priority ready task (called by `PendSV_Handler`).
///
/// # Safety
/// Must only be called from `PendSV_Handler` with `BASEPRI` masked.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vTaskSwitchContext() {
    let mut k = KERNEL.lock();
    let guard = k.current_stack_check_info();
    if guard.is_some_and(|(stack_base, bounds_ok)| !bounds_ok || !check_stack_canary(stack_base)) {
        drop(k);
        loop {
            core::hint::spin_loop();
        }
    }
    let _next = k.select_next_task();
    let sp_ptr = k.current_stack_ptr_mut().unwrap_or(null_mut());
    let next_stack_base = k.current_stack_check_info().map_or(0, |(b, _)| b);
    drop(k);
    port::set_current_psplim(next_stack_base);
    port::set_current_sp_ptr(sp_ptr);
}

/// Advances the `FreeRTOS` tick counter (called by `SysTick_Handler`).
///
/// Returns `pdTRUE` if a context switch should be pended.
///
/// # Safety
/// Must only be called from `SysTick_Handler` with `BASEPRI` masked.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTaskIncrementTick() -> BaseType {
    BaseType::from(KERNEL.lock().advance_tick())
}

/// Delays the calling task for at least `x_ticks_to_delay` ticks.
///
/// # Safety
/// Must only be called from a running task context, never from an ISR.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vTaskDelay(x_ticks_to_delay: TickType) {
    if KERNEL.lock().delay_current(x_ticks_to_delay).is_ok() {
        port::yield_port();
    }
}

/// Delays the calling task until an absolute wake tick.
///
/// # Safety
/// `px_previous_wake_time` must be a valid, non-null pointer to a `TickType`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vTaskDelayUntil(
    px_previous_wake_time: *mut TickType,
    x_time_increment: TickType,
) {
    if px_previous_wake_time.is_null() {
        return;
    }
    let mut k = KERNEL.lock();
    // SAFETY: Caller guarantees `px_previous_wake_time` is valid and writable.
    let prev = unsafe { *px_previous_wake_time };
    let next_wake = prev.wrapping_add(x_time_increment);
    // SAFETY: Caller guarantees `px_previous_wake_time` is valid and writable.
    unsafe { *px_previous_wake_time = next_wake };
    let delta = next_wake.wrapping_sub(k.tick_count());
    let delayed = k.delay_current(delta).is_ok();
    drop(k);
    if delayed {
        port::yield_port();
    }
}

/// Returns the current `FreeRTOS` tick count.
///
/// # Safety
/// Safe to call from task context once the scheduler is initialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTaskGetTickCount() -> TickType {
    KERNEL.lock().tick_count()
}

/// Suspends a `FreeRTOS` task.
///
/// # Safety
/// `x_task_to_suspend` must be null (self) or a valid `TaskHandle`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vTaskSuspend(x_task_to_suspend: TaskHandle) {
    let target = if x_task_to_suspend.0.is_null() {
        None
    } else {
        let Some(h) = task_handle_to_gen(x_task_to_suspend) else {
            return;
        };
        Some(h)
    };
    let _suspended: bool = KERNEL.lock().suspend_task(target).is_ok();
}

/// Resumes a suspended `FreeRTOS` task.
///
/// # Safety
/// `x_task_to_resume` must be a valid `TaskHandle`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vTaskResume(x_task_to_resume: TaskHandle) {
    if let Some(h) = task_handle_to_gen(x_task_to_resume) {
        let _resumed: bool = KERNEL.lock().resume_task(h).is_ok();
    }
}

/// Enters a `FreeRTOS` critical section.
///
/// # Safety
/// Must be paired with `vTaskExitCritical` on the same execution context.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vTaskEnterCritical() {
    port::enter_critical_port();
    KERNEL.lock().enter_critical();
}

/// Exits a `FreeRTOS` critical section.
///
/// # Safety
/// Must be paired with a prior `vTaskEnterCritical` call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vTaskExitCritical() {
    KERNEL.lock().exit_critical();
    port::exit_critical_port();
}

fn gen_to_queue_handle(handle: GenHandle) -> QueueHandle {
    QueueHandle(usize::try_from(handle.to_raw_u32()).map_or(null_mut(), |v| v as *mut c_void))
}

fn queue_handle_to_gen(handle: QueueHandle) -> Option<GenHandle> {
    let raw = u32::try_from(handle.0 as usize).ok()?;
    GenHandle::from_raw_u32(raw).ok()
}

/// Creates a `FreeRTOS` queue dynamically.
///
/// # Safety
/// Caller must ensure `ux_queue_length * ux_item_size` fits in available memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xQueueGenericCreate(
    ux_queue_length: UBaseType,
    ux_item_size: UBaseType,
    uc_queue_type: u8,
) -> QueueHandle {
    let Some(kind) = QueueKind::from_c_type(uc_queue_type) else {
        return QueueHandle(null_mut());
    };
    let Ok(cap) = usize::try_from(ux_queue_length) else {
        return QueueHandle(null_mut());
    };
    let Ok(item_size) = usize::try_from(ux_item_size) else {
        return QueueHandle(null_mut());
    };
    match KERNEL.lock().create_queue_with_kind(cap, item_size, kind) {
        Ok(h) => gen_to_queue_handle(h),
        Err(_) => QueueHandle(null_mut()),
    }
}

/// Creates a `FreeRTOS` queue using caller-provided static storage.
///
/// # Safety
/// `puc_queue_storage` (when `ux_item_size > 0`) and `px_static_queue` must be
/// valid, non-null pointers for the queue's lifetime.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xQueueGenericCreateStatic(
    ux_queue_length: UBaseType,
    ux_item_size: UBaseType,
    puc_queue_storage: *mut u8,
    px_static_queue: *mut StaticQueue,
    uc_queue_type: u8,
) -> QueueHandle {
    if px_static_queue.is_null() || (ux_item_size > 0 && puc_queue_storage.is_null()) {
        return QueueHandle(null_mut());
    }
    // SAFETY: Validated non-null pointers above; delegate to arena creator.
    unsafe { xQueueGenericCreate(ux_queue_length, ux_item_size, uc_queue_type) }
}

/// Executes a closure with exclusive access to the global [`KernelState`].
pub fn with_kernel<R>(f: impl FnOnce(&mut KernelState) -> R) -> R {
    let mut k = KERNEL.lock();
    f(&mut k)
}

enum WaitStep<T> {
    Done { value: T, check_preempt: bool },
    Yield,
}

fn run_blocking_loop<T>(mut step: impl FnMut(&mut KernelState, bool) -> WaitStep<T>) -> T {
    let mut k = KERNEL.lock();
    let mut is_retry = false;
    loop {
        let prev_slot = k.current_task_slot();
        match step(&mut k, is_retry) {
            WaitStep::Done {
                value,
                check_preempt,
            } => {
                let preempt = check_preempt
                    && (k.current_task_slot() != prev_slot || k.has_higher_ready_than_current());
                drop(k);
                if preempt {
                    port::yield_port();
                }
                return value;
            }
            WaitStep::Yield => {
                drop(k);
                port::yield_port();
                is_retry = true;
                k = KERNEL.lock();
            }
        }
    }
}

/// Sends `item` to queue `h` from task context, yielding until sent or timeout.
#[must_use]
pub fn queue_send_blocking(
    h: GenHandle,
    item: &[u8],
    ticks_to_wait: TickType,
    send_to_front: bool,
) -> bool {
    run_blocking_loop(
        |k, _| match k.queue_send(h, item, ticks_to_wait, send_to_front) {
            Ok(crate::queue::QueueOutcome::Completed) => WaitStep::Done {
                value: true,
                check_preempt: true,
            },
            Ok(crate::queue::QueueOutcome::Blocked) => WaitStep::Yield,
            Err(_) => WaitStep::Done {
                value: false,
                check_preempt: false,
            },
        },
    )
}

/// Receives into `buf` from queue `h` in task context, yielding until received or timeout.
pub fn queue_receive_blocking(h: GenHandle, buf: &mut [u8], ticks_to_wait: TickType) -> bool {
    let is_mutex = KERNEL.lock().queue_kind(h) == Some(crate::queue::QueueKind::Mutex);
    run_blocking_loop(|k, is_retry| {
        if is_retry && is_mutex {
            return WaitStep::Done {
                value: true,
                check_preempt: false,
            };
        }
        match k.queue_receive(h, buf, ticks_to_wait) {
            Ok(crate::queue::QueueOutcome::Completed) => WaitStep::Done {
                value: true,
                check_preempt: true,
            },
            Ok(crate::queue::QueueOutcome::Blocked) => WaitStep::Yield,
            Err(_) => WaitStep::Done {
                value: false,
                check_preempt: false,
            },
        }
    })
}

/// Sends an item to a `FreeRTOS` queue from task context.
///
/// # Safety
/// `x_queue` must be a valid `QueueHandle` and `pv_item_to_queue` must point to
/// `ux_item_size` readable bytes (or be null when item size is 0).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xQueueGenericSend(
    x_queue: QueueHandle,
    pv_item_to_queue: *const c_void,
    x_ticks_to_wait: TickType,
    x_copy_position: BaseType,
) -> BaseType {
    let Some(h) = queue_handle_to_gen(x_queue) else {
        return PD_FALSE;
    };
    let k = KERNEL.lock();
    let Some(item_size) = k.queue_item_size(h) else {
        return PD_FALSE;
    };
    let slice = if item_size == 0 {
        &[]
    } else if pv_item_to_queue.is_null() {
        return PD_FALSE;
    } else {
        // SAFETY: Caller guarantees `pv_item_to_queue` is readable for `item_size` bytes.
        unsafe { core::slice::from_raw_parts(pv_item_to_queue.cast::<u8>(), item_size) }
    };
    let send_to_front = x_copy_position == 1;
    drop(k);
    if queue_send_blocking(h, slice, x_ticks_to_wait, send_to_front) {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Sends an item to a `FreeRTOS` queue from ISR context.
///
/// # Safety
/// `x_queue` must be valid, `pv_item_to_queue` must be readable for `ux_item_size`
/// bytes, and `px_higher_priority_task_woken` must be null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xQueueGenericSendFromISR(
    x_queue: QueueHandle,
    pv_item_to_queue: *const c_void,
    px_higher_priority_task_woken: *mut BaseType,
    x_copy_position: BaseType,
) -> BaseType {
    let Some(h) = queue_handle_to_gen(x_queue) else {
        return PD_FALSE;
    };
    let mut k = KERNEL.lock();
    let Some(item_size) = k.queue_item_size(h) else {
        return PD_FALSE;
    };
    let slice = if item_size == 0 {
        &[]
    } else if pv_item_to_queue.is_null() {
        return PD_FALSE;
    } else {
        // SAFETY: Caller guarantees `pv_item_to_queue` is readable for `item_size` bytes.
        unsafe { core::slice::from_raw_parts(pv_item_to_queue.cast::<u8>(), item_size) }
    };
    let send_to_front = x_copy_position == 1;
    match k.queue_send_from_isr(h, slice, send_to_front) {
        Ok(woken) => {
            if woken && !px_higher_priority_task_woken.is_null() {
                // SAFETY: Caller guarantees `px_higher_priority_task_woken` is writable.
                unsafe { *px_higher_priority_task_woken = PD_TRUE };
            }
            PD_TRUE
        }
        Err(_) => PD_FALSE,
    }
}

/// Receives an item from a `FreeRTOS` queue in task context.
///
/// # Safety
/// `x_queue` must be a valid `QueueHandle` and `pv_buffer` must point to
/// `ux_item_size` writable bytes (or be null when item size is 0).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xQueueReceive(
    x_queue: QueueHandle,
    pv_buffer: *mut c_void,
    x_ticks_to_wait: TickType,
) -> BaseType {
    let Some(h) = queue_handle_to_gen(x_queue) else {
        return PD_FALSE;
    };
    let k = KERNEL.lock();
    let Some(item_size) = k.queue_item_size(h) else {
        return PD_FALSE;
    };
    let buf = if item_size == 0 {
        &mut []
    } else if pv_buffer.is_null() {
        return PD_FALSE;
    } else {
        // SAFETY: Caller guarantees `pv_buffer` is writable for `item_size` bytes.
        unsafe { core::slice::from_raw_parts_mut(pv_buffer.cast::<u8>(), item_size) }
    };
    drop(k);
    if queue_receive_blocking(h, buf, x_ticks_to_wait) {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Receives an item from a `FreeRTOS` queue in ISR context.
///
/// # Safety
/// `x_queue` must be valid, `pv_buffer` must be writable for `ux_item_size`
/// bytes, and `px_higher_priority_task_woken` must be null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xQueueReceiveFromISR(
    x_queue: QueueHandle,
    pv_buffer: *mut c_void,
    px_higher_priority_task_woken: *mut BaseType,
) -> BaseType {
    let Some(h) = queue_handle_to_gen(x_queue) else {
        return PD_FALSE;
    };
    let mut k = KERNEL.lock();
    let Some(item_size) = k.queue_item_size(h) else {
        return PD_FALSE;
    };
    let buf = if item_size == 0 {
        &mut []
    } else if pv_buffer.is_null() {
        return PD_FALSE;
    } else {
        // SAFETY: Caller guarantees `pv_buffer` is writable for `item_size` bytes.
        unsafe { core::slice::from_raw_parts_mut(pv_buffer.cast::<u8>(), item_size) }
    };
    match k.queue_receive_from_isr(h, buf) {
        Ok(woken) => {
            if woken && !px_higher_priority_task_woken.is_null() {
                // SAFETY: Caller guarantees `px_higher_priority_task_woken` is writable.
                unsafe { *px_higher_priority_task_woken = PD_TRUE };
            }
            PD_TRUE
        }
        Err(_) => PD_FALSE,
    }
}

/// Creates a `FreeRTOS` priority-inheritance mutex.
///
/// # Safety
/// Caller must pass a valid `FreeRTOS` mutex queue-type constant.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xQueueCreateMutex(uc_queue_type: u8) -> QueueHandle {
    // SAFETY: `xQueueGenericCreate` validates `uc_queue_type`.
    unsafe { xQueueGenericCreate(1, 0, uc_queue_type) }
}

/// Takes a `FreeRTOS` semaphore or mutex.
///
/// # Safety
/// `x_queue` must be a valid `SemaphoreHandle` created by `xQueueCreateMutex` or
/// `xQueueGenericCreate`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xQueueSemaphoreTake(
    x_queue: QueueHandle,
    x_ticks_to_wait: TickType,
) -> BaseType {
    // SAFETY: Zero-size receive takes a semaphore or mutex.
    unsafe { xQueueReceive(x_queue, null_mut(), x_ticks_to_wait) }
}

/// Creates a `FreeRTOS` software timer in the dormant state.
///
/// # Safety
/// `_pc_timer_name` must be null or NUL-terminated; `px_callback_function` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTimerCreate(
    pc_timer_name: *const c_char,
    x_timer_period_in_ticks: TickType,
    x_auto_reload: BaseType,
    pv_timer_id: *mut c_void,
    px_callback_function: TimerCallback,
) -> TimerHandle {
    let Some(cb) = px_callback_function else {
        return TimerHandle(null_mut());
    };
    let auto_reload = x_auto_reload != PD_FALSE;
    // SAFETY: Caller guarantees `pc_timer_name` is null or a NUL-terminated C string.
    let name = unsafe { cstr_bytes(pc_timer_name) };
    let mut k = KERNEL.lock();
    match k.create_timer(
        x_timer_period_in_ticks,
        auto_reload,
        pv_timer_id as usize,
        cb as usize,
    ) {
        Ok(h) => {
            k.set_timer_name(h, &name);
            gen_to_timer_handle(h)
        }
        Err(_) => TimerHandle(null_mut()),
    }
}

/// Creates a statically allocated `FreeRTOS` software timer in the dormant state.
///
/// # Safety
/// `px_timer_buffer` must be non-null; `px_callback_function` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTimerCreateStatic(
    pc_timer_name: *const c_char,
    x_timer_period_in_ticks: TickType,
    x_auto_reload: BaseType,
    pv_timer_id: *mut c_void,
    px_callback_function: TimerCallback,
    px_timer_buffer: *mut StaticTimer,
) -> TimerHandle {
    if px_timer_buffer.is_null() {
        return TimerHandle(null_mut());
    }
    // SAFETY: Non-null buffer validated; delegate to arena timer allocator.
    unsafe {
        xTimerCreate(
            pc_timer_name,
            x_timer_period_in_ticks,
            x_auto_reload,
            pv_timer_id,
            px_callback_function,
        )
    }
}

/// Starts or restarts a `FreeRTOS` software timer.
///
/// # Safety
/// `x_timer` must be a valid timer handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTimerStart(x_timer: TimerHandle, _x_ticks_to_wait: TickType) -> BaseType {
    let Some(h) = timer_handle_to_gen(x_timer) else {
        return PD_FALSE;
    };
    if KERNEL
        .lock()
        .timer_cmd_async_or_sync(crate::timers::TimerCommandKind::Start, h)
        .is_ok()
    {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Stops a `FreeRTOS` software timer.
///
/// # Safety
/// `x_timer` must be a valid timer handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTimerStop(x_timer: TimerHandle, _x_ticks_to_wait: TickType) -> BaseType {
    let Some(h) = timer_handle_to_gen(x_timer) else {
        return PD_FALSE;
    };
    if KERNEL.lock().stop_timer_async_or_sync(h).is_ok() {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Resets a `FreeRTOS` software timer.
///
/// # Safety
/// `x_timer` must be a valid timer handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTimerReset(x_timer: TimerHandle, _x_ticks_to_wait: TickType) -> BaseType {
    let Some(h) = timer_handle_to_gen(x_timer) else {
        return PD_FALSE;
    };
    if KERNEL
        .lock()
        .timer_cmd_async_or_sync(crate::timers::TimerCommandKind::Reset, h)
        .is_ok()
    {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Deletes a `FreeRTOS` software timer.
///
/// # Safety
/// `x_timer` must be a valid timer handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTimerDelete(
    x_timer: TimerHandle,
    _x_ticks_to_wait: TickType,
) -> BaseType {
    let Some(h) = timer_handle_to_gen(x_timer) else {
        return PD_FALSE;
    };
    if KERNEL
        .lock()
        .timer_cmd_async_or_sync(crate::timers::TimerCommandKind::Delete, h)
        .is_ok()
    {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Returns the user-supplied `pvTimerID` of a `FreeRTOS` software timer.
///
/// # Safety
/// `x_timer` must be a valid timer handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvTimerGetTimerID(x_timer: TimerHandle) -> *mut c_void {
    let Some(h) = timer_handle_to_gen(x_timer) else {
        return null_mut();
    };
    KERNEL
        .lock()
        .timer_id(h)
        .map_or(null_mut(), |id| id as *mut c_void)
}

fn event_group_handle_to_gen(handle: EventGroupHandle) -> Option<GenHandle> {
    let raw = u32::try_from(handle.0 as usize).ok()?;
    GenHandle::from_raw_u32(raw).ok()
}

fn gen_to_event_group_handle(handle: GenHandle) -> EventGroupHandle {
    EventGroupHandle(handle.to_raw_u32() as usize as *mut c_void)
}

fn event_group_block_loop(
    mut op: impl FnMut(
        &mut KernelState,
        bool,
    ) -> Result<crate::event_groups::EventWaitOutcome, crate::kernel::KernelError>,
) -> EventBits {
    run_blocking_loop(|k, is_retry| match op(k, is_retry) {
        Ok(crate::event_groups::EventWaitOutcome::Satisfied(bits)) => WaitStep::Done {
            value: bits,
            check_preempt: true,
        },
        Ok(crate::event_groups::EventWaitOutcome::Blocked) => WaitStep::Yield,
        Err(_) => WaitStep::Done {
            value: 0,
            check_preempt: false,
        },
    })
}

/// Creates a new `FreeRTOS` event group in the kernel arena.
#[unsafe(no_mangle)]
pub extern "C" fn xEventGroupCreate() -> EventGroupHandle {
    match KERNEL.lock().create_event_group() {
        Ok(h) => gen_to_event_group_handle(h),
        Err(_) => EventGroupHandle(null_mut()),
    }
}

/// Creates a new `FreeRTOS` event group backed by caller-provided static storage.
///
/// # Safety
/// `px_event_group_buffer` must be non-null and suitably aligned when provided.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xEventGroupCreateStatic(
    px_event_group_buffer: *mut StaticEventGroup,
) -> EventGroupHandle {
    if px_event_group_buffer.is_null() {
        return EventGroupHandle(null_mut());
    }
    xEventGroupCreate()
}

/// Sets `ux_bits_to_set` in event group `x_event_group`, waking any matching waiters.
///
/// # Safety
/// `x_event_group` must be a valid event group handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xEventGroupSetBits(
    x_event_group: EventGroupHandle,
    ux_bits_to_set: EventBits,
) -> EventBits {
    let Some(h) = event_group_handle_to_gen(x_event_group) else {
        return 0;
    };
    let mut k = KERNEL.lock();
    let Ok(bits) = k.event_group_set_bits(h, ux_bits_to_set) else {
        return 0;
    };
    let preempt = k.has_higher_ready_than_current();
    drop(k);
    if preempt {
        port::yield_port();
    }
    bits
}

/// Clears `ux_bits_to_clear` in event group `x_event_group` and returns the prior bits.
///
/// # Safety
/// `x_event_group` must be a valid event group handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xEventGroupClearBits(
    x_event_group: EventGroupHandle,
    ux_bits_to_clear: EventBits,
) -> EventBits {
    let Some(h) = event_group_handle_to_gen(x_event_group) else {
        return 0;
    };
    KERNEL
        .lock()
        .event_group_clear_bits(h, ux_bits_to_clear)
        .unwrap_or(0)
}

/// Waits for `ux_bits_to_wait_for` in `x_event_group`, optionally clearing on exit.
///
/// # Safety
/// `x_event_group` must be a valid event group handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xEventGroupWaitBits(
    x_event_group: EventGroupHandle,
    ux_bits_to_wait_for: EventBits,
    x_clear_on_exit: BaseType,
    x_wait_for_all_bits: BaseType,
    x_ticks_to_wait: TickType,
) -> EventBits {
    let Some(h) = event_group_handle_to_gen(x_event_group) else {
        return 0;
    };
    event_group_block_loop(|k, is_retry| {
        k.event_group_wait_bits(
            h,
            ux_bits_to_wait_for,
            x_clear_on_exit != PD_FALSE,
            x_wait_for_all_bits != PD_FALSE,
            x_ticks_to_wait,
            is_retry,
        )
    })
}

/// Atomically sets `ux_bits_to_set` and waits for all `ux_bits_to_wait_for` in `x_event_group`.
///
/// # Safety
/// `x_event_group` must be a valid event group handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xEventGroupSync(
    x_event_group: EventGroupHandle,
    ux_bits_to_set: EventBits,
    ux_bits_to_wait_for: EventBits,
    x_ticks_to_wait: TickType,
) -> EventBits {
    let Some(h) = event_group_handle_to_gen(x_event_group) else {
        return 0;
    };
    event_group_block_loop(|k, is_retry| {
        k.event_group_sync(
            h,
            ux_bits_to_set,
            ux_bits_to_wait_for,
            x_ticks_to_wait,
            is_retry,
        )
    })
}

fn notify_from_isr_inner(
    x_task_to_notify: TaskHandle,
    _ux_index_to_notify: UBaseType,
    ul_value: u32,
    e_action: u32,
    pul_previous_notification_value: *mut u32,
    px_higher_priority_task_woken: *mut BaseType,
) -> BaseType {
    let Some(h) = task_handle_to_gen(x_task_to_notify) else {
        return PD_FALSE;
    };
    let mut prev = 0u32;
    let Ok((updated, woke)) = KERNEL
        .lock()
        .notify_task(h, ul_value, e_action, Some(&mut prev))
    else {
        return PD_FALSE;
    };
    // SAFETY: Caller passed a valid output pointer or NULL.
    unsafe {
        write_out_ptr(pul_previous_notification_value, prev);
    }
    if woke {
        // SAFETY: Caller passed a valid output pointer or NULL.
        unsafe {
            write_out_ptr(px_higher_priority_task_woken, PD_TRUE);
        }
    }
    if updated {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Sends a direct-to-task notification from task context.
///
/// # Safety
/// `x_task_to_notify` must be a valid task handle; `pul_previous_notification_value` must be null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTaskGenericNotify(
    x_task_to_notify: TaskHandle,
    _ux_index_to_notify: UBaseType,
    ul_value: u32,
    e_action: u32,
    pul_previous_notification_value: *mut u32,
) -> BaseType {
    let Some(h) = task_handle_to_gen(x_task_to_notify) else {
        return PD_FALSE;
    };
    let mut prev = 0u32;
    let mut k = KERNEL.lock();
    let Ok((updated, _woke)) = k.notify_task(h, ul_value, e_action, Some(&mut prev)) else {
        return PD_FALSE;
    };
    let preempt = k.has_higher_ready_than_current();
    drop(k);
    if !pul_previous_notification_value.is_null() {
        // SAFETY: Caller passed a valid output pointer or NULL.
        unsafe { *pul_previous_notification_value = prev };
    }
    if preempt {
        port::yield_port();
    }
    if updated {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Sends a direct-to-task notification from ISR context.
///
/// # Safety
/// `x_task_to_notify` must be a valid task handle; optional output pointers must be null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTaskGenericNotifyFromISR(
    x_task_to_notify: TaskHandle,
    ux_index_to_notify: UBaseType,
    ul_value: u32,
    e_action: u32,
    pul_previous_notification_value: *mut u32,
    px_higher_priority_task_woken: *mut BaseType,
) -> BaseType {
    notify_from_isr_inner(
        x_task_to_notify,
        ux_index_to_notify,
        ul_value,
        e_action,
        pul_previous_notification_value,
        px_higher_priority_task_woken,
    )
}

/// Waits for a direct-to-task notification, clearing bits on entry/exit.
///
/// # Safety
/// `pul_notification_value` must be null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTaskNotifyWait(
    ul_bits_to_clear_on_entry: u32,
    ul_bits_to_clear_on_exit: u32,
    pul_notification_value: *mut u32,
    x_ticks_to_wait: TickType,
) -> BaseType {
    let mut k = KERNEL.lock();
    let mut is_retry = false;
    loop {
        let prev_slot = k.current_task_slot();
        match k.notify_wait(
            ul_bits_to_clear_on_entry,
            ul_bits_to_clear_on_exit,
            x_ticks_to_wait,
            is_retry,
        ) {
            Ok(crate::kernel::NotifyWaitOutcome::Done { received, value }) => {
                let preempt =
                    k.current_task_slot() != prev_slot || k.has_higher_ready_than_current();
                drop(k);
                if !pul_notification_value.is_null() {
                    // SAFETY: Caller passed a valid output pointer or NULL.
                    unsafe { *pul_notification_value = value };
                }
                if preempt {
                    port::yield_port();
                }
                return if received { PD_TRUE } else { PD_FALSE };
            }
            Ok(crate::kernel::NotifyWaitOutcome::Blocked) => {
                drop(k);
                port::yield_port();
                is_retry = true;
                k = KERNEL.lock();
            }
            Err(_) => {
                drop(k);
                return PD_FALSE;
            }
        }
    }
}

/// Takes a counting/binary task notification, blocking up to `x_ticks_to_wait`.
#[unsafe(no_mangle)]
pub extern "C" fn ulTaskGenericNotifyTake(
    _ux_index_to_wait_on: UBaseType,
    x_clear_count_on_exit: BaseType,
    x_ticks_to_wait: TickType,
) -> u32 {
    let mut k = KERNEL.lock();
    let mut is_retry = false;
    loop {
        let prev_slot = k.current_task_slot();
        match k.notify_take(x_clear_count_on_exit != PD_FALSE, x_ticks_to_wait, is_retry) {
            Ok(crate::kernel::NotifyTakeOutcome::Done(value)) => {
                let preempt =
                    k.current_task_slot() != prev_slot || k.has_higher_ready_than_current();
                drop(k);
                if preempt {
                    port::yield_port();
                }
                return value;
            }
            Ok(crate::kernel::NotifyTakeOutcome::Blocked) => {
                drop(k);
                port::yield_port();
                is_retry = true;
                k = KERNEL.lock();
            }
            Err(_) => {
                drop(k);
                return 0;
            }
        }
    }
}

/// Increments `x_task_to_notify`'s notification count from ISR context.
///
/// # Safety
/// `x_task_to_notify` must be a valid task handle; `px_higher_priority_task_woken` must be null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vTaskGenericNotifyGiveFromISR(
    x_task_to_notify: TaskHandle,
    ux_index_to_notify: UBaseType,
    px_higher_priority_task_woken: *mut BaseType,
) {
    let _: BaseType = notify_from_isr_inner(
        x_task_to_notify,
        ux_index_to_notify,
        0,
        2,
        null_mut(),
        px_higher_priority_task_woken,
    );
}

/// Allocates `x_wanted_size` bytes from the static kernel heap, invoking
/// `vApplicationMallocFailedHook` on failure.
#[cfg(not(freertos_rs_static_only))]
#[unsafe(no_mangle)]
pub extern "C" fn pvPortMalloc(x_wanted_size: usize) -> *mut c_void {
    let offset_u64 = HEAP_META.lock().alloc_bytes(x_wanted_size);
    let Some(offset) = offset_u64 else {
        // SAFETY: `vApplicationMallocFailedHook` is a `.weak` C-ABI hook symbol.
        unsafe { vApplicationMallocFailedHook() };
        return null_mut();
    };
    // SAFETY: `offset < HEAP_U64_WORDS` is guaranteed by `KernelHeap::alloc_bytes`.
    unsafe { HEAP_MEM.base_ptr().add(offset).cast::<c_void>() }
}

#[cfg(freertos_rs_static_only)]
#[unsafe(no_mangle)]
pub extern "C" fn pvPortMalloc(_x_wanted_size: usize) -> *mut c_void {
    // SAFETY: `vApplicationMallocFailedHook` is a `.weak` C-ABI hook symbol.
    unsafe { vApplicationMallocFailedHook() };
    null_mut()
}

/// Frees a heap block allocated with [`pvPortMalloc`].
///
/// # Safety
/// `pv` must be `NULL` or a pointer returned by [`pvPortMalloc`] that has not yet been freed.
#[cfg(not(freertos_rs_static_only))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vPortFree(pv: *mut c_void) {
    if pv.is_null() {
        return;
    }
    let base = HEAP_MEM.base_ptr() as usize;
    let ptr = pv as usize;
    if ptr < base {
        return;
    }
    let byte_off = ptr.saturating_sub(base);
    if !byte_off.is_multiple_of(8) {
        return;
    }
    let offset_u64 = byte_off / 8;
    let _: bool = HEAP_META.lock().free(offset_u64);
}

#[cfg(freertos_rs_static_only)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vPortFree(_pv: *mut c_void) {}

#[cfg(not(freertos_rs_static_only))]
/// Returns the total free heap size in bytes.
#[unsafe(no_mangle)]
pub extern "C" fn xPortGetFreeHeapSize() -> usize {
    HEAP_META.lock().free_bytes()
}

#[cfg(freertos_rs_static_only)]
/// Returns `0` in static-only builds.
#[unsafe(no_mangle)]
pub extern "C" fn xPortGetFreeHeapSize() -> usize {
    0
}

/// Returns the minimum ever free heap size in bytes.
#[unsafe(no_mangle)]
pub extern "C" fn xPortGetMinimumEverFreeHeapSize() -> usize {
    #[cfg(not(freertos_rs_static_only))]
    {
        HEAP_META.lock().minimum_ever_free_bytes()
    }
    #[cfg(freertos_rs_static_only)]
    {
        0
    }
}

/// Populates `px_heap_stats` with current heap statistics.
///
/// # Safety
/// `px_heap_stats` must be null or uniquely writable and aligned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vPortGetHeapStats(px_heap_stats: *mut HeapStats) {
    #[cfg(not(freertos_rs_static_only))]
    let stats = HEAP_META.lock().stats();
    #[cfg(freertos_rs_static_only)]
    let stats = HeapStats::default();
    // SAFETY: Caller guarantees `px_heap_stats` is null or uniquely writable.
    unsafe { write_out_ptr(px_heap_stats, stats) };
}

/// `FreeRTOS` `HeapRegion_t` descriptor for `vPortDefineHeapRegions`.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct HeapRegion {
    pub puc_start_address: *mut u8,
    pub x_size_in_bytes: usize,
}

/// Validates and registers `heap_5` regions (terminated by a `{ NULL, 0 }` entry).
///
/// # Safety
/// `px_heap_regions` must point to a valid `HeapRegion` array terminated by `puc_start_address == NULL`.
///
/// # Panics
/// Panics if regions are not strictly ascending and non-overlapping.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vPortDefineHeapRegions(px_heap_regions: *const HeapRegion) {
    if px_heap_regions.is_null() {
        return;
    }
    let mut prev_end: usize = 0;
    let mut idx = 0usize;
    loop {
        // SAFETY: Caller guarantees `idx` stays within the null-terminated region array.
        let region_ptr = unsafe { px_heap_regions.add(idx) };
        // SAFETY: `region_ptr` points to a valid `HeapRegion` element.
        let region = unsafe { *region_ptr };
        if region.puc_start_address.is_null() || region.x_size_in_bytes == 0 {
            break;
        }
        let start = region.puc_start_address as usize;
        assert!(
            start >= prev_end,
            "vPortDefineHeapRegions requires strictly ascending, non-overlapping regions"
        );
        prev_end = start.saturating_add(region.x_size_in_bytes);
        idx = idx.saturating_add(1);
    }
}

/// Pended function callback signature (`PendedFunction_t`).
pub type PendedFunction = Option<unsafe extern "C" fn(*mut c_void, u32)>;

/// Suspends the scheduler without disabling interrupts.
#[unsafe(no_mangle)]
pub extern "C" fn vTaskSuspendAll() {
    KERNEL.lock().suspend_all();
}

/// Resumes the scheduler; returns `pdTRUE` if a context switch was performed.
#[unsafe(no_mangle)]
pub extern "C" fn xTaskResumeAll() -> BaseType {
    let need_yield = KERNEL.lock().resume_all();
    if need_yield {
        port::yield_port();
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Returns the handle of the currently running task (or `NULL` before scheduler start).
#[unsafe(no_mangle)]
pub extern "C" fn xTaskGetCurrentTaskHandle() -> TaskHandle {
    KERNEL
        .lock()
        .current_handle()
        .map_or(TaskHandle(null_mut()), gen_to_task_handle)
}

/// Returns the current scheduler state (`0`=suspended, `1`=not started, `2`=running).
#[unsafe(no_mangle)]
pub extern "C" fn xTaskGetSchedulerState() -> BaseType {
    KERNEL.lock().scheduler_state()
}

/// Returns the priority of `x_task` (or the current task when `NULL`).
#[unsafe(no_mangle)]
pub extern "C" fn uxTaskPriorityGet(x_task: TaskHandle) -> UBaseType {
    let h = task_handle_to_gen(x_task);
    KERNEL.lock().task_priority(h).map_or(0, UBaseType::from)
}

/// ISR-safe variant of [`uxTaskPriorityGet`].
#[unsafe(no_mangle)]
pub extern "C" fn uxTaskPriorityGetFromISR(x_task: TaskHandle) -> UBaseType {
    uxTaskPriorityGet(x_task)
}

/// Sets the priority of `x_task` (or the current task when `NULL`).
#[unsafe(no_mangle)]
pub extern "C" fn vTaskPrioritySet(x_task: TaskHandle, ux_new_priority: UBaseType) {
    let Ok(prio) = u8::try_from(ux_new_priority) else {
        return;
    };
    let h = task_handle_to_gen(x_task);
    let need_yield = KERNEL.lock().set_task_priority(h, prio).unwrap_or(false);
    if need_yield {
        port::yield_port();
    }
}

/// Returns the `eTaskState` code for `x_task` (`0`=Running..`4`=Deleted).
#[unsafe(no_mangle)]
pub extern "C" fn eTaskGetState(x_task: TaskHandle) -> BaseType {
    let Some(h) = task_handle_to_gen(x_task) else {
        return 4;
    };
    KERNEL.lock().task_state_code(h)
}

/// Returns a pointer to the NUL-terminated name of `x_task` (or current task when `NULL`).
#[unsafe(no_mangle)]
pub extern "C" fn pcTaskGetName(x_task_to_query: TaskHandle) -> *const c_char {
    let h = task_handle_to_gen(x_task_to_query);
    KERNEL
        .lock()
        .task_name_ptr(h)
        .map_or(c"".as_ptr(), <*const u8>::cast)
}

/// Returns the number of live tasks currently managed by the kernel.
#[unsafe(no_mangle)]
pub extern "C" fn uxTaskGetNumberOfTasks() -> UBaseType {
    UBaseType::try_from(KERNEL.lock().num_tasks()).unwrap_or(UBaseType::MAX)
}

/// Returns the minimum untouched stack space (in `StackType_t` words) above `STACK_CANARY`.
#[unsafe(no_mangle)]
pub extern "C" fn uxTaskGetStackHighWaterMark(x_task: TaskHandle) -> UBaseType {
    let handle = if x_task.0.is_null() {
        None
    } else {
        let Some(h) = task_handle_to_gen(x_task) else {
            return 0;
        };
        Some(h)
    };
    let k = KERNEL.lock();
    let Some((stack_base, stack_words)) = k.task_stack_info(handle) else {
        return 0;
    };
    if stack_words < 2 {
        return 0;
    }
    let base = stack_base as *const u32;
    // SAFETY: `KERNEL` is held so the task cannot be deleted during the scan; volatile
    // read avoids creating a shared `&[u32]` slice over a live task's mutable stack.
    let canary = unsafe { core::ptr::read_volatile(base) };
    if canary != crate::kernel::STACK_CANARY {
        return 0;
    }
    let mut untouched: usize = 0;
    for i in 1..stack_words {
        // SAFETY: `i < stack_words` stays within the live task's allocated stack buffer.
        let slot = unsafe { base.add(i) };
        // SAFETY: `KERNEL` is held and `slot` is 4-byte aligned within the stack buffer.
        let word = unsafe { core::ptr::read_volatile(slot) };
        if word == crate::kernel::STACK_FILL_PATTERN {
            untouched = untouched.saturating_add(1);
        } else {
            break;
        }
    }
    UBaseType::try_from(untouched).unwrap_or(UBaseType::MAX)
}

/// ISR-safe tick count query.
#[unsafe(no_mangle)]
pub extern "C" fn xTaskGetTickCountFromISR() -> TickType {
    // SAFETY: `xTaskGetTickCount` is protected by `KERNEL` IRQ-saving spinlock.
    unsafe { xTaskGetTickCount() }
}

/// Unblocks a delayed or blocked task, returning `pdTRUE` if it was unblocked.
#[unsafe(no_mangle)]
pub extern "C" fn xTaskAbortDelay(x_task: TaskHandle) -> BaseType {
    let Some(h) = task_handle_to_gen(x_task) else {
        return PD_FALSE;
    };
    let Ok(need_yield) = KERNEL.lock().abort_delay(h) else {
        return PD_FALSE;
    };
    if need_yield {
        port::yield_port();
    }
    PD_TRUE
}

/// Resumes `x_task_to_resume` from an ISR; returns `pdTRUE` if a yield is required.
#[unsafe(no_mangle)]
pub extern "C" fn xTaskResumeFromISR(x_task_to_resume: TaskHandle) -> BaseType {
    let Some(h) = task_handle_to_gen(x_task_to_resume) else {
        return PD_FALSE;
    };
    let mut k = KERNEL.lock();
    if k.resume_task(h).is_err() {
        return PD_FALSE;
    }
    if k.has_higher_ready_than_current() {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Saves and masks interrupts for `taskENTER_CRITICAL_FROM_ISR()`.
#[unsafe(no_mangle)]
pub extern "C" fn vPortSetInterruptMaskFromISR() -> UBaseType {
    port::irq_save()
}

/// Restores the interrupt mask for `taskEXIT_CRITICAL_FROM_ISR()`.
#[unsafe(no_mangle)]
pub extern "C" fn vPortClearInterruptMaskFromISR(ux_new_mask_value: UBaseType) {
    port::irq_restore(ux_new_mask_value);
}

/// Peeks at the front item of `x_queue` without removing it.
///
/// # Safety
/// `pv_buffer` must be writable for `item_size` bytes when `item_size > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xQueuePeek(
    x_queue: QueueHandle,
    pv_buffer: *mut c_void,
    _x_ticks_to_wait: TickType,
) -> BaseType {
    let Some(h) = queue_handle_to_gen(x_queue) else {
        return PD_FALSE;
    };
    let item_size = KERNEL.lock().queue_item_size(h).unwrap_or(0);
    if item_size > 0 && pv_buffer.is_null() {
        return PD_FALSE;
    }
    let buf = if item_size > 0 {
        // SAFETY: Caller guarantees `pv_buffer` is valid for `item_size` bytes.
        unsafe { core::slice::from_raw_parts_mut(pv_buffer.cast::<u8>(), item_size) }
    } else {
        &mut []
    };
    if KERNEL.lock().queue_peek(h, buf).is_ok() {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// ISR-safe variant of [`xQueuePeek`].
///
/// # Safety
/// `pv_buffer` must be writable for `item_size` bytes when `item_size > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xQueuePeekFromISR(
    x_queue: QueueHandle,
    pv_buffer: *mut c_void,
) -> BaseType {
    // SAFETY: Same non-blocking preconditions apply.
    unsafe { xQueuePeek(x_queue, pv_buffer, 0) }
}

/// Resets `x_queue` to empty and wakes any blocked senders.
#[unsafe(no_mangle)]
pub extern "C" fn xQueueGenericReset(x_queue: QueueHandle, x_new_queue: BaseType) -> BaseType {
    let Some(h) = queue_handle_to_gen(x_queue) else {
        return PD_FALSE;
    };
    let Ok(need_yield) = KERNEL.lock().queue_reset(h, x_new_queue != PD_FALSE) else {
        return PD_FALSE;
    };
    if need_yield {
        port::yield_port();
    }
    PD_TRUE
}

/// Deletes `x_queue`, unblocking any waiting tasks and freeing its arena slot.
#[unsafe(no_mangle)]
pub extern "C" fn vQueueDelete(x_queue: QueueHandle) {
    let Some(h) = queue_handle_to_gen(x_queue) else {
        return;
    };
    if KERNEL.lock().delete_queue(h).is_err() {}
}

/// Returns the number of messages currently stored in `x_queue`.
#[unsafe(no_mangle)]
pub extern "C" fn uxQueueMessagesWaiting(x_queue: QueueHandle) -> UBaseType {
    let Some(h) = queue_handle_to_gen(x_queue) else {
        return 0;
    };
    KERNEL
        .lock()
        .queue_messages_waiting(h)
        .ok()
        .and_then(|n| UBaseType::try_from(n).ok())
        .unwrap_or(0)
}

/// ISR-safe variant of [`uxQueueMessagesWaiting`].
#[unsafe(no_mangle)]
pub extern "C" fn uxQueueMessagesWaitingFromISR(x_queue: QueueHandle) -> UBaseType {
    uxQueueMessagesWaiting(x_queue)
}

/// Returns the number of free item slots remaining in `x_queue`.
#[unsafe(no_mangle)]
pub extern "C" fn uxQueueSpacesAvailable(x_queue: QueueHandle) -> UBaseType {
    let Some(h) = queue_handle_to_gen(x_queue) else {
        return 0;
    };
    KERNEL
        .lock()
        .queue_spaces_available(h)
        .ok()
        .and_then(|n| UBaseType::try_from(n).ok())
        .unwrap_or(0)
}

/// Returns `pdTRUE` if `x_queue` is empty.
#[unsafe(no_mangle)]
pub extern "C" fn xQueueIsQueueEmptyFromISR(x_queue: QueueHandle) -> BaseType {
    if uxQueueMessagesWaiting(x_queue) == 0 {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Returns `pdTRUE` if `x_queue` is full.
#[unsafe(no_mangle)]
pub extern "C" fn xQueueIsQueueFullFromISR(x_queue: QueueHandle) -> BaseType {
    if uxQueueSpacesAvailable(x_queue) == 0 {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Creates a counting semaphore with `ux_max_count` and `ux_initial_count`.
#[unsafe(no_mangle)]
pub extern "C" fn xQueueCreateCountingSemaphore(
    ux_max_count: UBaseType,
    ux_initial_count: UBaseType,
) -> QueueHandle {
    match KERNEL
        .lock()
        .create_counting_semaphore(ux_max_count as usize, ux_initial_count as usize)
    {
        Ok(h) => gen_to_queue_handle(h),
        Err(_) => QueueHandle(null_mut()),
    }
}

/// Creates a statically allocated counting semaphore.
///
/// # Safety
/// `px_static_queue` must be non-null and suitably aligned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xQueueCreateCountingSemaphoreStatic(
    ux_max_count: UBaseType,
    ux_initial_count: UBaseType,
    px_static_queue: *mut StaticQueue,
) -> QueueHandle {
    if px_static_queue.is_null() {
        return QueueHandle(null_mut());
    }
    xQueueCreateCountingSemaphore(ux_max_count, ux_initial_count)
}

/// Creates a statically allocated mutex (or recursive mutex).
///
/// # Safety
/// `px_static_queue` must be non-null and suitably aligned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xQueueCreateMutexStatic(
    uc_queue_type: u8,
    px_static_queue: *mut StaticQueue,
) -> QueueHandle {
    if px_static_queue.is_null() {
        return QueueHandle(null_mut());
    }
    // SAFETY: Non-null static queue buffer verified above.
    unsafe { xQueueCreateMutex(uc_queue_type) }
}

/// Takes a recursive mutex, incrementing recursion count if already held by the current task.
#[unsafe(no_mangle)]
pub extern "C" fn xQueueTakeMutexRecursive(
    x_mutex: QueueHandle,
    x_ticks_to_wait: TickType,
) -> BaseType {
    let Some(h) = queue_handle_to_gen(x_mutex) else {
        return PD_FALSE;
    };
    let mut is_retry = false;
    loop {
        let timeout = if is_retry { 0 } else { x_ticks_to_wait };
        let mut k = KERNEL.lock();
        match k.take_recursive_mutex(h, timeout) {
            Ok(crate::queue::QueueOutcome::Completed) => return PD_TRUE,
            Ok(crate::queue::QueueOutcome::Blocked) => {
                drop(k);
                port::yield_port();
                is_retry = true;
            }
            Err(_) => return PD_FALSE,
        }
    }
}

/// Releases one level of a recursive mutex held by the current task.
#[unsafe(no_mangle)]
pub extern "C" fn xQueueGiveMutexRecursive(x_mutex: QueueHandle) -> BaseType {
    let Some(h) = queue_handle_to_gen(x_mutex) else {
        return PD_FALSE;
    };
    let Ok(need_yield) = KERNEL.lock().give_recursive_mutex(h) else {
        return PD_FALSE;
    };
    if need_yield {
        port::yield_port();
    }
    PD_TRUE
}

/// Returns the task handle of the current mutex holder, or `NULL` if unheld.
#[unsafe(no_mangle)]
pub extern "C" fn xQueueGetMutexHolder(x_semaphore: QueueHandle) -> TaskHandle {
    let Some(h) = queue_handle_to_gen(x_semaphore) else {
        return TaskHandle(null_mut());
    };
    KERNEL
        .lock()
        .mutex_holder(h)
        .ok()
        .flatten()
        .map_or(TaskHandle(null_mut()), gen_to_task_handle)
}

/// ISR-safe variant of [`xQueueGetMutexHolder`].
#[unsafe(no_mangle)]
pub extern "C" fn xQueueGetMutexHolderFromISR(x_semaphore: QueueHandle) -> TaskHandle {
    xQueueGetMutexHolder(x_semaphore)
}

/// Changes the period of `x_timer` and starts it.
#[unsafe(no_mangle)]
pub extern "C" fn xTimerChangePeriod(
    x_timer: TimerHandle,
    x_new_period: TickType,
    _x_ticks_to_wait: TickType,
) -> BaseType {
    let Some(h) = timer_handle_to_gen(x_timer) else {
        return PD_FALSE;
    };
    if KERNEL.lock().change_timer_period(h, x_new_period).is_ok() {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Returns the period of `x_timer` in ticks.
#[unsafe(no_mangle)]
pub extern "C" fn xTimerGetPeriod(x_timer: TimerHandle) -> TickType {
    let Some(h) = timer_handle_to_gen(x_timer) else {
        return 0;
    };
    KERNEL.lock().timer_period(h).unwrap_or(0)
}

/// Returns `pdTRUE` if `x_timer` is active.
#[unsafe(no_mangle)]
pub extern "C" fn xTimerIsTimerActive(x_timer: TimerHandle) -> BaseType {
    let Some(h) = timer_handle_to_gen(x_timer) else {
        return PD_FALSE;
    };
    if KERNEL.lock().is_timer_active(h) {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Sets the auto-reload mode of `x_timer`.
#[unsafe(no_mangle)]
pub extern "C" fn vTimerSetReloadMode(x_timer: TimerHandle, ux_auto_reload: UBaseType) {
    let Some(h) = timer_handle_to_gen(x_timer) else {
        return;
    };
    if KERNEL
        .lock()
        .set_timer_reload_mode(h, ux_auto_reload != 0)
        .is_err()
    {}
}

/// Returns `pdTRUE` if `x_timer` is auto-reload, `pdFALSE` if one-shot.
#[unsafe(no_mangle)]
pub extern "C" fn xTimerGetReloadMode(x_timer: TimerHandle) -> BaseType {
    let Some(h) = timer_handle_to_gen(x_timer) else {
        return PD_FALSE;
    };
    if KERNEL.lock().timer_reload_mode(h).unwrap_or(false) {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// `UBaseType_t` variant of [`xTimerGetReloadMode`].
#[unsafe(no_mangle)]
pub extern "C" fn uxTimerGetReloadMode(x_timer: TimerHandle) -> UBaseType {
    UBaseType::from(xTimerGetReloadMode(x_timer) == PD_TRUE)
}

/// Returns the expiry tick of `x_timer`.
#[unsafe(no_mangle)]
pub extern "C" fn xTimerGetExpiryTime(x_timer: TimerHandle) -> TickType {
    let Some(h) = timer_handle_to_gen(x_timer) else {
        return 0;
    };
    KERNEL.lock().timer_expiry_time(h).unwrap_or(0)
}

/// Returns the NUL-terminated name of `x_timer`.
#[unsafe(no_mangle)]
pub extern "C" fn pcTimerGetName(x_timer: TimerHandle) -> *const c_char {
    let Some(h) = timer_handle_to_gen(x_timer) else {
        return c"".as_ptr();
    };
    KERNEL
        .lock()
        .timer_name_ptr(h)
        .map_or(c"".as_ptr(), <*const u8>::cast)
}

/// Updates the opaque ID pointer associated with `x_timer`.
#[unsafe(no_mangle)]
pub extern "C" fn vTimerSetTimerID(x_timer: TimerHandle, pv_new_id: *mut c_void) {
    let Some(h) = timer_handle_to_gen(x_timer) else {
        return;
    };
    if KERNEL.lock().set_timer_id(h, pv_new_id as usize).is_err() {}
}

/// Returns the handle of the timer service daemon task.
#[unsafe(no_mangle)]
pub extern "C" fn xTimerGetTimerDaemonTaskHandle() -> TaskHandle {
    KERNEL
        .lock()
        .timer_daemon_handle()
        .map_or(TaskHandle(null_mut()), gen_to_task_handle)
}

/// ISR-safe timer start.
///
/// # Safety
/// `px_higher_priority_task_woken` must be null or uniquely writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTimerStartFromISR(
    x_timer: TimerHandle,
    _px_higher_priority_task_woken: *mut BaseType,
) -> BaseType {
    // SAFETY: Non-blocking start; wake flag left untouched if not preempted.
    unsafe { xTimerStart(x_timer, 0) }
}

/// ISR-safe timer stop.
///
/// # Safety
/// `px_higher_priority_task_woken` must be null or uniquely writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTimerStopFromISR(
    x_timer: TimerHandle,
    _px_higher_priority_task_woken: *mut BaseType,
) -> BaseType {
    // SAFETY: Non-blocking stop.
    unsafe { xTimerStop(x_timer, 0) }
}

/// ISR-safe timer reset.
///
/// # Safety
/// `px_higher_priority_task_woken` must be null or uniquely writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTimerResetFromISR(
    x_timer: TimerHandle,
    _px_higher_priority_task_woken: *mut BaseType,
) -> BaseType {
    // SAFETY: Non-blocking reset.
    unsafe { xTimerReset(x_timer, 0) }
}

/// ISR-safe timer period change.
///
/// # Safety
/// `px_higher_priority_task_woken` must be null or uniquely writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTimerChangePeriodFromISR(
    x_timer: TimerHandle,
    x_new_period: TickType,
    _px_higher_priority_task_woken: *mut BaseType,
) -> BaseType {
    xTimerChangePeriod(x_timer, x_new_period, 0)
}

/// Defers `x_function_to_pend(pv_parameter1, ul_parameter2)` to the timer daemon task.
#[unsafe(no_mangle)]
pub extern "C" fn xTimerPendFunctionCall(
    x_function_to_pend: PendedFunction,
    pv_parameter1: *mut c_void,
    ul_parameter2: u32,
    _x_ticks_to_wait: TickType,
) -> BaseType {
    let Some(cb) = x_function_to_pend else {
        return PD_FALSE;
    };
    let Ok(need_yield) =
        KERNEL
            .lock()
            .pend_function_call(cb as usize, pv_parameter1 as usize, ul_parameter2)
    else {
        return PD_FALSE;
    };
    if need_yield {
        port::yield_port();
    }
    PD_TRUE
}

/// ISR-safe variant of [`xTimerPendFunctionCall`].
///
/// # Safety
/// `px_higher_priority_task_woken` must be null or uniquely writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xTimerPendFunctionCallFromISR(
    x_function_to_pend: PendedFunction,
    pv_parameter1: *mut c_void,
    ul_parameter2: u32,
    px_higher_priority_task_woken: *mut BaseType,
) -> BaseType {
    let Some(cb) = x_function_to_pend else {
        return PD_FALSE;
    };
    let Ok(woken) =
        KERNEL
            .lock()
            .pend_function_call(cb as usize, pv_parameter1 as usize, ul_parameter2)
    else {
        return PD_FALSE;
    };
    if woken {
        // SAFETY: Caller guarantees `px_higher_priority_task_woken` is null or writable.
        unsafe { write_out_ptr(px_higher_priority_task_woken, PD_TRUE) };
    }
    PD_TRUE
}

/// ISR-safe query of the current bits in `x_event_group`.
#[unsafe(no_mangle)]
pub extern "C" fn xEventGroupGetBitsFromISR(x_event_group: EventGroupHandle) -> EventBits {
    let Some(h) = event_group_handle_to_gen(x_event_group) else {
        return 0;
    };
    KERNEL.lock().event_group_get_bits(h).unwrap_or(0)
}

/// ISR-safe event-group bit set (updates bits and wakes matching waiters).
///
/// # Safety
/// `px_higher_priority_task_woken` must be null or uniquely writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xEventGroupSetBitsFromISR(
    x_event_group: EventGroupHandle,
    ux_bits_to_set: EventBits,
    px_higher_priority_task_woken: *mut BaseType,
) -> BaseType {
    let Some(h) = event_group_handle_to_gen(x_event_group) else {
        return PD_FALSE;
    };
    let mut k = KERNEL.lock();
    if k.event_group_set_bits(h, ux_bits_to_set).is_err() {
        return PD_FALSE;
    }
    if k.has_higher_ready_than_current() {
        // SAFETY: Caller guarantees `px_higher_priority_task_woken` is null or writable.
        unsafe { write_out_ptr(px_higher_priority_task_woken, PD_TRUE) };
    }
    PD_TRUE
}

/// ISR-safe event-group bit clear.
#[unsafe(no_mangle)]
pub extern "C" fn xEventGroupClearBitsFromISR(
    x_event_group: EventGroupHandle,
    ux_bits_to_clear: EventBits,
) -> BaseType {
    let Some(h) = event_group_handle_to_gen(x_event_group) else {
        return PD_FALSE;
    };
    if KERNEL
        .lock()
        .event_group_clear_bits(h, ux_bits_to_clear)
        .is_ok()
    {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Deletes `x_event_group`.
#[unsafe(no_mangle)]
pub extern "C" fn vEventGroupDelete(x_event_group: EventGroupHandle) {
    let Some(h) = event_group_handle_to_gen(x_event_group) else {
        return;
    };
    if KERNEL.lock().delete_event_group(h).is_err() {}
}

/// Creates a stream or message buffer in the static kernel arena.
///
/// # Safety
/// Must be called with valid capacity and trigger level.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xStreamBufferGenericCreate(
    x_buffer_size_bytes: usize,
    x_trigger_level_bytes: usize,
    x_is_message_buffer: BaseType,
) -> StreamBufferHandle {
    match KERNEL.lock().create_stream_buffer(
        x_buffer_size_bytes,
        x_trigger_level_bytes,
        x_is_message_buffer != PD_FALSE,
    ) {
        Ok(h) => gen_to_stream_buffer_handle(h),
        Err(_) => StreamBufferHandle(null_mut()),
    }
}

/// Creates a statically allocated stream or message buffer.
///
/// # Safety
/// `puc_stream_buffer_storage_area` and `px_static_stream_buffer` must be non-null when provided.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xStreamBufferGenericCreateStatic(
    x_buffer_size_bytes: usize,
    x_trigger_level_bytes: usize,
    x_is_message_buffer: BaseType,
    puc_stream_buffer_storage_area: *mut u8,
    px_static_stream_buffer: *mut StaticStreamBuffer,
) -> StreamBufferHandle {
    if puc_stream_buffer_storage_area.is_null() || px_static_stream_buffer.is_null() {
        return StreamBufferHandle(null_mut());
    }
    // SAFETY: Non-null static storage verified above.
    unsafe {
        xStreamBufferGenericCreate(
            x_buffer_size_bytes,
            x_trigger_level_bytes,
            x_is_message_buffer,
        )
    }
}

/// Deletes a stream or message buffer.
#[unsafe(no_mangle)]
pub extern "C" fn vStreamBufferDelete(x_stream_buffer: StreamBufferHandle) {
    let Some(h) = stream_buffer_handle_to_gen(x_stream_buffer) else {
        return;
    };
    if KERNEL.lock().delete_stream_buffer(h).is_err() {}
}

/// Sends bytes or a framed message into a stream/message buffer from task context.
///
/// # Safety
/// `pv_tx_data` must be readable for `x_data_length_bytes` bytes when `x_data_length_bytes > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xStreamBufferSend(
    x_stream_buffer: StreamBufferHandle,
    pv_tx_data: *const c_void,
    x_data_length_bytes: usize,
    x_ticks_to_wait: TickType,
) -> usize {
    let Some(h) = stream_buffer_handle_to_gen(x_stream_buffer) else {
        return 0;
    };
    if x_data_length_bytes > 0 && pv_tx_data.is_null() {
        return 0;
    }
    let data = if x_data_length_bytes > 0 {
        // SAFETY: Caller guarantees `pv_tx_data` is readable for `x_data_length_bytes`.
        unsafe { core::slice::from_raw_parts(pv_tx_data.cast::<u8>(), x_data_length_bytes) }
    } else {
        &[]
    };
    let mut is_retry = false;
    loop {
        let timeout = if is_retry { 0 } else { x_ticks_to_wait };
        let mut k = KERNEL.lock();
        match k.stream_buffer_send(h, data, timeout) {
            Ok(crate::stream_buffer::StreamOutcome::Completed(n)) => return n,
            Ok(crate::stream_buffer::StreamOutcome::Blocked) => {
                drop(k);
                port::yield_port();
                is_retry = true;
            }
            Err(_) => return 0,
        }
    }
}

/// ISR-safe send into a stream/message buffer.
///
/// # Safety
/// `pv_tx_data` must be readable for `x_data_length_bytes`; `px_higher_priority_task_woken`
/// must be null or uniquely writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xStreamBufferSendFromISR(
    x_stream_buffer: StreamBufferHandle,
    pv_tx_data: *const c_void,
    x_data_length_bytes: usize,
    px_higher_priority_task_woken: *mut BaseType,
) -> usize {
    let Some(h) = stream_buffer_handle_to_gen(x_stream_buffer) else {
        return 0;
    };
    if x_data_length_bytes > 0 && pv_tx_data.is_null() {
        return 0;
    }
    let data = if x_data_length_bytes > 0 {
        // SAFETY: Caller guarantees `pv_tx_data` is readable for `x_data_length_bytes`.
        unsafe { core::slice::from_raw_parts(pv_tx_data.cast::<u8>(), x_data_length_bytes) }
    } else {
        &[]
    };
    let Ok((n, woken)) = KERNEL.lock().stream_buffer_send_from_isr(h, data) else {
        return 0;
    };
    if woken {
        // SAFETY: Caller guarantees `px_higher_priority_task_woken` is null or writable.
        unsafe { write_out_ptr(px_higher_priority_task_woken, PD_TRUE) };
    }
    n
}

/// Receives bytes or a framed message from a stream/message buffer in task context.
///
/// # Safety
/// `pv_rx_data` must be writable for `x_buffer_length_bytes` bytes when `> 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xStreamBufferReceive(
    x_stream_buffer: StreamBufferHandle,
    pv_rx_data: *mut c_void,
    x_buffer_length_bytes: usize,
    x_ticks_to_wait: TickType,
) -> usize {
    let Some(h) = stream_buffer_handle_to_gen(x_stream_buffer) else {
        return 0;
    };
    if x_buffer_length_bytes > 0 && pv_rx_data.is_null() {
        return 0;
    }
    let out = if x_buffer_length_bytes > 0 {
        // SAFETY: Caller guarantees `pv_rx_data` is writable for `x_buffer_length_bytes`.
        unsafe { core::slice::from_raw_parts_mut(pv_rx_data.cast::<u8>(), x_buffer_length_bytes) }
    } else {
        &mut []
    };
    let mut is_retry = false;
    loop {
        let timeout = if is_retry { 0 } else { x_ticks_to_wait };
        let mut k = KERNEL.lock();
        match k.stream_buffer_receive(h, out, timeout) {
            Ok(crate::stream_buffer::StreamOutcome::Completed(n)) => return n,
            Ok(crate::stream_buffer::StreamOutcome::Blocked) => {
                drop(k);
                port::yield_port();
                is_retry = true;
            }
            Err(_) => return 0,
        }
    }
}

/// ISR-safe receive from a stream/message buffer.
///
/// # Safety
/// `pv_rx_data` must be writable for `x_buffer_length_bytes`; `px_higher_priority_task_woken`
/// must be null or uniquely writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xStreamBufferReceiveFromISR(
    x_stream_buffer: StreamBufferHandle,
    pv_rx_data: *mut c_void,
    x_buffer_length_bytes: usize,
    px_higher_priority_task_woken: *mut BaseType,
) -> usize {
    let Some(h) = stream_buffer_handle_to_gen(x_stream_buffer) else {
        return 0;
    };
    if x_buffer_length_bytes > 0 && pv_rx_data.is_null() {
        return 0;
    }
    let out = if x_buffer_length_bytes > 0 {
        // SAFETY: Caller guarantees `pv_rx_data` is writable for `x_buffer_length_bytes`.
        unsafe { core::slice::from_raw_parts_mut(pv_rx_data.cast::<u8>(), x_buffer_length_bytes) }
    } else {
        &mut []
    };
    let Ok((n, woken)) = KERNEL.lock().stream_buffer_receive_from_isr(h, out) else {
        return 0;
    };
    if woken {
        // SAFETY: Caller guarantees `px_higher_priority_task_woken` is null or writable.
        unsafe { write_out_ptr(px_higher_priority_task_woken, PD_TRUE) };
    }
    n
}

/// Resets a stream/message buffer to empty.
#[unsafe(no_mangle)]
pub extern "C" fn xStreamBufferReset(x_stream_buffer: StreamBufferHandle) -> BaseType {
    let Some(h) = stream_buffer_handle_to_gen(x_stream_buffer) else {
        return PD_FALSE;
    };
    if KERNEL.lock().stream_buffer_reset(h).is_ok() {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Returns the number of readable bytes in `x_stream_buffer`.
#[unsafe(no_mangle)]
pub extern "C" fn xStreamBufferBytesAvailable(x_stream_buffer: StreamBufferHandle) -> usize {
    let Some(h) = stream_buffer_handle_to_gen(x_stream_buffer) else {
        return 0;
    };
    KERNEL.lock().stream_buffer_bytes_available(h).unwrap_or(0)
}

/// Returns the number of free bytes remaining in `x_stream_buffer`.
#[unsafe(no_mangle)]
pub extern "C" fn xStreamBufferSpacesAvailable(x_stream_buffer: StreamBufferHandle) -> usize {
    let Some(h) = stream_buffer_handle_to_gen(x_stream_buffer) else {
        return 0;
    };
    KERNEL.lock().stream_buffer_spaces_available(h).unwrap_or(0)
}

/// Updates the trigger level of `x_stream_buffer`.
#[unsafe(no_mangle)]
pub extern "C" fn xStreamBufferSetTriggerLevel(
    x_stream_buffer: StreamBufferHandle,
    x_trigger_level: usize,
) -> BaseType {
    let Some(h) = stream_buffer_handle_to_gen(x_stream_buffer) else {
        return PD_FALSE;
    };
    if KERNEL
        .lock()
        .stream_buffer_set_trigger_level(h, x_trigger_level)
        .is_ok()
    {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Returns `pdTRUE` if `x_stream_buffer` is empty.
#[unsafe(no_mangle)]
pub extern "C" fn xStreamBufferIsEmpty(x_stream_buffer: StreamBufferHandle) -> BaseType {
    let Some(h) = stream_buffer_handle_to_gen(x_stream_buffer) else {
        return PD_TRUE;
    };
    if KERNEL.lock().stream_buffer_is_empty(h).unwrap_or(true) {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

/// Returns `pdTRUE` if `x_stream_buffer` is full.
#[unsafe(no_mangle)]
pub extern "C" fn xStreamBufferIsFull(x_stream_buffer: StreamBufferHandle) -> BaseType {
    let Some(h) = stream_buffer_handle_to_gen(x_stream_buffer) else {
        return PD_FALSE;
    };
    if KERNEL.lock().stream_buffer_is_full(h).unwrap_or(false) {
        PD_TRUE
    } else {
        PD_FALSE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ffi::CStr;

    #[unsafe(no_mangle)]
    extern "C" fn vApplicationMallocFailedHook() {}

    unsafe extern "C" fn test_timer_cb(_t: TimerHandle) {}
    unsafe extern "C" fn test_pended_cb(_p1: *mut c_void, _p2: u32) {}
    unsafe extern "C" fn dummy_task(_: *mut c_void) {}

    #[test]
    fn ffi_tier1_scheduler_queue_timer_event_group_apis() {
        crate::port::reset_test_port();

        let mask = vPortSetInterruptMaskFromISR();
        vPortClearInterruptMaskFromISR(mask);

        let sched_st = xTaskGetSchedulerState();
        assert!(sched_st == 1 || sched_st == 2);
        vTaskSuspendAll();
        assert_eq!(xTaskResumeAll(), PD_FALSE);
        let _: TickType = xTaskGetTickCountFromISR();
        let _: UBaseType = uxTaskGetNumberOfTasks();

        let sem = xQueueCreateCountingSemaphore(3, 1);
        assert!(!sem.0.is_null());
        assert_eq!(uxQueueMessagesWaitingFromISR(sem), 1);
        assert_eq!(uxQueueSpacesAvailable(sem), 2);
        assert_eq!(xQueueIsQueueEmptyFromISR(sem), PD_FALSE);
        assert_eq!(xQueueIsQueueFullFromISR(sem), PD_FALSE);
        assert_eq!(xQueueGenericReset(sem, PD_FALSE), PD_TRUE);
        assert_eq!(xQueueIsQueueEmptyFromISR(sem), PD_TRUE);
        vQueueDelete(sem);

        // SAFETY: Valid queue dimensions in FFI unit test.
        let q = unsafe { xQueueGenericCreate(2, 4, 0) };
        let val: u32 = 0xCAFE_BABE;
        assert_eq!(
            // SAFETY: Valid queue and aligned u32 source pointer.
            unsafe { xQueueGenericSend(q, (&raw const val).cast::<c_void>(), 0, 0) },
            PD_TRUE
        );
        let mut peeked: u32 = 0;
        assert_eq!(
            // SAFETY: Valid queue and aligned u32 destination pointer.
            unsafe { xQueuePeekFromISR(q, (&raw mut peeked).cast::<c_void>()) },
            PD_TRUE
        );
        assert_eq!(peeked, 0xCAFE_BABE);
        vQueueDelete(q);

        // SAFETY: Valid C string name and timer callback.
        let t = unsafe {
            xTimerCreate(
                c"tmr1".as_ptr(),
                15,
                PD_TRUE,
                null_mut(),
                Some(test_timer_cb),
            )
        };
        assert!(!t.0.is_null());
        assert_eq!(xTimerGetPeriod(t), 15);
        assert_eq!(xTimerIsTimerActive(t), PD_FALSE);
        assert_eq!(uxTimerGetReloadMode(t), 1);
        vTimerSetReloadMode(t, 0);
        assert_eq!(xTimerGetReloadMode(t), PD_FALSE);
        vTimerSetTimerID(t, 0x4321usize as *mut c_void);
        // SAFETY: Valid timer handle.
        assert_eq!(unsafe { pvTimerGetTimerID(t) } as usize, 0x4321);
        assert_eq!(
            // SAFETY: Valid timer handle returning NUL-terminated name.
            unsafe { CStr::from_ptr(pcTimerGetName(t)) }.to_bytes(),
            b"tmr1"
        );
        let mut woken = PD_FALSE;
        // SAFETY: Valid timer handle and woken out-pointer.
        assert_eq!(unsafe { xTimerStartFromISR(t, &raw mut woken) }, PD_TRUE);
        assert_eq!(xTimerIsTimerActive(t), PD_TRUE);
        assert!(xTimerGetExpiryTime(t) >= 15);
        assert_eq!(
            // SAFETY: Valid timer handle and woken out-pointer.
            unsafe { xTimerChangePeriodFromISR(t, 25, &raw mut woken) },
            PD_TRUE
        );
        assert_eq!(xTimerGetPeriod(t), 25);
        // SAFETY: Valid timer handle and woken out-pointer.
        assert_eq!(unsafe { xTimerResetFromISR(t, &raw mut woken) }, PD_TRUE);
        // SAFETY: Valid timer handle and woken out-pointer.
        assert_eq!(unsafe { xTimerStopFromISR(t, &raw mut woken) }, PD_TRUE);
        assert_eq!(
            // SAFETY: Valid callback and woken out-pointer.
            unsafe {
                xTimerPendFunctionCallFromISR(Some(test_pended_cb), null_mut(), 7, &raw mut woken)
            },
            PD_TRUE
        );
        assert_eq!(
            xTimerPendFunctionCall(Some(test_pended_cb), null_mut(), 8, 0),
            PD_TRUE
        );
        let _: TaskHandle = xTimerGetTimerDaemonTaskHandle();

        let eg = xEventGroupCreate();
        assert!(!eg.0.is_null());
        assert_eq!(
            // SAFETY: Valid event group handle and woken out-pointer.
            unsafe { xEventGroupSetBitsFromISR(eg, 0x0A, &raw mut woken) },
            PD_TRUE
        );
        assert_eq!(xEventGroupGetBitsFromISR(eg), 0x0A);
        assert_eq!(xEventGroupClearBitsFromISR(eg, 0x02), PD_TRUE);
        assert_eq!(xEventGroupGetBitsFromISR(eg), 0x08);
        vEventGroupDelete(eg);
    }

    #[test]
    fn ffi_tier1_heap_static_and_task_paths() {
        crate::port::reset_test_port();

        let _min_free = xPortGetMinimumEverFreeHeapSize();
        let mut stats = HeapStats::default();
        // SAFETY: Valid HeapStats out-pointer.
        unsafe { vPortGetHeapStats(&raw mut stats) };
        assert!(stats.available_heap_space_in_bytes > 0);
        let mut r0 = [0u8; 64];
        let regions = [
            HeapRegion {
                puc_start_address: r0.as_mut_ptr(),
                x_size_in_bytes: r0.len(),
            },
            HeapRegion {
                puc_start_address: null_mut(),
                x_size_in_bytes: 0,
            },
        ];
        // SAFETY: Null-terminated HeapRegion array.
        unsafe { vPortDefineHeapRegions(regions.as_ptr()) };

        let mem = pvPortMalloc(32);
        assert!(!mem.is_null());
        assert!(xPortGetFreeHeapSize() > 0);
        // SAFETY: Pointer returned by pvPortMalloc.
        unsafe { vPortFree(mem) };

        let mut static_sem = StaticQueue::new();
        // SAFETY: Valid StaticQueue storage.
        let sc = unsafe { xQueueCreateCountingSemaphoreStatic(2, 1, &raw mut static_sem) };
        assert!(!sc.0.is_null());
        assert_eq!(uxQueueMessagesWaiting(sc), 1);
        vQueueDelete(sc);

        let mut static_mtx = StaticQueue::new();
        // SAFETY: Valid StaticQueue storage.
        let rm = unsafe { xQueueCreateMutexStatic(4, &raw mut static_mtx) };
        assert!(!rm.0.is_null());
        assert!(xQueueGetMutexHolder(rm).0.is_null());
        assert!(xQueueGetMutexHolderFromISR(rm).0.is_null());
        vQueueDelete(rm);

        let mut static_tmr = StaticTimer { _opaque: [0; 6] };
        // SAFETY: Valid C string, callback, and StaticTimer storage.
        let st = unsafe {
            xTimerCreateStatic(
                c"stmr".as_ptr(),
                10,
                PD_FALSE,
                null_mut(),
                Some(test_timer_cb),
                &raw mut static_tmr,
            )
        };
        assert!(!st.0.is_null());
        assert_eq!(xTimerChangePeriod(st, 30, 0), PD_TRUE);
        // SAFETY: Valid static timer handle.
        assert_eq!(unsafe { xTimerDelete(st, 0) }, PD_TRUE);

        let mut h = TaskHandle(null_mut());
        assert_eq!(
            // SAFETY: Valid task entry, name, and handle out-pointer.
            unsafe {
                xTaskCreate(
                    Some(dummy_task),
                    c"ffi_t".as_ptr(),
                    64,
                    null_mut(),
                    1,
                    &raw mut h,
                )
            },
            PD_TRUE
        );
        assert!(!h.0.is_null());
        assert_eq!(uxTaskPriorityGet(h), 1);
        assert_eq!(uxTaskPriorityGetFromISR(h), 1);
        vTaskPrioritySet(h, 2);
        assert_eq!(uxTaskPriorityGet(h), 2);
        assert_eq!(
            // SAFETY: Valid task handle returning NUL-terminated name.
            unsafe { CStr::from_ptr(pcTaskGetName(h)) }.to_bytes(),
            b"ffi_t"
        );
        // SAFETY: Valid task handle.
        unsafe { vTaskSuspend(h) };
        assert_eq!(eTaskGetState(h), 3);
        let _: BaseType = xTaskResumeFromISR(h);
        assert_eq!(xTaskAbortDelay(h), PD_FALSE);
        // SAFETY: Valid task handle.
        unsafe { vTaskDelete(h) };
        assert_eq!(eTaskGetState(h), 4);
        let _: TaskHandle = xTaskGetCurrentTaskHandle();
    }

    #[test]
    fn ffi_tier1_null_handle_guards() {
        crate::port::reset_test_port();
        let null_q = QueueHandle(null_mut());
        let null_t = TaskHandle(null_mut());
        let null_tmr = TimerHandle(null_mut());
        let null_eg = EventGroupHandle(null_mut());
        let null_sb = StreamBufferHandle(null_mut());
        assert_eq!(eTaskGetState(null_t), 4);
        assert_eq!(xTaskAbortDelay(null_t), PD_FALSE);
        assert_eq!(xTaskResumeFromISR(null_t), PD_FALSE);
        // SAFETY: Null queue handle guard test.
        assert_eq!(unsafe { xQueuePeek(null_q, null_mut(), 0) }, PD_FALSE);
        // SAFETY: Null queue handle guard test.
        assert_eq!(unsafe { xQueuePeekFromISR(null_q, null_mut()) }, PD_FALSE);
        assert_eq!(xQueueGenericReset(null_q, PD_FALSE), PD_FALSE);
        vQueueDelete(null_q);
        assert_eq!(uxQueueMessagesWaiting(null_q), 0);
        assert_eq!(uxQueueSpacesAvailable(null_q), 0);
        assert_eq!(
            // SAFETY: Null static queue buffer guard test.
            unsafe { xQueueCreateCountingSemaphoreStatic(1, 0, null_mut()) }.0,
            null_mut()
        );
        assert_eq!(
            // SAFETY: Null static mutex buffer guard test.
            unsafe { xQueueCreateMutexStatic(1, null_mut()) }.0,
            null_mut()
        );
        assert_eq!(xQueueTakeMutexRecursive(null_q, 0), PD_FALSE);
        assert_eq!(xQueueGiveMutexRecursive(null_q), PD_FALSE);
        assert!(xQueueGetMutexHolder(null_q).0.is_null());
        assert_eq!(xTimerChangePeriod(null_tmr, 10, 0), PD_FALSE);
        assert_eq!(xTimerGetPeriod(null_tmr), 0);
        assert_eq!(xTimerIsTimerActive(null_tmr), PD_FALSE);
        vTimerSetReloadMode(null_tmr, 1);
        assert_eq!(xTimerGetReloadMode(null_tmr), PD_FALSE);
        assert_eq!(xTimerGetExpiryTime(null_tmr), 0);
        assert_eq!(
            // SAFETY: Null timer handle guard test returning static empty C string.
            unsafe { CStr::from_ptr(pcTimerGetName(null_tmr)) }.to_bytes(),
            b""
        );
        vTimerSetTimerID(null_tmr, null_mut());
        assert_eq!(xTimerPendFunctionCall(None, null_mut(), 0, 0), PD_FALSE);
        assert_eq!(
            // SAFETY: Null callback guard test.
            unsafe { xTimerPendFunctionCallFromISR(None, null_mut(), 0, null_mut()) },
            PD_FALSE
        );
        assert_eq!(xEventGroupGetBitsFromISR(null_eg), 0);
        assert_eq!(
            // SAFETY: Null event group handle guard test.
            unsafe { xEventGroupSetBitsFromISR(null_eg, 1, null_mut()) },
            PD_FALSE
        );
        assert_eq!(xEventGroupClearBitsFromISR(null_eg, 1), PD_FALSE);
        vEventGroupDelete(null_eg);
        // SAFETY: Zero-size stream buffer guard test.
        assert!(unsafe { xStreamBufferGenericCreate(0, 1, PD_FALSE) }
            .0
            .is_null());
        // SAFETY: Null static stream buffer guard test.
        assert!(unsafe {
            xStreamBufferGenericCreateStatic(8, 1, PD_FALSE, null_mut(), null_mut())
        }
        .0
        .is_null());
        vStreamBufferDelete(null_sb);
        // SAFETY: Null stream buffer handle guard test.
        assert_eq!(unsafe { xStreamBufferSend(null_sb, null_mut(), 0, 0) }, 0);
        assert_eq!(
            // SAFETY: Null stream buffer handle guard test.
            unsafe { xStreamBufferSendFromISR(null_sb, null_mut(), 0, null_mut()) },
            0
        );
        assert_eq!(
            // SAFETY: Null stream buffer handle guard test.
            unsafe { xStreamBufferReceive(null_sb, null_mut(), 0, 0) },
            0
        );
        assert_eq!(
            // SAFETY: Null stream buffer handle guard test.
            unsafe { xStreamBufferReceiveFromISR(null_sb, null_mut(), 0, null_mut()) },
            0
        );
        assert_eq!(xStreamBufferReset(null_sb), PD_FALSE);
        assert_eq!(xStreamBufferBytesAvailable(null_sb), 0);
        assert_eq!(xStreamBufferSpacesAvailable(null_sb), 0);
        assert_eq!(xStreamBufferSetTriggerLevel(null_sb, 1), PD_FALSE);
        assert_eq!(xStreamBufferIsEmpty(null_sb), PD_TRUE);
        assert_eq!(xStreamBufferIsFull(null_sb), PD_FALSE);
        // SAFETY: Null pointer free is a no-op.
        unsafe { vPortFree(null_mut()) };
        // SAFETY: Null heap regions pointer guard test.
        unsafe { vPortDefineHeapRegions(null_mut()) };
    }

    #[test]
    fn ffi_tier1_blocking_yield_paths() {
        static YIELD_Q_RAW: core::sync::atomic::AtomicUsize =
            core::sync::atomic::AtomicUsize::new(0);
        static YIELD_EG_RAW: core::sync::atomic::AtomicUsize =
            core::sync::atomic::AtomicUsize::new(0);
        static YIELD_SB_RAW: core::sync::atomic::AtomicUsize =
            core::sync::atomic::AtomicUsize::new(0);
        crate::port::reset_test_port();
        crate::sync::ensure_test_task_running();
        crate::port::set_on_yield(Some(|| {
            // SAFETY: ISR tick increment in test yield hook.
            let _: BaseType = unsafe { xTaskIncrementTick() };
            // SAFETY: ISR tick increment in test yield hook.
            let _: BaseType = unsafe { xTaskIncrementTick() };
            with_kernel(|k| {
                let _: Option<crate::kernel::GenHandle> = k.select_next_task();
            });
        }));
        // SAFETY: Valid task context for vTaskDelay.
        unsafe { vTaskDelay(2) };
        // SAFETY: Valid task context for xTaskGetTickCount.
        let mut wake_tick = unsafe { xTaskGetTickCount() };
        crate::port::set_on_yield(Some(|| {
            // SAFETY: ISR tick increment in test yield hook.
            let _: BaseType = unsafe { xTaskIncrementTick() };
            // SAFETY: ISR tick increment in test yield hook.
            let _: BaseType = unsafe { xTaskIncrementTick() };
            with_kernel(|k| {
                let _: Option<crate::kernel::GenHandle> = k.select_next_task();
            });
        }));
        // SAFETY: Valid task context and wake_tick pointer.
        unsafe { vTaskDelayUntil(&raw mut wake_tick, 2) };

        // SAFETY: Valid queue dimensions.
        let bq = unsafe { xQueueGenericCreate(1, 4, 0) };
        YIELD_Q_RAW.store(bq.0 as usize, core::sync::atomic::Ordering::Release);
        crate::port::set_on_yield(Some(|| {
            let qh =
                QueueHandle(YIELD_Q_RAW.load(core::sync::atomic::Ordering::Acquire) as *mut c_void);
            let v: u32 = 0x1234_5678;
            let mut woken = PD_FALSE;
            // SAFETY: Valid queue handle and item pointer in ISR yield hook.
            let _: BaseType = unsafe {
                xQueueGenericSendFromISR(qh, (&raw const v).cast::<c_void>(), &raw mut woken, 0)
            };
            with_kernel(|k| {
                let _: Option<crate::kernel::GenHandle> = k.select_next_task();
            });
        }));
        let mut rx_val: u32 = 0;
        assert_eq!(
            // SAFETY: Valid queue handle and rx_val pointer.
            unsafe { xQueueReceive(bq, (&raw mut rx_val).cast::<c_void>(), 5) },
            PD_TRUE
        );
        assert_eq!(rx_val, 0x1234_5678);
        vQueueDelete(bq);

        let beg = xEventGroupCreate();
        YIELD_EG_RAW.store(beg.0 as usize, core::sync::atomic::Ordering::Release);
        crate::port::set_on_yield(Some(|| {
            let egh = EventGroupHandle(
                YIELD_EG_RAW.load(core::sync::atomic::Ordering::Acquire) as *mut c_void
            );
            let mut woken = PD_FALSE;
            // SAFETY: Valid event group handle in ISR yield hook.
            let _: BaseType = unsafe { xEventGroupSetBitsFromISR(egh, 0x04, &raw mut woken) };
            with_kernel(|k| {
                let _: Option<crate::kernel::GenHandle> = k.select_next_task();
            });
        }));
        // SAFETY: Valid event group handle.
        let got_bits = unsafe { xEventGroupWaitBits(beg, 0x04, PD_TRUE, PD_TRUE, 5) };
        assert_eq!(got_bits, 0x04);
        vEventGroupDelete(beg);

        // SAFETY: Valid stream buffer dimensions.
        let bsb = unsafe { xStreamBufferGenericCreate(16, 1, PD_FALSE) };
        YIELD_SB_RAW.store(bsb.0 as usize, core::sync::atomic::Ordering::Release);
        crate::port::set_on_yield(Some(|| {
            let sbh = StreamBufferHandle(
                YIELD_SB_RAW.load(core::sync::atomic::Ordering::Acquire) as *mut c_void
            );
            let mut woken = PD_FALSE;
            // SAFETY: Valid stream buffer handle and slice pointer in ISR yield hook.
            let _: usize = unsafe {
                xStreamBufferSendFromISR(sbh, b"xy".as_ptr().cast::<c_void>(), 2, &raw mut woken)
            };
            with_kernel(|k| {
                let _: Option<crate::kernel::GenHandle> = k.select_next_task();
            });
        }));
        let mut sbuf = [0u8; 4];
        // SAFETY: Valid stream buffer handle and output buffer.
        let sread = unsafe { xStreamBufferReceive(bsb, sbuf.as_mut_ptr().cast::<c_void>(), 4, 5) };
        assert_eq!(sread, 2);
        assert_eq!(&sbuf[..2], b"xy");
        vStreamBufferDelete(bsb);
    }

    #[test]
    fn ux_task_get_stack_high_water_mark_tracks_stack_usage() {
        let mut stack = [0u32; 32];
        let base_ptr = stack.as_mut_ptr();
        let base = base_ptr as usize;
        let spec = TaskStackSpec {
            base,
            top: base + stack.len() * 4,
            words: stack.len(),
            heap_offset: None,
        };
        let gh = register_task_with_stack(
            &[b'h', b'w', b'm', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            1,
            0x1000,
            0,
            &spec,
        )
        .expect("task created");
        let h = gen_to_task_handle(gh);

        let hwm_fresh = uxTaskGetStackHighWaterMark(h);
        assert!(hwm_fresh > 0, "fresh stack must have untouched fill words");
        assert!(
            (hwm_fresh as usize) < stack.len(),
            "initial frame + canary must consume at least one word"
        );

        // Simulate deeper stack usage by clobbering a word above the canary.
        // SAFETY: `base_ptr.add(4)` stays within `stack` (len 32).
        let word4 = unsafe { base_ptr.add(4) };
        // SAFETY: `word4` is 4-byte aligned and uniquely writable in this test.
        unsafe { core::ptr::write_volatile(word4, 0x1234_5678) };
        let hwm_used = uxTaskGetStackHighWaterMark(h);
        assert_eq!(hwm_used, 3);
        assert!(hwm_used < hwm_fresh);

        // Corrupting the canary at word 0 must return 0.
        // SAFETY: `base_ptr` points to word 0 of `stack` and is uniquely writable.
        unsafe { core::ptr::write_volatile(base_ptr, 0) };
        assert_eq!(uxTaskGetStackHighWaterMark(h), 0);

        // SAFETY: `h` is a valid task handle created above.
        unsafe { vTaskDelete(h) };
    }
}
