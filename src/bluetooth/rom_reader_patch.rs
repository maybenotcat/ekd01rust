//! Temporary NDS32 overlay for the exact original N22 controller patch.
//! Ordinary Bluetooth startup continues to upload the unmodified original image.
use super::patch::PAYLOAD;

pub const LOAD_ADDRESS: u32 = 0x0010_7300;
const ORIGINAL_BYTES: usize = 0x68f0;
const HOOK_OFFSET: usize = 0x4828;
const ORIGINAL_PROLOGUE: [u8; 4] = [0x3a, 0x6f, 0x98, 0xbc];
const EXTENSION: &[u8; 256] = include_bytes!("../../firmware/diagnostic/bt-rom-reader.bin");
pub const ENTRY_ADDRESS: u32 = LOAD_ADDRESS + HOOK_OFFSET as u32;
pub const WRAPPER_ADDRESS: u32 = LOAD_ADDRESS + ORIGINAL_BYTES as u32;
pub const MARKER_ADDRESS: u32 = WRAPPER_ADDRESS + 0xf4;
pub const MARKER: u32 = 0x5244_4d50;
pub const TOTAL_BYTES: usize = ORIGINAL_BYTES + EXTENSION.len();
const HOOK: [u8; 4] = branch(ENTRY_ADDRESS, WRAPPER_ADDRESS);

const fn branch(from: u32, to: u32) -> [u8; 4] {
    let delta = to as i64 - from as i64;
    assert!(delta % 2 == 0 && delta / 2 >= -0x800000 && delta / 2 <= 0x7fffff);
    (0x4800_0000 | ((delta / 2) as u32 & 0x00ff_ffff)).to_be_bytes()
}

const _: () = {
    assert!(PAYLOAD.len() == ORIGINAL_BYTES);
    let mut i = 0;
    while i < ORIGINAL_PROLOGUE.len() {
        assert!(PAYLOAD[HOOK_OFFSET + i] == ORIGINAL_PROLOGUE[i]);
        assert!(EXTENSION[0xc0 + i] == ORIGINAL_PROLOGUE[i]);
        i += 1;
    }
    let back = branch(WRAPPER_ADDRESS + 0xc4, ENTRY_ADDRESS + 4);
    i = 0;
    while i < 4 {
        assert!(EXTENSION[0xc4 + i] == back[i]);
        i += 1;
    }
};

/// Overlay as upload chunks rather than storing a duplicate 27 KiB image.
pub fn copy_range(offset: usize, output: &mut [u8]) {
    assert!(offset <= TOTAL_BYTES && output.len() <= TOTAL_BYTES - offset);
    for (index, byte) in output.iter_mut().enumerate() {
        let address = offset + index;
        *byte = if (HOOK_OFFSET..HOOK_OFFSET + 4).contains(&address) {
            HOOK[address - HOOK_OFFSET]
        } else if address < ORIGINAL_BYTES {
            PAYLOAD[address]
        } else {
            EXTENSION[address - ORIGINAL_BYTES]
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn original_blob_is_the_exact_n22_reference() {
        let hash = Sha256::digest(include_bytes!("../../firmware/original/bt-patch.bin"));
        let expected = [
            0x6f, 0x60, 0x18, 0x2b, 0xe1, 0x6c, 0xe8, 0x9c, 0x65, 0x82, 0x2a, 0xaf, 0xf6, 0xad,
            0xa8, 0x6c, 0xff, 0x9b, 0xde, 0xb9, 0x2f, 0xbf, 0x63, 0xab, 0xf9, 0x8a, 0xaa, 0xb9,
            0xd4, 0xe6, 0x70, 0x4b,
        ];
        assert_eq!(hash.as_slice(), expected);
    }

    #[test]
    fn upload_changes_only_the_entry_jump_and_adds_the_bounded_extension() {
        let mut uploaded = std::vec![0; TOTAL_BYTES];
        for (index, chunk) in uploaded.chunks_mut(240).enumerate() {
            copy_range(index * 240, chunk);
        }
        for index in 0..ORIGINAL_BYTES {
            if !(HOOK_OFFSET..HOOK_OFFSET + 4).contains(&index) {
                assert_eq!(
                    uploaded[index], PAYLOAD[index],
                    "Original byte changed at {index:x}"
                );
            }
        }
        assert_eq!(
            &uploaded[HOOK_OFFSET..HOOK_OFFSET + 4],
            &[0x48, 0x00, 0x10, 0x64]
        );
        assert_eq!(&uploaded[ORIGINAL_BYTES..], EXTENSION);
        assert_eq!(&EXTENSION[0xc4..0xc8], &[0x48, 0xff, 0xef, 0x3c]);
        assert!(EXTENSION[0xf0..].iter().all(|&b| b == 0));
        assert_eq!(MARKER_ADDRESS, 0x0010_dce4);
    }

    #[test]
    fn native_relative_jumps_match_the_reference_rom_encoding() {
        assert_eq!(branch(4, 0xb0), [0x48, 0, 0, 0x56]);
        assert_eq!(branch(0x10dcb4, 0x10bb2c), [0x48, 0xff, 0xef, 0x3c]);
    }
}
