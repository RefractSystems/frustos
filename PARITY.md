# FRustOS (`freertos-rs`) FreeRTOS C-ABI Parity Audit

Baseline: FreeRTOS V11.1.0 C-ABI (`examples/frustos/include/*.h` and `examples/frustos/src/ffi.rs`).

Status keys:
- **P** — Control flow, arguments, and return semantics match upstream FreeRTOS.
- **H** — Upstream behavior plus Rust hardening (generational `GenHandle` validation, `STACK_CANARY` + `MIN_SWITCH_HEADROOM_BYTES` pre-switch guard, checked arithmetic, `#![forbid(unsafe_code)]` kernel arena).
- **R** — Rust-only helper or safety boundary (no upstream C symbol).
- **D** — Deliberately out of scope or not yet implemented.

---

## `include/task.h` & `src/ffi.rs` (Task & Scheduler)

| Symbol | Status | Notes |
| --- | :---: | --- |
| `xTaskCreate` | **H** | Allocates stack in `KernelHeap` (`#![forbid(unsafe_code)]`), initializes `STACK_CANARY`, returns `GenHandle`. |
| `xTaskCreateStatic` | **H** | Validates non-null buffers, initializes `STACK_CANARY`, returns `GenHandle`. |
| `vTaskDelete` | **H** | Validates `GenHandle` (rejects stale/reused handles), frees `KernelHeap` stack if dynamic. |
| `vTaskStartScheduler` | **H** | Creates idle (and timer daemon) task, sets `PSPLIM` (Cortex-M33), starts port scheduler. |
| `vTaskSwitchContext` | **H** | Selects highest-priority ready task, updates `PSPLIM` and active SP pointer. |
| `vPortCheckStackBeforeSwitch` | **R** | Pre-switch `STACK_CANARY` and `MIN_SWITCH_HEADROOM_BYTES` check before `PendSV` frame push. |
| `xTaskIncrementTick` | **P** | Advances tick counter, unblocks expired delayed/overflow tasks, requests preemption. |
| `vTaskDelay` | **P** | Delays current task by `xTicksToDelay` ticks; yields if `> 0`. |
| `vTaskDelayUntil` | **H** | Periodic wake using `pxPreviousWakeTime`; validates non-null pointer. |
| `xTaskGetTickCount` | **P** | Returns current `TickType_t` under `KERNEL` lock. |
| `vTaskSuspend` | **H** | Rejects stale handles; removes from ready/delayed lists into `Suspended`. |
| `vTaskResume` | **H** | Rejects stale handles; restores to ready list and yields if higher priority. |
| `vTaskEnterCritical` / `taskENTER_CRITICAL` | **P** | Delegates to `port::enter_critical_port`. |
| `vTaskExitCritical` / `taskEXIT_CRITICAL` | **P** | Delegates to `port::exit_critical_port`. |
| `taskYIELD` | **P** | Inline `ecall` (RISC-V) or `SCB->ICSR.PENDSVSET` (ARM Cortex-M). |
| `xTaskGenericNotify` / `xTaskNotify` / `xTaskNotifyAndQuery` / `xTaskNotifyGive` | **H** | Indexed notification (`uxIndexToNotify == 0`), `GenHandle` validation. |
| `xTaskGenericNotifyFromISR` / `xTaskNotifyFromISR` | **H** | ISR-safe notification with `pxHigherPriorityTaskWoken`. |
| `xTaskNotifyWait` | **P** | Entry/exit bit clearing, blocking wait, previous/current value out-pointer. |
| `ulTaskGenericNotifyTake` / `ulTaskNotifyTake` | **P** | Binary/counting semaphore-style task notification wait. |
| `vTaskGenericNotifyGiveFromISR` / `vTaskNotifyGiveFromISR` | **P** | ISR-safe notification increment with wake flag. |
| `vTaskSuspendAll` / `xTaskResumeAll` | **P** | Defers ticks and preemption while `scheduler_suspend_depth > 0`; replays pended ticks on resume. |
| `xTaskGetCurrentTaskHandle` / `xTaskGetSchedulerState` | **P** | Returns current `GenHandle` and `taskSCHEDULER_{SUSPENDED,NOT_STARTED,RUNNING}`. |
| `uxTaskPriorityGet` / `uxTaskPriorityGetFromISR` / `vTaskPrioritySet` | **H** | Respects priority-inheritance floor when holding a mutex; moves ready list entries. |
| `eTaskGetState` / `pcTaskGetName` / `uxTaskGetNumberOfTasks` | **P** | Maps `TaskState` to `eTaskState` (`0..=4`) and returns NUL-terminated TCB name. |
| `uxTaskGetStackHighWaterMark` | **H** | Scans `0xA5A5_A5A5` fill words above `STACK_CANARY`; validates `GenHandle` and returns `0` if canary overwritten. |
| `xTaskGetTickCountFromISR` / `xTaskAbortDelay` / `xTaskResumeFromISR` | **H** | `GenHandle` validation + immediate ready-list wakeup. |
| `taskENTER_CRITICAL_FROM_ISR` / `taskEXIT_CRITICAL_FROM_ISR` | **P** | Delegates to `vPortSetInterruptMaskFromISR` / `vPortClearInterruptMaskFromISR`. |
| `vTaskEndScheduler` / `vTaskList` / `vTaskGetRunTimeStats` | **D** | Deliberately out of scope (legacy x86/DOS or formatting bloat). |

