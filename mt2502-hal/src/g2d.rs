//! MT2502 G2D solid rectangle fill into uncached PSRAM.
use crate::{mmio::*, registers};
use core::sync::atomic::{Ordering, compiler_fence};

const BASE: u32 = 0xa0440000;
const START: u32 = BASE;
const MODE_CTRL: u32 = BASE + 0x04;
const RESET: u32 = BASE + 0x08;
const STATUS: u32 = BASE + 0x0c;
const IRQ: u32 = BASE + 0x10;
const SLOW_DOWN: u32 = BASE + 0x14;
const ROI_CON: u32 = BASE + 0x40;
const W2M_ADDR: u32 = BASE + 0x44;
const W2M_PITCH: u32 = BASE + 0x48;
const ROI_OFFSET: u32 = BASE + 0x4c;
const ROI_SIZE: u32 = BASE + 0x50;
const ROI_BGCLR: u32 = BASE + 0x54;
const W2M_OFFSET: u32 = BASE + 0x68;
const DI_CON: u32 = BASE + 0x78;
const L0_CON: u32 = BASE + 0x80;
const L0_ADDR: u32 = BASE + 0x84;
const L0_PITCH: u32 = BASE + 0x88;
const L0_OFFSET: u32 = BASE + 0x8c;
const L0_SIZE: u32 = BASE + 0x90;
const L0_FONT_FOREGROUND_COLOR: u32 = BASE + 0x94;
const L1_CON: u32 = BASE + 0xc0;
const L1_PITCH: u32 = BASE + 0xc8;
const L1_OFFSET: u32 = BASE + 0xcc;
const L1_SIZE: u32 = BASE + 0xd0;
const L1_RECTANGLE_FILL_COLOR: u32 = BASE + 0xd4;

const CLOCK_GATE: u32 = 1 << 5;
const CLOCK_GATE_STATE: u32 = registers::CONFIG_base + 0x300;
const HARD_RESET: u16 = 2;
const BUSY: u16 = 1;
const BITBLT_MODE: u32 = 1;
const RGB565: u32 = 1;
const ARGB8888: u32 = 8;
const PARGB8888: u32 = 0x0c;
const BGR888: u32 = 0x13;
const ENABLE_LAYER0: u32 = 1 << 31;
const ENABLE_LAYER1: u32 = 1 << 30;
const DISABLE_BG: u32 = 1 << 19;
const RECT_FILL: u32 = 1 << 22;
const LAYER_ALPHA_ENABLE: u32 = 1 << 7;
const LAYER_ALPHA_FULL: u32 = 0xff << 8;
const LAYER_FONT_ENABLE: u32 = 1 << 30;
const LAYER_AA_FONT_8_BIT: u32 = 3 << 28;
const DEFAULT_WRITE_BURST: u32 = 0x0040_0000;
const POLL_LIMIT: usize = 100_000;

#[derive(Clone, Copy)]
pub enum BlitFormat {
    Rgb565,
    RgbBytes,
    Argb8888,
    PremultipliedArgb8888,
    AlphaMask8 { foreground: u32 },
}

#[derive(Clone, Copy)]
pub struct BlitSurface {
    pub address: u32,
    pub pitch_bytes: u16,
}

pub struct G2d {
    enabled: bool,
    timeout_registers: Option<[u32; 6]>,
}

impl G2d {
    pub fn new() -> Self {
        write32(registers::DRVPDN_CON0_CLR, CLOCK_GATE);
        Self {
            enabled: true,
            timeout_registers: None,
        }
    }

    fn reset() {
        write16(RESET, 0);
        write16(RESET, HARD_RESET);
        write16(RESET, 0);
    }

