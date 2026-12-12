use super::{HEIGHT, WIDTH};
use alloc::vec::Vec;
use crate::soc::memory::DmaAllocator;
use i_slint_renderer_software::{
    DrawTextureArgs, PhysicalRegion, RenderingRotation, Rgb565Pixel, TexturePixelFormat,
};
use mt2502_hal::g2d::{BlitFormat, BlitSurface, G2d};

const MIN_BLIT_PIXELS: usize = 4096;
type DmaBuffer = Vec<u32, DmaAllocator>;

pub(super) struct TextureBlitter {
    source: DmaBuffer,
    output: DmaBuffer,
    background: DmaBuffer,
    copy_ok: bool,
    alpha_layer0: Option<bool>,
    premultiplied_layer0: Option<bool>,
    mask_layer0: Option<bool>,
    logged_copy: bool,
    logged_alpha: bool,
    logged_mask: bool,
}

impl TextureBlitter {
    pub fn probe(engine: &mut G2d) -> Self {
        let mut this = Self {
            source: Vec::new_in(DmaAllocator),
            output: Vec::new_in(DmaAllocator),
            background: Vec::new_in(DmaAllocator),
            copy_ok: false,
            alpha_layer0: None,
            premultiplied_layer0: None,
            mask_layer0: None,
            logged_copy: false,
            logged_alpha: false,
            logged_mask: false,
        };
        if !engine.is_enabled() || !this.reserve(32, 12) {
            return this;
        }

        let colors = [
            0xf800, 0x07e0, 0x001f, 0xffff, 0x0000, 0x1cfc, 0xabc8, 0x5a5a,
        ];
        words_as_rgb565(&mut this.source)[..8].copy_from_slice(&colors);
        let packed_output = surface(this.output.as_mut_ptr() as u32, 8);
        let rgb565_ok = this.run(engine, [4, 2], 8, BlitFormat::Rgb565, packed_output, None)
            && read_pixels(&mut this.output).take(8).eq(colors);

        bytes(&mut this.source)[..24].copy_from_slice(&[
            255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 24, 156, 231, 255, 0, 255, 0,
            255, 255,
        ]);
        this.output.fill(0xa55a_a55a);
        let pitched_output = surface(this.output.as_mut_ptr() as u32 + 2, 12);
        this.copy_ok = this.run(
            engine,
            [3, 2],
            12,
            BlitFormat::RgbBytes,
            pitched_output,
            None,
        ) && read_pixels(&mut this.output).eq([
            0xa55a, 0xf800, 0x07e0, 0x001f, 0xa55a, 0xa55a, 0xa55a, 0, 0x1cfc, 0xf81f, 0xa55a,
            0xa55a,
        ]);
        if this.reserve_background(8) {
            words_as_rgb565(&mut this.background)
                .copy_from_slice(&[0x001f, 0x001f, 0x001f, 0, 0, 0xf800, 0xf800, 0]);
            let background = surface(this.background.as_ptr() as u32, 8);
            this.alpha_layer0 = this.probe_alpha(engine, BlitFormat::Argb8888, background);
            this.premultiplied_layer0 =
                this.probe_alpha(engine, BlitFormat::PremultipliedArgb8888, background);
            this.mask_layer0 = this.probe_mask(engine, background);
        }
        crate::soc::DebugUart::hex("[G2D] BLIT_PROBE_RGB565", u32::from(rgb565_ok));
        crate::soc::DebugUart::hex("[G2D] BLIT_PROBE_COPY", u32::from(this.copy_ok));
        crate::soc::DebugUart::hex(
            "[G2D] BLIT_PROBE_ALPHA",
            u32::from(this.alpha_layer0.is_some()),
        );
        crate::soc::DebugUart::hex(
            "[G2D] BLIT_PROBE_PREMULTIPLIED",
            u32::from(this.premultiplied_layer0.is_some()),
        );
        crate::soc::DebugUart::hex(
            "[G2D] BLIT_PROBE_MASK8",
            u32::from(this.mask_layer0.is_some()),
        );
        this
    }