---

## `include/queue.h` & `include/semphr.h` (Queues, Semaphores & Mutexes)

| Symbol | Status | Notes |
| --- | :---: | --- |
| `xQueueGenericCreate` / `xQueueCreate` | **H** | Bounded `MAX_QUEUES` / `MAX_QUEUE_BYTES` arena; returns `GenHandle`. |
| `xQueueGenericCreateStatic` / `xQueueCreateStatic` | **H** | Validates static buffer; returns `GenHandle`. |
| `xQueueGenericSend` / `xQueueSend` | **H** | Supports `queueSEND_TO_BACK`, `queueSEND_TO_FRONT`, `queueOVERWRITE`, and mutex disinheritance. |
| `xQueueGenericSendFromISR` / `xQueueSendFromISR` | **H** | Non-blocking ISR send with `pxHigherPriorityTaskWoken`. |
| `xQueueReceive` | **H** | Blocking FIFO receive with timeout and priority-ordered waiter wakeup. |
| `xQueueReceiveFromISR` | **H** | Non-blocking ISR receive with `pxHigherPriorityTaskWoken`. |
| `xQueueCreateMutex` / `xSemaphoreCreateMutex` | **H** | Priority-inheritance mutex in `QueueSlot`. |
| `xQueueSemaphoreTake` / `xSemaphoreTake` | **H** | Binary/counting/mutex take with priority inheritance on contention. |
| `xSemaphoreCreateBinary` / `xSemaphoreCreateBinaryStatic` | **P** | Macro in `semphr.h` delegating to `xQueueGenericCreate*`. |
| `xSemaphoreGive` / `xSemaphoreGiveFromISR` | **P** | Macro in `semphr.h` delegating to `xQueueGenericSend*`. |
| `xQueueSendToFront` / `xQueueOverwrite` / `xQueuePeek` / `xQueueGenericReset` / `vQueueDelete` | **H** | `GenHandle` validation, waiter wakeup, and generation bump on delete. |
| `uxQueueMessagesWaiting` / `uxQueueSpacesAvailable` / `*FromISR` | **P** | Returns current count/spaces under `KERNEL` lock. |
| `xSemaphoreCreateCounting*` / `xSemaphoreCreateMutexStatic` / `xSemaphoreCreateRecursiveMutex*` | **H** | Recursive mutexes track `recursive_count` + priority inheritance. |
| `xSemaphoreTakeRecursive` / `xSemaphoreGiveRecursive` / `xSemaphoreTakeFromISR` | **H** | Ownership-checked recursive take/give and non-blocking ISR take. |
| `xSemaphoreGetMutexHolder*` / `uxSemaphoreGetCount` / `vSemaphoreDelete` | **H** | Returns `GenHandle`-backed holder or `NULL`. |
| `xQueueCreateSet*` / `xQueueAddToSet` / `xQueueSelectFromSet*` | **D** | Deferred until required by middleware. |

---

## `include/timers.h` (Software Timers)

