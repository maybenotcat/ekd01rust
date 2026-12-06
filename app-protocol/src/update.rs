//! OTA envelope and resumable transfer geometry. Hashes provide integrity, not
//! publisher authentication; access still requires an authenticated BLE bond.
use crate::UpdateTarget;

pub const HEADER_BYTES: usize = 64;
pub const GZIP_HEADER_BYTES: usize = 96;
pub const MAX_COMPRESSED_BYTES: u32 = SLOT_BYTES + 65536;
pub const STREAM_HEADER_BYTES: usize = 8;
pub const STREAM_PACKET_BYTES: usize = 244;
pub const STREAM_DATA_BYTES: usize = STREAM_PACKET_BYTES - STREAM_HEADER_BYTES;
pub const STREAM_WINDOW_PACKETS: usize = 8;
pub const SLOT_BYTES: u32 = ekd01_boot_contract::APPLICATION_SLOT_BYTES;
pub const LAYOUT_VERSION: u8 = ekd01_boot_contract::LAYOUT_VERSION;
pub const SECTOR_BYTES: u32 = 4096;
pub const CHECKPOINT_BYTES: u32 = 64 * 1024;
pub const MAX_CHUNK_BYTES: usize = 1024;
pub const IMAGE_DESCRIPTOR_OFFSET: usize = 0x520 + 64;
pub const IMAGE_DESCRIPTOR_BYTES: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Hardware {
    Can = 0,
    Uart = 1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Header,
    Unsupported,
    Hardware,
    Size,
    Offset,
    Alignment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub hardware: Hardware,
    pub image_bytes: u32,
    pub build_id: [u8; 8],
    pub sha256: [u8; 32],
}

/// Version two wraps the unchanged raw-image identity with gzip transfer metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompressedManifest {
    pub image: Manifest,
    pub compressed_bytes: u32,
    pub compressed_sha256: [u8; 32],
}
impl CompressedManifest {
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() != GZIP_HEADER_BYTES
            || bytes[4] != 2
            || bytes[56] != 1
            || bytes[57..64].iter().any(|b| *b != 0)
        {
            return Err(Error::Header);
        }
        let mut original: [u8; HEADER_BYTES] = bytes[..HEADER_BYTES].try_into().unwrap();
        original[4] = 1;
        original[52..].fill(0);
        let result = Self {
            image: Manifest::decode(&original)?,
            compressed_bytes: u32::from_le_bytes(bytes[52..56].try_into().unwrap()),
            compressed_sha256: bytes[64..96].try_into().unwrap(),
        };
        result.validate()?;
        Ok(result)
    }
    pub fn validate(self) -> Result<(), Error> {
        self.image.validate()?;
        if !(18..=MAX_COMPRESSED_BYTES).contains(&self.compressed_bytes) {
            return Err(Error::Size);
        }
        Ok(())
    }
    pub fn encode(self) -> Result<[u8; GZIP_HEADER_BYTES], Error> {
        self.validate()?;
        let mut bytes = [0; GZIP_HEADER_BYTES];
        bytes[..HEADER_BYTES].copy_from_slice(&self.image.encode()?);
        bytes[4] = 2;
        bytes[52..56].copy_from_slice(&self.compressed_bytes.to_le_bytes());
        bytes[56] = 1; // One gzip member, no optional header fields.
        bytes[64..96].copy_from_slice(&self.compressed_sha256);
        Ok(bytes)
    }
}

