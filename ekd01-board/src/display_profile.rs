//! N22 serial panel bus selections.
pub const EKD_LCD_SOFTWARE_TE_VALUE: u32 = 16;
pub const EKD_LCD_SIF0_TIMING: u32 = 0x7700;
pub const EKD_LCD_GMC_BURST: u32 = 4;
pub const EKD_LCD_SIF_PIXEL_INIT_CLEAR_MASK: u32 = 0xc0;
pub const EKD_LCD_SIF_INIT_CLEAR_MASK: u32 = 0x0f;
pub const EKD_LCD_SIF_INIT_SET_BITS: u32 = 0x01000000;
pub const EKD_LCD_SIF_TIMING_PRESERVE_MASK: u32 = 0xff000000;
pub const EKD_LCD_PAD_DRIVE_MASK: u32 = 0x00c00000;
pub const EKD_LCD_PAD_DRIVE_VALUE: u32 = 0x00800000;
pub const EKD_LCD_DMA_TIMEOUT_TICKS: u32 = 64;
// More than two 60 Hz refresh periods even with 128 Hz tick quantization.
pub const EKD_LCD_TE_TIMEOUT_TICKS: u32 = 6;
pub const TE_TIMEOUT_LIMIT: u8 = 3;

use mt2502_hal::lcd::{BusConfiguration, TeDelay};

// The stock panel callbacks report the same timing for the TE calculation.
const REFRESH_HZ: u8 = 60;
const BACK_PORCH: u32 = 12;
const FRONT_PORCH: u32 = 12;
const SCAN_LINES: u32 = super::display::WIDTH as u32 + BACK_PORCH + FRONT_PORCH;
const LINE_NS: u32 = 1_000_000_000 / (REFRESH_HZ as u32 * SCAN_LINES);
// Serial clock selector 0 in the firmware's MT2502 interface table.
const SIF_MHZ: u32 = 132;
// Four-wire RGB565 uses two 8-bit transactions. With WR1/WR2/CSS/CSH
// set to zero each phase takes one clock, plus two clocks between bytes.
const CLOCKS_PER_PIXEL: u32 = 2 * (1 + 8 * 2 + 1 + 2);

/// Delay in physical panel coordinates. When DMA outruns scanout, give
/// the panel enough lead to finish the window before the writer catches it.
pub fn te_delay([x0, y0, x1, y1]: [u16; 4]) -> TeDelay {
    let rows = u32::from(y1 - y0 + 1);
    let pixels = u32::from(x1 - x0 + 1) * rows;
    let transfer_lines = pixels * CLOCKS_PER_PIXEL * 1000 / (LINE_NS * SIF_MHZ);
    TeDelay {
        clocks_per_line: LINE_NS * SIF_MHZ / 1000,
        lines: BACK_PORCH + u32::from(y0) + rows.saturating_sub(transfer_lines),
    }
}

pub const BUS: BusConfiguration = BusConfiguration {
    gmc_burst: EKD_LCD_GMC_BURST,
    software_te: EKD_LCD_SOFTWARE_TE_VALUE,
    clock_selection: 0,
    pixel_clear: EKD_LCD_SIF_PIXEL_INIT_CLEAR_MASK,
    serial_clear: EKD_LCD_SIF_INIT_CLEAR_MASK,
    serial_bits: EKD_LCD_SIF_INIT_SET_BITS,
    timing_preserve: EKD_LCD_SIF_TIMING_PRESERVE_MASK,
    timing: EKD_LCD_SIF0_TIMING,
    drive_mask: EKD_LCD_PAD_DRIVE_MASK,
    drive_bits: EKD_LCD_PAD_DRIVE_VALUE,
};
