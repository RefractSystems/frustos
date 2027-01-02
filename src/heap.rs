//! `#![forbid(unsafe_code)]` 8-byte-aligned static heap allocator for `freertos-rs`.
//!
//! Replaces `FreeRTOS` C `heap_4.c` with a safe block-metadata allocator over
//! a fixed `[u64; HEAP_U64_WORDS]` backing array, supporting `xTaskCreate`
//! stack allocation and `vTaskDelete` reclamation.

#![forbid(unsafe_code)]

#[cfg(not(kani))]
use crate::list::MAX_TASKS;

/// Default 12 KiB total heap (`1536 * 8` bytes), overridable via `FREERTOS_RS_HEAP_U64_WORDS`.
pub const HEAP_U64_WORDS: usize = crate::config::HEAP_U64_WORDS;

// Keep `coalesce()` within `verify_heap_alloc_free_no_overlap_and_bounds`'s `unwind(6)` bound.
#[cfg(kani)]
const MAX_HEAP_BLOCKS: usize = 4;
#[cfg(not(kani))]
const MAX_HEAP_BLOCKS: usize = MAX_TASKS * 2;

#[derive(Copy, Clone, Debug, Default)]
struct HeapBlock {
    active: bool,
    used: bool,
    offset_u64: usize,
    len_u64: usize,
}

impl HeapBlock {
    const fn empty() -> Self {
        Self {
            active: false,
            used: false,
            offset_u64: 0,
            len_u64: 0,
        }
    }
}

/// `FreeRTOS` `HeapStats_t` structure returned by `vPortGetHeapStats`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct HeapStats {
    pub available_heap_space_in_bytes: usize,
    pub size_of_largest_free_block_in_bytes: usize,
    pub size_of_smallest_free_block_in_bytes: usize,
    pub number_of_free_blocks: usize,
    pub minimum_ever_free_bytes_remaining: usize,
    pub number_of_successful_allocations: usize,
    pub number_of_successful_frees: usize,
}

/// Safe block allocator tracking 8-byte-aligned regions in `[0..HEAP_U64_WORDS]`.
pub struct KernelHeap {
    blocks: [HeapBlock; MAX_HEAP_BLOCKS],
    initialized: bool,
    min_ever_free_bytes: usize,
    total_allocations: usize,
    total_frees: usize,
}

impl Default for KernelHeap {
    fn default() -> Self {
        Self::new()
    }
}