impl Manifest {
    /// Fixed binary header, followed by exactly image_bytes of packed GFH image.
    /// Reserved bytes must stay zero so newer formats cannot be misinterpreted.
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() != HEADER_BYTES || &bytes[..4] != b"EKOT" || bytes[4] != 1 {
            return Err(Error::Header);
        }
        if bytes[5] != UpdateTarget::DisplayApplication as u8 || bytes[7] != LAYOUT_VERSION {
            return Err(Error::Unsupported);
        }
        if bytes[52..].iter().any(|byte| *byte != 0) {
            return Err(Error::Header);
        }
        let hardware = match bytes[6] {
            0 => Hardware::Can,
            1 => Hardware::Uart,
            _ => return Err(Error::Hardware),
        };
        let result = Self {
            hardware,
            image_bytes: u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
            build_id: bytes[12..20].try_into().unwrap(),
            sha256: bytes[20..52].try_into().unwrap(),
        };
        result.validate()?;
        Ok(result)
    }

    pub fn validate(self) -> Result<(), Error> {
        if self.image_bytes < (IMAGE_DESCRIPTOR_OFFSET + IMAGE_DESCRIPTOR_BYTES) as u32
            || self.image_bytes > SLOT_BYTES
            || self.image_bytes % 4 != 0
        {
            return Err(Error::Size);
        }
        Ok(())
    }

    pub fn encode(self) -> Result<[u8; HEADER_BYTES], Error> {
        self.validate()?;
        let mut bytes = [0; HEADER_BYTES];
        bytes[..4].copy_from_slice(b"EKOT");
        bytes[4] = 1;
        bytes[5] = UpdateTarget::DisplayApplication as u8;
        bytes[6] = self.hardware as u8;
        bytes[7] = LAYOUT_VERSION;
        bytes[8..12].copy_from_slice(&self.image_bytes.to_le_bytes());
        bytes[12..20].copy_from_slice(&self.build_id);
        bytes[20..52].copy_from_slice(&self.sha256);
        Ok(bytes)
    }

    pub fn validate_descriptor(self, bytes: &[u8]) -> Result<(), Error> {
        if bytes.len() != IMAGE_DESCRIPTOR_BYTES
            || &bytes[..4] != b"EKAP"
            || bytes[4] != 1
            || bytes[6..8] != [LAYOUT_VERSION, 0]
            || bytes[8..] != self.build_id
        {
            return Err(Error::Header);
        }
        if bytes[5] != self.hardware as u8 {
            return Err(Error::Hardware);
        }
        Ok(())
    }
}

/// A chunk never crosses a sector: the writer can erase only when starting a
/// new sector and yield between operations. Duplicate retries are read/compared
/// by the owner; they must never trigger another erase.
pub fn validate_chunk(image_bytes: u32, offset: u32, length: usize) -> Result<(), Error> {
    if length == 0
        || length > MAX_CHUNK_BYTES
        || offset > image_bytes
        || length > (image_bytes - offset) as usize
    {
        return Err(Error::Offset);
    }
    if offset % 4 != 0 || length % 4 != 0 {
        return Err(Error::Alignment);
    }
    if length as u32 > SECTOR_BYTES - offset % SECTOR_BYTES {
        return Err(Error::Offset);
    }
    Ok(())
}

pub fn durable_offset(received: u32) -> u32 {
    received / CHECKPOINT_BYTES * CHECKPOINT_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> Manifest {
        Manifest {
            hardware: Hardware::Uart,
            image_bytes: 4096,
            build_id: *b"12345678",
            sha256: [42; 32],
        }
    }

    #[test]
    fn envelope_roundtrip_rejects_other_targets_layouts_and_extensions() {
        let original = manifest();
        let bytes = original.encode().unwrap();
        assert_eq!(Manifest::decode(&bytes), Ok(original));
        for index in [4, 5, 6, 7, 52, 63] {
            let mut invalid = bytes;
            invalid[index] = 99;
            assert!(Manifest::decode(&invalid).is_err());
        }
        assert!(Manifest::decode(&bytes[..63]).is_err());
        for size in [0, 0x560, SLOT_BYTES + 4, u32::MAX, 4095] {
            assert!(
                Manifest {
                    image_bytes: size,
                    ..original
                }
                .encode()
                .is_err()
            );
        }
    }

    #[test]
    fn descriptor_binds_actual_image_hardware_and_build_to_envelope() {
        let manifest = manifest();
        let mut descriptor = *b"EKAP\x01\x01\x02\x0012345678";
        assert_eq!(manifest.validate_descriptor(&descriptor), Ok(()));
        descriptor[5] = 0;
        assert_eq!(
            manifest.validate_descriptor(&descriptor),
            Err(Error::Hardware)
        );
        descriptor[5] = 1;
        descriptor[15] ^= 1;
        assert_eq!(
            manifest.validate_descriptor(&descriptor),
            Err(Error::Header)
        );
    }

    #[test]
    fn chunks_and_resume_cannot_cross_flash_boundaries_or_overflow() {
        assert_eq!(validate_chunk(8192, 0, 1024), Ok(()));
        assert_eq!(validate_chunk(8192, 4092, 4), Ok(()));
        assert!(validate_chunk(8192, 4092, 8).is_err());
        assert!(validate_chunk(8192, 8192, 4).is_err());
        assert!(validate_chunk(8192, u32::MAX, 4).is_err());
        assert!(validate_chunk(8192, 1, 4).is_err());
        assert!(validate_chunk(8192, 0, usize::MAX).is_err());
        assert!(validate_chunk(8192, 0, 0).is_err());
        assert_eq!(durable_offset(65535), 0);
        assert_eq!(durable_offset(65536), 65536);
        assert_eq!(durable_offset(100000), 65536);
    }
}
