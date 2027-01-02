//! Safe `#![forbid(unsafe_code)]` `FreeRTOS` kernel state arena, scheduler, and generational handles.
//!
//! `KernelState::new()` is dependency-injection friendly and can be instantiated
//! directly in host tests without any global state.

#![forbid(unsafe_code)]

use core::num::NonZeroU32;

use crate::event_groups::{
    condition_met, EventGroupEntry, EventWaitOutcome, EventWaiter, EVENT_BITS_MASK,
    MAX_EVENT_GROUPS,
};
use crate::list::{IndexList, ListId, ListNode, MAX_PRIORITIES, MAX_TASKS};
use crate::queue::{QueueKind, QueueOutcome, QueueSlot, MAX_QUEUES, MAX_QUEUE_BYTES};
use crate::stream_buffer::{StreamBufferSlot, StreamOutcome, MAX_STREAM_BUFFERS, MAX_STREAM_BYTES};
use crate::timers::{
    PendedFunctionCall, TimerCommand, TimerCommandKind, TimerSlot, MAX_PENDED_CALLS, MAX_TIMERS,
    MAX_TIMER_COMMANDS,
};
use crate::types::{EventBits, TickType};

/// Maximum 21-bit generation value before wrapping back to `1`.
pub(crate) const MAX_GENERATION: u32 = 0x001F_FFFF;

/// Advances a 21-bit generation counter, wrapping from [`MAX_GENERATION`] back to `1`.
pub(crate) const fn next_generation(current: u32) -> u32 {
    if current >= MAX_GENERATION {
        1
    } else {
        current.saturating_add(1)
    }
}

/// Canary word written at the bottom of each task stack for pre-switch overflow detection.
pub const STACK_CANARY: u32 = 0xDEAD_BEEF;

/// Fill pattern written to untouched task stack words for high-water mark scanning.
pub const STACK_FILL_PATTERN: u32 = 0xA5A5_A5A5;

/// Counts contiguous untouched [`STACK_FILL_PATTERN`] words above [`STACK_CANARY`].
///
/// Returns `0` if the slice has fewer than 2 words or if word 0 no longer holds [`STACK_CANARY`].
#[must_use]
pub fn count_stack_high_water_words(words: &[u32]) -> usize {
    let Some((&canary, body)) = words.split_first() else {
        return 0;
    };
    if canary != STACK_CANARY {
        return 0;
    }
    body.iter()
        .take_while(|&&w| w == STACK_FILL_PATTERN)
        .count()
}

/// Minimum headroom (in bytes) required above `stack_base` before a `PendSV` frame push.
pub const MIN_SWITCH_HEADROOM_BYTES: usize = 64;

/// Errors returned loudly by [`KernelState`] operations (never silent fallbacks).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum KernelError {
    /// Handle was zero (`NULL`), encoded an out-of-range slot, or had generation `0`.
    InvalidHandle,
    /// Handle refers to a slot that has since been deleted or reused.
    StaleHandle,
    /// All [`MAX_TASKS`] TCB slots are currently occupied.
    ArenaFull,
    /// Priority exceeds `MAX_PRIORITIES - 1`.
    InvalidPriority,
    /// No ready task exists to run.
    NoReadyTask,
    /// Operation requires an active current task.
    SchedulerNotStarted,
    /// Task is already in the suspended state.
    AlreadySuspended,
    /// Task is not currently suspended.
    NotSuspended,
    /// Queue or semaphore is full (cannot send without blocking).
    QueueFull,
    /// Queue or semaphore is empty (cannot receive/take without blocking).
    QueueEmpty,
    /// Invalid queue capacity or item size exceeds `MAX_QUEUE_BYTES`.
    InvalidQueueConfig,
    /// Task attempted to release a mutex it does not hold.
    NotMutexOwner,
}

/// Object namespace tag stored in bits `29..32` of a 32-bit [`GenHandle`].
#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum HandleKind {
    Task = 1,
    Queue = 2,
    Timer = 3,
    EventGroup = 4,
    StreamBuffer = 5,
}

impl HandleKind {
    const fn from_tag(tag: u32) -> Option<Self> {
        match tag {
            1 => Some(Self::Task),
            2 => Some(Self::Queue),
            3 => Some(Self::Timer),
            4 => Some(Self::EventGroup),
            5 => Some(Self::StreamBuffer),
            _ => None,
        }
    }
}

/// 32-bit C-ABI compatible generational handle: `(kind_3 << 29) | (gen_21 << 8) | (slot_8 + 1)`.
///
/// Encoding `slot + 1` in the low byte guarantees the raw `u32` is always non-zero,
/// so C `NULL` (`0`) is never a valid handle. The 3-bit [`HandleKind`] tag prevents
/// cross-type handle aliasing through `void *` APIs such as `pvTimerGetTimerID`.
#[repr(transparent)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct GenHandle(NonZeroU32);

impl GenHandle {
    /// Packs `(kind, slot, gen)` into a non-zero 32-bit type-tagged generational handle.
    #[must_use]
    pub fn pack_typed(kind: HandleKind, slot: usize, generation: u32) -> Option<Self> {
        if slot >= MAX_TASKS || !(1..=MAX_GENERATION).contains(&generation) {
            return None;
        }
        let slot_u32 = u32::try_from(slot).ok()?.checked_add(1)?;
        let raw = (u32::from(kind as u8) << 29) | (generation << 8) | slot_u32;
        NonZeroU32::new(raw).map(Self)
    }

    /// Packs `(slot, gen)` as a [`HandleKind::Task`] handle.
    #[must_use]
    pub fn pack(slot: usize, generation: u32) -> Option<Self> {
        Self::pack_typed(HandleKind::Task, slot, generation)
    }

    /// Reconstructs a [`GenHandle`] from a raw 32-bit C-ABI value (`0` -> `Err(InvalidHandle)`).
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] if `raw == 0` or encodes an invalid kind/slot/generation.
    pub fn from_raw_u32(raw: u32) -> Result<Self, KernelError> {
        let nz = NonZeroU32::new(raw).ok_or(KernelError::InvalidHandle)?;
        let slot_plus_one = (raw & 0xFF) as usize;
        let generation = (raw >> 8) & MAX_GENERATION;
        let kind = HandleKind::from_tag(raw >> 29);
        if kind.is_none() || slot_plus_one == 0 || slot_plus_one > MAX_TASKS || generation == 0 {
            return Err(KernelError::InvalidHandle);
        }
        Ok(Self(nz))
    }

    /// Returns the raw non-zero 32-bit representation.
    #[must_use]
    pub const fn to_raw_u32(self) -> u32 {
        self.0.get()
    }

    /// Returns the object namespace tag.
    #[must_use]
    pub const fn kind(self) -> Option<HandleKind> {
        HandleKind::from_tag(self.0.get() >> 29)
    }

    /// Returns the zero-based arena slot index.
    #[must_use]
    pub const fn slot(self) -> usize {
        ((self.0.get() & 0xFF) as usize).saturating_sub(1)
    }

    /// Returns the 21-bit generation tag.
    #[must_use]
    pub const fn generation(self) -> u32 {
        (self.0.get() >> 8) & MAX_GENERATION
    }
}

/// Lifecycle state of a task slot in the kernel arena.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TaskState {
    Free,
    Ready,
    Delayed,
    OverflowDelayed,
    Suspended,
    Blocked,
}

/// Task-notification state matching `FreeRTOS` `ucNotifyState`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NotifyState {
    NotWaiting,
    Waiting,
    Notified,
}

/// Outcome of `xTaskNotifyWait`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NotifyWaitOutcome {
    Done { received: bool, value: u32 },
    Blocked,
}

/// Outcome of `ulTaskGenericNotifyTake`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NotifyTakeOutcome {
    Done(u32),
    Blocked,
}

/// Task Control Block metadata stored in [`KernelState`].
#[derive(Copy, Clone, Debug)]
pub struct TaskControlBlock {
    pub occupied: bool,
    pub generation: u32,
    pub name: [u8; 16],
    pub priority: u8,
    pub base_priority: u8,
    pub mutexes_held: u16,
    pub state: TaskState,
    pub entry: usize,
    pub arg: usize,
    pub stack_base: usize,
    pub stack_words: usize,
    pub stack_ptr: usize,
    pub heap_offset_u64: Option<usize>,
    pub event_waiter: Option<EventWaiter>,
    pub event_wait_result: Option<EventBits>,
    pub notify_value: u32,
    pub notify_state: NotifyState,
}

impl TaskControlBlock {
    const fn empty() -> Self {
        Self {
            occupied: false,
            generation: 1,
            name: [0; 16],
            priority: 0,
            base_priority: 0,
            mutexes_held: 0,
            state: TaskState::Free,
            entry: 0,
            arg: 0,
            stack_base: 0,
            stack_words: 0,
            stack_ptr: 0,
            heap_offset_u64: None,
            event_waiter: None,
            event_wait_result: None,
            notify_value: 0,
            notify_state: NotifyState::NotWaiting,
        }
    }
}

/// Safe, arena-backed `FreeRTOS` scheduler state.
pub struct KernelState {
    tasks: [TaskControlBlock; MAX_TASKS],
    nodes: [ListNode; MAX_TASKS],
    queues: [QueueSlot; MAX_QUEUES],
    timers: [TimerSlot; MAX_TIMERS],
    event_groups: [EventGroupEntry; MAX_EVENT_GROUPS],
    stream_buffers: [StreamBufferSlot; MAX_STREAM_BUFFERS],
    timer_service_task: Option<usize>,
    ready_lists: [IndexList; MAX_PRIORITIES],
    top_ready_priority_mask: u32,
    delayed_list: IndexList,
    overflow_delayed_list: IndexList,
    suspended_list: IndexList,
    current_task: Option<usize>,
    tick_count: TickType,
    scheduler_running: bool,
    scheduler_suspend_depth: u32,
    pending_ticks: u32,
    pended_calls: [Option<PendedFunctionCall>; MAX_PENDED_CALLS],
    pended_head: usize,
    pended_tail: usize,
    pended_len: usize,
    timer_cmds: [Option<TimerCommand>; MAX_TIMER_COMMANDS],
    timer_cmd_head: usize,
    timer_cmd_tail: usize,
    timer_cmd_len: usize,
    critical_nesting: u32,
}

impl Default for KernelState {
    fn default() -> Self {
        Self::new()
    }
}

