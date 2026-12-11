use super::g2d_texture::TextureBlitter;
use super::{Framebuffer, HEIGHT, WIDTH};
use i_slint_renderer_software::{
    DrawRectangleArgs, DrawTextureArgs, PhysicalRegion, RenderingRotation, Rgb565Pixel,
    TargetPixel, TargetPixelBuffer,
};
use mt2502_hal::g2d::G2d;
use slint::{Brush, Color};

const MIN_FILL_PIXELS: u32 = 4096;

pub(super) fn probe(framebuffer: &mut Framebuffer) -> G2d {
    let mut engine = G2d::new();
    let pixels = &mut framebuffer.pixels;
    let expected = Rgb565Pixel::from_rgb(0x18, 0x9c, 0xe7);
    // Exercise nonzero offsets, multiple rows and the actual framebuffer pitch.
    let success = unsafe {
        engine.fill_rgb565(
            pixels.as_mut_ptr() as u32,
            WIDTH as u16,
            [2, 1, 32, 4],
            expected.0,
        )
    };
    let mut mismatch = None;
    let mut first_written = None;
    for (index, pixel) in pixels[..WIDTH * 6].iter().enumerate() {
        // The DMA engine wrote this memory independently of the CPU.
        let actual = unsafe { core::ptr::read_volatile(pixel) }.0;
        let inside = (1..5).contains(&(index / WIDTH)) && (2..34).contains(&(index % WIDTH));
        let expected = if inside { expected.0 } else { 0 };
        if actual != 0 && first_written.is_none() {
            first_written = Some((index, actual));
        }
        if actual != expected && mismatch.is_none() {
            mismatch = Some((index, expected, actual));
        }
    }
    if success && mismatch.is_none() {
        crate::soc::DebugUart::log("[G2D] RGB565_FILL_PROBE_OK\n");
    } else {
        use crate::soc::DebugUart;
        let (registers, timed_out) = engine.probe_registers();
        if timed_out {
            DebugUart::log("[G2D] BUSY_TIMEOUT\n");
        }
        for (label, value) in [
            "[G2D] PDN_CON0",
            "[G2D] STATUS",
            "[G2D] IRQ",
            "[G2D] ROI_CON",
            "[G2D] W2M_ADDR",
            "[G2D] W2M_PITCH",
        ]
        .into_iter()
        .zip(registers)
        {
            DebugUart::hex(label, value);
        }
        if let Some((index, expected, actual)) = mismatch {
            DebugUart::hex("[G2D] FIRST_MISMATCH_INDEX", index as u32);
            DebugUart::hex(
                "[G2D] EXPECTED_ACTUAL",
                u32::from(expected) << 16 | u32::from(actual),
            );
        }
        if let Some((index, actual)) = first_written {
            DebugUart::hex(
                "[G2D] FIRST_NONZERO_INDEX_VALUE",
                (index as u32) << 16 | u32::from(actual),
            );
        } else {
            DebugUart::log("[G2D] NO_PIXELS_WRITTEN\n");
        }
        engine.disable();
        DebugUart::log("[G2D] RGB565_FILL_PROBE_FAILED; software fallback\n");
    }
    pixels.fill(Rgb565Pixel(0));
    engine
}

pub(super) struct RenderBuffer<'a> {
    pub framebuffer: &'a mut Framebuffer,
    pub engine: &'a mut G2d,
    pub textures: &'a mut TextureBlitter,
}

impl RenderBuffer<'_> {
    fn fill(&mut self, color: Color, region: &PhysicalRegion, bounds: [i32; 4]) -> bool {
        let size = region.bounding_box_size();
        if !self.engine.is_enabled()
            || color.alpha() != 255
            || size.width * size.height < MIN_FILL_PIXELS
        {
            return false;
        }
        let pixel = Rgb565Pixel::from_rgb(color.red(), color.green(), color.blue());
        let pixels = &mut self.framebuffer.pixels;
        for (origin, size) in region.iter() {
            let left = origin.x.max(bounds[0]);
            let top = origin.y.max(bounds[1]);
            let right = (origin.x + size.width as i32).min(bounds[2]);
            let bottom = (origin.y + size.height as i32).min(bounds[3]);
            if left >= right || top >= bottom {
                continue;
            }
            let width = (right - left) as u16;
            let height = (bottom - top) as u16;
            if u32::from(width) * u32::from(height) >= MIN_FILL_PIXELS {
                // This slice is the uncached, exclusively owned LCD framebuffer.
                let success = unsafe {
                    self.engine.fill_rgb565(
                        pixels.as_mut_ptr() as u32,
                        WIDTH as u16,
                        [left as u16, top as u16, width, height],
                        pixel.0,
                    )
                };
                if !success {
                    // The operation is opaque, so Slint can repeat it in full.
                    crate::soc::DebugUart::log("[G2D] FILL_FAILED; software fallback\n");
                    return false;
                }
            } else {
                for y in top as usize..bottom as usize {
                    pixels[y * WIDTH + left as usize..y * WIDTH + right as usize].fill(pixel);
                }
            }
        }
        true
    }
}

impl TargetPixelBuffer for RenderBuffer<'_> {
    type TargetPixel = Rgb565Pixel;

    fn line_slice(&mut self, line_number: usize) -> &mut [Rgb565Pixel] {
        let start = line_number * WIDTH;
        &mut self.framebuffer.pixels[start..start + WIDTH]
    }

    fn num_lines(&self) -> usize {
        HEIGHT
    }

    fn draw_texture(&mut self, args: &DrawTextureArgs, clip: &PhysicalRegion) -> bool {
        self.textures
            .draw(self.engine, &mut self.framebuffer.pixels, args, clip)
    }

    fn fill_background(&mut self, brush: &Brush, region: &PhysicalRegion) -> bool {
        let Brush::SolidColor(color) = brush else {
            return false;
        };
        self.fill(*color, region, [0, 0, WIDTH as i32, HEIGHT as i32])
    }

    fn draw_rectangle(&mut self, args: &DrawRectangleArgs, clip: &PhysicalRegion) -> bool {
        let Brush::SolidColor(color) = args.background else {
            return false;
        };
        if args.alpha != 255
            || args.border_width != 0.0
            || args.top_left_radius != 0.0
            || args.top_right_radius != 0.0
            || args.bottom_left_radius != 0.0
            || args.bottom_right_radius != 0.0
            || args.rotation != RenderingRotation::NoRotation
            || [args.x, args.y, args.width, args.height]
                .iter()
                .any(|&value| value.abs() > 2048.0 || value != (value as i32) as f32)
        {
            return false;
        }
        self.fill(
            color,
            clip,
            [
                (args.x as i32).max(0),
                (args.y as i32).max(0),
                (args.x as i32 + args.width as i32).min(WIDTH as i32),
                (args.y as i32 + args.height as i32).min(HEIGHT as i32),
            ],
        )
    }
}
