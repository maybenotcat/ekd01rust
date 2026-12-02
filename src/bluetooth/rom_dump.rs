//! Temporary, read-only BT ROM capture. Remove ENABLED after collecting the ROM.
use core::{cell::Cell, fmt};
use critical_section::Mutex;

pub const ENABLED: bool = false;
pub const START: u32 = 0;
pub const END: u32 = 0x0005_0000;
pub const LINE_BYTES: usize = 32;
pub const DEADLINE_SECONDS: u32 = 600;
pub const CODE_PROBES: [u32; 3] = [0x0000_4870, 0x0000_5770, 0x0002_8318];
const _: () = assert!(START % 4 == 0 && END > START && (END - START) % LINE_BYTES as u32 == 0);
static ACTIVE: Mutex<Cell<bool>> = Mutex::new(Cell::new(false));

/// A necessary sanity check, not a proof of full ROM coverage or correctness.
pub fn code_probes_readable(probes: &[[u8; 4]; CODE_PROBES.len()]) -> bool {
    probes
        .iter()
        .all(|word| *word != [0; 4] && *word != [0xff; 4])
}

pub fn active() -> bool {
    critical_section::with(|cs| ACTIVE.borrow(cs).get())
}
pub(super) struct ActiveGuard;
impl ActiveGuard {
    pub fn new() -> Self {
        critical_section::with(|cs| ACTIVE.borrow(cs).set(true));
        Self
    }
}
impl Drop for ActiveGuard {
    fn drop(&mut self) {
        critical_section::with(|cs| ACTIVE.borrow(cs).set(false));
    }
}

pub struct Crc32(u32);
impl Crc32 {
    pub const fn new() -> Self {
        Self(!0)
    }
    pub fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= byte as u32;
            for _ in 0..8 {
                self.0 = (self.0 >> 1) ^ 0u32.wrapping_sub(self.0 & 1) & 0xedb8_8320;
            }
        }
    }
    pub fn value(&self) -> u32 {
        !self.0
    }
}

pub struct Line<'a> {
    pub address: u32,
    pub bytes: &'a [u8],
}
impl fmt::Display for Line<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "[BTROM] {:08X}:", self.address)?;
        for &byte in self.bytes {
            write!(out, " {byte:02X}")?;
        }
        write!(out, " CRC32={:08X}", crate::crc::crc32(self.bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masked_code_capture_is_rejected_even_when_its_transport_crc_is_valid() {
        assert!(!code_probes_readable(&[[0; 4]; 3]));
        let mut probes = [[0x3a, 0x6f, 0xa0, 0x84]; 3];
        assert!(code_probes_readable(&probes));
        probes[1] = [0; 4];
        assert!(!code_probes_readable(&probes));
        probes[1] = [0xff; 4];
        assert!(!code_probes_readable(&probes));
    }

    #[test]
    fn capture_crc_is_independent_of_word_or_line_chunking() {
        let bytes = b"123456789";
        for chunk in 1..=bytes.len() {
            let mut crc = Crc32::new();
            for part in bytes.chunks(chunk) {
                crc.update(part);
            }
            assert_eq!(crc.value(), 0xcbf4_3926);
            assert_eq!(crc.value(), crate::crc::crc32(bytes));
        }
    }

    #[test]
    fn hex_lines_keep_address_byte_order_and_checksum() {
        let bytes = [0x00, 0x80, 0xff, 0x12];
        let text = std::format!(
            "{}",
            Line {
                address: 0x1234,
                bytes: &bytes
            }
        );
        assert_eq!(
            text,
            std::format!(
                "[BTROM] 00001234: 00 80 FF 12 CRC32={:08X}",
                crate::crc::crc32(&bytes)
            )
        );
        assert_eq!((END - START) as usize / LINE_BYTES, 10240);
    }
}
