# FRustOS Safety-Claim Matrix

Every load-bearing safety claim in `examples/frustos/` (`freertos-rs`), its exact
verification status, and what remains **outside** the proved boundary.

Checked automatically by `DryRunExecutionTest.test_safety_matrix_symbols_exist`
in `test_freertos_rs_ci.py` (run by `//examples/frustos:ci_static`): every backticked
reference of the form `verus:<fn>`, `kani:<fn>`, `unit:<fn>`, or `sim:<stem>` MUST
exist in the repository.

Status tags:
- **Proved-Spec-Only** — proved by Verus in `verus/kernel_invariants.rs` over an abstract spec model (not yet directly bound to `src/` types).
- **Bounded-Kani** — bounded model-checked over real `src/` code under `#[cfg(kani)]` in `src/verify.rs`.
- **Host-Unit-Tested** — verified by a deterministic host unit test (`#[test]`), not yet exercised end-to-end in VirtMCU simulation.
- **VirtMCU-Sim-Tested** — executed end-to-end as compiled firmware in deterministic VirtMCU simulation.
- **Not-Proved** — outside current formal/simulation guarantees (documented explicitly).

| ID | Claim | Status | Evidence | Unproved TCB / Limit |
| --- | --- | --- | --- | --- |
| FR-001 | `GenHandle` round-trips 3-bit kind tag + 21-bit generation + 1-based 8-bit slot and rejects `0`/NULL or invalid kind | Bounded-Kani, Proved-Spec-Only, Host-Unit-Tested, VirtMCU-Sim-Tested | `kani:verify_gen_handle_roundtrip_and_invalid_rejected`, `verus:lemma_handle_roundtrip`, `unit:handle_kind_tag_prevents_cross_type_aliasing`, `sim:freertos_rs_stale_handle` | Verus lemma is an abstract model; C-ABI callers casting arbitrary integers rely on `ffi.rs` boundary validation. |
| FR-002 | Deleted handle is rejected after slot reuse (ABA safety) and cross-type handles cannot alias | Bounded-Kani, Host-Unit-Tested, VirtMCU-Sim-Tested | `kani:verify_next_generation_never_aliases_or_zeros`, `kani:verify_task_aba_stale_handle_rejected`, `kani:verify_object_aba_stale_handles_rejected`, `unit:stale_handle_rejected_after_delete_and_slot_reuse`, `unit:generation_counters_wrap_at_max_generation_without_bricking_slots`, `unit:handle_kind_tag_prevents_cross_type_aliasing`, `sim:freertos_rs_stale_handle` | 21-bit generation wraps after `0x001F_FFFF` deletes on the same slot (proven non-aliasing on any single step). |
| FR-003 | Kernel heap allocations stay in bounds, never overlap, and reject double-free | Bounded-Kani, VirtMCU-Sim-Tested | `kani:verify_heap_alloc_free_no_overlap_and_bounds`, `sim:freertos_rs_heap_parity` | Bounded Kani unwind (`6`). |
| FR-004 | Queue ring buffer stays bounded by capacity and preserves FIFO byte order | Bounded-Kani, Proved-Spec-Only, Host-Unit-Tested, VirtMCU-Sim-Tested | `kani:verify_queue_ring_bounds_and_fifo`, `verus:lemma_ring_push_preserves_invariant`, `verus:lemma_ring_pop_preserves_invariant`, `unit:queue_slot_push_pop_wraps_and_preserves_fifo`, `sim:freertos_rs_queue_parity` | Bounded Kani unwind (`6`, `cap <= 4`). |
| FR-005 | Stream/message buffer ring framing stays within capacity | Bounded-Kani | `kani:verify_stream_buffer_ring_bounds_and_framing` | Bounded Kani unwind (`10`). |
| FR-006 | Intrusive index list push/pop preserves FIFO ordering and bounds | Bounded-Kani | `kani:verify_index_list_push_remove_bounded` | Bounded Kani unwind (`6`). |
| FR-007 | Null output pointers and null C-string pointers are safely rejected in `ffi.rs` helpers | Bounded-Kani | `kani:verify_ffi_pointer_helpers_null_safe` | Covers helper functions only, not arbitrary non-null dangling/aliased C pointers. |
| FR-008 | Pre-switch stack guard detects canary overwrite and insufficient headroom | Host-Unit-Tested, VirtMCU-Sim-Tested | `unit:stack_high_water_mark_scans_untouched_fill_words`, `sim:freertos_rs_stack_guard` | Detects overflow at switch boundary; does not prove absence of mid-frame stack smash before next switch. |
| FR-009 | `uxTaskGetStackHighWaterMark` scans contiguous `0xA5A5_A5A5` words above `STACK_CANARY` | Host-Unit-Tested | `unit:stack_high_water_mark_scans_untouched_fill_words` | Returns `0` if canary is corrupted; not yet run end-to-end in VirtMCU simulation or on physical silicon. |
| FR-010 | Mutex priority inheritance boosts low holder and restores base priority on nested release | Host-Unit-Tested, VirtMCU-Sim-Tested | `unit:priority_inheritance_boosts_low_holder_and_nested_release_restores_at_zero`, `sim:freertos_rs_prio_inherit` | Not formally proved for unbounded nested mutex chains. |
| FR-011 | `PendSV`/`SVC` naked asm context switch, FPU lazy stacking, and `BASEPRI`/CLINT masking | Not-Proved | — | Architecture-specific `unsafe` asm in `src/port/` and `unsafe` wrappers in `src/ffi.rs` are in the unproved TCB. |
| FR-012 | Hard real-time worst-case interrupt/scheduling latency bounds | Not-Proved | — | No formal timing proof; VirtMCU simulation is functionally deterministic, not cycle-accurate silicon timing. |
| FR-013 | Physical-silicon execution parity of showcase LCD board demos | Not-Proved | — | Showcase demos currently run in VirtMCU; clock/pinmux/wait-state/power-up sequencing requires hardware validation. |

## Unproved Trusted Computing Base (TCB)
- `src/ffi.rs` (`unsafe` C-ABI pointer dereferences and aliasing invariants outside `kani:verify_ffi_pointer_helpers_null_safe`).
- `src/port/` (naked-assembly `PendSV_Handler`, `SVC_Handler`, `BASEPRI`/CLINT interrupt masking, Cortex-M33 `PSPLIM`).
- Compiler toolchain (`rustc` / LLVM / `lld`) and proof checkers (`verus`, `kani`).
- That each spec/assertion accurately captures the intended safety requirement.