    fn probe_mask(&mut self, engine: &mut G2d, background: BlitSurface) -> Option<bool> {
        bytes(&mut self.source)[..8].copy_from_slice(&[0, 255, 128, 128, 255, 0, 255, 0]);
        let output = surface(self.output.as_mut_ptr() as u32, 8);
        let format = BlitFormat::AlphaMask8 {
            foreground: 0xffff0000,
        };
        let preferred = self.alpha_layer0.unwrap_or(false);
        for foreground_on_layer0 in [preferred, !preferred] {
            self.output.fill(0xa55a_a55a);
            if !self.run(
                engine,
                [4, 2],
                4,
                format,
                output,
                Some((background, foreground_on_layer0)),
            ) {
                return None;
            }
            if read_pixels(&mut self.output).take(8).enumerate().all(
                |(index, actual)| match index {
                    2 => matches!(actual & !31, 0x7800 | 0x8000) && matches!(actual & 31, 15 | 16),
                    3 => matches!(actual, 0x7800 | 0x8000),
                    _ => actual == [0x001f, 0xf800, 0, 0, 0xf800, 0xf800, 0xf800, 0][index],
                },
            ) {
                return Some(foreground_on_layer0);
            }
            crate::soc::DebugUart::hex(
                "[G2D] MASK8_LAYER0_FOREGROUND",
                u32::from(foreground_on_layer0),
            );
            for pair in words_as_rgb565(&mut self.output)[..8].chunks_exact(2) {
                let low = unsafe { core::ptr::read_volatile(&pair[0]) };
                let high = unsafe { core::ptr::read_volatile(&pair[1]) };
                crate::soc::DebugUart::hex(
                    "[G2D] MASK8_ACTUAL_PAIR",
                    u32::from(high) << 16 | u32::from(low),
                );
            }
        }
        None
    }

    fn probe_alpha(
        &mut self,
        engine: &mut G2d,
        format: BlitFormat,
        background: BlitSurface,
    ) -> Option<bool> {
        let component = if matches!(format, BlitFormat::PremultipliedArgb8888) {
            128
        } else {
            255
        };
        self.source[..8].copy_from_slice(&[
            0,
            0xffff0000,
            0x80000000 | component << 16,
            0x80000000 | component << 8,
            0x80000000 | component,
            0,
            0xff0000ff,
            0xffffffff,
        ]);
        let output = surface(self.output.as_mut_ptr() as u32, 8);
        for foreground_on_layer0 in [false, true] {
            self.output.fill(0xa55a_a55a);
            if !self.run(
                engine,
                [4, 2],
                16,
                format,
                output,
                Some((background, foreground_on_layer0)),
            ) {
                return None;
            }
            if read_pixels(&mut self.output).take(8).enumerate().all(
                |(index, actual)| match index {
                    2 => matches!(actual & !31, 0x7800 | 0x8000) && matches!(actual & 31, 15 | 16),
                    3 => matches!(actual, 0x03e0 | 0x0400),
                    4 => matches!(actual, 0x000f | 0x0010),
                    _ => actual == [0x001f, 0xf800, 0, 0, 0, 0xf800, 0x001f, 0xffff][index],
                },
            ) {
                return Some(foreground_on_layer0);
            }
            let label = if matches!(format, BlitFormat::Argb8888) {
                "[G2D] ARGB_LAYER0_FOREGROUND"
            } else {
                "[G2D] PARGB_LAYER0_FOREGROUND"
            };
            crate::soc::DebugUart::hex(label, u32::from(foreground_on_layer0));
            for pair in words_as_rgb565(&mut self.output)[..8].chunks_exact(2) {
                let low = unsafe { core::ptr::read_volatile(&pair[0]) };
                let high = unsafe { core::ptr::read_volatile(&pair[1]) };
                crate::soc::DebugUart::hex(
                    "[G2D] ALPHA_ACTUAL_PAIR",
                    u32::from(high) << 16 | u32::from(low),
                );
            }
        }
        None
    }

    fn reserve(&mut self, source_bytes: usize, output_pixels: usize) -> bool {
        let source_words = source_bytes.div_ceil(4);
        if self
            .source
            .try_reserve(source_words.saturating_sub(self.source.len()))
            .is_err()
            || self
                .output
                .try_reserve(output_pixels.div_ceil(2).saturating_sub(self.output.len()))
                .is_err()
        {
            return false;
        }
        self.source.resize(source_words, 0);
        self.output.resize(output_pixels.div_ceil(2), 0);
        true
    }

