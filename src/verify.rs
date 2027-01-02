//! Feature-gated (`--features kani` / `cfg(kani)`) bounded model-checking
//! proofs for `freertos-rs` unsafe/FFI wrappers, handle encoding, heap
//! partitioning, queue ring arithmetic, and intrusive index lists.

#[cfg(kani)]
mod kani_proofs {
    use crate::ffi::{cstr_bytes, write_out_ptr};
    use crate::heap::{KernelHeap, HEAP_U64_WORDS};
    use crate::kernel::GenHandle;
    use crate::list::{IndexList, ListId, ListNode, MAX_TASKS};
    use crate::queue::QueueSlot;

    #[kani::proof]
    fn verify_gen_handle_roundtrip_and_invalid_rejected() {
        let slot: usize = kani::any();
        let generation: u32 = kani::any();
        kani::assume(slot < MAX_TASKS && generation >= 1 && generation <= 0x00FF_FFFF);

        let handle = GenHandle::pack(slot, generation);
        kani::assert(handle.is_some(), "valid slot and nonzero gen must pack");
        let h = handle.expect("packed");
        let raw = h.to_raw_u32();
        let unpacked = GenHandle::from_raw_u32(raw).expect("valid raw handle must unpack");
        kani::assert(unpacked.slot() == slot, "slot roundtrip preserved");
        kani::assert(
            unpacked.generation() == generation,
            "gen roundtrip preserved",
        );

        kani::assert(
            GenHandle::pack(slot, 0).is_none(),
            "zero generation rejected",
        );
        kani::assert(
            GenHandle::from_raw_u32(0).is_err(),
            "zero raw handle rejected",
        );
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn verify_heap_alloc_free_no_overlap_and_bounds() {
        let mut heap = KernelHeap::new();
        let w1: usize = kani::any();
        let w2: usize = kani::any();
        kani::assume(w1 <= 512 && w2 <= 512);

        if let Some((off1, len1)) = heap.alloc_u32_words(w1) {
            kani::assert(off1 < HEAP_U64_WORDS, "off1 in bounds");
            kani::assert(
                len1 >= 1 && off1.saturating_add(len1) <= HEAP_U64_WORDS,
                "range1 in bounds",
            );
            if let Some((off2, len2)) = heap.alloc_u32_words(w2) {
                kani::assert(
                    off2.saturating_add(len2) <= HEAP_U64_WORDS,
                    "range2 in bounds",
                );
                let disjoint =
                    off1.saturating_add(len1) <= off2 || off2.saturating_add(len2) <= off1;
                kani::assert(disjoint, "concurrent heap allocations must never overlap");
                kani::assert(heap.free(off2), "freeing valid offset2 succeeds");
            }
            kani::assert(heap.free(off1), "freeing valid offset1 succeeds");
            kani::assert(!heap.free(off1), "double free rejected");
        }
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn verify_queue_ring_bounds_and_fifo() {
        let cap: usize = kani::any();
        kani::assume(cap >= 1 && cap <= 4);

        let mut q = QueueSlot::empty();
        q.occupied = true;
        q.capacity = cap;
        q.item_size = 1;

        let count: usize = kani::any();
        kani::assume(count <= cap);
        let mut expected = [0u8; 4];
        for i in 0..count {
            let v: u8 = kani::any();
            expected[i] = v;
            q.push_item(&[v], false);
            kani::assert(q.len <= q.capacity, "queue len bounded by capacity");
            kani::assert(q.tail < q.capacity, "tail in bounds");
        }
        for i in 0..count {
            let mut out = [0u8; 1];
            q.pop_item(&mut out);
            kani::assert(out[0] == expected[i], "FIFO item order preserved");
            kani::assert(q.head < q.capacity, "head in bounds");
        }
        kani::assert(q.len == 0 && q.head == q.tail, "FIFO drained to empty");
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn verify_index_list_push_remove_bounded() {
        let mut nodes = [ListNode::new(); MAX_TASKS];
        let mut list = IndexList::new();
        let s0: usize = kani::any();
        let s1: usize = kani::any();
        kani::assume(s0 < MAX_TASKS && s1 < MAX_TASKS && s0 != s1);

        list.push_back(&mut nodes, s0, ListId::Ready(0));
        list.push_back(&mut nodes, s1, ListId::Ready(0));
        kani::assert(list.pop_front(&mut nodes) == Some(s0), "FIFO first");
        kani::assert(list.pop_front(&mut nodes) == Some(s1), "FIFO second");
        kani::assert(list.pop_front(&mut nodes).is_none(), "drained");
    }

    #[kani::proof]
    #[kani::unwind(20)]
    fn verify_ffi_pointer_helpers_null_safe() {
        let null_ptr: *mut u32 = core::ptr::null_mut();
        // SAFETY: Null pointer is explicitly handled by returning false.
        let wrote_null = unsafe { write_out_ptr(null_ptr, 42u32) };
        kani::assert(!wrote_null, "null out pointer must return false");

        let mut val = 0u32;
        let expected: u32 = kani::any();
        // SAFETY: `&raw mut val` is aligned, valid, and uniquely writable.
        let wrote_valid = unsafe { write_out_ptr(&raw mut val, expected) };
        kani::assert(
            wrote_valid && val == expected,
            "valid out pointer writes value",
        );

        // SAFETY: Null C-string pointer returns zeroed 16-byte buffer safely.
        let empty = unsafe { cstr_bytes(core::ptr::null()) };
        kani::assert(empty == [0u8; 16], "null C string produces zeroed name");
    }

    #[kani::proof]
    #[kani::unwind(10)]
    fn verify_stream_buffer_ring_bounds_and_framing() {
        use crate::stream_buffer::{StreamBufferSlot, MESSAGE_LENGTH_BYTES};
        let mut sb = StreamBufferSlot::empty();
        sb.occupied = true;
        sb.is_message_buffer = true;
        sb.capacity = 12;

        let b0: u8 = kani::any();
        let b1: u8 = kani::any();
        let ok = sb.send_message(&[b0, b1]);
        kani::assert(ok, "2-byte message fits in 12-byte message buffer");
        kani::assert(
            sb.bytes_available() == MESSAGE_LENGTH_BYTES + 2,
            "length header + payload accounted",
        );
        let mut out = [0u8; 4];
        let rx = sb.receive_message(&mut out);
        kani::assert(rx == Some(2), "message length preserved");
        kani::assert(out[0] == b0 && out[1] == b1, "payload preserved");
        kani::assert(sb.is_empty(), "buffer drained");
    }

    #[kani::proof]
    fn verify_next_generation_never_aliases_or_zeros() {
        use crate::kernel::{next_generation, MAX_GENERATION};
        let current: u32 = kani::any();
        kani::assume(current >= 1 && current <= MAX_GENERATION);
        let next = next_generation(current);
        kani::assert(
            next >= 1 && next <= MAX_GENERATION,
            "next generation stays in valid non-zero 24-bit range",
        );
        kani::assert(
            next != current,
            "single delete/recreate must never reuse the previous generation",
        );
    }

    #[kani::proof]
    #[kani::unwind(8)]
    fn verify_task_aba_stale_handle_rejected() {
        use crate::kernel::{KernelError, KernelState};
        let mut k = KernelState::new();
        let prio1: u8 = kani::any();
        let prio2: u8 = kani::any();
        kani::assume(prio1 <= 7 && prio2 <= 7);

        let h1 = k.create_task(b"a", prio1, 0, 0, 0, 0).expect("create h1");
        k.delete_task(Some(h1)).expect("delete h1");
        let h2 = k.create_task(b"b", prio2, 0, 0, 0, 0).expect("create h2");

        kani::assert(h1.slot() == h2.slot(), "slot reused");
        kani::assert(h1 != h2, "reused slot gets distinct handle");
        kani::assert(
            k.resolve_task(h1) == Err(KernelError::StaleHandle),
            "stale task handle rejected by resolve_task",
        );
        kani::assert(
            k.notify_task(h1, 0, 2, None) == Err(KernelError::StaleHandle),
            "stale task handle rejected by notify_task",
        );
    }

    #[kani::proof]
    #[kani::unwind(8)]
    fn verify_object_aba_stale_handles_rejected() {
        use crate::kernel::KernelState;
        let mut k = KernelState::new();

        let q1 = k.create_queue(1, 2).expect("q1");
        k.delete_queue(q1).expect("del q1");
        let q2 = k.create_queue(1, 2).expect("q2");
        kani::assert(
            q1 != q2 && k.delete_queue(q1).is_err(),
            "stale queue rejected",
        );

        let t1 = k.create_timer(1, false, 0, 0).expect("t1");
        k.delete_timer(t1).expect("del t1");
        let t2 = k.create_timer(1, false, 0, 0).expect("t2");
        kani::assert(
            t1 != t2 && k.delete_timer(t1).is_err(),
            "stale timer rejected",
        );

        let eg1 = k.create_event_group().expect("eg1");
        k.delete_event_group(eg1).expect("del eg1");
        let eg2 = k.create_event_group().expect("eg2");
        kani::assert(
            eg1 != eg2 && k.delete_event_group(eg1).is_err(),
            "stale event group rejected",
        );

        let sb1 = k.create_stream_buffer(4, 1, false).expect("sb1");
        k.delete_stream_buffer(sb1).expect("del sb1");
        let sb2 = k.create_stream_buffer(4, 1, false).expect("sb2");
        kani::assert(
            sb1 != sb2 && k.delete_stream_buffer(sb1).is_err(),
            "stale stream buffer rejected",
        );
    }
}