impl KernelHeap {
    /// Creates a new uninitialized [`KernelHeap`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            blocks: [HeapBlock::empty(); MAX_HEAP_BLOCKS],
            initialized: false,
            min_ever_free_bytes: HEAP_U64_WORDS.saturating_mul(8),
            total_allocations: 0,
            total_frees: 0,
        }
    }

    fn ensure_init(&mut self) {
        if !self.initialized {
            if let Some(first) = self.blocks.get_mut(0) {
                *first = HeapBlock {
                    active: true,
                    used: false,
                    offset_u64: 0,
                    len_u64: HEAP_U64_WORDS,
                };
            }
            self.initialized = true;
        }
    }

    /// Allocates at least `words_u32` 32-bit stack words (8-byte aligned).
    /// Returns `(offset_u64, len_u64)` on success.
    pub fn alloc_u32_words(&mut self, words_u32: usize) -> Option<(usize, usize)> {
        self.ensure_init();
        let need_u64 = words_u32.div_ceil(2).max(1);

        let idx = self
            .blocks
            .iter()
            .position(|b| b.active && !b.used && b.len_u64 >= need_u64)?;

        let (offset_u64, len_u64) = {
            let b = self.blocks.get(idx)?;
            (b.offset_u64, b.len_u64)
        };
        let rem = len_u64.saturating_sub(need_u64);

        if rem > 0 {
            let free_slot = self.blocks.iter().position(|b| !b.active)?;
            if let Some(split) = self.blocks.get_mut(free_slot) {
                *split = HeapBlock {
                    active: true,
                    used: false,
                    offset_u64: offset_u64.saturating_add(need_u64),
                    len_u64: rem,
                };
            }
        }

        if let Some(b) = self.blocks.get_mut(idx) {
            b.used = true;
            b.len_u64 = need_u64;
        }
        self.total_allocations = self.total_allocations.saturating_add(1);
        let free_now = self.free_bytes();
        if free_now < self.min_ever_free_bytes {
            self.min_ever_free_bytes = free_now;
        }
        Some((offset_u64, need_u64))
    }

    /// Allocates at least `bytes` bytes (8-byte aligned), returning the `u64` heap offset.
    pub fn alloc_bytes(&mut self, bytes: usize) -> Option<usize> {
        if bytes == 0 {
            return None;
        }
        let words_u32 = bytes.div_ceil(4);
        self.alloc_u32_words(words_u32).map(|(offset, _)| offset)
    }

    /// Returns the total free heap size in bytes.
    #[must_use]
    pub fn free_bytes(&self) -> usize {
        if !self.initialized {
            return HEAP_U64_WORDS.saturating_mul(8);
        }
        self.blocks
            .iter()
            .filter(|b| b.active && !b.used)
            .map(|b| b.len_u64.saturating_mul(8))
            .sum()
    }

    /// Frees the allocated block at `offset_u64` and coalesces adjacent free blocks.
    pub fn free(&mut self, offset_u64: usize) -> bool {
        self.ensure_init();
        let Some(idx) = self
            .blocks
            .iter()
            .position(|b| b.active && b.used && b.offset_u64 == offset_u64)
        else {
            return false;
        };
        if let Some(b) = self.blocks.get_mut(idx) {
            b.used = false;
        }
        self.total_frees = self.total_frees.saturating_add(1);
        self.coalesce();
        true
    }

    /// Returns the lowest free heap size in bytes ever observed.
    #[must_use]
    pub const fn minimum_ever_free_bytes(&self) -> usize {
        self.min_ever_free_bytes
    }

    /// Collects [`HeapStats`] matching `FreeRTOS` `vPortGetHeapStats`.
    #[must_use]
    pub fn stats(&self) -> HeapStats {
        if !self.initialized {
            let total = HEAP_U64_WORDS.saturating_mul(8);
            return HeapStats {
                available_heap_space_in_bytes: total,
                size_of_largest_free_block_in_bytes: total,
                size_of_smallest_free_block_in_bytes: total,
                number_of_free_blocks: 1,
                minimum_ever_free_bytes_remaining: total,
                number_of_successful_allocations: 0,
                number_of_successful_frees: 0,
            };
        }
        let mut available = 0usize;
        let mut largest = 0usize;
        let mut smallest = usize::MAX;
        let mut free_blocks = 0usize;
        for b in &self.blocks {
            if b.active && !b.used {
                let bytes = b.len_u64.saturating_mul(8);
                available = available.saturating_add(bytes);
                largest = largest.max(bytes);
                smallest = smallest.min(bytes);
                free_blocks = free_blocks.saturating_add(1);
            }
        }
        HeapStats {
            available_heap_space_in_bytes: available,
            size_of_largest_free_block_in_bytes: largest,
            size_of_smallest_free_block_in_bytes: if free_blocks == 0 { 0 } else { smallest },
            number_of_free_blocks: free_blocks,
            minimum_ever_free_bytes_remaining: self.min_ever_free_bytes,
            number_of_successful_allocations: self.total_allocations,
            number_of_successful_frees: self.total_frees,
        }
    }

    fn coalesce(&mut self) {
        loop {
            let mut merged = false;
            for i in 0..MAX_HEAP_BLOCKS {
                let Some(bi) = self.blocks.get(i).copied() else {
                    continue;
                };
                if !bi.active || bi.used {
                    continue;
                }
                let end_i = bi.offset_u64.saturating_add(bi.len_u64);
                for j in 0..MAX_HEAP_BLOCKS {
                    if i == j {
                        continue;
                    }
                    let Some(bj) = self.blocks.get(j).copied() else {
                        continue;
                    };
                    if bj.active && !bj.used && bj.offset_u64 == end_i {
                        if let Some(b_dst) = self.blocks.get_mut(i) {
                            b_dst.len_u64 = b_dst.len_u64.saturating_add(bj.len_u64);
                        }
                        if let Some(b_src) = self.blocks.get_mut(j) {
                            *b_src = HeapBlock::empty();
                        }
                        merged = true;
                        break;
                    }
                }
                if merged {
                    break;
                }
            }
            if !merged {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alloc_free_and_coalesce() {
        let mut heap = KernelHeap::new();
        let (off1, len1) = heap.alloc_u32_words(128).expect("alloc1");
        let (off2, len2) = heap.alloc_u32_words(256).expect("alloc2");
        assert_eq!(off1, 0);
        assert_eq!(len1, 64);
        assert_eq!(off2, 64);
        assert_eq!(len2, 128);

        assert!(heap.free(off1));
        assert!(heap.free(off2));

        // After coalescing, the entire heap is contiguous again.
        let (off3, len3) = heap
            .alloc_u32_words(HEAP_U64_WORDS * 2)
            .expect("full alloc");
        assert_eq!(off3, 0);
        assert_eq!(len3, HEAP_U64_WORDS);

        let st = heap.stats();
        assert_eq!(st.available_heap_space_in_bytes, 0);
        assert_eq!(st.number_of_free_blocks, 0);
        assert_eq!(st.size_of_smallest_free_block_in_bytes, 0);
        assert_eq!(st.minimum_ever_free_bytes_remaining, 0);
        assert_eq!(st.number_of_successful_allocations, 3);
        assert_eq!(st.number_of_successful_frees, 2);
        assert_eq!(heap.minimum_ever_free_bytes(), 0);
    }

    #[test]
    fn uninitialized_heap_stats_reports_full_capacity() {
        let mut heap = KernelHeap::default();
        assert_eq!(heap.alloc_bytes(0), None);
        assert!(!heap.free(9999));
        let st = heap.stats();
        let total = HEAP_U64_WORDS * 8;
        assert_eq!(st.available_heap_space_in_bytes, total);
        assert_eq!(st.size_of_largest_free_block_in_bytes, total);
        assert_eq!(st.size_of_smallest_free_block_in_bytes, total);
        assert_eq!(st.number_of_free_blocks, 1);
    }
}