    fn reserve_background(&mut self, pixels: usize) -> bool {
        let words = pixels.div_ceil(2);
        if self
            .background
            .try_reserve(words.saturating_sub(self.background.len()))
            .is_err()
        {
            return false;
        }
        self.background.resize(words, 0);
        true
    }

    fn run(
        &mut self,
        engine: &mut G2d,
        size: [u16; 2],
        source_pitch: usize,
        format: BlitFormat,
        destination: BlitSurface,
        overlay: Option<(BlitSurface, bool)>,
    ) -> bool {
        // All three buffers use the physical DMA heap and are disjoint.
        unsafe {
            engine.blit_rgb565(
                surface(self.source.as_ptr() as u32, source_pitch),
                destination,
                overlay.map(|(background, _)| background),
                size,
                format,
                overlay.is_some_and(|(_, foreground_on_layer0)| foreground_on_layer0),
            )
        }
    }

    pub fn draw(
        &mut self,
        engine: &mut G2d,
        framebuffer: &mut [Rgb565Pixel],
        args: &DrawTextureArgs,
        clip: &PhysicalRegion,
    ) -> bool {
        if !engine.is_enabled()
            || (!self.copy_ok
                && self.alpha_layer0.is_none()
                && self.premultiplied_layer0.is_none()
                && self.mask_layer0.is_none())
            || args.rotation != RenderingRotation::NoRotation
            || args.tiling.is_some()
            || args.dst_width.saturating_mul(args.dst_height) < MIN_BLIT_PIXELS
        {
            return false;
        }
        let source = args.source();
        if args.dst_width != source.width as usize || args.dst_height != source.height as usize {
            return false;
        }
        let (format, bytes_per_pixel, foreground_on_layer0) =
            match (source.pixel_format, args.colorize, args.alpha) {
                (TexturePixelFormat::Rgb, None, 255) if self.copy_ok => {
                    (BlitFormat::RgbBytes, 3, None)
                }
                (TexturePixelFormat::Rgba, None, 255) if self.alpha_layer0.is_some() => {
                    (BlitFormat::Argb8888, 4, self.alpha_layer0)
                }
                (TexturePixelFormat::RgbaPremultiplied, None, 255)
                    if self.premultiplied_layer0.is_some() =>
                {
                    (
                        BlitFormat::PremultipliedArgb8888,
                        4,
                        self.premultiplied_layer0,
                    )
                }
                (TexturePixelFormat::AlphaMap, Some(color), _)
                    if self.mask_layer0.is_some() && color.alpha() == 255 =>
                {
                    let foreground =
                        u32::from_be_bytes([255, color.red(), color.green(), color.blue()]);
                    (BlitFormat::AlphaMask8 { foreground }, 1, self.mask_layer0)
                }
                (TexturePixelFormat::AlphaMap, Some(_), _) if self.alpha_layer0.is_some() => {
                    (BlitFormat::Argb8888, 1, self.alpha_layer0)
                }
                _ => return false,
            };

        // A single rectangle can be committed atomically after G2D finishes.
        let mut rectangles = clip.iter();
        let Some((origin, size)) = rectangles.next() else {
            return true;
        };
        if rectangles.next().is_some() {
            return false;
        }
        let x = (origin.x as isize).max(args.dst_x).max(0);
        let y = (origin.y as isize).max(args.dst_y).max(0);
        let right = (origin.x as isize + size.width as isize)
            .min(args.dst_x.saturating_add(args.dst_width as isize))
            .min(WIDTH as isize);
        let bottom = (origin.y as isize + size.height as isize)
            .min(args.dst_y.saturating_add(args.dst_height as isize))
            .min(HEIGHT as isize);
        if right <= x || bottom <= y {
            return true;
        }
        let width = (right - x) as usize;
        let height = (bottom - y) as usize;
        let stride = width.next_multiple_of(4);
        let source_pitch = stride
            * match format {
                BlitFormat::RgbBytes => 3,
                BlitFormat::AlphaMask8 { .. } => 1,
                _ => 4,
            };
        let src_x = (x - args.dst_x) as usize;
        let src_y = (y - args.dst_y) as usize;
        let start = src_y * source.byte_stride + src_x * bytes_per_pixel;
        let row_bytes = width * bytes_per_pixel;
        if width * height < MIN_BLIT_PIXELS
            || source.byte_stride < source.width as usize * bytes_per_pixel
            || start + (height - 1) * source.byte_stride + row_bytes > source.data.len()
            || !self.reserve(
                source_pitch * height,
                if foreground_on_layer0.is_some() {
                    stride * height
                } else {
                    0
                },
            )
            || (foreground_on_layer0.is_some() && !self.reserve_background(stride * height))
        {
            return false;
        }

        let rows = (0..height).map(|row| {
            let offset = start + row * source.byte_stride;
            &source.data[offset..offset + row_bytes]
        });
        let x = x as usize;
        let y = y as usize;
        match format {
            BlitFormat::RgbBytes | BlitFormat::AlphaMask8 { .. } => {
                for (input, output) in rows.zip(bytes(&mut self.source).chunks_mut(source_pitch)) {
                    output[..row_bytes].copy_from_slice(input);
                }
            }
            BlitFormat::Rgb565 => return false,
            BlitFormat::Argb8888 | BlitFormat::PremultipliedArgb8888 => {
                for (input, output) in rows.zip(self.source.chunks_mut(stride)) {
                    if let Some(color) = args.colorize {
                        for (&mask, pixel) in input.iter().zip(output) {
                            let alpha = (u16::from(mask) * u16::from(color.alpha()) / 255) as u8;
                            *pixel = u32::from_be_bytes([
                                alpha,
                                color.red(),
                                color.green(),
                                color.blue(),
                            ]);
                        }
                    } else {
                        for (rgba, pixel) in input.chunks_exact(4).zip(output) {
                            *pixel = u32::from_be_bytes([rgba[3], rgba[0], rgba[1], rgba[2]]);
                        }
                    }
                }
            }
        }
        let frame = surface(framebuffer[y * WIDTH + x..].as_mut_ptr() as u32, WIDTH * 2);
        let (blit_width, destination, overlay) = if let Some(layer) = foreground_on_layer0 {
            for (row, background) in words_as_rgb565(&mut self.background)
                .chunks_mut(stride)
                .enumerate()
            {
                let start = (y + row) * WIDTH + x;
                for (pixel, dest) in framebuffer[start..start + width].iter().zip(background) {
                    *dest = pixel.0;
                }
            }
            (
                stride,
                surface(self.output.as_mut_ptr() as u32, stride * 2),
                Some((surface(self.background.as_ptr() as u32, stride * 2), layer)),
            )
        } else {
            (width, frame, None)
        };
        if !self.run(
            engine,
            [blit_width as u16, height as u16],
            source_pitch,
            format,
            destination,
            overlay,
        ) {
            return false;
        }
        for (row, output) in words_as_rgb565(&mut self.output).chunks(stride).enumerate() {
            let start = (y + row) * WIDTH + x;
            for (dest, &pixel) in framebuffer[start..start + width].iter_mut().zip(output) {
                dest.0 = pixel;
            }
        }
        let (logged, label) = match format {
            BlitFormat::RgbBytes => (&mut self.logged_copy, "[G2D] FIRST_TEXTURE_COPY_PIXELS"),
            BlitFormat::AlphaMask8 { .. } => (&mut self.logged_mask, "[G2D] FIRST_MASK8_PIXELS"),
            _ => (&mut self.logged_alpha, "[G2D] FIRST_TEXTURE_BLEND_PIXELS"),
        };
        if !*logged {
            *logged = true;
            crate::soc::DebugUart::hex(label, (width * height) as u32);
        }
        true
    }
}

fn surface(address: u32, pitch_bytes: usize) -> BlitSurface {
    BlitSurface {
        address,
        pitch_bytes: pitch_bytes as u16,
    }
}

fn words_as_rgb565(words: &mut [u32]) -> &mut [u16] {
    // Both integer types admit every bit pattern. The source provides alignment.
    unsafe { core::slice::from_raw_parts_mut(words.as_mut_ptr().cast(), words.len() * 2) }
}

fn bytes(words: &mut [u32]) -> &mut [u8] {
    // The byte view covers the same initialized allocation.
    unsafe { core::slice::from_raw_parts_mut(words.as_mut_ptr().cast(), words.len() * 4) }
}

fn read_pixels(words: &mut [u32]) -> impl Iterator<Item = u16> + '_ {
    words_as_rgb565(words)
        .iter()
        .map(|pixel| unsafe { core::ptr::read_volatile(pixel) })
}
