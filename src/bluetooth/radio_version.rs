//! Version layout proven from the 8A00/ROM0 controller instruction dump.
pub const READ_WORD: u16 = 0xfcd1;
pub const WRITE_WORD: u16 = 0xfcd0;
pub const READ_LOCAL_VERSION: u16 = 0x1001;
pub const VERSION_BLOCK: u32 = 0x0010_24d4;
pub const VERSION_WORD: u32 = VERSION_BLOCK + 4;
pub const BLUETOOTH_40: u8 = 0x06;
pub const BLUETOOTH_42: u8 = 0x08;
pub const KNOWN_HW: u16 = 0x8a00;
pub const KNOWN_ROM: u8 = 0;

/// Match the original patch selector: HW is a u16, ROM revision is a u8.
/// Other identification-register bytes are not part of the ROM revision.
pub fn supported_rom(hardware: [u8; 4], rom: [u8; 4]) -> bool {
    u16::from_le_bytes([hardware[0], hardware[1]]) == KNOWN_HW && rom[0] == KNOWN_ROM
}

/// Preserve both revisions and the company ID. Only the two version bytes change.
/// Cross-check SRAM against the real HCI response before allowing a write.
pub fn replacement(block: [u8; 8], hci: [u8; 8]) -> Option<[u8; 4]> {
    let valid_version = |v| matches!(v, BLUETOOTH_40 | BLUETOOTH_42);
    if block[2..4] != [0x46, 0]
        || !valid_version(block[6])
        || !valid_version(block[7])
        || hci
            != [
                block[7], block[4], block[5], block[6], block[2], block[3], block[0], block[1],
            ]
    {
        return None;
    }
    Some([block[4], block[5], BLUETOOTH_42, BLUETOOTH_42])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identification_uses_the_same_fields_as_the_original_patch_selector() {
        assert!(supported_rom([0, 0x8a, 0, 0], [0, 0, 0, 0]));
        // Full word observed in bl_dump_3.log after original patch upload.
        assert!(supported_rom([0, 0x8a, 0, 0], [0, 0x8a, 0, 0]));
        assert!(!supported_rom([0, 0x8a, 0, 0], [1, 0x8a, 0, 0]));
        assert!(!supported_rom([1, 0x8a, 0, 0], [0; 4]));
        assert!(!supported_rom([0; 4], [0; 4]));
    }

    #[test]
    fn preserves_nonzero_revisions_and_is_idempotent() {
        let block = [0x34, 0x12, 0x46, 0, 0x78, 0x56, 6, 6];
        let hci = [6, 0x78, 0x56, 6, 0x46, 0, 0x34, 0x12];
        assert_eq!(replacement(block, hci), Some([0x78, 0x56, 8, 8]));
        let mut updated = block;
        updated[6..8].fill(8);
        let mut hci = hci;
        hci[0] = 8;
        hci[3] = 8;
        assert_eq!(replacement(updated, hci), Some([0x78, 0x56, 8, 8]));
    }

    #[test]
    fn rejects_masked_memory_unknown_versions_and_inconsistent_hci() {
        assert_eq!(replacement([0; 8], [0; 8]), None);
        let block = [0, 0, 0x46, 0, 0, 0, 6, 6];
        let hci = [6, 0, 0, 6, 0x46, 0, 0, 0];
        for index in 0..8 {
            let mut mismatch = hci;
            mismatch[index] ^= 1;
            assert_eq!(replacement(block, mismatch), None);
        }
        let mut unknown = block;
        unknown[6] = 3;
        assert_eq!(replacement(unknown, hci), None);
    }
}
