//! Linker-defined application memory ranges; hardware implementation is in HAL.
unsafe extern "C" {
    static __flash_image_end: u8;
    static __heap_start: u8;
    static __heap_end: u8;
    static __dma_heap_start: u8;
    static __dma_heap_end: u8;
}
use core::alloc::{AllocError, Allocator, GlobalAlloc, Layout};
use core::ptr::NonNull;

static DMA_HEAP: embedded_alloc::LlffHeap = embedded_alloc::LlffHeap::empty();

/// Physical PSRAM shared with LCD and G2D. Only initialized before UI startup.
#[derive(Clone, Copy)]
pub(crate) struct DmaAllocator;

// All instances share the same heap. GlobalAlloc requires nonzero sizes.
unsafe impl Allocator for DmaAllocator {
    fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        let pointer = if layout.size() == 0 {
            layout.dangling_ptr()
        } else {
            NonNull::new(unsafe { DMA_HEAP.alloc(layout) }).ok_or(AllocError)?
        };
        Ok(NonNull::slice_from_raw_parts(pointer, layout.size()))
    }

    unsafe fn deallocate(&self, pointer: NonNull<u8>, layout: Layout) {
        if layout.size() != 0 {
            unsafe { DMA_HEAP.dealloc(pointer.as_ptr(), layout) };
        }
    }
}
type Hardware = ekd01_board::memory::Memory<super::Environment>;
pub struct Memory;
impl Memory {
    pub fn probe_heap() -> bool {
        // The linker reserves this range; entry has not initialized the allocator.
        unsafe {
            Hardware::probe_heap(
                core::ptr::addr_of!(__heap_start) as u32,
                core::ptr::addr_of!(__heap_end) as u32,
            )
        }
    }
    /// # Safety
    /// Only call at startup, before either allocator has been initialized.
    pub unsafe fn initialize_heaps(heap: &'static embedded_alloc::LlffHeap) {
        Hardware::initialize_cache(core::ptr::addr_of!(__flash_image_end) as u32);
        let start = core::ptr::addr_of!(__heap_start) as u32;
        let end = core::ptr::addr_of!(__heap_end) as u32;
        let alias = critical_section::with(|_| unsafe {
            mt2502_hal::cache::map_psram_heap(start, end)
        });
        let base = alias.unwrap_or(start);
        super::DebugUart::hex("[CACHE] CPU_HEAP_BASE", base);
        if alias.is_none() {
            super::DebugUart::log("[CACHE] PSRAM_ALIAS_FAILED; physical heap fallback\n");
        }
        let dma = core::ptr::addr_of!(__dma_heap_start) as usize;
        let dma_end = core::ptr::addr_of!(__dma_heap_end) as usize;
        unsafe {
            DMA_HEAP.init(dma, dma_end - dma);
            heap.init(base as usize, (end - start) as usize);
        }
    }
}