    pub fn disable(&mut self) {
        if self.enabled {
            Self::reset();
            write32(registers::DRVPDN_CON0_SET, CLOCK_GATE);
            self.enabled = false;
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn probe_registers(&self) -> ([u32; 6], bool) {
        match self.timeout_registers {
            Some(registers) => (registers, true),
            None => (self.read_probe_registers(), false),
        }
    }

    fn read_probe_registers(&self) -> [u32; 6] {
        [
            read32(CLOCK_GATE_STATE),
            u32::from(read16(STATUS)),
            read32(IRQ),
            read32(ROI_CON),
            read32(W2M_ADDR),
            read32(W2M_PITCH),
        ]
    }

    /// # Safety
    /// The caller must exclusively own G2D and the destination, which must be
    /// uncached and remain accessible by the multimedia bus until completion.
    pub unsafe fn fill_rgb565(
        &mut self,
        address: u32,
        pitch_pixels: u16,
        [x, y, width, height]: [u16; 4],
        color: u16,
    ) -> bool {
        let pitch = u32::from(pitch_pixels) * 2;
        let right = u32::from(x) + u32::from(width);
        let bottom = u32::from(y) + u32::from(height);
        if !self.enabled
            || address & 31 != 0
            || address < 0x0010_0000
            || width == 0
            || height == 0
            || right > u32::from(pitch_pixels)
            || right > 2048
            || bottom > 2048
            || pitch > 0x2000
            || address.saturating_add((bottom - 1) * pitch + right * 2) > 0x0070_0000
        {
            return false;
        }

        let offset = u32::from(x) << 16 | u32::from(y);
        let size = u32::from(width) << 16 | u32::from(height);
        Self::reset();
        write32(MODE_CTRL, 0);
        write32(ROI_CON, 0);
        write32(DI_CON, 0);
        // The SDK configures both layer formats even when only layer 1 is enabled.
        write32(L0_CON, RGB565);
        write32(L1_CON, RECT_FILL | RGB565);
        write32(L0_ADDR, address);
        write16(L0_PITCH, pitch as u16);
        write32(L0_OFFSET, 0);
        write32(L0_SIZE, u32::from(pitch_pixels) << 16 | bottom);
        write32(W2M_ADDR, address);
        write16(L1_PITCH, pitch as u16);
        write32(W2M_PITCH, pitch);
        write32(W2M_OFFSET, offset);
        write32(ROI_OFFSET, offset);
        write32(L1_OFFSET, offset);
        write32(ROI_SIZE, size);
        write32(L1_SIZE, size);
        write32(L1_RECTANGLE_FILL_COLOR, u32::from(color));
        write32(ROI_CON, ENABLE_LAYER1 | DISABLE_BG | RGB565);
        self.start_and_wait()
    }

    /// Copy an opaque source or blend an ARGB source over RGB565.
    ///
    /// # Safety
    /// Every supplied surface must cover the requested rectangle in uncached
    /// PSRAM. The destination must be disjoint from both input surfaces.
    /// The caller must exclusively own the destination and G2D until completion.
    pub unsafe fn blit_rgb565(
        &mut self,
        source: BlitSurface,
        destination: BlitSurface,
        background_surface: Option<BlitSurface>,
        [width, height]: [u16; 2],
        format: BlitFormat,
        foreground_on_layer0: bool,
    ) -> bool {
        let (source_format, source_bpp, background) = match format {
            BlitFormat::Rgb565 => (RGB565, 2, 0),
            BlitFormat::RgbBytes => (BGR888, 3, 0),
            BlitFormat::Argb8888 => (ARGB8888, 4, ENABLE_LAYER0),
            BlitFormat::PremultipliedArgb8888 => (PARGB8888, 4, ENABLE_LAYER0),
            BlitFormat::AlphaMask8 { .. } => (
                ARGB8888 | LAYER_FONT_ENABLE | LAYER_AA_FONT_8_BIT,
                1,
                ENABLE_LAYER0,
            ),
        };
        let in_psram = |surface: BlitSurface, bytes_per_pixel: u32, alignment: u32| {
            let pitch = u32::from(surface.pitch_bytes);
            let row = u32::from(width) * bytes_per_pixel;
            let length = u32::from(height.saturating_sub(1)) * pitch + row;
            surface.address.is_multiple_of(alignment)
                && surface.address >= 0x0010_0000
                && pitch >= row
                && pitch <= 0x2000
                && pitch.is_multiple_of(alignment)
                && surface.address.saturating_add(length) <= 0x0070_0000
        };
        if !self.enabled
            || width == 0
            || height == 0
            || width > 2048
            || height > 2048
            || !in_psram(source, source_bpp, 4)
            || !in_psram(destination, 2, 2)
            || (background != 0 && !background_surface.is_some_and(|s| in_psram(s, 2, 2)))
        {
            return false;
        }

        let size = u32::from(width) << 16 | u32::from(height);
        Self::reset();
        write32(MODE_CTRL, 0);
        write32(ROI_CON, 0);
        write32(DI_CON, 0);
        write32(W2M_ADDR, destination.address);
        write32(W2M_PITCH, u32::from(destination.pitch_bytes));
        write32(W2M_OFFSET, 0);
        write32(ROI_OFFSET, 0);
        write32(ROI_SIZE, size);
        let foreground = if background != 0 && foreground_on_layer0 {
            0
        } else {
            L1_CON - L0_CON
        };
        let back = (L1_CON - L0_CON) - foreground;
        write32(L0_CON + back, RGB565);
        if let Some(surface) = background_surface {
            write32(L0_ADDR + back, surface.address);
            write16(L0_PITCH + back, surface.pitch_bytes);
        }
        write32(L0_OFFSET + back, 0);
        write32(L0_SIZE + back, size);
        let alpha = if background == 0 {
            0
        } else {
            LAYER_ALPHA_ENABLE | LAYER_ALPHA_FULL
        };
        write32(L0_CON + foreground, source_format | alpha);
        write32(L0_ADDR + foreground, source.address);
        write16(L0_PITCH + foreground, source.pitch_bytes);
        write32(L0_OFFSET + foreground, 0);
        write32(L0_SIZE + foreground, size);
        if let BlitFormat::AlphaMask8 { foreground: color } = format {
            write32(L0_FONT_FOREGROUND_COLOR + foreground, color);
        }
        write32(ROI_BGCLR, 0);
        let mode = if background == 0 {
            DISABLE_BG
        } else {
            background
        };
        write32(ROI_CON, ENABLE_LAYER1 | mode | RGB565);
        self.start_and_wait()
    }

    fn start_and_wait(&mut self) -> bool {
        write32(SLOW_DOWN, DEFAULT_WRITE_BURST);
        write32(IRQ, 0);
        write32(MODE_CTRL, BITBLT_MODE);
        compiler_fence(Ordering::SeqCst);
        write16(START, 1);
        for _ in 0..POLL_LIMIT {
            if read16(STATUS) & BUSY == 0 {
                compiler_fence(Ordering::SeqCst);
                return true;
            }
        }
        self.timeout_registers = Some(self.read_probe_registers());
        self.disable();
        compiler_fence(Ordering::SeqCst);
        false
    }
}
