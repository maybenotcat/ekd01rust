//! Shared XIP and PSRAM cache programming.
use crate::{mmio::*, registers::*};
/// # Safety
/// Execute from SRAM after installing this routine; no concurrent CPU/DMA user
/// may access the cache while mappings change. The supplied range must describe
/// executable NOR. This function does not discover a binary's linker layout.
#[unsafe(link_section = ".ramfunc")]
#[inline(never)]
pub unsafe fn configure_xip(start: u32, end: u32) {
    let control = read16(CACHE_CON) as u32;
    write16(CACHE_CON, (control & !EKD_CACHE_DISABLE_MASK) as u16);
    write32(CACHE_OP, EKD_CACHE_INVALIDATE_ALL);
    for offset in (8..=0x24).step_by(4) {
        write32(L1_CACHE_base + offset, 0);
    }
    write32(CACHE_REGION_EN, 0);
    for channel in 0..16 {
        write32(MPU_PROT(channel), 0);
        write32(MPU_CACHE(channel), 0);
    }
    write32(MPU_PROT(0), start);
    write32(MPU_CACHE(0), end);
    write32(CACHE_REGION_EN, 1);
    write16(
        CACHE_CON,
        ((control & !EKD_CACHE_RECONFIGURE_MASK) | EKD_CACHE_32K_4WAY_CONTROL) as u16,
    );
    let _ = read16(CACHE_CON);
}

/// Install the MT2502 8 MiB PSRAM alias and cache only the CPU heap on channel 1.
/// # Safety
/// Call once after XIP setup, with exclusive access to remap channel 0 and
/// unused physical heap pages. Use only the returned alias for future access.
#[unsafe(link_section = ".ramfunc")]
#[inline(never)]
pub unsafe fn map_psram_heap(start: u32, end: u32) -> Option<u32> {
    const ALIAS: u32 = 0xf000_0000;
    // SDK SetupRemap: index 17 for 64 MiB, decreasing by one per halving.
    const REMAP_8_MIB: u32 = (14 << 1) | 1;
    if start >= end || end > 0x0080_0000 || (start | end) & 0xfff != 0 {
        return None;
    }
    write32(NCREMAP_LO0, 0);
    write32(NCREMAP_HI0, ALIAS | REMAP_8_MIB);
    if read32(NCREMAP_HI0) != ALIAS | REMAP_8_MIB || read32(NCREMAP_LO0) != 0 {
        return None;
    }
    // Confirm both ends of the alias before enabling caching. No allocator
    // metadata exists yet, and neither address has been used through the alias.
    write32(start, 0x1357_9bdf);
    write32(end - 4, 0x2468_ace0);
    if read32(ALIAS | start) != 0x1357_9bdf || read32(ALIAS | (end - 4)) != 0x2468_ace0 {
        return None;
    }
    let region = ALIAS | start | MPU_CACHEABLE | MPU_PRIV_RW_USER_RO;
    write32(MPU_PROT(1), region);
    write32(MPU_CACHE(1), ALIAS | end);
    let enabled = read32(CACHE_REGION_EN);
    write32(CACHE_REGION_EN, enabled | 2);
    if read32(CACHE_REGION_EN) != (enabled | 2)
        || read32(MPU_PROT(1)) != region
        || read32(MPU_CACHE(1)) != (ALIAS | end)
        || read32(ALIAS | start) != 0x1357_9bdf
        || read32(ALIAS | (end - 4)) != 0x2468_ace0
    {
        write32(CACHE_REGION_EN, enabled);
        return None;
    }
    Some(ALIAS | start)
}

pub fn control() -> u16 {
    read16(CACHE_CON)
}
pub fn invalidate_and_disable() {
    update16(CACHE_CON, EKD_CACHE_DISABLE_MASK, 0);
    write32(CACHE_OP, EKD_CACHE_INVALIDATE_ALL);
    write32(CACHE_REGION_EN, 0);
}
pub fn disable_for_jump() {
    update16(CACHE_CON, 3, 0);
    write32(CACHE_REGION_EN, 0);
}
