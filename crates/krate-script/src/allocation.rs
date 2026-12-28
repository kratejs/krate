//! On macOS, malloc can keep large freed buffers resident even after
//! malloc_zone_pressure_relief. Give these blocks back at collection time.
#![allow(unsafe_code)]

use rquickjs::allocator::Allocator;
use std::ptr;

pub(crate) struct PageHeap;

// Keep the ordinary heap for QuickJS arenas. Store the block length in front
// of the payload, preserving the system allocator's 16-byte alignment.
const MAPPED: usize = 1 << 20;
const HEADER: usize = 16;

fn allocate(size: usize, zero: bool) -> *mut u8 {
    if size == 0 || size > isize::MAX as usize - HEADER {
        return ptr::null_mut();
    }
    let len = size + HEADER;
    // SAFETY: len covers the header and the payload. Anonymous private
    // mappings start zeroed and are exclusively owned by this allocator.
    unsafe {
        let block = if size >= MAPPED {
            let mapped = libc::mmap(
                ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            );
            if mapped == libc::MAP_FAILED {
                return ptr::null_mut();
            }
            mapped
        } else if zero {
            libc::calloc(1, len)
        } else {
            libc::malloc(len)
        };
        if block.is_null() {
            return ptr::null_mut();
        }
        block.cast::<usize>().write(size);
        block.cast::<u8>().add(HEADER)
    }
}

// SAFETY: all successful allocations have an aligned, initialized size header.
// Only the payload is exposed to QuickJS. The same size selects the matching
// deallocator and bounds copies when moving between malloc and mmap.
unsafe impl Allocator for PageHeap {
    fn alloc(&mut self, size: usize) -> *mut u8 {
        allocate(size, false)
    }

    fn calloc(&mut self, count: usize, size: usize) -> *mut u8 {
        allocate(count.checked_mul(size).unwrap_or(0), true)
    }

    unsafe fn usable_size(ptr: *mut u8) -> usize {
        unsafe { ptr.sub(HEADER).cast::<usize>().read() }
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8) {
        unsafe {
            let size = Self::usable_size(ptr);
            let block = ptr.sub(HEADER).cast();
            if size >= MAPPED {
                libc::munmap(block, size + HEADER);
            } else {
                libc::free(block);
            }
        }
    }

    unsafe fn realloc(&mut self, ptr: *mut u8, size: usize) -> *mut u8 {
        if ptr.is_null() {
            return self.alloc(size);
        }
        unsafe {
            if size == 0 {
                self.dealloc(ptr);
                return ptr::null_mut();
            }
            let old = Self::usable_size(ptr);
            if old < MAPPED && size < MAPPED {
                let block = libc::realloc(ptr.sub(HEADER).cast(), HEADER + size);
                if block.is_null() {
                    return ptr::null_mut();
                }
                block.cast::<usize>().write(size);
                return block.cast::<u8>().add(HEADER);
            }
            let next = self.alloc(size);
            if !next.is_null() {
                ptr::copy_nonoverlapping(ptr, next, old.min(size));
                self.dealloc(ptr);
            }
            next
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligned_blocks_keep_their_contents_across_the_mapping_boundary() {
        let mut heap = PageHeap;
        assert!(heap.alloc(0).is_null());
        assert!(heap.alloc(usize::MAX).is_null());
        assert!(heap.calloc(usize::MAX, 2).is_null());
        // SAFETY: use each non-null allocation only until release or resize.
        unsafe {
            for length in [1, 127, MAPPED - 1, MAPPED, MAPPED + 1] {
                let mut block = heap.calloc(1, length);
                assert!(!block.is_null());
                assert!(std::slice::from_raw_parts(block, length)
                    .iter()
                    .all(|v| *v == 0));
                let mut previous = length;
                for next in [32, MAPPED + 5, MAPPED * 2, MAPPED - 1, 11] {
                    assert_eq!(block as usize % HEADER, 0);
                    assert_eq!(PageHeap::usable_size(block), previous);
                    block.write_bytes(42, previous);
                    assert!(heap.realloc(block, usize::MAX).is_null());
                    let resized = heap.realloc(block, next);
                    assert!(!resized.is_null());
                    let copied = std::slice::from_raw_parts(resized, previous.min(next));
                    assert!(copied.iter().all(|v| *v == 42));
                    block = resized;
                    previous = next;
                }
                assert!(heap.realloc(block, 0).is_null());
            }
            let empty = heap.realloc(ptr::null_mut(), MAPPED);
            assert!(!empty.is_null());
            heap.dealloc(empty);
        }
    }
}