| Symbol | Status | Notes |
| --- | :---: | --- |
| `xTimerCreate` / `xTimerCreateStatic` | **H** | Bounded `MAX_TIMERS` arena; returns `GenHandle`. |
| `xTimerStart` / `xTimerStop` / `xTimerReset` / `xTimerDelete` | **H** | Rejects stale timer handles; updates daemon timer list. |
| `pvTimerGetTimerID` | **H** | Returns timer ID pointer after `GenHandle` validation. |
| `xTimerChangePeriod` / `xTimerGetPeriod` / `xTimerIsTimerActive` | **H** | Validates non-zero period and `GenHandle`. |
| `vTimerSetReloadMode` / `xTimerGetReloadMode` / `xTimerGetExpiryTime` / `pcTimerGetName` / `vTimerSetTimerID` | **P** | Reads/updates `TimerSlot` metadata under `KERNEL` lock. |
| `xTimerStartFromISR` / `xTimerStopFromISR` / `xTimerResetFromISR` / `xTimerChangePeriodFromISR` | **P** | Non-blocking ISR timer state updates. |
| `xTimerPendFunctionCall` / `xTimerPendFunctionCallFromISR` / `xTimerGetTimerDaemonTaskHandle` | **H** | Bounded `MAX_PENDED_CALLS` ring drained by `timer_service_entry`. |

---

## `include/event_groups.h` (Event Groups)

| Symbol | Status | Notes |
| --- | :---: | --- |
| `xEventGroupCreate` / `xEventGroupCreateStatic` | **H** | Bounded `MAX_EVENT_GROUPS` arena; returns `GenHandle`. |
| `xEventGroupSetBits` / `xEventGroupClearBits` | **H** | Validates `EVENT_BITS_MASK` (24-bit) and `GenHandle`. |
| `xEventGroupWaitBits` / `xEventGroupSync` | **H** | Any/all matching, clear-on-exit, blocking timeout. |
| `xEventGroupGetBits` / `xEventGroupGetBitsFromISR` / `xEventGroupSetBitsFromISR` / `xEventGroupClearBitsFromISR` / `vEventGroupDelete` | **H** | Validates `GenHandle` and sets `pxHigherPriorityTaskWoken`. |

---

## Stream & Message Buffers (`stream_buffer.h`, `message_buffer.h`)

| Symbol | Status | Notes |
| --- | :---: | --- |
| `xStreamBufferGenericCreate*` / `vStreamBufferDelete` / `xStreamBufferSend*` / `xStreamBufferReceive*` | **H** | `#![forbid(unsafe_code)]` ring in `src/stream_buffer.rs` + safe `split()` SPSC veneer. |
| `xMessageBufferCreate*` / `xMessageBufferSend*` / `xMessageBufferReceive*` / `vMessageBufferDelete` | **H** | 4-byte little-endian length framing; preserves message on short output buffer. |

---

## Heap & Memory (`portable.h`)

| Symbol | Status | Notes |
| --- | :---: | --- |
| `pvPortMalloc` | **H** | Backed by `#![forbid(unsafe_code)]` `KernelHeap` (`[u64; HEAP_U64_WORDS]`); disabled under `freertos_rs_static_only`. |
| `vPortFree` | **H** | Coalescing free; ignores null and invalid offsets without UB. |
| `xPortGetFreeHeapSize` / `xPortGetMinimumEverFreeHeapSize` / `vPortGetHeapStats` | **P** | Live free bytes, watermark, and `HeapStats_t` from `KernelHeap`. |
| `vPortDefineHeapRegions` | **H** | Validates strictly ascending, non-overlapping `HeapRegion_t` descriptors. |
| `FreeRtosAllocator` | **R** | `GlobalAlloc` adapter refusing ISR allocations. |
| `heap_1` / `heap_2` / `heap_3` | **D** | Deliberately out of scope (superseded by `KernelHeap` + static allocation). |

---

## Rust-Only Helpers (`src/ffi.rs`, `src/kernel.rs`, `src/port/test_port.rs`)

| Symbol | Status | Notes |
| --- | :---: | --- |
| `with_kernel` | **R** | Safe closure access to `KERNEL` lock for native Rust apps. |
| `queue_send_blocking` / `queue_receive_blocking` | **R** | Slice-based Rust helpers over `xQueueGenericSend` / `xQueueReceive`. |
| `TestPort` / `TestPortSnapshot` | **R** | DI-friendly & thread-local host test port for deterministic unit testing. |