impl KernelState {
    /// Constructs a fresh, empty [`KernelState`] without touching any globals.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            tasks: [TaskControlBlock::empty(); MAX_TASKS],
            nodes: [ListNode::new(); MAX_TASKS],
            queues: [QueueSlot::empty(); MAX_QUEUES],
            timers: [TimerSlot::empty(); MAX_TIMERS],
            event_groups: [EventGroupEntry::empty(); MAX_EVENT_GROUPS],
            stream_buffers: [StreamBufferSlot::empty(); MAX_STREAM_BUFFERS],
            timer_service_task: None,
            ready_lists: [IndexList::new(); MAX_PRIORITIES],
            top_ready_priority_mask: 0,
            delayed_list: IndexList::new(),
            overflow_delayed_list: IndexList::new(),
            suspended_list: IndexList::new(),
            current_task: None,
            tick_count: 0,
            scheduler_running: false,
            scheduler_suspend_depth: 0,
            pending_ticks: 0,
            pended_calls: [None; MAX_PENDED_CALLS],
            pended_head: 0,
            pended_tail: 0,
            pended_len: 0,
            timer_cmds: [None; MAX_TIMER_COMMANDS],
            timer_cmd_head: 0,
            timer_cmd_tail: 0,
            timer_cmd_len: 0,
            critical_nesting: 0,
        }
    }

    /// Creates a task in the arena and links it into the ready list for `priority`.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidPriority`] or [`KernelError::ArenaFull`].
    pub fn create_task(
        &mut self,
        name: &[u8],
        priority: u8,
        entry: usize,
        arg: usize,
        stack_base: usize,
        stack_words: usize,
    ) -> Result<GenHandle, KernelError> {
        if usize::from(priority) >= MAX_PRIORITIES {
            return Err(KernelError::InvalidPriority);
        }

        let slot = self
            .tasks
            .iter()
            .position(|t| !t.occupied)
            .ok_or(KernelError::ArenaFull)?;

        let generation = self.tasks.get(slot).map_or(1, |t| t.generation);
        let mut copied_name = [0u8; 16];
        let copy_len = name.len().min(copied_name.len());
        if let (Some(dst), Some(src)) = (copied_name.get_mut(..copy_len), name.get(..copy_len)) {
            dst.copy_from_slice(src);
        }

        if let Some(tcb) = self.tasks.get_mut(slot) {
            *tcb = TaskControlBlock {
                occupied: true,
                generation,
                name: copied_name,
                priority,
                base_priority: priority,
                mutexes_held: 0,
                state: TaskState::Ready,
                entry,
                arg,
                stack_base,
                stack_words,
                stack_ptr: stack_base,
                heap_offset_u64: None,
                event_waiter: None,
                event_wait_result: None,
                notify_value: 0,
                notify_state: NotifyState::NotWaiting,
            };
        }
        if let Some(node) = self.nodes.get_mut(slot) {
            *node = ListNode::new();
        }
        self.link_ready(slot, priority);

        GenHandle::pack(slot, generation).ok_or(KernelError::InvalidHandle)
    }

    /// Resolves a [`GenHandle`] to its arena slot, rejecting stale or invalid handles.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn resolve_task(&self, handle: GenHandle) -> Result<usize, KernelError> {
        if handle.kind() != Some(HandleKind::Task) {
            return Err(KernelError::InvalidHandle);
        }
        let slot = handle.slot();
        let tcb = self.tasks.get(slot).ok_or(KernelError::InvalidHandle)?;
        if !tcb.occupied || tcb.generation != handle.generation() {
            return Err(KernelError::StaleHandle);
        }
        Ok(slot)
    }

    /// Deletes a task by handle (or the current task if `handle` is `None`), bumping
    /// the slot's generation so any existing handle becomes stale.
    ///
    /// # Errors
    /// Returns [`KernelError::StaleHandle`], [`KernelError::InvalidHandle`], or
    /// [`KernelError::SchedulerNotStarted`].
    pub fn delete_task(&mut self, handle: Option<GenHandle>) -> Result<(), KernelError> {
        let slot = match handle {
            Some(h) => self.resolve_task(h)?,
            None => self.current_task.ok_or(KernelError::SchedulerNotStarted)?,
        };

        self.unlink_current_list(slot);
        self.clear_stream_waiter(slot);
        if let Some(tcb) = self.tasks.get_mut(slot) {
            tcb.occupied = false;
            tcb.state = TaskState::Free;
            tcb.generation = next_generation(tcb.generation);
        }

        if self.current_task == Some(slot) {
            self.current_task = self.pick_highest_ready_slot();
        }
        Ok(())
    }

    /// Starts the scheduler by selecting the highest-priority ready task.
    ///
    /// # Errors
    /// Returns [`KernelError::NoReadyTask`] if no ready task exists.
    pub fn start_scheduler(&mut self) -> Result<GenHandle, KernelError> {
        let slot = self
            .pick_highest_ready_slot()
            .ok_or(KernelError::NoReadyTask)?;
        self.current_task = Some(slot);
        self.scheduler_running = true;
        let generation = self.tasks.get(slot).map_or(1, |t| t.generation);
        GenHandle::pack(slot, generation).ok_or(KernelError::InvalidHandle)
    }

    /// Returns `true` if a ready task has strictly higher priority than `current_task`.
    #[must_use]
    pub fn has_higher_ready_than_current(&self) -> bool {
        let Some(highest) = self.highest_ready_priority() else {
            return false;
        };
        let cur_prio = self
            .current_task
            .and_then(|c| self.tasks.get(c))
            .map_or(0, |t| t.priority);
        highest > cur_prio
    }

    /// Selects the next task to run: highest non-empty priority, rotating FIFO round-robin
    /// if the current task is still ready at that same priority.
    pub fn select_next_task(&mut self) -> Option<GenHandle> {
        if self.scheduler_suspend_depth > 0 {
            return self.current_handle();
        }
        let highest_prio = self.highest_ready_priority()?;
        let prio_idx = usize::from(highest_prio);

        let should_rotate = self.current_task.is_some_and(|cur_slot| {
            let is_ready = self.tasks.get(cur_slot).is_some_and(|t| {
                t.occupied && t.state == TaskState::Ready && t.priority == highest_prio
            });
            let is_front = self
                .ready_lists
                .get(prio_idx)
                .is_some_and(|l| l.peek_front() == Some(cur_slot));
            is_ready && is_front
        });
        if let Some(list) = self.ready_lists.get_mut(prio_idx).filter(|_| should_rotate) {
            list.rotate_front_to_back(&mut self.nodes, ListId::Ready(highest_prio));
        }

        let next_slot = self.ready_lists.get(prio_idx)?.peek_front()?;
        self.current_task = Some(next_slot);
        let generation = self.tasks.get(next_slot)?.generation;
        GenHandle::pack(next_slot, generation)
    }

    /// Delays the current task for `ticks` ticks (`0` yields via round-robin rotation).
    ///
    /// # Errors
    /// Returns [`KernelError::SchedulerNotStarted`] if no task is currently running.
    pub fn delay_current(&mut self, ticks: TickType) -> Result<(), KernelError> {
        let slot = self.current_task.ok_or(KernelError::SchedulerNotStarted)?;
        if ticks == 0 {
            let Some(tcb) = self.tasks.get(slot) else {
                return Err(KernelError::InvalidHandle);
            };
            let prio = tcb.priority;
            let prio_idx = usize::from(prio);
            let is_ready = tcb.state == TaskState::Ready;
            if let Some(list) = self
                .ready_lists
                .get_mut(prio_idx)
                .filter(|l| is_ready && l.peek_front() == Some(slot))
            {
                list.rotate_front_to_back(&mut self.nodes, ListId::Ready(prio));
                self.current_task = self.pick_highest_ready_slot();
            }
            return Ok(());
        }

        let wake_tick = self.tick_count.wrapping_add(ticks);
        self.unlink_current_list(slot);
        if wake_tick < self.tick_count {
            if let Some(tcb) = self.tasks.get_mut(slot) {
                tcb.state = TaskState::OverflowDelayed;
            }
            self.overflow_delayed_list.insert_sorted(
                &mut self.nodes,
                slot,
                ListId::OverflowDelayed,
                wake_tick,
            );
        } else {
            if let Some(tcb) = self.tasks.get_mut(slot) {
                tcb.state = TaskState::Delayed;
            }
            self.delayed_list
                .insert_sorted(&mut self.nodes, slot, ListId::Delayed, wake_tick);
        }

        self.current_task = self.pick_highest_ready_slot();
        Ok(())
    }

    /// Advances the tick counter by 1, swapping delayed/overflow-delayed lists on wrap-around
    /// and waking all tasks whose wake tick has arrived. Returns `true` if preemption is needed.
    pub fn advance_tick(&mut self) -> bool {
        if self.scheduler_suspend_depth > 0 {
            self.pending_ticks = self.pending_ticks.saturating_add(1);
            return false;
        }
        self.advance_tick_unconditionally()
    }

    fn advance_tick_unconditionally(&mut self) -> bool {
        self.tick_count = self.tick_count.wrapping_add(1);
        if self.tick_count == 0 {
            core::mem::swap(&mut self.delayed_list, &mut self.overflow_delayed_list);
            let mut cur = self.delayed_list.peek_front();
            while let Some(idx) = cur {
                if let Some(node) = self.nodes.get_mut(idx) {
                    node.list_id = Some(ListId::Delayed);
                    cur = node.next;
                } else {
                    break;
                }
                if let Some(tcb) = self.tasks.get_mut(idx) {
                    tcb.state = TaskState::Delayed;
                }
            }
        }

        let mut woke_higher_or_equal = false;
        while let Some(front) = self.delayed_list.peek_front() {
            let sort_key = self.nodes.get(front).map_or(TickType::MAX, |n| n.sort_key);
            if sort_key > self.tick_count {
                break;
            }
            self.delayed_list.pop_front(&mut self.nodes);
            self.clear_stream_waiter(front);
            let prio = self.tasks.get(front).map_or(0, |t| {
                // Handled below via mutable borrow.
                t.priority
            });
            if let Some(tcb) = self.tasks.get_mut(front) {
                tcb.state = TaskState::Ready;
            }
            self.link_ready(front, prio);
            if let Some(cur) = self.current_task {
                let cur_prio = self.tasks.get(cur).map_or(0, |t| t.priority);
                if prio >= cur_prio {
                    woke_higher_or_equal = true;
                }
            } else {
                woke_higher_or_equal = true;
            }
        }
        let should_slice = self.scheduler_running
            && self.highest_ready_priority().is_some_and(|p| {
                self.ready_lists
                    .get(usize::from(p))
                    .is_some_and(|l| l.len() > 1)
            });
        if should_slice {
            woke_higher_or_equal = true;
        }
        if self.has_due_timer() && self.wake_timer_service_task() {
            woke_higher_or_equal = true;
        }
        woke_higher_or_equal
    }

    /// Sets `stack_ptr` and optional `heap_offset_u64` for a newly created task.
    pub fn set_task_stack(
        &mut self,
        handle: GenHandle,
        stack_ptr: usize,
        heap_offset: Option<usize>,
    ) {
        if let Some(tcb) = self
            .resolve_task(handle)
            .ok()
            .and_then(|slot| self.tasks.get_mut(slot))
        {
            tcb.stack_ptr = stack_ptr;
            tcb.heap_offset_u64 = heap_offset;
        }
    }

    /// Returns the `heap_offset_u64` for `handle` (or `current_task` if `None`), if any.
    #[must_use]
    pub fn task_heap_offset(&self, handle: Option<GenHandle>) -> Option<usize> {
        let slot = match handle {
            Some(h) => self.resolve_task(h).ok()?,
            None => self.current_task?,
        };
        self.tasks.get(slot).and_then(|t| t.heap_offset_u64)
    }

    /// Returns a raw pointer to the current task's `stack_ptr` field for the context-switch port.
    pub fn current_stack_ptr_mut(&mut self) -> Option<*mut usize> {
        let slot = self.current_task?;
        self.tasks
            .get_mut(slot)
            .map(|tcb| core::ptr::from_mut(&mut tcb.stack_ptr))
    }

    /// Checks whether `current_sp` for `slot` stays within `[stack_base + 64, stack_end]`.
    #[must_use]
    pub fn check_stack_bounds(&self, slot: usize, current_sp: usize) -> bool {
        let Some(tcb) = self.tasks.get(slot) else {
            return false;
        };
        if tcb.stack_base == 0 || tcb.stack_words == 0 {
            return true;
        }
        let stack_end = tcb
            .stack_base
            .saturating_add(tcb.stack_words.saturating_mul(4));
        let min_sp = tcb.stack_base.saturating_add(MIN_SWITCH_HEADROOM_BYTES);
        current_sp >= min_sp && current_sp <= stack_end
    }

    /// Checks stack bounds and returns `(stack_base, bounds_ok)` for the current task.
    #[must_use]
    pub fn current_stack_check_info(&self) -> Option<(usize, bool)> {
        let slot = self.current_task?;
        let tcb = self.tasks.get(slot)?;
        let ok = self.check_stack_bounds(slot, tcb.stack_ptr);
        Some((tcb.stack_base, ok))
    }

    /// Returns `(stack_base, stack_words)` for `handle` (or the current task if `None`).
    #[must_use]
    pub fn task_stack_info(&self, handle: Option<GenHandle>) -> Option<(usize, usize)> {
        let slot = match handle {
            Some(h) => self.resolve_task(h).ok()?,
            None => self.current_task?,
        };
        let tcb = self.tasks.get(slot)?;
        if tcb.stack_base == 0 || tcb.stack_words == 0 {
            return None;
        }
        Some((tcb.stack_base, tcb.stack_words))
    }

    /// Checks `current_sp` against the task owning `sp_ptr` (i.e. `CURRENT_TCB_SP_PTR`)
    /// before a context-switch frame push, returning `(handle, stack_base, bounds_ok)`.
    #[must_use]
    pub fn stack_guard_info_for_sp_ptr(
        &self,
        sp_ptr: usize,
        current_sp: usize,
    ) -> Option<(GenHandle, usize, bool)> {
        let slot = self
            .tasks
            .iter()
            .position(|t| t.occupied && core::ptr::addr_of!(t.stack_ptr) as usize == sp_ptr)
            .or(self.current_task)?;
        let tcb = self.tasks.get(slot)?;
        let handle = GenHandle::pack(slot, tcb.generation)?;
        let ok = self.check_stack_bounds(slot, current_sp);
        Some((handle, tcb.stack_base, ok))
    }

    /// Suspends the specified task (or current task when `handle` is `None`).
    ///
    /// # Errors
    /// Returns [`KernelError`] if the handle is invalid/stale or already suspended.
    pub fn suspend_task(&mut self, handle: Option<GenHandle>) -> Result<(), KernelError> {
        let slot = match handle {
            Some(h) => self.resolve_task(h)?,
            None => self.current_task.ok_or(KernelError::SchedulerNotStarted)?,
        };
        if self.tasks.get(slot).map(|t| t.state) == Some(TaskState::Suspended) {
            return Err(KernelError::AlreadySuspended);
        }
        self.unlink_current_list(slot);
        self.clear_stream_waiter(slot);
        if let Some(tcb) = self.tasks.get_mut(slot) {
            tcb.state = TaskState::Suspended;
        }
        self.suspended_list
            .push_back(&mut self.nodes, slot, ListId::Suspended);
        if self.current_task == Some(slot) {
            self.current_task = self.pick_highest_ready_slot();
        }
        Ok(())
    }

    /// Resumes a suspended task back to its ready list.
    ///
    /// # Errors
    /// Returns [`KernelError`] if the handle is invalid/stale or not suspended.
    pub fn resume_task(&mut self, handle: GenHandle) -> Result<(), KernelError> {
        let slot = self.resolve_task(handle)?;
        if self.tasks.get(slot).map(|t| t.state) != Some(TaskState::Suspended) {
            return Err(KernelError::NotSuspended);
        }
        self.suspended_list
            .remove(&mut self.nodes, slot, ListId::Suspended);
        let prio = if let Some(tcb) = self.tasks.get_mut(slot) {
            tcb.state = TaskState::Ready;
            tcb.priority
        } else {
            return Err(KernelError::InvalidHandle);
        };
        self.link_ready(slot, prio);
        Ok(())
    }

    /// Returns the current tick count.
    #[must_use]
    pub const fn tick_count(&self) -> TickType {
        self.tick_count
    }

    /// Sets the tick count (for deterministic wrap-around testing).
    pub fn set_tick_count_for_test(&mut self, tick: TickType) {
        self.tick_count = tick;
    }

    /// Returns the currently running task handle, if any.
    #[must_use]
    pub fn current_handle(&self) -> Option<GenHandle> {
        let slot = self.current_task?;
        let tcb = self.tasks.get(slot)?;
        if tcb.occupied {
            GenHandle::pack(slot, tcb.generation)
        } else {
            None
        }
    }

    /// Increments critical-section nesting depth.
    pub fn enter_critical(&mut self) {
        self.critical_nesting = self.critical_nesting.saturating_add(1);
    }

    /// Decrements critical-section nesting depth.
    pub fn exit_critical(&mut self) {
        self.critical_nesting = self.critical_nesting.saturating_sub(1);
    }

    /// Returns a read-only reference to a TCB by handle.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn task_info(&self, handle: GenHandle) -> Result<&TaskControlBlock, KernelError> {
        let slot = self.resolve_task(handle)?;
        self.tasks.get(slot).ok_or(KernelError::InvalidHandle)
    }

    fn highest_ready_priority(&self) -> Option<u8> {
        if self.top_ready_priority_mask == 0 {
            None
        } else {
            let lz = u8::try_from(self.top_ready_priority_mask.leading_zeros()).ok()?;
            31u8.checked_sub(lz)
        }
    }

    fn pick_highest_ready_slot(&self) -> Option<usize> {
        let prio = self.highest_ready_priority()?;
        self.ready_lists.get(usize::from(prio))?.peek_front()
    }

    fn link_ready(&mut self, slot: usize, prio: u8) {
        if let Some(list) = self.ready_lists.get_mut(usize::from(prio)) {
            list.push_back(&mut self.nodes, slot, ListId::Ready(prio));
            self.top_ready_priority_mask |= 1u32 << prio;
        }
    }

    fn unlink_current_list(&mut self, slot: usize) {
        let Some(list_id) = self.nodes.get(slot).and_then(|n| n.list_id) else {
            return;
        };
        match list_id {
            ListId::Ready(prio) => {
                if let Some(list) = self.ready_lists.get_mut(usize::from(prio)) {
                    list.remove(&mut self.nodes, slot, ListId::Ready(prio));
                    if list.is_empty() {
                        self.top_ready_priority_mask &= !(1u32 << prio);
                    }
                }
            }
            ListId::Delayed => {
                self.delayed_list
                    .remove(&mut self.nodes, slot, ListId::Delayed);
            }
            ListId::OverflowDelayed => {
                self.overflow_delayed_list
                    .remove(&mut self.nodes, slot, ListId::OverflowDelayed);
            }
            ListId::Suspended => {
                self.suspended_list
                    .remove(&mut self.nodes, slot, ListId::Suspended);
            }
            ListId::WaitSend(q_idx) => {
                if let Some(q) = self.queues.get_mut(usize::from(q_idx)) {
                    q.wait_send
                        .remove(&mut self.nodes, slot, ListId::WaitSend(q_idx));
                }
            }
            ListId::WaitReceive(q_idx) => {
                if let Some(q) = self.queues.get_mut(usize::from(q_idx)) {
                    q.wait_recv
                        .remove(&mut self.nodes, slot, ListId::WaitReceive(q_idx));
                }
            }
        }
    }

    /// Returns the currently running task slot index, if any.
    #[must_use]
    pub const fn current_slot(&self) -> Option<usize> {
        self.current_task
    }

    /// Creates a standard `FreeRTOS` FIFO queue (`QueueKind::Base`).
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidQueueConfig`] or [`KernelError::ArenaFull`].
    pub fn create_queue(
        &mut self,
        capacity: usize,
        item_size: usize,
    ) -> Result<GenHandle, KernelError> {
        self.create_queue_with_kind(capacity, item_size, QueueKind::Base)
    }

    /// Creates a `FreeRTOS` binary semaphore (empty initially, 1-slot, 0-byte items).
    ///
    /// # Errors
    /// Returns [`KernelError::ArenaFull`].
    pub fn create_binary_semaphore(&mut self) -> Result<GenHandle, KernelError> {
        self.create_queue_with_kind(1, 0, QueueKind::BinarySemaphore)
    }

    /// Creates a `FreeRTOS` priority-inheritance mutex (available initially).
    ///
    /// # Errors
    /// Returns [`KernelError::ArenaFull`].
    pub fn create_mutex(&mut self) -> Result<GenHandle, KernelError> {
        self.create_queue_with_kind(1, 0, QueueKind::Mutex)
    }

    /// Creates a queue/semaphore/mutex of the given [`QueueKind`].
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidQueueConfig`] or [`KernelError::ArenaFull`].
    pub fn create_queue_with_kind(
        &mut self,
        capacity: usize,
        item_size: usize,
        kind: QueueKind,
    ) -> Result<GenHandle, KernelError> {
        if capacity == 0 {
            return Err(KernelError::InvalidQueueConfig);
        }
        let total_bytes = capacity
            .checked_mul(item_size)
            .ok_or(KernelError::InvalidQueueConfig)?;
        if total_bytes > MAX_QUEUE_BYTES {
            return Err(KernelError::InvalidQueueConfig);
        }

        let slot = self
            .queues
            .iter()
            .position(|q| !q.occupied)
            .ok_or(KernelError::ArenaFull)?;

        let generation = self.queues.get(slot).map_or(1, |q| q.generation);
        let initial_len = usize::from(matches!(kind, QueueKind::Mutex | QueueKind::RecursiveMutex));
        if let Some(q) = self.queues.get_mut(slot) {
            *q = QueueSlot {
                occupied: true,
                generation,
                kind,
                capacity,
                item_size,
                len: initial_len,
                head: 0,
                tail: 0,
                buffer: [0; MAX_QUEUE_BYTES],
                wait_send: IndexList::new(),
                wait_recv: IndexList::new(),
                mutex_holder: None,
                recursive_count: 0,
            };
        }
        GenHandle::pack_typed(HandleKind::Queue, slot, generation).ok_or(KernelError::InvalidHandle)
    }

    /// Resolves a queue [`GenHandle`] to its arena slot.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn resolve_queue(&self, handle: GenHandle) -> Result<usize, KernelError> {
        if handle.kind() != Some(HandleKind::Queue) {
            return Err(KernelError::InvalidHandle);
        }
        let slot = handle.slot();
        let q = self.queues.get(slot).ok_or(KernelError::InvalidHandle)?;
        if !q.occupied || q.generation != handle.generation() {
            return Err(KernelError::StaleHandle);
        }
        Ok(slot)
    }

    /// Sends an item to a queue or gives a semaphore/mutex from task context.
    ///
    /// # Errors
    /// Returns [`KernelError`] on invalid/stale handle, item size mismatch, or full queue.
    pub fn queue_send(
        &mut self,
        handle: GenHandle,
        item: &[u8],
        timeout: TickType,
        send_to_front: bool,
    ) -> Result<QueueOutcome, KernelError> {
        let q_slot = self.resolve_queue(handle)?;
        let kind = self.queues.get(q_slot).map(|q| q.kind);
        if kind == Some(QueueKind::Mutex) {
            let cur = self.current_task.ok_or(KernelError::SchedulerNotStarted)?;
            self.give_mutex_for_slot(handle, cur)?;
            return Ok(QueueOutcome::Completed);
        }

        let item_size = self.queues.get(q_slot).map_or(0, |q| q.item_size);
        if item.len() != item_size {
            return Err(KernelError::InvalidQueueConfig);
        }

        let is_full = self.queues.get(q_slot).is_none_or(|q| q.len >= q.capacity);
        if is_full {
            if timeout == 0 {
                return Err(KernelError::QueueFull);
            }
            let cur = self.current_task.ok_or(KernelError::SchedulerNotStarted)?;
            self.block_current_on_queue_send(cur, q_slot)?;
            return Ok(QueueOutcome::Blocked);
        }

        self.push_queue_item(q_slot, item, send_to_front);
        let _woken: bool = self.wake_highest_queue_waiter(q_slot, false);
        Ok(QueueOutcome::Completed)
    }

    /// Non-blocking ISR send; returns `true` if a higher-priority task was woken.
    ///
    /// # Errors
    /// Returns [`KernelError`] on invalid/stale handle, item size mismatch, or full queue.
    pub fn queue_send_from_isr(
        &mut self,
        handle: GenHandle,
        item: &[u8],
        send_to_front: bool,
    ) -> Result<bool, KernelError> {
        let q_slot = self.resolve_queue(handle)?;
        let item_size = self.queues.get(q_slot).map_or(0, |q| q.item_size);
        if item.len() != item_size {
            return Err(KernelError::InvalidQueueConfig);
        }
        let is_full = self.queues.get(q_slot).is_none_or(|q| q.len >= q.capacity);
        if is_full {
            return Err(KernelError::QueueFull);
        }
        self.push_queue_item(q_slot, item, send_to_front);
        Ok(self.wake_highest_queue_waiter(q_slot, false))
    }

    /// Receives an item from a queue or takes a semaphore from task context.
    ///
    /// # Errors
    /// Returns [`KernelError`] on invalid/stale handle, buffer size mismatch, or empty queue.
    pub fn queue_receive(
        &mut self,
        handle: GenHandle,
        buf: &mut [u8],
        timeout: TickType,
    ) -> Result<QueueOutcome, KernelError> {
        let q_slot = self.resolve_queue(handle)?;
        let kind = self.queues.get(q_slot).map(|q| q.kind);
        if kind == Some(QueueKind::Mutex) {
            return self.take_mutex(handle, timeout);
        }

        let item_size = self.queues.get(q_slot).map_or(0, |q| q.item_size);
        if buf.len() != item_size {
            return Err(KernelError::InvalidQueueConfig);
        }

        let is_empty = self.queues.get(q_slot).is_none_or(|q| q.len == 0);
        if is_empty {
            if timeout == 0 {
                return Err(KernelError::QueueEmpty);
            }
            let cur = self.current_task.ok_or(KernelError::SchedulerNotStarted)?;
            self.block_current_on_queue_recv(cur, q_slot)?;
            return Ok(QueueOutcome::Blocked);
        }

        self.pop_queue_item(q_slot, buf);
        let _woken: bool = self.wake_highest_queue_waiter(q_slot, true);
        Ok(QueueOutcome::Completed)
    }

    /// Non-blocking ISR receive; returns `true` if a higher-priority task was woken.
    ///
    /// # Errors
    /// Returns [`KernelError`] on invalid/stale handle, buffer size mismatch, or empty queue.
    pub fn queue_receive_from_isr(
        &mut self,
        handle: GenHandle,
        buf: &mut [u8],
    ) -> Result<bool, KernelError> {
        let q_slot = self.resolve_queue(handle)?;
        let item_size = self.queues.get(q_slot).map_or(0, |q| q.item_size);
        if buf.len() != item_size {
            return Err(KernelError::InvalidQueueConfig);
        }
        let is_empty = self.queues.get(q_slot).is_none_or(|q| q.len == 0);
        if is_empty {
            return Err(KernelError::QueueEmpty);
        }
        self.pop_queue_item(q_slot, buf);
        Ok(self.wake_highest_queue_waiter(q_slot, true))
    }

    /// Acquires a priority-inheritance mutex for the current task.
    ///
    /// # Errors
    /// Returns [`KernelError`] on invalid/stale handle, non-mutex queue, or empty/blocked with `timeout == 0`.
    pub fn take_mutex(
        &mut self,
        handle: GenHandle,
        timeout: TickType,
    ) -> Result<QueueOutcome, KernelError> {
        let q_slot = self.resolve_queue(handle)?;
        let cur = self.current_task.ok_or(KernelError::SchedulerNotStarted)?;
        let holder = {
            let q = self.queues.get(q_slot).ok_or(KernelError::InvalidHandle)?;
            if q.kind != QueueKind::Mutex {
                return Err(KernelError::InvalidQueueConfig);
            }
            q.mutex_holder
        };

        if let Some(holder_slot) = holder {
            if timeout == 0 {
                return Err(KernelError::QueueEmpty);
            }
            let cur_prio = self.tasks.get(cur).map_or(0, |t| t.priority);
            let holder_prio = self.tasks.get(holder_slot).map_or(0, |t| t.priority);
            if holder_prio < cur_prio {
                self.set_effective_priority(holder_slot, cur_prio);
            }
            self.block_current_on_queue_recv(cur, q_slot)?;
            return Ok(QueueOutcome::Blocked);
        }

        if let Some(q) = self.queues.get_mut(q_slot) {
            q.mutex_holder = Some(cur);
            q.len = 0;
        }
        if let Some(tcb) = self.tasks.get_mut(cur) {
            tcb.mutexes_held = tcb.mutexes_held.saturating_add(1);
        }
        Ok(QueueOutcome::Completed)
    }

    /// Releases a priority-inheritance mutex held by `holder_slot`, restoring
    /// `base_priority` only when `mutexes_held` reaches `0`.
    ///
    /// # Errors
    /// Returns [`KernelError`] if the handle is invalid/stale or `holder_slot` is not the owner.
    pub fn give_mutex_for_slot(
        &mut self,
        handle: GenHandle,
        holder_slot: usize,
    ) -> Result<(), KernelError> {
        let q_slot = self.resolve_queue(handle)?;
        let current_holder = self
            .queues
            .get(q_slot)
            .ok_or(KernelError::InvalidHandle)?
            .mutex_holder;
        if current_holder != Some(holder_slot) {
            return Err(KernelError::NotMutexOwner);
        }

        let should_restore = if let Some(tcb) = self.tasks.get_mut(holder_slot) {
            tcb.mutexes_held = tcb.mutexes_held.saturating_sub(1);
            if tcb.mutexes_held == 0 && tcb.priority != tcb.base_priority {
                Some(tcb.base_priority)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(base_prio) = should_restore {
            self.set_effective_priority(holder_slot, base_prio);
        }

        let waiter = self
            .queues
            .get_mut(q_slot)
            .and_then(|q| q.wait_recv.pop_front(&mut self.nodes));

        if let Some(w_slot) = waiter {
            if let Some(q) = self.queues.get_mut(q_slot) {
                q.mutex_holder = Some(w_slot);
                q.len = 0;
                if q.kind == QueueKind::RecursiveMutex {
                    q.recursive_count = 1;
                }
            }
            if let Some(w_tcb) = self.tasks.get_mut(w_slot) {
                w_tcb.mutexes_held = w_tcb.mutexes_held.saturating_add(1);
                w_tcb.state = TaskState::Ready;
                let w_prio = w_tcb.priority;
                self.link_ready(w_slot, w_prio);
            }
            self.current_task = self.pick_highest_ready_slot();
        } else if let Some(q) = self.queues.get_mut(q_slot) {
            q.mutex_holder = None;
            q.len = 1;
        }
        Ok(())
    }

    /// Registers the dedicated timer service task slot.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] when `handle` is not a live task.
    pub fn register_timer_service_task(&mut self, handle: GenHandle) -> Result<(), KernelError> {
        let slot = self.resolve_task(handle)?;
        self.timer_service_task = Some(slot);
        Ok(())
    }

    /// Suspends the scheduler (nested depth tracked; ticks are queued into `pending_ticks`).
    pub fn suspend_all(&mut self) {
        self.scheduler_suspend_depth = self.scheduler_suspend_depth.saturating_add(1);
    }

    /// Resumes the scheduler; replays any pended ticks when depth reaches `0`.
    /// Returns `true` if a context switch is needed.
    pub fn resume_all(&mut self) -> bool {
        if self.scheduler_suspend_depth == 0 {
            return false;
        }
        self.scheduler_suspend_depth = self.scheduler_suspend_depth.saturating_sub(1);
        if self.scheduler_suspend_depth > 0 {
            return false;
        }
        let mut need_yield = false;
        let pending = self.pending_ticks;
        self.pending_ticks = 0;
        for _ in 0..pending {
            if self.advance_tick_unconditionally() {
                need_yield = true;
            }
        }
        if self.has_higher_ready_than_current() {
            need_yield = true;
        }
        need_yield
    }

    /// Returns `FreeRTOS` scheduler state: `0` = suspended, `1` = not started, `2` = running.
    #[must_use]
    pub const fn scheduler_state(&self) -> crate::types::BaseType {
        if !self.scheduler_running {
            1
        } else if self.scheduler_suspend_depth > 0 {
            0
        } else {
            2
        }
    }

    /// Returns the effective priority of `handle` (or current task when `None`).
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`], [`KernelError::StaleHandle`], or [`KernelError::SchedulerNotStarted`].
    pub fn task_priority(&self, handle: Option<GenHandle>) -> Result<u8, KernelError> {
        let slot = match handle {
            Some(h) => self.resolve_task(h)?,
            None => self.current_task.ok_or(KernelError::SchedulerNotStarted)?,
        };
        Ok(self
            .tasks
            .get(slot)
            .ok_or(KernelError::InvalidHandle)?
            .priority)
    }

    /// Sets `base_priority` (and effective `priority` unless boosted by a mutex) for `handle`
    /// (or current task when `None`). Returns `true` if a yield is needed.
    ///
    /// # Errors
    /// Returns [`KernelError`] on invalid priority or invalid/stale handle.
    pub fn set_task_priority(
        &mut self,
        handle: Option<GenHandle>,
        new_prio: u8,
    ) -> Result<bool, KernelError> {
        if usize::from(new_prio) >= MAX_PRIORITIES {
            return Err(KernelError::InvalidPriority);
        }
        let slot = match handle {
            Some(h) => self.resolve_task(h)?,
            None => self.current_task.ok_or(KernelError::SchedulerNotStarted)?,
        };
        let (old_prio, mutexes_held) = {
            let tcb = self.tasks.get(slot).ok_or(KernelError::InvalidHandle)?;
            (tcb.priority, tcb.mutexes_held)
        };
        if let Some(tcb) = self.tasks.get_mut(slot) {
            tcb.base_priority = new_prio;
        }
        let effective = if mutexes_held > 0 {
            old_prio.max(new_prio)
        } else {
            new_prio
        };
        if effective != old_prio {
            self.set_effective_priority(slot, effective);
        }
        Ok(self.has_higher_ready_than_current() || self.current_task == Some(slot))
    }

    /// Returns `FreeRTOS` `eTaskState`: `0`=Running, `1`=Ready, `2`=Blocked, `3`=Suspended, `4`=Deleted.
    #[must_use]
    pub fn task_state_code(&self, handle: GenHandle) -> crate::types::BaseType {
        let Ok(slot) = self.resolve_task(handle) else {
            return 4;
        };
        if self.current_task == Some(slot) {
            return 0;
        }
        match self.tasks.get(slot).map(|t| t.state) {
            Some(TaskState::Ready) => 1,
            Some(TaskState::Delayed | TaskState::OverflowDelayed | TaskState::Blocked) => 2,
            Some(TaskState::Suspended) => 3,
            Some(TaskState::Free) | None => 4,
        }
    }

    /// Returns a pointer to the task's NUL-terminated name buffer (valid while `KernelState` lives).
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn task_name_ptr(&self, handle: Option<GenHandle>) -> Result<*const u8, KernelError> {
        let slot = match handle {
            Some(h) => self.resolve_task(h)?,
            None => self.current_task.ok_or(KernelError::SchedulerNotStarted)?,
        };
        let tcb = self.tasks.get(slot).ok_or(KernelError::InvalidHandle)?;
        Ok(tcb.name.as_ptr())
    }

    /// Returns the number of currently occupied tasks in the arena.
    #[must_use]
    pub fn num_tasks(&self) -> usize {
        self.tasks.iter().filter(|t| t.occupied).count()
    }

    /// Unblocks a delayed or blocked task immediately, returning `true` if it preempts current.
    ///
    /// # Errors
    /// Returns [`KernelError`] if handle is invalid/stale or task is not blocked/delayed.
    pub fn abort_delay(&mut self, handle: GenHandle) -> Result<bool, KernelError> {
        let slot = self.resolve_task(handle)?;
        let state = self
            .tasks
            .get(slot)
            .ok_or(KernelError::InvalidHandle)?
            .state;
        if !matches!(
            state,
            TaskState::Delayed | TaskState::OverflowDelayed | TaskState::Blocked
        ) {
            return Err(KernelError::NotSuspended);
        }
        self.unlink_current_list(slot);
        let prio = self.tasks.get(slot).map_or(0, |t| t.priority);
        if let Some(tcb) = self.tasks.get_mut(slot) {
            tcb.state = TaskState::Ready;
        }
        self.link_ready(slot, prio);
        Ok(self.has_higher_ready_than_current())
    }

    /// Creates a counting semaphore with `max_count` and `initial_count`.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidQueueConfig`] or [`KernelError::ArenaFull`].
    pub fn create_counting_semaphore(
        &mut self,
        max_count: usize,
        initial_count: usize,
    ) -> Result<GenHandle, KernelError> {
        if max_count == 0 || initial_count > max_count {
            return Err(KernelError::InvalidQueueConfig);
        }
        let handle = self.create_queue_with_kind(max_count, 0, QueueKind::CountingSemaphore)?;
        let slot = self.resolve_queue(handle)?;
        if let Some(q) = self.queues.get_mut(slot) {
            q.len = initial_count;
        }
        Ok(handle)
    }

    /// Peeks at the front item of a queue without removing it.
    ///
    /// # Errors
    /// Returns [`KernelError::QueueEmpty`] if empty or [`KernelError::InvalidHandle`].
    pub fn queue_peek(&self, handle: GenHandle, out_buf: &mut [u8]) -> Result<(), KernelError> {
        let q_slot = self.resolve_queue(handle)?;
        let q = self.queues.get(q_slot).ok_or(KernelError::InvalidHandle)?;
        if q.len == 0 {
            return Err(KernelError::QueueEmpty);
        }
        if q.item_size > 0 {
            if out_buf.len() < q.item_size {
                return Err(KernelError::InvalidQueueConfig);
            }
            let offset = q.head.saturating_mul(q.item_size);
            let end = offset.saturating_add(q.item_size);
            let src = q
                .buffer
                .get(offset..end)
                .ok_or(KernelError::InvalidQueueConfig)?;
            if let Some(dst) = out_buf.get_mut(..q.item_size) {
                dst.copy_from_slice(src);
            }
        }
        Ok(())
    }

    /// Resets a queue to empty (or available for mutexes), waking any send waiters.
    /// Returns `true` if a higher-priority waiter was woken.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn queue_reset(
        &mut self,
        handle: GenHandle,
        _new_queue: bool,
    ) -> Result<bool, KernelError> {
        let q_slot = self.resolve_queue(handle)?;
        let kind = self
            .queues
            .get(q_slot)
            .ok_or(KernelError::InvalidHandle)?
            .kind;
        if let Some(q) = self.queues.get_mut(q_slot) {
            q.head = 0;
            q.tail = 0;
            q.len = usize::from(matches!(kind, QueueKind::Mutex | QueueKind::RecursiveMutex));
            q.mutex_holder = None;
            q.recursive_count = 0;
        }
        while let Some(w_slot) = self
            .queues
            .get_mut(q_slot)
            .and_then(|q| q.wait_send.pop_front(&mut self.nodes))
        {
            let prio = self.tasks.get(w_slot).map_or(0, |t| t.priority);
            if let Some(tcb) = self.tasks.get_mut(w_slot) {
                tcb.state = TaskState::Ready;
            }
            self.link_ready(w_slot, prio);
        }
        Ok(self.has_higher_ready_than_current())
    }

    /// Deletes a queue/semaphore/mutex, freeing its arena slot and bumping generation.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn delete_queue(&mut self, handle: GenHandle) -> Result<(), KernelError> {
        let q_slot = self.resolve_queue(handle)?;
        while let Some(w_slot) = self
            .queues
            .get_mut(q_slot)
            .and_then(|q| q.wait_send.pop_front(&mut self.nodes))
        {
            let prio = self.tasks.get(w_slot).map_or(0, |t| t.priority);
            if let Some(tcb) = self.tasks.get_mut(w_slot) {
                tcb.state = TaskState::Ready;
            }
            self.link_ready(w_slot, prio);
        }
        while let Some(w_slot) = self
            .queues
            .get_mut(q_slot)
            .and_then(|q| q.wait_recv.pop_front(&mut self.nodes))
        {
            let prio = self.tasks.get(w_slot).map_or(0, |t| t.priority);
            if let Some(tcb) = self.tasks.get_mut(w_slot) {
                tcb.state = TaskState::Ready;
            }
            self.link_ready(w_slot, prio);
        }
        if let Some(q) = self.queues.get_mut(q_slot) {
            q.occupied = false;
            q.generation = next_generation(q.generation);
            q.len = 0;
            q.mutex_holder = None;
            q.recursive_count = 0;
        }
        Ok(())
    }

    /// Returns the number of items currently stored in the queue.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn queue_messages_waiting(&self, handle: GenHandle) -> Result<usize, KernelError> {
        let q_slot = self.resolve_queue(handle)?;
        Ok(self
            .queues
            .get(q_slot)
            .ok_or(KernelError::InvalidHandle)?
            .len)
    }

    /// Returns the number of free spaces remaining in the queue.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn queue_spaces_available(&self, handle: GenHandle) -> Result<usize, KernelError> {
        let q_slot = self.resolve_queue(handle)?;
        let q = self.queues.get(q_slot).ok_or(KernelError::InvalidHandle)?;
        Ok(q.capacity.saturating_sub(q.len))
    }

    /// Returns the current holder task handle of a mutex, or `None` if unheld.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn mutex_holder(&self, handle: GenHandle) -> Result<Option<GenHandle>, KernelError> {
        let q_slot = self.resolve_queue(handle)?;
        let holder = self
            .queues
            .get(q_slot)
            .ok_or(KernelError::InvalidHandle)?
            .mutex_holder;
        Ok(holder.and_then(|slot| {
            self.tasks
                .get(slot)
                .filter(|t| t.occupied)
                .and_then(|t| GenHandle::pack(slot, t.generation))
        }))
    }

    /// Acquires a recursive mutex, incrementing `recursive_count` if already held by current.
    ///
    /// # Errors
    /// Returns [`KernelError`] on invalid/stale handle, non-recursive-mutex, or timeout.
    pub fn take_recursive_mutex(
        &mut self,
        handle: GenHandle,
        timeout: TickType,
    ) -> Result<QueueOutcome, KernelError> {
        let q_slot = self.resolve_queue(handle)?;
        let cur = self.current_task.ok_or(KernelError::SchedulerNotStarted)?;
        let (kind, holder) = {
            let q = self.queues.get(q_slot).ok_or(KernelError::InvalidHandle)?;
            (q.kind, q.mutex_holder)
        };
        if kind != QueueKind::RecursiveMutex {
            return Err(KernelError::InvalidQueueConfig);
        }
        if holder == Some(cur) {
            if let Some(q) = self.queues.get_mut(q_slot) {
                q.recursive_count = q.recursive_count.saturating_add(1);
            }
            return Ok(QueueOutcome::Completed);
        }
        if let Some(holder_slot) = holder {
            if timeout == 0 {
                return Err(KernelError::QueueEmpty);
            }
            let cur_prio = self.tasks.get(cur).map_or(0, |t| t.priority);
            let holder_prio = self.tasks.get(holder_slot).map_or(0, |t| t.priority);
            if holder_prio < cur_prio {
                self.set_effective_priority(holder_slot, cur_prio);
            }
            self.block_current_on_queue_recv(cur, q_slot)?;
            return Ok(QueueOutcome::Blocked);
        }
        if let Some(q) = self.queues.get_mut(q_slot) {
            q.mutex_holder = Some(cur);
            q.recursive_count = 1;
            q.len = 0;
        }
        if let Some(tcb) = self.tasks.get_mut(cur) {
            tcb.mutexes_held = tcb.mutexes_held.saturating_add(1);
        }
        Ok(QueueOutcome::Completed)
    }

    /// Releases one level of a recursive mutex held by the current task.
    ///
    /// # Errors
    /// Returns [`KernelError`] if not held by current task or invalid handle.
    pub fn give_recursive_mutex(&mut self, handle: GenHandle) -> Result<bool, KernelError> {
        let q_slot = self.resolve_queue(handle)?;
        let cur = self.current_task.ok_or(KernelError::SchedulerNotStarted)?;
        let (kind, holder, count) = {
            let q = self.queues.get(q_slot).ok_or(KernelError::InvalidHandle)?;
            (q.kind, q.mutex_holder, q.recursive_count)
        };
        if kind != QueueKind::RecursiveMutex {
            return Err(KernelError::InvalidQueueConfig);
        }
        if holder != Some(cur) || count == 0 {
            return Err(KernelError::NotMutexOwner);
        }
        if count > 1 {
            if let Some(q) = self.queues.get_mut(q_slot) {
                q.recursive_count = count.saturating_sub(1);
            }
            return Ok(false);
        }
        if let Some(q) = self.queues.get_mut(q_slot) {
            q.recursive_count = 0;
        }
        self.give_mutex_for_slot(handle, cur)?;
        Ok(self.has_higher_ready_than_current())
    }

    /// Stores a NUL-terminated timer name on `handle`.
    pub fn set_timer_name(&mut self, handle: GenHandle, name: &[u8]) {
        if let Some(t) = self
            .resolve_timer(handle)
            .ok()
            .and_then(|slot| self.timers.get_mut(slot))
        {
            t.name = [0; 16];
            let limit = name.len().min(15);
            if let (Some(dst), Some(src)) = (t.name.get_mut(..limit), name.get(..limit)) {
                dst.copy_from_slice(src);
            }
        }
    }

    /// Returns a pointer to the timer's NUL-terminated name buffer.
    #[must_use]
    pub fn timer_name_ptr(&self, handle: GenHandle) -> Option<*const u8> {
        let slot = self.resolve_timer(handle).ok()?;
        Some(self.timers.get(slot)?.name.as_ptr())
    }

    /// Changes the period of `handle` and restarts it from `tick_count`.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidQueueConfig`] if `new_period == 0` or [`KernelError::InvalidHandle`].
    pub fn change_timer_period(
        &mut self,
        handle: GenHandle,
        new_period: TickType,
    ) -> Result<(), KernelError> {
        if new_period == 0 {
            return Err(KernelError::InvalidQueueConfig);
        }
        let slot = self.resolve_timer(handle)?;
        let now = self.tick_count;
        let t = self
            .timers
            .get_mut(slot)
            .ok_or(KernelError::InvalidHandle)?;
        t.period_ticks = new_period;
        t.active = true;
        t.expiry_tick = now.wrapping_add(new_period);
        Ok(())
    }

    /// Returns the configured period of timer `handle`.
    #[must_use]
    pub fn timer_period(&self, handle: GenHandle) -> Option<TickType> {
        let slot = self.resolve_timer(handle).ok()?;
        Some(self.timers.get(slot)?.period_ticks)
    }

    /// Returns `true` if timer `handle` is currently active.
    #[must_use]
    pub fn is_timer_active(&self, handle: GenHandle) -> bool {
        self.resolve_timer(handle)
            .ok()
            .and_then(|s| self.timers.get(s))
            .is_some_and(|t| t.active)
    }

    /// Updates the auto-reload mode of timer `handle`.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] when `handle` is invalid or stale.
    pub fn set_timer_reload_mode(
        &mut self,
        handle: GenHandle,
        auto_reload: bool,
    ) -> Result<(), KernelError> {
        let slot = self.resolve_timer(handle)?;
        let t = self
            .timers
            .get_mut(slot)
            .ok_or(KernelError::InvalidHandle)?;
        t.auto_reload = auto_reload;
        Ok(())
    }

    /// Returns `Some(true)` for auto-reload, `Some(false)` for one-shot, or `None` if invalid.
    #[must_use]
    pub fn timer_reload_mode(&self, handle: GenHandle) -> Option<bool> {
        let slot = self.resolve_timer(handle).ok()?;
        Some(self.timers.get(slot)?.auto_reload)
    }

    /// Returns the expiry tick of timer `handle`.
    #[must_use]
    pub fn timer_expiry_time(&self, handle: GenHandle) -> Option<TickType> {
        let slot = self.resolve_timer(handle).ok()?;
        Some(self.timers.get(slot)?.expiry_tick)
    }

    /// Updates the opaque timer ID of timer `handle`.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] when `handle` is invalid or stale.
    pub fn set_timer_id(&mut self, handle: GenHandle, timer_id: usize) -> Result<(), KernelError> {
        let slot = self.resolve_timer(handle)?;
        let t = self
            .timers
            .get_mut(slot)
            .ok_or(KernelError::InvalidHandle)?;
        t.timer_id = timer_id;
        Ok(())
    }

    /// Returns the timer service daemon task handle if registered.
    #[must_use]
    pub fn timer_daemon_handle(&self) -> Option<GenHandle> {
        let slot = self.timer_service_task?;
        let t = self.tasks.get(slot).filter(|t| t.occupied)?;
        GenHandle::pack(slot, t.generation)
    }

    /// Queues a deferred function call for the timer daemon task.
    /// Returns `true` if the timer daemon was woken and preempts current.
    ///
    /// # Errors
    /// Returns [`KernelError::QueueFull`] if the pended-call ring is full.
    pub fn pend_function_call(
        &mut self,
        callback_addr: usize,
        param1: usize,
        param2: u32,
    ) -> Result<bool, KernelError> {
        if self.pended_len >= MAX_PENDED_CALLS {
            return Err(KernelError::QueueFull);
        }
        if let Some(slot) = self.pended_calls.get_mut(self.pended_tail) {
            *slot = Some(PendedFunctionCall {
                callback_addr,
                param1,
                param2,
            });
        }
        self.pended_tail = self.pended_tail.saturating_add(1) % MAX_PENDED_CALLS;
        self.pended_len = self.pended_len.saturating_add(1);
        Ok(self.wake_timer_service_task())
    }

    /// Pops the next deferred pended function call, if any.
    pub fn pop_pended_call(&mut self) -> Option<PendedFunctionCall> {
        if self.pended_len == 0 {
            return None;
        }
        let call = self.pended_calls.get_mut(self.pended_head)?.take();
        self.pended_head = self.pended_head.saturating_add(1) % MAX_PENDED_CALLS;
        self.pended_len = self.pended_len.saturating_sub(1);
        call
    }

    /// Enqueues an asynchronous timer command (`Start`, `Stop`, `Reset`, or `Delete`)
    /// for the `Tmr Svc` daemon queue.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] if `handle` is invalid/stale, or
    /// [`KernelError::QueueFull`] if the timer command queue is full.
    pub fn enqueue_timer_command(
        &mut self,
        kind: TimerCommandKind,
        handle: GenHandle,
    ) -> Result<bool, KernelError> {
        let _ = self.resolve_timer(handle)?;
        if self.timer_cmd_len >= MAX_TIMER_COMMANDS {
            return Err(KernelError::QueueFull);
        }
        if let Some(slot) = self.timer_cmds.get_mut(self.timer_cmd_tail) {
            *slot = Some(TimerCommand {
                kind,
                handle_raw: handle.to_raw_u32(),
            });
        }
        self.timer_cmd_tail = self.timer_cmd_tail.saturating_add(1) % MAX_TIMER_COMMANDS;
        self.timer_cmd_len = self.timer_cmd_len.saturating_add(1);
        Ok(self.wake_timer_service_task())
    }

    /// Enqueues an asynchronous `Stop` command for the `Tmr Svc` daemon queue.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] if `handle` is invalid/stale, or
    /// [`KernelError::QueueFull`] if the timer command queue is full.
    pub fn enqueue_timer_stop(&mut self, handle: GenHandle) -> Result<bool, KernelError> {
        self.enqueue_timer_command(TimerCommandKind::Stop, handle)
    }

    /// Dispatches a timer command asynchronously via `Tmr Svc` when the daemon is
    /// registered and the caller is not the daemon itself; otherwise executes synchronously.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::QueueFull`].
    pub fn timer_cmd_async_or_sync(
        &mut self,
        kind: TimerCommandKind,
        handle: GenHandle,
    ) -> Result<(), KernelError> {
        if self.timer_service_task.is_some() && !self.is_current_task_timer_daemon() {
            let _ = self.enqueue_timer_command(kind, handle)?;
            Ok(())
        } else {
            match kind {
                TimerCommandKind::Start => self.start_timer(handle),
                TimerCommandKind::Stop => self.stop_timer(handle),
                TimerCommandKind::Reset => self.reset_timer(handle),
                TimerCommandKind::Delete => self.delete_timer(handle),
            }
        }
    }

    /// Stops a timer asynchronously via `Tmr Svc` when the daemon is registered and
    /// the caller is not the daemon itself; otherwise stops synchronously.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::QueueFull`].
    pub fn stop_timer_async_or_sync(&mut self, handle: GenHandle) -> Result<(), KernelError> {
        self.timer_cmd_async_or_sync(TimerCommandKind::Stop, handle)
    }

    /// Drains all pending asynchronous timer commands in `Tmr Svc` daemon context.
    pub fn process_timer_commands(&mut self) -> usize {
        let mut processed: usize = 0;
        while self.timer_cmd_len > 0 {
            let cmd = self
                .timer_cmds
                .get_mut(self.timer_cmd_head)
                .and_then(Option::take);
            self.timer_cmd_head = self.timer_cmd_head.saturating_add(1) % MAX_TIMER_COMMANDS;
            self.timer_cmd_len = self.timer_cmd_len.saturating_sub(1);
            if let Some(c) = cmd {
                if let Ok(h) = GenHandle::from_raw_u32(c.handle_raw) {
                    let _ = match c.kind {
                        TimerCommandKind::Start => self.start_timer(h),
                        TimerCommandKind::Stop => self.stop_timer(h),
                        TimerCommandKind::Reset => self.reset_timer(h),
                        TimerCommandKind::Delete => self.delete_timer(h),
                    };
                }
                processed = processed.saturating_add(1);
            }
        }
        processed
    }

    /// Returns the current bits of event group `handle`.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn event_group_get_bits(&self, handle: GenHandle) -> Result<EventBits, KernelError> {
        let (slot, _) = self.resolve_event_group(handle)?;
        Ok(self
            .event_groups
            .get(slot)
            .ok_or(KernelError::InvalidHandle)?
            .bits)
    }

    /// Deletes event group `handle`, marking its slot inactive.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn delete_event_group(&mut self, handle: GenHandle) -> Result<(), KernelError> {
        let (slot, _) = self.resolve_event_group(handle)?;
        if let Some(eg) = self.event_groups.get_mut(slot) {
            eg.active = false;
            eg.bits = 0;
        }
        Ok(())
    }

    /// Returns `true` once the scheduler has started and a current task exists.
    #[must_use]
    pub const fn is_scheduler_started(&self) -> bool {
        self.current_task.is_some()
    }

    /// Returns `true` if the currently running task is the timer service daemon.
    #[must_use]
    pub fn is_current_task_timer_daemon(&self) -> bool {
        self.current_task.is_some() && self.current_task == self.timer_service_task
    }

    /// Returns `true` if at least one software timer slot is occupied.
    #[must_use]
    pub fn has_any_timer(&self) -> bool {
        self.timers.iter().any(|t| t.occupied)
    }

    fn resolve_timer(&self, handle: GenHandle) -> Result<usize, KernelError> {
        if handle.kind() != Some(HandleKind::Timer) {
            return Err(KernelError::InvalidHandle);
        }
        let slot = handle.slot();
        let t = self.timers.get(slot).ok_or(KernelError::InvalidHandle)?;
        if !t.occupied || t.generation != handle.generation() {
            return Err(KernelError::InvalidHandle);
        }
        Ok(slot)
    }

    /// Creates a software timer in the dormant state.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidQueueConfig`] if `period_ticks == 0`, [`KernelError::ArenaFull`]
    /// if no timer slot is free, or [`KernelError::InvalidHandle`] if packing fails.
    pub fn create_timer(
        &mut self,
        period_ticks: TickType,
        auto_reload: bool,
        timer_id: usize,
        callback_addr: usize,
    ) -> Result<GenHandle, KernelError> {
        if period_ticks == 0 {
            return Err(KernelError::InvalidQueueConfig);
        }
        let slot = self
            .timers
            .iter()
            .position(|t| !t.occupied)
            .ok_or(KernelError::ArenaFull)?;
        let t = self
            .timers
            .get_mut(slot)
            .ok_or(KernelError::InvalidHandle)?;
        t.occupied = true;
        t.active = false;
        t.auto_reload = auto_reload;
        t.period_ticks = period_ticks;
        t.expiry_tick = 0;
        t.timer_id = timer_id;
        t.callback_addr = callback_addr;
        GenHandle::pack_typed(HandleKind::Timer, slot, t.generation)
            .ok_or(KernelError::InvalidHandle)
    }

    /// Starts or restarts a software timer relative to the current tick count.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] when `handle` is invalid or stale.
    pub fn start_timer(&mut self, handle: GenHandle) -> Result<(), KernelError> {
        let slot = self.resolve_timer(handle)?;
        let now = self.tick_count;
        let t = self
            .timers
            .get_mut(slot)
            .ok_or(KernelError::InvalidHandle)?;
        t.active = true;
        t.expiry_tick = now.wrapping_add(t.period_ticks);
        Ok(())
    }

    /// Stops an active software timer.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] when `handle` is invalid or stale.
    pub fn stop_timer(&mut self, handle: GenHandle) -> Result<(), KernelError> {
        let slot = self.resolve_timer(handle)?;
        let t = self
            .timers
            .get_mut(slot)
            .ok_or(KernelError::InvalidHandle)?;
        t.active = false;
        Ok(())
    }

    /// Resets an active or dormant software timer relative to the current tick count.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] when `handle` is invalid or stale.
    pub fn reset_timer(&mut self, handle: GenHandle) -> Result<(), KernelError> {
        self.start_timer(handle)
    }

    /// Deletes a software timer and bumps its generation counter.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] when `handle` is invalid or stale.
    pub fn delete_timer(&mut self, handle: GenHandle) -> Result<(), KernelError> {
        let slot = self.resolve_timer(handle)?;
        let t = self
            .timers
            .get_mut(slot)
            .ok_or(KernelError::InvalidHandle)?;
        t.occupied = false;
        t.active = false;
        t.generation = next_generation(t.generation);
        Ok(())
    }

    /// Returns the user-supplied `timer_id` for a valid timer handle.
    #[must_use]
    pub fn timer_id(&self, handle: GenHandle) -> Option<usize> {
        let slot = self.resolve_timer(handle).ok()?;
        Some(self.timers.get(slot)?.timer_id)
    }

    fn has_due_timer(&self) -> bool {
        let now = self.tick_count;
        self.timers.iter().any(|t| {
            t.occupied && t.active && now.wrapping_sub(t.expiry_tick) < (TickType::MAX / 2)
        })
    }

    fn wake_timer_service_task(&mut self) -> bool {
        let Some(svc_slot) = self.timer_service_task else {
            return false;
        };
        let Some(tcb) = self.tasks.get_mut(svc_slot) else {
            return false;
        };
        if !tcb.occupied || tcb.state != TaskState::Blocked {
            return false;
        }
        tcb.state = TaskState::Ready;
        let prio = tcb.priority;
        self.link_ready(svc_slot, prio);
        let cur_prio = self
            .current_task
            .and_then(|c| self.tasks.get(c))
            .map_or(0, |t| t.priority);
        prio >= cur_prio
    }

    /// Pops the next due software timer, rescheduling auto-reload timers or stopping one-shots.
    pub fn pop_due_timer(&mut self) -> Option<(GenHandle, usize)> {
        let now = self.tick_count;
        let slot = self.timers.iter().position(|t| {
            t.occupied && t.active && now.wrapping_sub(t.expiry_tick) < (TickType::MAX / 2)
        })?;
        let t = self.timers.get_mut(slot)?;
        let handle = GenHandle::pack_typed(HandleKind::Timer, slot, t.generation)?;
        let cb = t.callback_addr;
        if t.auto_reload {
            t.expiry_tick = now.wrapping_add(t.period_ticks);
        } else {
            t.active = false;
        }
        Some((handle, cb))
    }

    /// Blocks the timer service task until the next timer expiry tick.
    pub fn block_timer_service_task(&mut self) {
        let Some(svc_slot) = self.timer_service_task else {
            return;
        };
        if self
            .tasks
            .get(svc_slot)
            .is_some_and(|tcb| tcb.state == TaskState::Ready)
        {
            self.unlink_current_list(svc_slot);
            if let Some(tcb_mut) = self.tasks.get_mut(svc_slot) {
                tcb_mut.state = TaskState::Blocked;
            }
        }
        self.current_task = self.pick_highest_ready_slot();
    }

    /// Returns the `item_size` of a queue, if valid.
    #[must_use]
    pub fn queue_item_size(&self, handle: GenHandle) -> Option<usize> {
        let slot = self.resolve_queue(handle).ok()?;
        self.queues.get(slot).map(|q| q.item_size)
    }

    /// Returns the [`QueueKind`] of a queue, if valid.
    #[must_use]
    pub fn queue_kind(&self, handle: GenHandle) -> Option<QueueKind> {
        let slot = self.resolve_queue(handle).ok()?;
        self.queues.get(slot).map(|q| q.kind)
    }

    /// Returns the slot index of the currently running task, if any.
    #[must_use]
    pub const fn current_task_slot(&self) -> Option<usize> {
        self.current_task
    }

    fn resolve_event_group(&self, handle: GenHandle) -> Result<(usize, u32), KernelError> {
        if handle.kind() != Some(HandleKind::EventGroup) {
            return Err(KernelError::InvalidHandle);
        }
        let slot = handle.slot();
        let entry = self
            .event_groups
            .get(slot)
            .ok_or(KernelError::InvalidHandle)?;
        if !entry.active {
            return Err(KernelError::StaleHandle);
        }
        if entry.generation != handle.generation() {
            return Err(KernelError::StaleHandle);
        }
        Ok((slot, entry.generation))
    }

    /// Creates a new event group in the kernel arena.
    ///
    /// # Errors
    /// Returns [`KernelError::ArenaFull`] when all event-group slots are in use.
    pub fn create_event_group(&mut self) -> Result<GenHandle, KernelError> {
        for (slot, entry) in self.event_groups.iter_mut().enumerate() {
            if !entry.active {
                let generation = next_generation(entry.generation);
                entry.active = true;
                entry.generation = generation;
                entry.bits = 0;
                return GenHandle::pack_typed(HandleKind::EventGroup, slot, generation)
                    .ok_or(KernelError::ArenaFull);
            }
        }
        Err(KernelError::ArenaFull)
    }

    fn wake_event_waiters(
        &mut self,
        slot: usize,
        generation: u32,
        snapshot_bits: EventBits,
    ) -> EventBits {
        let mut bits_to_clear: EventBits = 0;
        for t_slot in 0..MAX_TASKS {
            let Some(tcb) = self.tasks.get(t_slot) else {
                continue;
            };
            if !tcb.occupied || tcb.state != TaskState::Blocked {
                continue;
            }
            let Some(waiter) = tcb.event_waiter else {
                continue;
            };
            if waiter.group_slot != slot || waiter.group_gen != generation {
                continue;
            }
            if !condition_met(snapshot_bits, waiter.wait_bits, waiter.wait_for_all) {
                continue;
            }
            let prio = tcb.priority;
            if waiter.clear_on_exit {
                bits_to_clear |= waiter.wait_bits;
            }
            if let Some(tcb_mut) = self.tasks.get_mut(t_slot) {
                tcb_mut.event_wait_result = Some(snapshot_bits);
                tcb_mut.event_waiter = None;
                tcb_mut.state = TaskState::Ready;
            }
            self.delayed_list
                .remove(&mut self.nodes, t_slot, ListId::Delayed);
            self.link_ready(t_slot, prio);
        }
        bits_to_clear
    }

    /// Sets `bits_to_set` in event group `handle`, wakes matching waiters, and returns resulting bits.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn event_group_set_bits(
        &mut self,
        handle: GenHandle,
        bits_to_set: EventBits,
    ) -> Result<EventBits, KernelError> {
        let (slot, generation) = self.resolve_event_group(handle)?;
        let existing_bits = self
            .event_groups
            .get(slot)
            .ok_or(KernelError::InvalidHandle)?
            .bits;
        let new_bits = existing_bits | (bits_to_set & EVENT_BITS_MASK);
        if let Some(eg) = self.event_groups.get_mut(slot) {
            eg.bits = new_bits;
        }
        let to_clear = self.wake_event_waiters(slot, generation, new_bits);
        let eg = self
            .event_groups
            .get_mut(slot)
            .ok_or(KernelError::InvalidHandle)?;
        eg.bits &= !to_clear;
        Ok(eg.bits)
    }

    /// Clears `bits_to_clear` in event group `handle` and returns the prior bits value.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn event_group_clear_bits(
        &mut self,
        handle: GenHandle,
        bits_to_clear: EventBits,
    ) -> Result<EventBits, KernelError> {
        let (slot, _) = self.resolve_event_group(handle)?;
        let eg = self
            .event_groups
            .get_mut(slot)
            .ok_or(KernelError::InvalidHandle)?;
        let prev = eg.bits;
        eg.bits &= !(bits_to_clear & EVENT_BITS_MASK);
        Ok(prev)
    }

    /// Waits for `wait_bits` on event group `handle`, blocking up to `ticks_to_wait`.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn event_group_wait_bits(
        &mut self,
        handle: GenHandle,
        wait_bits: EventBits,
        clear_on_exit: bool,
        wait_for_all: bool,
        ticks_to_wait: TickType,
        is_retry: bool,
    ) -> Result<EventWaitOutcome, KernelError> {
        let (slot, generation) = self.resolve_event_group(handle)?;
        let masked = wait_bits & EVENT_BITS_MASK;
        let cur = self.current_task.ok_or(KernelError::InvalidHandle)?;

        if is_retry {
            if let Some(tcb_mut) = self.tasks.get_mut(cur) {
                tcb_mut.event_waiter = None;
                if let Some(res) = tcb_mut.event_wait_result.take() {
                    return Ok(EventWaitOutcome::Satisfied(res));
                }
            }
            let eg = self
                .event_groups
                .get_mut(slot)
                .ok_or(KernelError::InvalidHandle)?;
            let cur_bits = eg.bits;
            if condition_met(cur_bits, masked, wait_for_all) && clear_on_exit {
                eg.bits &= !masked;
            }
            return Ok(EventWaitOutcome::Satisfied(cur_bits));
        }

        let eg = self
            .event_groups
            .get_mut(slot)
            .ok_or(KernelError::InvalidHandle)?;
        let cur_bits = eg.bits;
        if condition_met(cur_bits, masked, wait_for_all) {
            if clear_on_exit {
                eg.bits &= !masked;
            }
            return Ok(EventWaitOutcome::Satisfied(cur_bits));
        }
        if ticks_to_wait == 0 || masked == 0 {
            return Ok(EventWaitOutcome::Satisfied(cur_bits));
        }

        self.block_current_for_event(
            slot,
            generation,
            masked,
            wait_for_all,
            clear_on_exit,
            ticks_to_wait,
        );
        Ok(EventWaitOutcome::Blocked)
    }

    /// Atomically sets `bits_to_set` and waits for all `wait_bits` (clearing them on exit).
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn event_group_sync(
        &mut self,
        handle: GenHandle,
        bits_to_set: EventBits,
        wait_bits: EventBits,
        ticks_to_wait: TickType,
        is_retry: bool,
    ) -> Result<EventWaitOutcome, KernelError> {
        if is_retry {
            return self.event_group_wait_bits(handle, wait_bits, true, true, 0, true);
        }
        let (slot, generation) = self.resolve_event_group(handle)?;
        let masked_wait = wait_bits & EVENT_BITS_MASK;
        let existing_bits = self
            .event_groups
            .get(slot)
            .ok_or(KernelError::InvalidHandle)?
            .bits;
        let new_bits = existing_bits | (bits_to_set & EVENT_BITS_MASK);
        if let Some(eg) = self.event_groups.get_mut(slot) {
            eg.bits = new_bits;
        }

        let to_clear = self.wake_event_waiters(slot, generation, new_bits);
        if condition_met(new_bits, masked_wait, true) {
            if let Some(eg) = self.event_groups.get_mut(slot) {
                eg.bits &= !(to_clear | masked_wait);
            }
            return Ok(EventWaitOutcome::Satisfied(new_bits));
        }
        let eg = self
            .event_groups
            .get_mut(slot)
            .ok_or(KernelError::InvalidHandle)?;
        eg.bits &= !to_clear;
        if ticks_to_wait == 0 || masked_wait == 0 {
            return Ok(EventWaitOutcome::Satisfied(eg.bits));
        }
        self.block_current_for_event(slot, generation, masked_wait, true, true, ticks_to_wait);
        Ok(EventWaitOutcome::Blocked)
    }

    fn block_current_for_event(
        &mut self,
        group_slot: usize,
        group_gen: u32,
        wait_bits: EventBits,
        wait_for_all: bool,
        clear_on_exit: bool,
        ticks_to_wait: TickType,
    ) {
        let Some(cur) = self.current_task else {
            return;
        };
        self.unlink_current_list(cur);
        if let Some(tcb) = self.tasks.get_mut(cur) {
            tcb.state = TaskState::Blocked;
            tcb.event_wait_result = None;
            tcb.event_waiter = Some(EventWaiter {
                group_slot,
                group_gen,
                wait_bits,
                wait_for_all,
                clear_on_exit,
            });
        }
        if ticks_to_wait != TickType::MAX {
            let wake_tick = self.tick_count.saturating_add(ticks_to_wait);
            self.delayed_list
                .insert_sorted(&mut self.nodes, cur, ListId::Delayed, wake_tick);
        }
        self.current_task = self.pick_highest_ready_slot();
    }

    fn block_current_for_notify(&mut self, ticks_to_wait: TickType) {
        let Some(cur) = self.current_task else {
            return;
        };
        self.unlink_current_list(cur);
        if let Some(tcb) = self.tasks.get_mut(cur) {
            tcb.state = TaskState::Blocked;
            tcb.notify_state = NotifyState::Waiting;
        }
        if ticks_to_wait != TickType::MAX {
            let wake_tick = self.tick_count.saturating_add(ticks_to_wait);
            self.delayed_list
                .insert_sorted(&mut self.nodes, cur, ListId::Delayed, wake_tick);
        }
        self.current_task = self.pick_highest_ready_slot();
    }

    /// Sends a direct-to-task notification to `target`, returning `(updated, woke_higher_or_equal)`.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn notify_task(
        &mut self,
        target: GenHandle,
        value: u32,
        action: u32,
        prev_out: Option<&mut u32>,
    ) -> Result<(bool, bool), KernelError> {
        let slot = self.resolve_task(target)?;
        let (prev, was_notified, was_waiting, prio, state) = {
            let tcb = self.tasks.get(slot).ok_or(KernelError::InvalidHandle)?;
            (
                tcb.notify_value,
                tcb.notify_state == NotifyState::Notified,
                tcb.notify_state == NotifyState::Waiting,
                tcb.priority,
                tcb.state,
            )
        };
        if let Some(out) = prev_out {
            *out = prev;
        }
        let new_value = match action {
            0 => prev,
            1 => prev | value,
            2 => prev.wrapping_add(1),
            3 => value,
            4 => {
                if was_notified {
                    return Ok((false, false));
                }
                value
            }
            _ => return Err(KernelError::InvalidHandle),
        };
        if let Some(tcb) = self.tasks.get_mut(slot) {
            tcb.notify_value = new_value;
            tcb.notify_state = NotifyState::Notified;
            if was_waiting && state == TaskState::Blocked {
                tcb.state = TaskState::Ready;
            }
        }
        let mut woke_higher_or_equal = false;
        if was_waiting && state == TaskState::Blocked {
            self.delayed_list
                .remove(&mut self.nodes, slot, ListId::Delayed);
            self.link_ready(slot, prio);
            woke_higher_or_equal = self.current_task.is_none_or(|cur| {
                self.tasks
                    .get(cur)
                    .is_none_or(|cur_tcb| prio >= cur_tcb.priority)
            });
        }
        Ok((true, woke_higher_or_equal))
    }

    /// Waits for a task notification, clearing `bits_clear_on_entry` / `bits_clear_on_exit`.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] when there is no current task.
    pub fn notify_wait(
        &mut self,
        bits_clear_on_entry: u32,
        bits_clear_on_exit: u32,
        ticks_to_wait: TickType,
        is_retry: bool,
    ) -> Result<NotifyWaitOutcome, KernelError> {
        let cur = self.current_task.ok_or(KernelError::InvalidHandle)?;
        let (is_notified, value) = {
            let tcb = self.tasks.get(cur).ok_or(KernelError::InvalidHandle)?;
            (tcb.notify_state == NotifyState::Notified, tcb.notify_value)
        };
        if !is_retry && !is_notified {
            if let Some(tcb) = self.tasks.get_mut(cur) {
                tcb.notify_value &= !bits_clear_on_entry;
            }
            if ticks_to_wait == 0 {
                let cleared = self.tasks.get(cur).map_or(0, |t| t.notify_value);
                return Ok(NotifyWaitOutcome::Done {
                    received: false,
                    value: cleared,
                });
            }
            self.block_current_for_notify(ticks_to_wait);
            return Ok(NotifyWaitOutcome::Blocked);
        }
        if let Some(tcb) = self.tasks.get_mut(cur) {
            if is_notified {
                tcb.notify_value &= !bits_clear_on_exit;
            }
            tcb.notify_state = NotifyState::NotWaiting;
        }
        Ok(NotifyWaitOutcome::Done {
            received: is_notified,
            value,
        })
    }

    /// Takes a counting/binary task notification, decrementing or clearing on exit.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] when there is no current task.
    pub fn notify_take(
        &mut self,
        clear_on_exit: bool,
        ticks_to_wait: TickType,
        is_retry: bool,
    ) -> Result<NotifyTakeOutcome, KernelError> {
        let cur = self.current_task.ok_or(KernelError::InvalidHandle)?;
        let value = self
            .tasks
            .get(cur)
            .ok_or(KernelError::InvalidHandle)?
            .notify_value;
        if !is_retry && value == 0 {
            if ticks_to_wait == 0 {
                return Ok(NotifyTakeOutcome::Done(0));
            }
            self.block_current_for_notify(ticks_to_wait);
            return Ok(NotifyTakeOutcome::Blocked);
        }
        if let Some(tcb) = self.tasks.get_mut(cur) {
            if value > 0 {
                tcb.notify_value = if clear_on_exit {
                    0
                } else {
                    value.saturating_sub(1)
                };
            }
            tcb.notify_state = NotifyState::NotWaiting;
        }
        Ok(NotifyTakeOutcome::Done(value))
    }

    fn clear_stream_waiter(&mut self, task_slot: usize) {
        for sb in &mut self.stream_buffers {
            if sb.wait_send == Some(task_slot) {
                sb.wait_send = None;
            }
            if sb.wait_recv == Some(task_slot) {
                sb.wait_recv = None;
            }
        }
    }

    fn wake_stream_waiter(&mut self, task_slot: usize) -> bool {
        let is_waiting = self.tasks.get(task_slot).is_some_and(|t| {
            t.occupied
                && matches!(
                    t.state,
                    TaskState::Delayed | TaskState::OverflowDelayed | TaskState::Blocked
                )
        });
        if !is_waiting {
            return false;
        }
        self.unlink_current_list(task_slot);
        let prio = self.tasks.get(task_slot).map_or(0, |t| t.priority);
        if let Some(tcb) = self.tasks.get_mut(task_slot) {
            tcb.state = TaskState::Ready;
        }
        self.link_ready(task_slot, prio);
        true
    }

    fn resolve_stream_buffer(&self, handle: GenHandle) -> Result<usize, KernelError> {
        if handle.kind() != Some(HandleKind::StreamBuffer) {
            return Err(KernelError::InvalidHandle);
        }
        let slot = handle.slot();
        let sb = self
            .stream_buffers
            .get(slot)
            .ok_or(KernelError::InvalidHandle)?;
        if !sb.occupied || sb.generation != handle.generation() {
            return Err(KernelError::StaleHandle);
        }
        Ok(slot)
    }

    /// Creates a stream or message buffer in the static kernel arena.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidQueueConfig`] or [`KernelError::ArenaFull`].
    pub fn create_stream_buffer(
        &mut self,
        capacity: usize,
        trigger_level: usize,
        is_message_buffer: bool,
    ) -> Result<GenHandle, KernelError> {
        if capacity == 0
            || capacity > MAX_STREAM_BYTES
            || trigger_level == 0
            || trigger_level > capacity
        {
            return Err(KernelError::InvalidQueueConfig);
        }
        let slot = self
            .stream_buffers
            .iter()
            .position(|sb| !sb.occupied)
            .ok_or(KernelError::ArenaFull)?;
        let generation = self.stream_buffers.get(slot).map_or(1, |sb| sb.generation);
        if let Some(sb) = self.stream_buffers.get_mut(slot) {
            *sb = StreamBufferSlot::empty();
            sb.occupied = true;
            sb.generation = generation;
            sb.is_message_buffer = is_message_buffer;
            sb.capacity = capacity;
            sb.trigger_level = trigger_level;
        }
        GenHandle::pack_typed(HandleKind::StreamBuffer, slot, generation)
            .ok_or(KernelError::InvalidHandle)
    }

    /// Deletes a stream or message buffer, waking any waiting task.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn delete_stream_buffer(&mut self, handle: GenHandle) -> Result<(), KernelError> {
        let slot = self.resolve_stream_buffer(handle)?;
        let (ws, wr) = self
            .stream_buffers
            .get(slot)
            .map_or((None, None), |sb| (sb.wait_send, sb.wait_recv));
        for w in [ws, wr].into_iter().flatten() {
            let prio = self.tasks.get(w).map_or(0, |t| t.priority);
            if let Some(tcb) = self.tasks.get_mut(w) {
                tcb.state = TaskState::Ready;
            }
            self.link_ready(w, prio);
        }
        if let Some(sb) = self.stream_buffers.get_mut(slot) {
            sb.occupied = false;
            sb.generation = next_generation(sb.generation);
            sb.len = 0;
            sb.wait_send = None;
            sb.wait_recv = None;
        }
        Ok(())
    }

    fn try_stream_send(
        &mut self,
        slot: usize,
        data: &[u8],
        wake_on_empty: bool,
    ) -> Result<(usize, bool), KernelError> {
        let (is_msg, sent) = {
            let sb = self
                .stream_buffers
                .get_mut(slot)
                .ok_or(KernelError::InvalidHandle)?;
            if sb.is_message_buffer {
                let ok = sb.send_message(data);
                (true, if ok { data.len() } else { 0 })
            } else {
                (false, sb.push_bytes(data))
            }
        };
        if sent == 0 && !(wake_on_empty && data.is_empty()) {
            return Ok((0, false));
        }
        let wake_recv = {
            let sb = self
                .stream_buffers
                .get_mut(slot)
                .ok_or(KernelError::InvalidHandle)?;
            let should_wake = if is_msg {
                sb.len > 0
            } else {
                sb.len >= sb.trigger_level
            };
            if should_wake {
                sb.wait_recv.take()
            } else {
                None
            }
        };
        let woke = wake_recv.is_some_and(|w_slot| self.wake_stream_waiter(w_slot));
        Ok((sent, woke))
    }

    fn try_stream_receive(
        &mut self,
        slot: usize,
        out: &mut [u8],
        wake_on_empty: bool,
    ) -> Result<(usize, bool), KernelError> {
        let read = {
            let sb = self
                .stream_buffers
                .get_mut(slot)
                .ok_or(KernelError::InvalidHandle)?;
            if sb.is_message_buffer {
                sb.receive_message(out).unwrap_or(0)
            } else {
                sb.pop_bytes(out)
            }
        };
        if read == 0 && !(wake_on_empty && out.is_empty()) {
            return Ok((0, false));
        }
        let wake_send = self
            .stream_buffers
            .get_mut(slot)
            .and_then(|sb| sb.wait_send.take());
        let woke = wake_send.is_some_and(|w_slot| self.wake_stream_waiter(w_slot));
        Ok((read, woke))
    }

    /// Sends bytes (or a framed message) into a stream/message buffer from task context.
    ///
    /// # Errors
    /// Returns [`KernelError`] on invalid/stale handle or scheduler not started when blocking.
    pub fn stream_buffer_send(
        &mut self,
        handle: GenHandle,
        data: &[u8],
        timeout: TickType,
    ) -> Result<StreamOutcome, KernelError> {
        let slot = self.resolve_stream_buffer(handle)?;
        let (sent, woke) = self.try_stream_send(slot, data, true)?;
        if sent > 0 || data.is_empty() {
            if woke {
                self.current_task = self.pick_highest_ready_slot();
            }
            return Ok(StreamOutcome::Completed(sent));
        }
        if timeout == 0 {
            return Ok(StreamOutcome::Completed(0));
        }
        let cur = self.current_task.ok_or(KernelError::SchedulerNotStarted)?;
        if let Some(sb) = self.stream_buffers.get_mut(slot) {
            sb.wait_send = Some(cur);
        }
        self.delay_current(timeout)?;
        Ok(StreamOutcome::Blocked)
    }

    /// Sends bytes (or a framed message) from ISR context.
    /// Returns `(bytes_written, higher_priority_task_woken)`.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn stream_buffer_send_from_isr(
        &mut self,
        handle: GenHandle,
        data: &[u8],
    ) -> Result<(usize, bool), KernelError> {
        let slot = self.resolve_stream_buffer(handle)?;
        let (sent, woke) = self.try_stream_send(slot, data, false)?;
        let woke_higher = woke && self.has_higher_ready_than_current();
        Ok((sent, woke_higher))
    }

    /// Receives bytes (or a framed message) from a stream/message buffer in task context.
    ///
    /// # Errors
    /// Returns [`KernelError`] on invalid/stale handle or scheduler not started when blocking.
    pub fn stream_buffer_receive(
        &mut self,
        handle: GenHandle,
        out: &mut [u8],
        timeout: TickType,
    ) -> Result<StreamOutcome, KernelError> {
        let slot = self.resolve_stream_buffer(handle)?;
        let (read, woke) = self.try_stream_receive(slot, out, true)?;
        if read > 0 || out.is_empty() {
            if woke {
                self.current_task = self.pick_highest_ready_slot();
            }
            return Ok(StreamOutcome::Completed(read));
        }
        if timeout == 0 {
            return Ok(StreamOutcome::Completed(0));
        }
        let cur = self.current_task.ok_or(KernelError::SchedulerNotStarted)?;
        if let Some(sb) = self.stream_buffers.get_mut(slot) {
            sb.wait_recv = Some(cur);
        }
        self.delay_current(timeout)?;
        Ok(StreamOutcome::Blocked)
    }

    /// Receives bytes (or a framed message) from ISR context.
    /// Returns `(bytes_read, higher_priority_task_woken)`.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn stream_buffer_receive_from_isr(
        &mut self,
        handle: GenHandle,
        out: &mut [u8],
    ) -> Result<(usize, bool), KernelError> {
        let slot = self.resolve_stream_buffer(handle)?;
        let (read, woke) = self.try_stream_receive(slot, out, false)?;
        let woke_higher = woke && self.has_higher_ready_than_current();
        Ok((read, woke_higher))
    }

    /// Resets a stream/message buffer to empty if no task is blocked on it.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`], [`KernelError::StaleHandle`], or [`KernelError::QueueFull`].
    pub fn stream_buffer_reset(&mut self, handle: GenHandle) -> Result<(), KernelError> {
        let slot = self.resolve_stream_buffer(handle)?;
        let ok = self
            .stream_buffers
            .get_mut(slot)
            .ok_or(KernelError::InvalidHandle)?
            .reset();
        if ok {
            Ok(())
        } else {
            Err(KernelError::QueueFull)
        }
    }

    /// Returns readable bytes in stream/message buffer `handle`.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn stream_buffer_bytes_available(&self, handle: GenHandle) -> Result<usize, KernelError> {
        let slot = self.resolve_stream_buffer(handle)?;
        Ok(self
            .stream_buffers
            .get(slot)
            .ok_or(KernelError::InvalidHandle)?
            .bytes_available())
    }

    /// Returns free bytes in stream/message buffer `handle`.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn stream_buffer_spaces_available(&self, handle: GenHandle) -> Result<usize, KernelError> {
        let slot = self.resolve_stream_buffer(handle)?;
        Ok(self
            .stream_buffers
            .get(slot)
            .ok_or(KernelError::InvalidHandle)?
            .spaces_available())
    }

    /// Updates `trigger_level` for stream buffer `handle`.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidQueueConfig`] or [`KernelError::InvalidHandle`].
    pub fn stream_buffer_set_trigger_level(
        &mut self,
        handle: GenHandle,
        level: usize,
    ) -> Result<(), KernelError> {
        let slot = self.resolve_stream_buffer(handle)?;
        let sb = self
            .stream_buffers
            .get_mut(slot)
            .ok_or(KernelError::InvalidHandle)?;
        if level == 0 || level > sb.capacity {
            return Err(KernelError::InvalidQueueConfig);
        }
        sb.trigger_level = level;
        Ok(())
    }

    /// Returns `true` if stream/message buffer `handle` is empty.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn stream_buffer_is_empty(&self, handle: GenHandle) -> Result<bool, KernelError> {
        let slot = self.resolve_stream_buffer(handle)?;
        Ok(self
            .stream_buffers
            .get(slot)
            .ok_or(KernelError::InvalidHandle)?
            .is_empty())
    }

    /// Returns `true` if stream/message buffer `handle` is full.
    ///
    /// # Errors
    /// Returns [`KernelError::InvalidHandle`] or [`KernelError::StaleHandle`].
    pub fn stream_buffer_is_full(&self, handle: GenHandle) -> Result<bool, KernelError> {
        let slot = self.resolve_stream_buffer(handle)?;
        Ok(self
            .stream_buffers
            .get(slot)
            .ok_or(KernelError::InvalidHandle)?
            .is_full())
    }

    fn set_effective_priority(&mut self, slot: usize, new_prio: u8) {
        let Some((old_prio, state)) = self.tasks.get(slot).map(|t| (t.priority, t.state)) else {
            return;
        };
        if old_prio == new_prio {
            return;
        }
        if state == TaskState::Ready {
            self.unlink_current_list(slot);
        }
        if let Some(tcb) = self.tasks.get_mut(slot) {
            tcb.priority = new_prio;
        }
        if state == TaskState::Ready {
            self.link_ready(slot, new_prio);
        }
    }

    fn block_current_on_queue(
        &mut self,
        slot: usize,
        q_slot: usize,
        on_send: bool,
    ) -> Result<(), KernelError> {
        let q_idx = u8::try_from(q_slot).map_err(|_| KernelError::InvalidHandle)?;
        let prio = self.tasks.get(slot).map_or(0, |t| t.priority);
        let sort_key = TickType::MAX.saturating_sub(u32::from(prio));
        self.unlink_current_list(slot);
        self.clear_stream_waiter(slot);
        if let Some(tcb) = self.tasks.get_mut(slot) {
            tcb.state = TaskState::Blocked;
        }
        if let Some(q) = self.queues.get_mut(q_slot) {
            if on_send {
                q.wait_send
                    .insert_sorted(&mut self.nodes, slot, ListId::WaitSend(q_idx), sort_key);
            } else {
                q.wait_recv.insert_sorted(
                    &mut self.nodes,
                    slot,
                    ListId::WaitReceive(q_idx),
                    sort_key,
                );
            }
        }
        self.current_task = self.pick_highest_ready_slot();
        Ok(())
    }

    fn block_current_on_queue_send(
        &mut self,
        slot: usize,
        q_slot: usize,
    ) -> Result<(), KernelError> {
        self.block_current_on_queue(slot, q_slot, true)
    }

    fn block_current_on_queue_recv(
        &mut self,
        slot: usize,
        q_slot: usize,
    ) -> Result<(), KernelError> {
        self.block_current_on_queue(slot, q_slot, false)
    }

    fn wake_highest_queue_waiter(&mut self, q_slot: usize, wake_send: bool) -> bool {
        let waiter = if let Some(q) = self.queues.get_mut(q_slot) {
            if wake_send {
                q.wait_send.pop_front(&mut self.nodes)
            } else {
                q.wait_recv.pop_front(&mut self.nodes)
            }
        } else {
            None
        };
        let Some(w_slot) = waiter else {
            return false;
        };
        let w_prio = if let Some(tcb) = self.tasks.get_mut(w_slot) {
            tcb.state = TaskState::Ready;
            tcb.priority
        } else {
            return false;
        };
        self.link_ready(w_slot, w_prio);
        let cur_prio = self
            .current_task
            .and_then(|c| self.tasks.get(c))
            .map_or(0, |t| t.priority);
        w_prio > cur_prio
    }

    fn push_queue_item(&mut self, q_slot: usize, item: &[u8], send_to_front: bool) {
        if let Some(q) = self.queues.get_mut(q_slot) {
            q.push_item(item, send_to_front);
        }
    }

    fn pop_queue_item(&mut self, q_slot: usize, buf: &mut [u8]) {
        if let Some(q) = self.queues.get_mut(q_slot) {
            q.pop_item(buf);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_high_water_mark_scans_untouched_fill_words() {
        let mut stack = [STACK_FILL_PATTERN; 8];
        stack[0] = STACK_CANARY;
        assert_eq!(count_stack_high_water_words(&stack), 7);

        stack[5] = 0x1234_5678;
        assert_eq!(count_stack_high_water_words(&stack), 4);

        stack[1] = 0xCAFE_BABE;
        assert_eq!(count_stack_high_water_words(&stack), 0);

        stack[1] = STACK_FILL_PATTERN;
        stack[0] = 0;
        assert_eq!(count_stack_high_water_words(&stack), 0);
        assert_eq!(count_stack_high_water_words(&[]), 0);
        assert_eq!(count_stack_high_water_words(&[STACK_CANARY]), 0);
    }

    #[test]
    fn stale_handle_rejected_after_delete_and_slot_reuse() {
        let mut kernel = KernelState::new();

        // NULL (0) is never valid.
        assert_eq!(GenHandle::from_raw_u32(0), Err(KernelError::InvalidHandle));

        let h1 = kernel
            .create_task(b"t1", 2, 0x1000, 0, 0x2000_0000, 256)
            .expect("create t1");
        assert_ne!(h1.to_raw_u32(), 0);

        kernel.delete_task(Some(h1)).expect("delete t1");

        // Deleting or resolving h1 again must fail loudly with StaleHandle.
        assert_eq!(kernel.resolve_task(h1), Err(KernelError::StaleHandle));
        assert_eq!(kernel.delete_task(Some(h1)), Err(KernelError::StaleHandle));

        // Reusing the same slot bumps generation; old handle h1 must still fail.
        let h2 = kernel
            .create_task(b"t2", 2, 0x1000, 0, 0x2000_0400, 256)
            .expect("create t2");
        assert_eq!(h2.slot(), h1.slot());
        assert_ne!(h2.generation(), h1.generation());
        assert_eq!(kernel.resolve_task(h1), Err(KernelError::StaleHandle));
        assert_eq!(kernel.resolve_task(h2), Ok(h2.slot()));
    }

    #[test]
    fn priority_ordered_ready_lists_and_fifo_round_robin() {
        let mut kernel = KernelState::new();

        let low = kernel
            .create_task(b"low", 1, 0, 0, 0x2000_0000, 128)
            .expect("low");
        let high_a = kernel
            .create_task(b"highA", 5, 0, 0, 0x2000_0200, 128)
            .expect("highA");
        let high_b = kernel
            .create_task(b"highB", 5, 0, 0, 0x2000_0400, 128)
            .expect("highB");

        let first = kernel.start_scheduler().expect("start");
        assert_eq!(first, high_a);

        // Equal priority round-robins FIFO: high_a -> high_b -> high_a.
        assert_eq!(kernel.select_next_task(), Some(high_b));
        assert_eq!(kernel.select_next_task(), Some(high_a));

        // Lower-priority task only runs once both priority-5 tasks are suspended.
        kernel.suspend_task(Some(high_a)).expect("suspend highA");
        kernel.suspend_task(Some(high_b)).expect("suspend highB");
        assert_eq!(kernel.select_next_task(), Some(low));

        // Resuming high_b preempts low on next selection.
        kernel.resume_task(high_b).expect("resume highB");
        assert_eq!(kernel.select_next_task(), Some(high_b));
    }

    #[test]
    fn delayed_and_overflow_delayed_swap_across_tick_wraparound() {
        let mut kernel = KernelState::new();
        kernel.set_tick_count_for_test(TickType::MAX - 2);

        let t_wrap = kernel
            .create_task(b"wrap", 4, 0, 0, 0x2000_0000, 128)
            .expect("wrap");
        let t_pre_wrap = kernel
            .create_task(b"pre", 3, 0, 0, 0x2000_0200, 128)
            .expect("pre");
        let _idle = kernel
            .create_task(b"idle", 0, 0, 0, 0x2000_0400, 128)
            .expect("idle");

        assert_eq!(kernel.start_scheduler().expect("start"), t_wrap);

        // t_wrap delays 5 ticks from u32::MAX - 2 -> wake_tick = 2 (goes to overflow_delayed_list).
        kernel.delay_current(5).expect("delay t_wrap");
        assert_eq!(
            kernel.task_info(t_wrap).expect("info").state,
            TaskState::OverflowDelayed
        );
        assert_eq!(kernel.current_handle(), Some(t_pre_wrap));

        // t_pre_wrap delays 1 tick from u32::MAX - 2 -> wake_tick = u32::MAX - 1 (normal delayed_list).
        kernel.delay_current(1).expect("delay t_pre_wrap");
        assert_eq!(
            kernel.task_info(t_pre_wrap).expect("info").state,
            TaskState::Delayed
        );

        // Tick -> u32::MAX - 1: t_pre_wrap wakes.
        assert!(kernel.advance_tick());
        assert_eq!(
            kernel.task_info(t_pre_wrap).expect("info").state,
            TaskState::Ready
        );
        assert_eq!(
            kernel.task_info(t_wrap).expect("info").state,
            TaskState::OverflowDelayed
        );

        // Tick -> u32::MAX: t_wrap still in overflow.
        kernel.advance_tick();
        assert_eq!(
            kernel.task_info(t_wrap).expect("info").state,
            TaskState::OverflowDelayed
        );

        // Tick -> 0 (wrap-around): lists swap, t_wrap moves to Delayed, not yet wake_tick (2).
        kernel.advance_tick();
        assert_eq!(kernel.tick_count(), 0);
        assert_eq!(
            kernel.task_info(t_wrap).expect("info").state,
            TaskState::Delayed
        );

        // Tick -> 1: still waiting.
        kernel.advance_tick();
        assert_eq!(
            kernel.task_info(t_wrap).expect("info").state,
            TaskState::Delayed
        );

        // Tick -> 2: t_wrap wakes!
        assert!(kernel.advance_tick());
        assert_eq!(
            kernel.task_info(t_wrap).expect("info").state,
            TaskState::Ready
        );
        assert_eq!(kernel.select_next_task(), Some(t_wrap));
    }

    #[test]
    fn priority_inheritance_boosts_low_holder_and_nested_release_restores_at_zero() {
        let mut kernel = KernelState::new();

        let low = kernel
            .create_task(b"low", 1, 0, 0, 0x2000_0000, 128)
            .expect("low");
        let m1 = kernel.create_mutex().expect("m1");
        let m2 = kernel.create_mutex().expect("m2");

        // Low starts and acquires two nested mutexes.
        assert_eq!(kernel.start_scheduler().expect("start"), low);
        assert_eq!(kernel.take_mutex(m1, 10), Ok(QueueOutcome::Completed));
        assert_eq!(kernel.take_mutex(m2, 10), Ok(QueueOutcome::Completed));
        assert_eq!(kernel.task_info(low).expect("low").mutexes_held, 2);

        // Medium (prio 3) and High (prio 6) arrive; High runs and blocks on m1.
        let med = kernel
            .create_task(b"med", 3, 0, 0, 0x2000_0200, 128)
            .expect("med");
        let high = kernel
            .create_task(b"high", 6, 0, 0, 0x2000_0400, 128)
            .expect("high");
        assert_eq!(kernel.select_next_task(), Some(high));

        // High blocks on m1 -> Low is boosted from 1 to 6 and preempts Medium!
        assert_eq!(kernel.take_mutex(m1, 10), Ok(QueueOutcome::Blocked));
        assert_eq!(kernel.task_info(low).expect("low").priority, 6);
        assert_eq!(kernel.task_info(low).expect("low").base_priority, 1);
        assert_eq!(kernel.current_handle(), Some(low));
        assert_ne!(kernel.current_handle(), Some(med));

        // Releasing m2 (mutexes_held: 2 -> 1) MUST NOT drop boosted priority yet.
        let low_slot = low.slot();
        kernel.give_mutex_for_slot(m2, low_slot).expect("give m2");
        assert_eq!(kernel.task_info(low).expect("low").mutexes_held, 1);
        assert_eq!(kernel.task_info(low).expect("low").priority, 6);

        // Releasing m1 (mutexes_held: 1 -> 0) restores Low's base_priority (1) and wakes High.
        kernel.give_mutex_for_slot(m1, low_slot).expect("give m1");
        assert_eq!(kernel.task_info(low).expect("low").mutexes_held, 0);
        assert_eq!(kernel.task_info(low).expect("low").priority, 1);
        assert_eq!(kernel.current_handle(), Some(high));
    }

    #[test]
    fn binary_semaphore_and_queue_with_isr_and_raii_mutex_guard() {
        use crate::queue::{IsrToken, MutexGuard, QueueRef, TaskToken};

        let mut kernel = KernelState::new();
        let low = kernel
            .create_task(b"low", 1, 0, 0, 0x2000_0000, 128)
            .expect("low");
        let high = kernel
            .create_task(b"high", 5, 0, 0, 0x2000_0200, 128)
            .expect("high");

        let sem = kernel.create_binary_semaphore().expect("sem");
        let qh = kernel.create_queue(2, 4).expect("queue");
        let mtx = kernel.create_mutex().expect("mtx");

        let task_tok = TaskToken::new();
        let isr_tok = IsrToken::new();

        assert_eq!(kernel.start_scheduler().expect("start"), high);

        // High blocks on empty binary semaphore; Low runs.
        assert_eq!(
            kernel.queue_receive(sem, &mut [], 10),
            Ok(QueueOutcome::Blocked)
        );
        assert_eq!(kernel.current_handle(), Some(low));

        // ISR gives binary semaphore -> wakes High and reports higher_priority_task_woken = true.
        assert_eq!(kernel.queue_send_from_isr(sem, &[], false), Ok(true));
        assert_eq!(kernel.select_next_task(), Some(high));

        // Queue send/receive + ISR send/receive.
        {
            let mut q = QueueRef::new(&mut kernel, qh);
            assert_eq!(
                q.send(&task_tok, &[1, 2, 3, 4], 0),
                Ok(QueueOutcome::Completed)
            );
            assert_eq!(q.send_from_isr(&isr_tok, &[5, 6, 7, 8]), Ok(false));
            let mut out = [0u8; 4];
            assert_eq!(
                q.receive(&task_tok, &mut out, 0),
                Ok(QueueOutcome::Completed)
            );
            assert_eq!(out, [1, 2, 3, 4]);
            assert_eq!(q.receive_from_isr(&isr_tok, &mut out), Ok(false));
            assert_eq!(out, [5, 6, 7, 8]);
        }

        // RAII MutexGuard acquires and automatically releases on Drop.
        {
            let _guard = MutexGuard::lock(&mut kernel, mtx, &task_tok, 0).expect("lock");
        }
        assert_eq!(kernel.task_info(high).expect("high").mutexes_held, 0);
    }

    #[test]
    fn stack_overflow_guard_catches_out_of_bounds_sp_before_switch() {
        let mut kernel = KernelState::new();
        let t = kernel
            .create_task(b"ovf", 2, 0, 0, 0x2000_1000, 128)
            .expect("create");
        let slot = t.slot();

        // Valid SP near top of 512-byte stack (0x2000_1000..0x2000_1200).
        assert!(kernel.check_stack_bounds(slot, 0x2000_1180));

        // SP encroaching into the bottom 64-byte PendSV frame headroom fails before push.
        assert!(!kernel.check_stack_bounds(slot, 0x2000_1020));
        assert!(!kernel.check_stack_bounds(slot, 0x2000_0FF0));
    }

    fn tier1_setup_tasks_and_mutex(k: &mut KernelState) -> GenHandle {
        let low = k.create_task(b"low", 1, 0, 0, 0, 0).expect("low");
        let high = k.create_task(b"high", 3, 0, 0, 0, 0).expect("high");
        assert_eq!(k.num_tasks(), 2);
        assert_eq!(k.start_scheduler().expect("start"), high);
        assert_eq!(k.scheduler_state(), 2);
        assert_eq!(k.task_state_code(high), 0); // eRunning
        assert_eq!(k.task_state_code(low), 1); // eReady

        // Task name & priority get/set + abort_delay
        let name_ptr = k.task_name_ptr(Some(low)).expect("name");
        assert!(!name_ptr.is_null());
        assert!(k.task_info(low).expect("info").name.starts_with(b"low\0"));
        assert_eq!(k.task_priority(Some(low)), Ok(1));
        assert!(!k.set_task_priority(Some(low), 2).expect("set prio 2"));
        assert!(k.set_task_priority(Some(low), 4).expect("set prio 4"));
        assert!(!k.set_task_priority(Some(low), 2).expect("restore prio 2"));
        assert_eq!(k.task_priority(Some(low)), Ok(2));

        // Delay current (high), then abort_delay from low
        k.delay_current(5).expect("delay");
        assert_eq!(k.task_state_code(high), 2); // eBlocked
        assert_eq!(k.current_handle(), Some(low));
        assert!(k.abort_delay(high).expect("abort delay"));
        assert_eq!(k.select_next_task(), Some(high));

        // SuspendAll / ResumeAll defers ticks and replays them
        k.suspend_all();
        assert_eq!(k.scheduler_state(), 0);
        assert!(!k.advance_tick());
        assert!(!k.advance_tick());
        assert_eq!(k.select_next_task(), Some(high));
        assert!(!k.resume_all());
        assert_eq!(k.scheduler_state(), 2);

        // Recursive mutex: nested acquire + contention + priority inheritance + release
        let rmtx = k
            .create_queue_with_kind(1, 0, QueueKind::RecursiveMutex)
            .expect("rmtx");
        assert_eq!(k.mutex_holder(rmtx), Ok(None));
        k.delay_current(10).expect("delay high");
        assert_eq!(k.current_handle(), Some(low));
        assert_eq!(k.take_recursive_mutex(rmtx, 0), Ok(QueueOutcome::Completed));
        assert_eq!(k.take_recursive_mutex(rmtx, 0), Ok(QueueOutcome::Completed));
        assert_eq!(k.mutex_holder(rmtx), Ok(Some(low)));
        assert_eq!(k.give_recursive_mutex(rmtx), Ok(false));
        assert_eq!(k.mutex_holder(rmtx), Ok(Some(low)));
        assert!(!k.give_recursive_mutex(rmtx).expect("final give"));
        assert_eq!(k.mutex_holder(rmtx), Ok(None));

        // Counting semaphore, queue peek/reset/delete
        let csem = k.create_counting_semaphore(4, 2).expect("csem");
        assert_eq!(k.queue_messages_waiting(csem), Ok(2));
        assert_eq!(k.queue_spaces_available(csem), Ok(2));
        assert_eq!(k.queue_reset(csem, false), Ok(false));
        assert_eq!(k.queue_messages_waiting(csem), Ok(0));
        k.delete_queue(csem).expect("delete");
        assert_eq!(
            k.queue_messages_waiting(csem),
            Err(KernelError::StaleHandle)
        );

        // Pended function calls
        assert!(k.register_timer_service_task(low).is_ok());
        assert_eq!(k.timer_daemon_handle(), Some(low));
        assert!(k.is_current_task_timer_daemon());
        assert!(k.pend_function_call(0x1000, 0x2000, 99).is_ok());
        let call = k.pop_pended_call().expect("pop pended");
        assert_eq!(call.callback_addr, 0x1000);
        assert_eq!(call.param1, 0x2000);
        assert_eq!(call.param2, 99);
        assert!(k.pop_pended_call().is_none());

        // Event group get/delete & stack guard info
        let eg = k.create_event_group().expect("eg");
        assert_eq!(k.event_group_set_bits(eg, 0x55), Ok(0x55));
        assert_eq!(k.event_group_get_bits(eg), Ok(0x55));
        k.delete_event_group(eg).expect("del eg");
        assert_eq!(k.event_group_get_bits(eg), Err(KernelError::StaleHandle));

        let t_guarded = k
            .create_task(b"grd", 1, 0, 0, 0x2000_2000, 128)
            .expect("grd");
        k.set_task_stack(t_guarded, 0x2000_2180, Some(7));
        assert_eq!(k.task_heap_offset(Some(t_guarded)), Some(7));
        assert!(k.check_stack_bounds(t_guarded.slot(), 0x2000_2180));
        k.delete_task(Some(t_guarded)).expect("del guarded");
        low
    }

    fn tier1_stream_buffer_paths(k: &mut KernelState) {
        assert_eq!(
            k.create_stream_buffer(0, 1, false),
            Err(KernelError::InvalidQueueConfig)
        );
        let sb = k.create_stream_buffer(16, 2, false).expect("sb");
        assert_eq!(
            k.stream_buffer_send(sb, b"abcd", 0),
            Ok(StreamOutcome::Completed(4))
        );
        assert_eq!(k.stream_buffer_bytes_available(sb), Ok(4));
        assert_eq!(k.stream_buffer_spaces_available(sb), Ok(12));
        assert_eq!(k.stream_buffer_is_empty(sb), Ok(false));
        assert_eq!(k.stream_buffer_is_full(sb), Ok(false));
        assert_eq!(k.stream_buffer_set_trigger_level(sb, 1), Ok(()));
        assert_eq!(
            k.stream_buffer_set_trigger_level(sb, 0),
            Err(KernelError::InvalidQueueConfig)
        );
        let mut rx = [0u8; 2];
        assert_eq!(
            k.stream_buffer_receive(sb, &mut rx, 0),
            Ok(StreamOutcome::Completed(2))
        );
        assert_eq!(&rx, b"ab");
        assert_eq!(k.stream_buffer_send_from_isr(sb, b"ef"), Ok((2, false)));
        assert_eq!(
            k.stream_buffer_receive_from_isr(sb, &mut rx),
            Ok((2, false))
        );
        assert_eq!(&rx, b"cd");
        assert!(k.stream_buffer_reset(sb).is_ok());
        assert!(k.delete_stream_buffer(sb).is_ok());
        assert_eq!(
            k.stream_buffer_bytes_available(sb),
            Err(KernelError::StaleHandle)
        );
    }

    fn tier1_blocking_queue_and_mutex(k: &mut KernelState, t1: GenHandle, t2: GenHandle) {
        let q = k.create_queue(1, 4).expect("q");
        assert_eq!(
            k.queue_send(q, &[1, 2, 3, 4], 0, false),
            Ok(QueueOutcome::Completed)
        );
        let mut peek = [0u8; 4];
        assert_eq!(k.queue_peek(q, &mut peek), Ok(()));
        assert_eq!(peek, [1, 2, 3, 4]);
        assert_eq!(
            k.queue_send(q, &[5, 6, 7, 8], 5, false),
            Ok(QueueOutcome::Blocked)
        );
        assert_eq!(k.current_handle(), Some(t2));
        let mut rx_q = [0u8; 4];
        assert_eq!(
            k.queue_receive(q, &mut rx_q, 0),
            Ok(QueueOutcome::Completed)
        );
        assert_eq!(rx_q, [1, 2, 3, 4]);
        assert_eq!(k.select_next_task(), Some(t1));

        let rm = k
            .create_queue_with_kind(1, 0, QueueKind::RecursiveMutex)
            .expect("rm");
        assert_eq!(
            k.queue_send(q, &[9, 9, 9, 9], 0, false),
            Ok(QueueOutcome::Completed)
        );
        let q2 = k.create_queue(1, 4).expect("q2");
        assert_eq!(k.queue_receive(q2, &mut rx_q, 5), Ok(QueueOutcome::Blocked));
        assert_eq!(k.current_handle(), Some(t2));
        assert_eq!(k.take_recursive_mutex(rm, 0), Ok(QueueOutcome::Completed));
        assert_eq!(
            k.queue_send(q2, &[1, 1, 1, 1], 0, false),
            Ok(QueueOutcome::Completed)
        );
        assert_eq!(k.select_next_task(), Some(t1));
        assert_eq!(k.take_recursive_mutex(rm, 5), Ok(QueueOutcome::Blocked));
        assert_eq!(k.task_priority(Some(t2)), Ok(2));
        assert!(!k.give_recursive_mutex(rm).expect("give rm"));
        assert_eq!(k.task_priority(Some(t2)), Ok(1));
        assert_eq!(k.current_handle(), Some(t1));
        assert!(!k.give_recursive_mutex(rm).expect("t1 give rm"));
    }

    fn tier1_timers_notify_event_and_stream(k: &mut KernelState, t1: GenHandle) {
        let tmr_one = k.create_timer(2, false, 11, 0x1000).expect("tmr_one");
        let tmr_auto = k.create_timer(2, true, 22, 0x2000).expect("tmr_auto");
        k.set_timer_name(tmr_one, b"one");
        assert!(k.timer_name_ptr(tmr_one).is_some());
        k.start_timer(tmr_one).expect("start one");
        k.start_timer(tmr_auto).expect("start auto");
        assert!(k.is_timer_active(tmr_one));
        k.set_timer_reload_mode(tmr_one, false).expect("reload");
        assert_eq!(k.timer_reload_mode(tmr_one), Some(false));
        k.set_timer_id(tmr_one, 33).expect("set id");
        assert_eq!(k.timer_id(tmr_one), Some(33));
        assert!(k.timer_expiry_time(tmr_one).is_some());
        let _: bool = k.advance_tick();
        let _: bool = k.advance_tick();
        assert_eq!(k.pop_due_timer(), Some((tmr_one, 0x1000)));
        assert!(!k.is_timer_active(tmr_one));
        assert_eq!(k.pop_due_timer(), Some((tmr_auto, 0x2000)));
        assert!(k.is_timer_active(tmr_auto));
        assert_eq!(k.pop_due_timer(), None);
        k.delete_timer(tmr_one).expect("del one");
        k.delete_timer(tmr_auto).expect("del auto");

        assert!(k.notify_task(t1, 0x0F, 1, None).expect("eSetBits").0);
        assert!(k.notify_task(t1, 0, 2, None).expect("eIncrement").0);
        assert!(
            k.notify_task(t1, 42, 3, None)
                .expect("eSetValueWithOverwrite")
                .0
        );
        assert!(
            !k.notify_task(t1, 99, 4, None)
                .expect("eSetValueWithoutOverwrite")
                .0
        );
        assert_eq!(
            k.notify_wait(0, !0u32, 0, false),
            Ok(NotifyWaitOutcome::Done {
                received: true,
                value: 42
            })
        );
        assert!(k.notify_task(t1, 0, 2, None).expect("eIncrement2").0);
        assert_eq!(
            k.notify_take(true, 0, false),
            Ok(NotifyTakeOutcome::Done(1))
        );

        let eg2 = k.create_event_group().expect("eg2");
        assert_eq!(
            k.event_group_wait_bits(eg2, 0b11, true, true, 5, false),
            Ok(EventWaitOutcome::Blocked)
        );
        assert_eq!(k.event_group_set_bits(eg2, 0b11), Ok(0));
        assert_eq!(k.select_next_task(), Some(t1));
        assert_eq!(
            k.event_group_wait_bits(eg2, 0b11, true, true, 0, true),
            Ok(EventWaitOutcome::Satisfied(0b11))
        );
        k.delete_event_group(eg2).expect("del eg2");

        let sb2 = k.create_stream_buffer(4, 1, false).expect("sb2");
        let mut sbuf = [0u8; 4];
        assert_eq!(
            k.stream_buffer_receive(sb2, &mut sbuf, 2),
            Ok(StreamOutcome::Blocked)
        );
        let _: bool = k.advance_tick();
        let _: bool = k.advance_tick();
        assert_eq!(k.select_next_task(), Some(t1));
        assert_eq!(
            k.stream_buffer_send(sb2, b"ok", 0),
            Ok(StreamOutcome::Completed(2))
        );
        assert_eq!(k.task_state_code(t1), 0);

        assert_eq!(
            k.stream_buffer_send(sb2, b"12", 0),
            Ok(StreamOutcome::Completed(2))
        );
        let t3 = k.create_task(b"t3", 3, 0, 0, 0, 0).expect("t3");
        assert_eq!(k.select_next_task(), Some(t3));
        assert_eq!(
            k.stream_buffer_send(sb2, b"x", 10),
            Ok(StreamOutcome::Blocked)
        );
        k.delete_task(Some(t3)).expect("delete blocked sender");
        assert_eq!(
            k.stream_buffer_receive(sb2, &mut sbuf, 0),
            Ok(StreamOutcome::Completed(4))
        );
        assert_eq!(k.task_state_code(t3), 4);
        k.delete_stream_buffer(sb2).expect("del sb2");
    }

    #[test]
    fn tier1_scheduler_task_queue_recursive_mutex_timer_and_event_group() {
        let mut k = KernelState::new();
        assert_eq!(k.scheduler_state(), 1);
        let low = tier1_setup_tasks_and_mutex(&mut k);
        tier1_stream_buffer_paths(&mut k);

        let t1 = k.create_task(b"t1", 2, 0, 0, 0, 0).expect("t1");
        let t2 = k.create_task(b"t2", 1, 0, 0, 0, 0).expect("t2");
        let _: bool = k.set_task_priority(Some(low), 1).expect("lower low prio");
        assert_eq!(k.select_next_task(), Some(t1));
        assert_eq!(k.current_handle(), Some(t1));

        tier1_blocking_queue_and_mutex(&mut k, t1, t2);
        tier1_timers_notify_event_and_stream(&mut k, t1);
    }

    #[test]
    fn generation_counters_wrap_at_max_generation_without_bricking_slots() {
        assert_eq!(next_generation(0), 1);
        assert_eq!(next_generation(MAX_GENERATION - 1), MAX_GENERATION);
        assert_eq!(next_generation(MAX_GENERATION), 1);
        assert_eq!(next_generation(MAX_GENERATION + 10), 1);

        let mut k = KernelState::new();
        k.queues[0].generation = MAX_GENERATION;
        let q = k
            .create_queue(1, 4)
            .expect("create queue at MAX_GENERATION");
        assert_eq!(q.generation(), MAX_GENERATION);
        k.delete_queue(q).expect("delete queue wraps to 1");
        let q2 = k.create_queue(1, 4).expect("recreate queue after wrap");
        assert_eq!(q2.generation(), 1);
        assert_eq!(k.delete_queue(q), Err(KernelError::StaleHandle));

        k.timers[0].generation = MAX_GENERATION;
        let t = k
            .create_timer(1, false, 0, 0)
            .expect("create timer at MAX_GENERATION");
        assert_eq!(t.generation(), MAX_GENERATION);
        k.delete_timer(t).expect("delete timer wraps to 1");
        let t2 = k
            .create_timer(1, false, 0, 0)
            .expect("recreate timer after wrap");
        assert_eq!(t2.generation(), 1);
        assert_eq!(k.delete_timer(t), Err(KernelError::InvalidHandle));

        k.event_groups[0].generation = MAX_GENERATION - 1;
        let eg = k
            .create_event_group()
            .expect("create event group at MAX_GENERATION");
        assert_eq!(eg.generation(), MAX_GENERATION);
        k.delete_event_group(eg).expect("delete event group");
        let eg2 = k
            .create_event_group()
            .expect("recreate event group wraps to 1");
        assert_eq!(eg2.generation(), 1);

        k.stream_buffers[0].generation = MAX_GENERATION;
        let sb = k
            .create_stream_buffer(4, 1, false)
            .expect("create stream buffer at MAX_GENERATION");
        assert_eq!(sb.generation(), MAX_GENERATION);
        k.delete_stream_buffer(sb)
            .expect("delete stream buffer wraps to 1");
        let sb2 = k
            .create_stream_buffer(4, 1, false)
            .expect("recreate stream buffer after wrap");
        assert_eq!(sb2.generation(), 1);
        assert_eq!(k.delete_stream_buffer(sb), Err(KernelError::StaleHandle));
    }

    #[test]
    fn handle_kind_tag_prevents_cross_type_aliasing() {
        let mut k = KernelState::new();
        let task = k.create_task(b"t", 1, 0, 0, 0, 0).expect("task");
        let queue = k.create_queue(1, 4).expect("queue");
        let timer = k.create_timer(1, false, 0, 0).expect("timer");
        let eg = k.create_event_group().expect("eg");
        let sb = k.create_stream_buffer(4, 1, false).expect("sb");

        // All five objects share slot=0, gen=1, yet their handles are distinct.
        assert_eq!(task.slot(), queue.slot());
        assert_eq!(task.generation(), queue.generation());
        assert_ne!(task, queue);
        assert_ne!(task, timer);
        assert_ne!(task, eg);
        assert_ne!(task, sb);

        assert_eq!(task.kind(), Some(HandleKind::Task));
        assert_eq!(queue.kind(), Some(HandleKind::Queue));
        assert_eq!(timer.kind(), Some(HandleKind::Timer));
        assert_eq!(eg.kind(), Some(HandleKind::EventGroup));
        assert_eq!(sb.kind(), Some(HandleKind::StreamBuffer));

        // Cross-type resolution is rejected even with matching (slot, gen).
        assert_eq!(k.resolve_task(queue), Err(KernelError::InvalidHandle));
        assert_eq!(
            k.notify_task(queue, 0, 2, None),
            Err(KernelError::InvalidHandle)
        );
        assert_eq!(k.resolve_queue(task), Err(KernelError::InvalidHandle));
        assert_eq!(k.delete_timer(task), Err(KernelError::InvalidHandle));
        assert_eq!(k.delete_event_group(task), Err(KernelError::InvalidHandle));
        assert_eq!(
            k.delete_stream_buffer(task),
            Err(KernelError::InvalidHandle)
        );

        // Invalid kind tags (0, 6, 7) are rejected by from_raw_u32.
        assert_eq!(
            GenHandle::from_raw_u32((0 << 29) | (1 << 8) | 1),
            Err(KernelError::InvalidHandle)
        );
        assert_eq!(
            GenHandle::from_raw_u32((6 << 29) | (1 << 8) | 1),
            Err(KernelError::InvalidHandle)
        );
        assert_eq!(
            GenHandle::from_raw_u32((7 << 29) | (1 << 8) | 1),
            Err(KernelError::InvalidHandle)
        );
    }

    #[test]
    fn xtimer_stop_queues_async_when_daemon_registered_and_drains_on_service() {
        let mut k = KernelState::new();
        let daemon = k.create_task(b"Tmr Svc", 4, 0, 0, 0, 0).expect("daemon");
        let worker = k.create_task(b"worker", 5, 0, 0, 0, 0).expect("worker");
        k.register_timer_service_task(daemon)
            .expect("register daemon");
        assert_eq!(k.select_next_task(), Some(worker));

        let timer = k.create_timer(10, false, 0, 0).expect("timer");
        k.start_timer(timer).expect("start timer");
        assert!(k.timers[timer.slot()].active);

        // From non-daemon task, stop is queued asynchronously until Tmr Svc drains it.
        k.stop_timer_async_or_sync(timer)
            .expect("enqueue async stop");
        assert!(
            k.timers[timer.slot()].active,
            "must remain active before Tmr Svc runs"
        );
        assert_eq!(k.process_timer_commands(), 1);
        assert!(
            !k.timers[timer.slot()].active,
            "must stop once Tmr Svc drains command"
        );

        // Stale timer handle is rejected immediately on enqueue.
        k.delete_timer(timer).expect("delete timer");
        assert_eq!(
            k.stop_timer_async_or_sync(timer),
            Err(KernelError::InvalidHandle)
        );

        // Start, Reset, and Delete all queue asynchronously when called from non-daemon task.
        let t2 = k.create_timer(10, false, 0, 0).expect("t2");
        assert!(!k.timers[t2.slot()].active);
        k.timer_cmd_async_or_sync(TimerCommandKind::Start, t2)
            .expect("enqueue start");
        assert!(!k.timers[t2.slot()].active);
        assert_eq!(k.process_timer_commands(), 1);
        assert!(k.timers[t2.slot()].active);

        k.timer_cmd_async_or_sync(TimerCommandKind::Reset, t2)
            .expect("enqueue reset");
        k.timer_cmd_async_or_sync(TimerCommandKind::Delete, t2)
            .expect("enqueue delete");
        assert!(k.timers[t2.slot()].occupied);
        assert_eq!(k.process_timer_commands(), 2);
        assert!(!k.timers[t2.slot()].occupied);
    }
}
