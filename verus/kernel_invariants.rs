//! Selective Verus deductive invariant proofs for `freertos-rs` — **abstract
//! spec model** (not yet directly linked against `src/` types).
//!
//! Covers handle encoding (`src/kernel.rs` `GenHandle`: 3-bit kind tag in bits
//! `29..32`, 21-bit generation in bits `8..29`, 1-based 8-bit slot in bits `0..8`)
//! and ring-buffer invariants.
//!
//! Run with: `verus --crate-type lib verus/kernel_invariants.rs`

#[allow(unused_imports)]
use vstd::prelude::*;

verus! {

pub open spec fn valid_handle(slot: nat, generation: nat, max_tasks: nat) -> bool {
    slot < max_tasks && generation >= 1 && generation <= 0x001F_FFFFnat
}

/// Mirrors `GenHandle::pack` in `src/kernel.rs`: `(kind_3 << 29) | (gen_21 << 8) | (slot_8 + 1)`.
pub open spec fn pack_handle(slot: nat, generation: nat) -> nat {
    (1nat * 536_870_912nat) + (generation * 256nat) + (slot + 1)
}

pub open spec fn unpack_slot(raw: nat) -> nat {
    ((raw % 256nat) - 1) as nat
}

pub open spec fn unpack_gen(raw: nat) -> nat {
    (raw / 256nat) % 2_097_152nat
}

pub proof fn lemma_handle_roundtrip(slot: nat, generation: nat, max_tasks: nat)
    requires
        valid_handle(slot, generation, max_tasks),
        max_tasks <= 255nat,
    ensures
        unpack_slot(pack_handle(slot, generation)) == slot,
        unpack_gen(pack_handle(slot, generation)) == generation,
        pack_handle(slot, generation) >= 536_871_169nat,
        pack_handle(slot, generation) <= 0xFFFF_FFFFnat,
{
    let raw = pack_handle(slot, generation);
    let slot_plus_one = slot + 1;
    assert(slot_plus_one >= 1 && slot_plus_one <= 255nat);
    assert(raw % 256nat == slot_plus_one) by (nonlinear_arith)
        requires raw == 536_870_912nat + generation * 256nat + slot_plus_one, slot_plus_one < 256nat;
    assert((raw / 256nat) % 2_097_152nat == generation) by (nonlinear_arith)
        requires raw == 536_870_912nat + generation * 256nat + slot_plus_one,
            slot_plus_one < 256nat,
            generation <= 0x001F_FFFFnat;
}

/// Bit-exact `u32` verification matching `GenHandle::pack_typed` and `slot()`/`generation()`/`kind()`.
pub proof fn lemma_pack_unpack_u32_bit_exact(kind: u32, generation: u32, slot: u32)
    requires
        kind >= 1u32 && kind <= 5u32,
        generation >= 1u32 && generation <= 0x001F_FFFFu32,
        slot < 255u32,
    ensures
        (((kind << 29u32) | (generation << 8u32) | ((slot + 1u32) as u32)) >> 29u32) == kind,
        ((((kind << 29u32) | (generation << 8u32) | ((slot + 1u32) as u32)) >> 8u32) & 0x001F_FFFFu32) == generation,
        (((kind << 29u32) | (generation << 8u32) | ((slot + 1u32) as u32)) & 0xFFu32) == ((slot + 1u32) as u32),
        ((kind << 29u32) | (generation << 8u32) | ((slot + 1u32) as u32)) != 0u32,
{
    assert((((kind << 29u32) | (generation << 8u32) | ((slot + 1u32) as u32)) >> 29u32) == kind) by (bit_vector)
        requires kind >= 1u32 && kind <= 5u32, generation >= 1u32 && generation <= 0x001F_FFFFu32, slot < 255u32;
    assert(((((kind << 29u32) | (generation << 8u32) | ((slot + 1u32) as u32)) >> 8u32) & 0x001F_FFFFu32) == generation) by (bit_vector)
        requires kind >= 1u32 && kind <= 5u32, generation >= 1u32 && generation <= 0x001F_FFFFu32, slot < 255u32;
    assert((((kind << 29u32) | (generation << 8u32) | ((slot + 1u32) as u32)) & 0xFFu32) == ((slot + 1u32) as u32)) by (bit_vector)
        requires kind >= 1u32 && kind <= 5u32, generation >= 1u32 && generation <= 0x001F_FFFFu32, slot < 255u32;
    assert(((kind << 29u32) | (generation << 8u32) | ((slot + 1u32) as u32)) != 0u32) by (bit_vector)
        requires kind >= 1u32 && kind <= 5u32, generation >= 1u32 && generation <= 0x001F_FFFFu32, slot < 255u32;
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

} // verus!
