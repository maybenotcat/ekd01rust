//! Resumable display updates. Storage and hardware policy are supplied by one
//! owner; native tests substitute bytes, never emulate the CPU or its flash.
use crate::crc::crc32;
use ekd01_app_protocol::{
    Status,
    update::{self, Hardware, Manifest},
};
use sha2::{Digest, Sha256};

pub const JOURNAL_BYTES: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peer {
    pub kind: u8,
    pub address: [u8; 6],
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{vec, vec::Vec};

    struct Memory {
        bytes: Vec<u8>,
        record: Option<Record>,
        writes: usize,
        erases: usize,
        commits: usize,
        activated: bool,
        available: bool,
        fail_commit: bool,
        fail_program: bool,
    }
    impl Default for Memory {
        fn default() -> Self {
            Self {
                bytes: vec![0x55; update::SLOT_BYTES as usize],
                record: None,
                writes: 0,
                erases: 0,
                commits: 0,
                activated: false,
                available: true,
                fail_commit: false,
                fail_program: false,
            }
        }
    }
    impl Storage for Memory {
        fn available(&self) -> bool {
            self.available
        }
        fn load(&mut self) -> Result<Option<Record>, Status> {
            Ok(self.record)
        }
        fn commit(&mut self, record: Record) -> Result<(), Status> {
            self.commits += 1;
            if self.fail_commit {
                return Err(Status::Storage);
            }
            self.record = Record::decode(&record.encode());
            assert!(self.record.is_some());
            Ok(())
        }
        fn read(&self, offset: u32, bytes: &mut [u8]) -> Result<(), Status> {
            bytes.copy_from_slice(
                self.bytes
                    .get(offset as usize..offset as usize + bytes.len())
                    .ok_or(Status::Invalid)?,
            );
            Ok(())
        }
        fn erase_sector(&mut self, offset: u32) -> Result<(), Status> {
            assert_eq!(offset % update::SECTOR_BYTES, 0);
            self.erases += 1;
            self.bytes
                .get_mut(offset as usize..offset as usize + update::SECTOR_BYTES as usize)
                .ok_or(Status::Invalid)?
                .fill(0xff);
            Ok(())
        }
        fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Status> {
            self.writes += 1;
            let target = self
                .bytes
                .get_mut(offset as usize..offset as usize + bytes.len())
                .ok_or(Status::Invalid)?;
            for (to, from) in target.iter_mut().zip(bytes) {
                assert_eq!(*to & from, *from, "writing NOR without erase");
                *to &= from;
            }
            if self.fail_program {
                Err(Status::Storage)
            } else {
                Ok(())
            }
        }
        fn activate(&mut self) -> Result<(), Status> {
            assert_eq!(self.record.unwrap().phase, Phase::Activated);
            self.activated = true;
            self.available = false;
            Ok(())
        }
    }
    const OWNER: Peer = Peer {
        kind: 0,
        address: [1, 2, 3, 4, 5, 6],
    };
    const BUILD: [u8; 8] = *b"oldbuild";
    fn image(size: usize) -> (Vec<u8>, Manifest) {
        let mut bytes = vec![0xa5; size];
        bytes[..4].copy_from_slice(b"MMM\x01");
        bytes[8..17].copy_from_slice(b"FILE_INFO");
        bytes[24..28].copy_from_slice(&[0, 1, 7, 0]);
        for (offset, value) in [
            (28, 0x10050000u32),
            (32, size as u32),
            (40, 0x520),
            (44, 0),
            (48, 0x520),
        ] {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        for vector in 0..8 {
            let offset = 0x520 + vector * 4;
            bytes[offset..offset + 4].copy_from_slice(&0xe59ff018u32.to_le_bytes());
            bytes[offset + 32..offset + 36].copy_from_slice(&0x10050570u32.to_le_bytes());
        }
        bytes[0x560..0x570].copy_from_slice(b"EKAP\x01\x01\x02\x00newbuild");
        let manifest = Manifest {
            hardware: Hardware::Uart,
            image_bytes: size as u32,
            build_id: *b"newbuild",
            sha256: Sha256::digest(&bytes).into(),
        };
        (bytes, manifest)
    }
    fn updater() -> Updater<Memory> {
        Updater::new(Memory::default(), Hardware::Uart, BUILD)
    }
    fn gzip(bytes: &[u8], manifest: Manifest) -> (Vec<u8>, update::CompressedManifest) {
        use std::io::Write;
        let mut writer = flate2::GzBuilder::new()
            .mtime(0)
            .write(Vec::new(), flate2::Compression::default());
        writer.write_all(bytes).unwrap();
        let compressed = writer.finish().unwrap();
        let transfer = update::CompressedManifest {
            image: manifest,
            compressed_bytes: compressed.len() as u32,
            compressed_sha256: Sha256::digest(&compressed).into(),
        };
        assert_eq!(
            update::CompressedManifest::decode(&transfer.encode().unwrap()),
            Ok(transfer)
        );
        (compressed, transfer)
    }
    #[test]
    fn gzip_upload_stays_in_ram_until_complete_and_expands_to_verified_spare_image() {
        for size in [4096, 65540, 1024 * 1024] {
            let (image, manifest) = image(size);
            let (compressed, transfer) = gzip(&image, manifest);
            let mut receiver = crate::update::ram::RamTransfer::new(transfer, OWNER, 7).unwrap();
            let mut updater = updater();
            updater.begin(OWNER, manifest).unwrap();
            let mut offset = 0;
            while offset < compressed.len() {
                let end = (offset + 236).min(compressed.len());
                assert_eq!(
                    receiver.push(8, offset as u32, &compressed[offset..end]),
                    Err(Status::Conflict)
                );
                if end < compressed.len() {
                    assert_eq!(
                        receiver.push(7, end as u32, &compressed[offset..end]),
                        Err(Status::Conflict)
                    );
                }
                receiver
                    .push(7, offset as u32, &compressed[offset..end])
                    .unwrap();
                receiver
                    .push(7, offset as u32, &compressed[offset..end])
                    .unwrap();
                offset = end;
                if offset < compressed.len() {
                    assert_eq!(receiver.finish(), Err(Status::Conflict));
                    assert_eq!(receiver.received(), offset as u32);
                }
                assert_eq!(updater.io.writes, 0);
                assert_eq!(updater.io.erases, 0);
            }
            receiver.finish().unwrap();
            while receiver.expanding() {
                receiver.poll(&mut updater).unwrap();
            }
            for _ in 0..2000 {
                updater.poll();
                if updater.phase() == Phase::Ready {
                    break;
                }
            }
            assert_eq!(updater.phase(), Phase::Ready);
            assert_eq!(&updater.io.bytes[..size], image);
            assert!(updater.io.bytes[size..].iter().all(|b| *b == 0xff));
            assert!(!updater.io.activated);
        }
    }
    #[test]
    fn gzip_rejects_hash_crc_trailing_data_and_incorrect_expanded_size_without_activation() {
        let (image, manifest) = image(8192);
        for corruption in 0..6 {
            let (mut compressed, mut transfer) = gzip(&image, manifest);
            let end = compressed.len();
            match corruption {
                0 => compressed[12] ^= 1, // Hash mismatch, before any flash write.
                1 => {
                    compressed[end - 8] ^= 1;
                } // gzip CRC mismatch.
                2 => {
                    compressed.insert(end - 8, 0);
                } // Trailing deflate bytes.
                3 => transfer.image.image_bytes += 4,
                4 => {
                    compressed.truncate(end - 9);
                }
                _ => {
                    transfer.image.image_bytes = 4096;
                    compressed[end - 4..].copy_from_slice(&4096u32.to_le_bytes());
                }
            }
            if corruption != 0 {
                transfer.compressed_bytes = compressed.len() as u32;
                transfer.compressed_sha256 = Sha256::digest(&compressed).into();
            }
            let mut receiver = crate::update::ram::RamTransfer::new(transfer, OWNER, 1).unwrap();
            let mut updater = updater();
            updater.begin(OWNER, transfer.image).unwrap();
            for (index, chunk) in compressed.chunks(236).enumerate() {
                receiver.push(1, (index * 236) as u32, chunk).unwrap();
            }
            let mut failed = receiver.finish().is_err();
            if failed {
                assert_eq!(updater.io.writes, 0);
            }
            for _ in 0..100 {
                if failed || !receiver.expanding() {
                    break;
                }
                failed = receiver.poll(&mut updater).is_err();
            }
            assert!(failed, "gzip corruption {corruption} accepted");
            assert!(!updater.io.activated);
            assert_ne!(updater.phase(), Phase::Ready);
        }
    }
    fn send(
        engine: &mut Updater<Memory>,
        bytes: &[u8],
        manifest: Manifest,
        start: usize,
        end: usize,
    ) {
        let mut offset = start;
        while offset < end {
            let length = (end - offset)
                .min(update::MAX_CHUNK_BYTES)
                .min(update::SECTOR_BYTES as usize - offset % update::SECTOR_BYTES as usize);
            engine
                .chunk(
                    OWNER,
                    &manifest.sha256,
                    offset as u32,
                    &bytes[offset..offset + length],
                )
                .unwrap();
            offset += length;
        }
    }
    fn verify(engine: &mut Updater<Memory>) {
        for _ in 0..1100 {
            if engine.phase != Phase::Verifying {
                break;
            }
            engine.poll();
        }
    }

    #[test]
    fn journal_crc_and_geometry_fail_closed() {
        let (_, manifest) = image(65540);
        let record = Record {
            generation: u32::MAX,
            phase: Phase::Receiving,
            peer: OWNER,
            committed: 65536,
            source_build: BUILD,
            manifest,
        };
        assert_eq!(Record::decode(&record.encode()), Some(record));
        for index in 0..JOURNAL_BYTES {
            let mut bad = record.encode();
            bad[index] ^= 1;
            assert!(Record::decode(&bad).is_none());
        }
        assert!(
            Record::decode(
                &Record {
                    committed: 4,
                    ..record
                }
                .encode()
            )
            .is_none()
        );
        assert!(
            Record {
                generation: 0,
                ..record
            }
            .newer_than(record)
        );
    }

    #[test]
    fn updates_one_megabyte_and_full_slot_without_touching_other_regions() {
        for size in [1024 * 1024 + 4, update::SLOT_BYTES as usize] {
            let (bytes, manifest) = image(size);
            let mut engine = updater();
            engine.begin(OWNER, manifest).unwrap();
            assert_eq!(
                engine.activate(OWNER, &manifest.sha256),
                Err(Status::Conflict)
            );
            send(&mut engine, &bytes, manifest, 0, size);
            // Journal frequency follows 64 KiB checkpoints, not packet count.
            assert!(engine.io.commits <= size.div_ceil(update::CHECKPOINT_BYTES as usize) + 2);
            engine.finish(OWNER, &manifest.sha256).unwrap();
            verify(&mut engine);
            assert_eq!(engine.phase(), Phase::Ready);
            assert_eq!(&engine.io.bytes[..size], bytes.as_slice());
            assert!(engine.io.bytes[size..].iter().all(|&b| b == 0xff));
            assert!(!engine.io.activated);
            engine.activate(OWNER, &manifest.sha256).unwrap();
            assert!(engine.io.activated);
            assert_eq!(engine.phase(), Phase::Activated);
        }
    }

    #[test]
    fn power_loss_resumes_only_durable_prefix_and_reerases_suffix() {
        let (bytes, manifest) = image(100004);
        let mut engine = updater();
        engine.begin(OWNER, manifest).unwrap();
        send(&mut engine, &bytes, manifest, 0, 71680);
        assert_eq!(engine.progress().1, 65536);
        let mut restarted = Updater::new(engine.io, Hardware::Uart, BUILD);
        restarted.begin(OWNER, manifest).unwrap();
        assert_eq!(restarted.progress(), (65536, 65536, 0));
        send(&mut restarted, &bytes, manifest, 65536, bytes.len());
        restarted.finish(OWNER, &manifest.sha256).unwrap();
        verify(&mut restarted);
        assert_eq!(restarted.phase(), Phase::Ready);
        let mut reboot = Updater::new(restarted.io, Hardware::Uart, BUILD);
        reboot.begin(OWNER, manifest).unwrap();
        assert_eq!(reboot.phase(), Phase::Receiving);
        assert_eq!(
            reboot.activate(OWNER, &manifest.sha256),
            Err(Status::Conflict)
        );
        reboot.finish(OWNER, &manifest.sha256).unwrap();
        verify(&mut reboot);
        assert_eq!(reboot.phase(), Phase::Ready);
    }

    #[test]
    fn duplicates_do_not_erase_and_other_peers_or_images_cannot_take_over() {
        let (bytes, manifest) = image(8192);
        let mut engine = updater();
        engine.begin(OWNER, manifest).unwrap();
        send(&mut engine, &bytes, manifest, 0, 1024);
        let erases = engine.io.erases;
        engine
            .chunk(OWNER, &manifest.sha256, 0, &bytes[..1024])
            .unwrap();
        assert_eq!(engine.io.erases, erases);
        assert_eq!(
            engine.chunk(OWNER, &manifest.sha256, 0, &[0; 1024]),
            Err(Status::Conflict)
        );
        assert_eq!(
            engine.chunk(OWNER, &manifest.sha256, 2048, &bytes[2048..3072]),
            Err(Status::Conflict)
        );
        assert_eq!(
            engine.begin(
                Peer {
                    address: [9; 6],
                    ..OWNER
                },
                manifest
            ),
            Err(Status::Unauthorized)
        );
        assert_eq!(
            engine.begin(
                OWNER,
                Manifest {
                    sha256: [0; 32],
                    ..manifest
                }
            ),
            Err(Status::Conflict)
        );
        engine.cancel_local().unwrap();
        engine.begin(OWNER, manifest).unwrap();
        engine.cancel(OWNER, &manifest.sha256).unwrap();
        let mut reboot = Updater::new(engine.io, Hardware::Uart, BUILD);
        reboot.inspect(OWNER).unwrap();
        assert_eq!(reboot.phase(), Phase::Idle);
    }

    #[test]
    fn storage_failures_never_advance_durable_progress_or_mark_pending() {
        let (bytes, manifest) = image(8192);
        let mut engine = updater();
        engine.io.fail_commit = true;
        assert_eq!(engine.begin(OWNER, manifest), Err(Status::Storage));
        assert_eq!(engine.io.erases, 0);
        engine.io.fail_commit = false;
        engine.begin(OWNER, manifest).unwrap();
        send(&mut engine, &bytes, manifest, 0, 1024);
        engine.io.fail_program = true;
        assert_eq!(
            engine.chunk(OWNER, &manifest.sha256, 1024, &bytes[1024..2048]),
            Err(Status::Storage)
        );
        assert_eq!(engine.progress().0, 0);
        engine.io.fail_program = false;
        send(&mut engine, &bytes, manifest, 0, bytes.len());
        engine.finish(OWNER, &manifest.sha256).unwrap();
        verify(&mut engine);
        engine.io.fail_commit = true;
        assert_eq!(
            engine.activate(OWNER, &manifest.sha256),
            Err(Status::Storage)
        );
        assert!(!engine.io.activated);
        engine.io.fail_commit = false;
        engine.io.bytes[1000] ^= 1;
        let mut reboot = Updater::new(engine.io, Hardware::Uart, BUILD);
        reboot.begin(OWNER, manifest).unwrap();
        reboot.finish(OWNER, &manifest.sha256).unwrap();
        verify(&mut reboot);
        assert_eq!(reboot.phase(), Phase::Failed);
        assert_eq!(reboot.error(), Status::Integrity);
        assert!(!reboot.io.activated);
    }

    #[test]
    fn wrong_hardware_or_unconfirmed_loader_never_writes_flash() {
        let (_, manifest) = image(8192);
        let mut engine = updater();
        assert_eq!(
            engine.begin(
                OWNER,
                Manifest {
                    hardware: Hardware::Can,
                    ..manifest
                }
            ),
            Err(Status::Invalid)
        );
        engine.io.available = false;
        assert_eq!(engine.begin(OWNER, manifest), Err(Status::Unsupported));
        assert_eq!(engine.io.commits, 0);
        assert_eq!(engine.io.erases, 0);
    }

    #[test]
    fn completed_same_or_different_builds_expose_an_empty_valid_status_not_a_stale_checkpoint() {
        for same_build in [false, true] {
            let (bytes, manifest) = image(8192);
            let source = if same_build { manifest.build_id } else { BUILD };
            let mut engine = Updater::new(Memory::default(), Hardware::Uart, source);
            engine.begin(OWNER, manifest).unwrap();
            send(&mut engine, &bytes, manifest, 0, bytes.len());
            engine.finish(OWNER, &manifest.sha256).unwrap();
            verify(&mut engine);
            engine.activate(OWNER, &manifest.sha256).unwrap();
            let mut booted = Updater::new(engine.io, Hardware::Uart, manifest.build_id);
            if same_build {
                assert_eq!(booted.inspect_local(), Err(Status::Busy));
            }
            booted.io.available = true; // First-frame confirmation completed.
            booted.inspect_local().unwrap();
            assert_eq!(booted.check_installed(OWNER, &manifest.sha256), Ok(()));
            assert_eq!(booted.check_installed(OWNER, &[0; 32]), Err(Status::Conflict));
            assert_eq!(booted.phase(), Phase::Idle);
            assert_eq!(booted.progress(), (0, 0, 0));
            assert_eq!(booted.manifest(), None);
            booted.begin(OWNER, manifest).unwrap(); // A subsequent explicit update is possible.
            assert_eq!(booted.progress(), (0, 0, 0));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Phase {
    Idle = 0,
    Receiving = 1,
    Verifying = 2,
    Ready = 3,
    Activated = 4,
    Failed = 5,
}

/// A durable record never claims an uncommitted suffix. Ready records are
/// rehashed on restoration; no retained state is trusted to activate an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub generation: u32,
    pub phase: Phase,
    pub peer: Peer,
    pub committed: u32,
    pub source_build: [u8; 8],
    pub manifest: Manifest,
}
impl Record {
    pub fn encode(self) -> [u8; JOURNAL_BYTES] {
        let mut bytes = [0; JOURNAL_BYTES];
        bytes[..4].copy_from_slice(b"EKUJ");
        bytes[4] = 1;
        bytes[5] = self.phase as u8;
        bytes[6] = self.peer.kind;
        bytes[8..14].copy_from_slice(&self.peer.address);
        bytes[16..20].copy_from_slice(&self.committed.to_le_bytes());
        bytes[20..24].copy_from_slice(&self.generation.to_le_bytes());
        bytes[24..32].copy_from_slice(&self.source_build);
        bytes[32..96].copy_from_slice(&self.manifest.encode().expect("validated journal manifest"));
        let crc = crc32(&bytes[..96]);
        bytes[96..100].copy_from_slice(&crc.to_le_bytes());
        bytes
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != JOURNAL_BYTES
            || &bytes[..4] != b"EKUJ"
            || bytes[4] != 1
            || bytes[6] > 1
            || bytes[7] != 0
            || bytes[14..16] != [0, 0]
            || crc32(&bytes[..96]) != u32::from_le_bytes(bytes[96..100].try_into().ok()?)
        {
            return None;
        }
        let phase = match bytes[5] {
            0 => Phase::Idle,
            1 => Phase::Receiving,
            3 => Phase::Ready,
            4 => Phase::Activated,
            _ => return None,
        };
        let manifest = Manifest::decode(&bytes[32..96]).ok()?;
        let committed = u32::from_le_bytes(bytes[16..20].try_into().ok()?);
        if committed > manifest.image_bytes
            || (committed != manifest.image_bytes && committed % update::CHECKPOINT_BYTES != 0)
            || (matches!(phase, Phase::Ready | Phase::Activated)
                && committed != manifest.image_bytes)
            || (phase == Phase::Idle && committed != 0)
        {
            return None;
        }
        Some(Self {
            generation: u32::from_le_bytes(bytes[20..24].try_into().ok()?),
            phase,
            peer: Peer {
                kind: bytes[6],
                address: bytes[8..14].try_into().ok()?,
            },
            committed,
            source_build: bytes[24..32].try_into().ok()?,
            manifest,
        })
    }
    pub fn newer_than(self, other: Self) -> bool {
        self.generation.wrapping_sub(other.generation) as i32 > 0
    }
}

/// Each operation is synchronous and bounded. No borrow of a peripheral or
/// filesystem may escape it. All offsets are relative to the spare payload.
pub trait Storage {
    fn available(&self) -> bool;
    fn load(&mut self) -> Result<Option<Record>, Status>;
    fn commit(&mut self, record: Record) -> Result<(), Status>;
    fn read(&self, offset: u32, bytes: &mut [u8]) -> Result<(), Status>;
    fn erase_sector(&mut self, offset: u32) -> Result<(), Status>;
    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Status>;
    fn activate(&mut self) -> Result<(), Status>;
}

pub struct Updater<S> {
    io: S,
    hardware: Hardware,
    build: [u8; 8],
    loaded: bool,
    record: Option<Record>,
    phase: Phase,
    received: u32,
    verified: u32,
    padding: u32,
    hasher: Option<Sha256>,
    error: Status,
}
impl<S: Storage> Updater<S> {
    pub fn new(io: S, hardware: Hardware, build: [u8; 8]) -> Self {
        Self {
            io,
            hardware,
            build,
            loaded: false,
            record: None,
            phase: Phase::Idle,
            received: 0,
            verified: 0,
            padding: 0,
            hasher: None,
            error: Status::Ok,
        }
    }
    pub fn available(&self) -> bool {
        self.io.available()
    }
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn error(&self) -> Status {
        self.error
    }
    pub fn fail(&mut self, error: Status) {
        self.phase = Phase::Failed;
        self.error = error;
        self.hasher = None;
    }
    pub fn progress(&self) -> (u32, u32, u32) {
        if self.phase == Phase::Idle {
            return (0, 0, 0);
        }
        (
            self.received,
            self.record.map_or(0, |r| r.committed),
            self.verified,
        )
    }
    pub fn manifest(&self) -> Option<Manifest> {
        (self.phase != Phase::Idle).then(|| self.record.unwrap().manifest)
    }
    fn load(&mut self) -> Result<(), Status> {
        if self.loaded {
            return Ok(());
        }
        let record = self.io.load()?;
        if record.is_some_and(|r| {
            r.source_build == self.build
                && r.phase == Phase::Activated
                && r.manifest.build_id == self.build
        }) && !self.io.available()
        {
            return Err(Status::Busy);
        } // Do not call a same-build trial complete before confirmation.
        self.record = record;
        self.loaded = true;
        if let Some(record) = self.record {
            if record.source_build == self.build && record.manifest.hardware == self.hardware {
                self.received = record.committed;
                self.phase = match record.phase {
                    Phase::Ready => Phase::Receiving, // Reverify flash after every reset.
                    Phase::Activated if record.manifest.build_id == self.build => Phase::Idle,
                    Phase::Activated => {
                        self.error = Status::Conflict;
                        Phase::Failed
                    } // Rollback/ambiguous activation; never retry automatically.
                    phase => phase,
                };
            }
        }
        Ok(())
    }
    fn owner(&mut self, peer: Peer, hash: &[u8; 32]) -> Result<Record, Status> {
        self.load()?;
        let record = self
            .record
            .filter(|_| self.phase != Phase::Idle)
            .ok_or(Status::Conflict)?;
        if record.peer != peer {
            return Err(Status::Unauthorized);
        }
        if record.manifest.sha256 != *hash {
            return Err(Status::Conflict);
        }
        Ok(record)
    }
    pub fn inspect(&mut self, peer: Peer) -> Result<(), Status> {
        self.load()?;
        if self.phase != Phase::Idle && self.record.is_some_and(|r| r.peer != peer) {
            return Err(Status::Unauthorized);
        }
        Ok(())
    }
    /// Physical presence may recover a transfer whose bonded owner was lost.
    /// This does not grant another BLE client authority to take it over.
    pub fn inspect_local(&mut self) -> Result<(), Status> {
        self.load()
    }
    pub fn check_installed(&mut self, peer: Peer, hash: &[u8; 32]) -> Result<(), Status> {
        self.load()?;
        let record = self.record.ok_or(Status::Conflict)?;
        if record.peer != peer {
            return Err(Status::Unauthorized);
        }
        if record.phase != Phase::Activated || record.manifest.sha256 != *hash
            || record.manifest.build_id != self.build || record.manifest.hardware != self.hardware {
            return Err(Status::Conflict);
        }
        Ok(())
    }
    pub fn cancel_local(&mut self) -> Result<(), Status> {
        self.load()?;
        if self.phase == Phase::Idle {
            return Ok(());
        }
        let record = self.record.ok_or(Status::Conflict)?;
        self.cancel(record.peer, &record.manifest.sha256)
    }
    fn persist(&mut self, mut record: Record) -> Result<(), Status> {
        record.generation = self.record.map_or(0, |r| r.generation).wrapping_add(1);
        self.io.commit(record)?;
        self.record = Some(record);
        Ok(())
    }
    pub fn begin(&mut self, peer: Peer, manifest: Manifest) -> Result<(), Status> {
        manifest.validate().map_err(|_| Status::Invalid)?;
        if manifest.hardware != self.hardware {
            return Err(Status::Invalid);
        }
        if peer.kind > 1 {
            return Err(Status::Invalid);
        }
        if !self.available() {
            return Err(Status::Unsupported);
        }
        self.load()?;
        if self.phase != Phase::Idle {
            let existing = self.owner(peer, &manifest.sha256)?;
            if existing.manifest != manifest {
                return Err(Status::Conflict);
            }
            return if self.phase == Phase::Failed {
                Err(Status::Integrity)
            } else {
                Ok(())
            };
        }
        self.persist(Record {
            generation: 0,
            phase: Phase::Receiving,
            peer,
            committed: 0,
            source_build: self.build,
            manifest,
        })?;
        self.phase = Phase::Receiving;
        self.received = 0;
        self.verified = 0;
        self.error = Status::Ok;
        Ok(())
    }
    fn checkpoint(&mut self, complete: bool) -> Result<(), Status> {
        let mut record = self.record.ok_or(Status::Conflict)?;
        let committed = if complete {
            self.received
        } else {
            update::durable_offset(self.received)
        };
        if record.committed != committed || record.phase != Phase::Receiving {
            record.committed = committed;
            record.phase = Phase::Receiving;
            self.persist(record)?;
        }
        Ok(())
    }
    pub fn chunk(
        &mut self,
        peer: Peer,
        hash: &[u8; 32],
        offset: u32,
        bytes: &[u8],
    ) -> Result<(), Status> {
        let record = self.owner(peer, hash)?;
        if !self.available() {
            return Err(Status::Busy);
        }
        if self.phase != Phase::Receiving {
            return Err(Status::Busy);
        }
        update::validate_chunk(record.manifest.image_bytes, offset, bytes.len())
            .map_err(|_| Status::Invalid)?;
        if offset < self.received {
            if offset + bytes.len() as u32 > self.received {
                return Err(Status::Conflict);
            }
            let mut existing = [0u8; update::MAX_CHUNK_BYTES];
            self.io.read(offset, &mut existing[..bytes.len()])?;
            if &existing[..bytes.len()] != bytes {
                return Err(Status::Conflict);
            }
            return self.checkpoint(false);
        }
        if offset != self.received {
            return Err(Status::Conflict);
        }
        let result = (|| {
            if offset % update::SECTOR_BYTES == 0 {
                self.io.erase_sector(offset)?;
            }
            self.io.program(offset, bytes)
        })();
        if let Err(error) = result {
            // A partially programmed sector is retried in full; never program
            // uncertain NOR contents without erasing them first.
            self.received = offset / update::SECTOR_BYTES * update::SECTOR_BYTES;
            self.error = error;
            return Err(error);
        }
        self.received += bytes.len() as u32;
        self.error = Status::Ok;
        self.checkpoint(false)
    }
    pub fn finish(&mut self, peer: Peer, hash: &[u8; 32]) -> Result<(), Status> {
        let record = self.owner(peer, hash)?;
        if !self.available() {
            return Err(Status::Busy);
        }
        if matches!(self.phase, Phase::Ready | Phase::Verifying) {
            return Ok(());
        }
        if self.phase != Phase::Receiving || self.received != record.manifest.image_bytes {
            return Err(Status::Conflict);
        }
        self.checkpoint(true)?;
        self.phase = Phase::Verifying;
        self.verified = 0;
        self.padding = record
            .manifest
            .image_bytes
            .next_multiple_of(update::SECTOR_BYTES);
        self.hasher = Some(Sha256::new());
        self.error = Status::Ok;
        Ok(())
    }
    /// One mapped read/hash block or one sector erase per application turn.
    /// This also runs without an active connection; activation is always explicit.
    pub fn poll(&mut self) {
        if self.phase != Phase::Verifying {
            return;
        }
        if let Err(error) = self.verify_step() {
            self.phase = Phase::Failed;
            self.error = error;
            self.hasher = None;
        }
    }
    fn verify_step(&mut self) -> Result<(), Status> {
        if !self.available() {
            return Err(Status::Busy);
        }
        let mut record = self.record.ok_or(Status::Conflict)?;
        let size = record.manifest.image_bytes;
        if self.verified < size {
            let mut bytes = [0u8; update::SECTOR_BYTES as usize];
            let length = (size - self.verified).min(update::SECTOR_BYTES) as usize;
            self.io.read(self.verified, &mut bytes[..length])?;
            if self.verified == 0 {
                if ekd01_boot_contract::validate_application(&bytes[..length])
                    .map_err(|_| Status::Integrity)?
                    != size
                {
                    return Err(Status::Integrity);
                }
                let at = update::IMAGE_DESCRIPTOR_OFFSET;
                record
                    .manifest
                    .validate_descriptor(&bytes[at..at + update::IMAGE_DESCRIPTOR_BYTES])
                    .map_err(|_| Status::Integrity)?;
            }
            self.hasher
                .as_mut()
                .ok_or(Status::Integrity)?
                .update(&bytes[..length]);
            self.verified += length as u32;
            if self.verified == size {
                let digest: [u8; 32] = self
                    .hasher
                    .take()
                    .ok_or(Status::Integrity)?
                    .finalize()
                    .into();
                if digest != record.manifest.sha256 {
                    return Err(Status::Integrity);
                }
            }
            return Ok(());
        }
        // Embassy Boot swaps the entire active partition, not just GFH length.
        // Clear its unused tail so a previous image cannot leak into the update.
        if self.padding < update::SLOT_BYTES {
            self.io.erase_sector(self.padding)?;
            self.padding += update::SECTOR_BYTES;
            return Ok(());
        }
        record.phase = Phase::Ready;
        record.committed = size;
        self.persist(record)?;
        self.phase = Phase::Ready;
        Ok(())
    }
    pub fn cancel(&mut self, peer: Peer, hash: &[u8; 32]) -> Result<(), Status> {
        let mut record = self.owner(peer, hash)?;
        if !self.available() || self.phase == Phase::Activated {
            return Err(Status::Busy);
        }
        record.phase = Phase::Idle;
        record.committed = 0;
        self.persist(record)?; // A durable tombstone supersedes both older records.
        self.phase = Phase::Idle;
        self.received = 0;
        self.verified = 0;
        self.hasher = None;
        self.error = Status::Ok;
        Ok(())
    }
    pub fn validate_activation(&mut self, peer: Peer, hash: &[u8; 32]) -> Result<(), Status> {
        self.owner(peer, hash)?;
        if self.phase == Phase::Activated {
            return Ok(());
        }
        if self.phase != Phase::Ready {
            return Err(Status::Conflict);
        }
        if !self.available() {
            return Err(Status::Busy);
        }
        Ok(())
    }
    pub fn activate(&mut self, peer: Peer, hash: &[u8; 32]) -> Result<(), Status> {
        self.validate_activation(peer, hash)?;
        if self.phase == Phase::Activated {
            return Ok(());
        }
        let mut record = self.record.ok_or(Status::Conflict)?;
        record.phase = Phase::Activated;
        self.persist(record)?;
        self.io.activate()?; // Pending marker is written last, after all checks.
        self.phase = Phase::Activated;
        Ok(())
    }
}
