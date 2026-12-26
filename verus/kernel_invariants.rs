//! Selective Verus deductive invariant proofs for `freertos-rs` — **abstract
//! spec model** (not yet directly linked against `src/` types).
//!
//! Covers handle encoding (`src/kernel.rs` `GenHandle`: 24-bit generation in
//! bits `8..32`, 1-based 8-bit slot in bits `0..8`), heap conservation/non-overlap,
//! and ring-buffer invariants.
//!
//! Run with: `verus --crate-type lib verus/kernel_invariants.rs`

#[allow(unused_imports)]
use vstd::prelude::*;

verus! {

pub open spec fn valid_handle(slot: nat, generation: nat, max_tasks: nat) -> bool {
    slot < max_tasks && generation >= 1 && generation <= 0x00FF_FFFFnat
}

/// Mirrors `GenHandle::pack` in `src/kernel.rs`: `(gen_24 << 8) | (slot_8 + 1)`.
pub open spec fn pack_handle(slot: nat, generation: nat) -> nat {
    (generation * 256nat) + (slot + 1)
}

pub open spec fn unpack_slot(raw: nat) -> nat {
    ((raw % 256nat) - 1) as nat
}

pub open spec fn unpack_gen(raw: nat) -> nat {
    raw / 256nat
}

pub proof fn lemma_handle_roundtrip(slot: nat, generation: nat, max_tasks: nat)
    requires
        valid_handle(slot, generation, max_tasks),
        max_tasks <= 255nat,
    ensures
        unpack_slot(pack_handle(slot, generation)) == slot,
        unpack_gen(pack_handle(slot, generation)) == generation,
        pack_handle(slot, generation) >= 257nat,
        pack_handle(slot, generation) <= 0xFFFF_FFFFnat,
{
    let raw = pack_handle(slot, generation);
    let slot_plus_one = slot + 1;
    assert(raw == generation * 256nat + slot_plus_one);
    assert(slot_plus_one >= 1 && slot_plus_one <= 255nat);
    assert(raw % 256nat == slot_plus_one) by (nonlinear_arith)
        requires raw == generation * 256nat + slot_plus_one, slot_plus_one < 256nat;
    assert(raw / 256nat == generation) by (nonlinear_arith)
        requires raw == generation * 256nat + slot_plus_one, slot_plus_one < 256nat;
}

pub open spec fn valid_ring(head: nat, tail: nat, len: nat, cap: nat) -> bool {
    cap >= 1 && len <= cap && head < cap && tail < cap
        && tail == ((head + len) % cap)
}

pub proof fn lemma_ring_push_preserves_invariant(head: nat, tail: nat, len: nat, cap: nat)
    requires
        valid_ring(head, tail, len, cap),
        len < cap,
    ensures
        valid_ring(head, ((tail + 1) % cap), len + 1, cap),
{
    let sum = head + len;
    if sum < cap {
        vstd::arithmetic::div_mod::lemma_small_mod(sum, cap);
    } else {
        let diff = (sum - cap) as nat;
        vstd::arithmetic::div_mod::lemma_mod_sub_multiples_vanish(sum as int, cap as int);
        vstd::arithmetic::div_mod::lemma_small_mod(diff, cap);
        vstd::arithmetic::div_mod::lemma_mod_sub_multiples_vanish((sum + 1) as int, cap as int);
    }
}

pub proof fn lemma_ring_pop_preserves_invariant(head: nat, tail: nat, len: nat, cap: nat)
    requires
        valid_ring(head, tail, len, cap),
        len >= 1,
    ensures
        valid_ring(((head + 1) % cap), tail, (len - 1) as nat, cap),
{
    if head + 1 < cap {
        vstd::arithmetic::div_mod::lemma_small_mod(head + 1, cap);
    } else {
        let lm1 = (len - 1) as nat;
        vstd::arithmetic::div_mod::lemma_mod_self_0(cap as int);
        vstd::arithmetic::div_mod::lemma_mod_multiples_vanish(1, lm1 as int, cap as int);
    }
}

pub proof fn lemma_heap_split_conserves_words(
    block_offset: nat,
    block_len: nat,
    alloc_len: nat,
    total_words: nat,
)
    requires
        block_offset + block_len <= total_words,
        alloc_len >= 1,
        alloc_len <= block_len,
    ensures
        block_offset + alloc_len <= total_words,
        (block_offset + alloc_len) + (block_len - alloc_len) == block_offset + block_len,
{
}

pub proof fn lemma_stream_message_framing_bounds(
    msg_len: nat,
    len_bytes: nat,
    used: nat,
    cap: nat,
)
    requires
        len_bytes == 4nat,
        used <= cap,
        len_bytes + msg_len <= cap - used,
    ensures
        used + len_bytes + msg_len <= cap,
{
}

} // verus!
