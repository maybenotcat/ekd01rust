//! Display OTA adapter. Motor firmware is a separate, currently unsupported target.
pub mod engine;
pub mod ram;

use crate::{
    boot,
    storage::{FlashBus, SettingsStore},
};
use alloc::vec::Vec;
use ekd01_app_protocol::{
    Status, opcode,
    update::{self, Hardware, Manifest},
};
use engine::{Peer, Phase, Record, Storage, Updater};

struct DisplayStorage {
    bus: FlashBus,
    store: SettingsStore,
}
impl Storage for DisplayStorage {
    fn available(&self) -> bool {
        self.bus.borrow().available() && boot::spare_slot_available(&self.bus)
    }
    fn load(&mut self) -> Result<Option<Record>, Status> {
        let mut selected: Option<Record> = None;
        let mut found = false;
        for path in ["/ota-a", "/ota-b"] {
            match self.store.read(path) {
                Ok(bytes) => {
                    found = true;
                    if let Some(record) = Record::decode(&bytes) {
                        if let Some(old) = selected {
                            if old.generation == record.generation && old != record {
                                return Err(Status::Storage);
                            }
                        }
                        if selected.is_none_or(|old| record.newer_than(old)) {
                            selected = Some(record);
                        }
                    }
                }
                Err(littlefs_rust::Error::NotFound) => {}
                Err(_) => return Err(Status::Storage),
            }
        }
        if found && selected.is_none() {
            return Err(Status::Storage);
        }
        Ok(selected)
    }
    fn commit(&mut self, record: Record) -> Result<(), Status> {
        let path = if record.generation & 1 == 0 {
            "/ota-a"
        } else {
            "/ota-b"
        };
        self.store
            .write_verified(path, &record.encode())
            .map_err(|_| Status::Storage)
    }
    fn read(&self, offset: u32, bytes: &mut [u8]) -> Result<(), Status> {
        self.bus
            .borrow()
            .update_region()
            .map_err(|_| Status::Storage)?
            .read(offset, bytes)
            .map_err(|_| Status::Storage)
    }
    fn erase_sector(&mut self, offset: u32) -> Result<(), Status> {
        self.bus
            .borrow()
            .update_region()
            .map_err(|_| Status::Storage)?
            .erase_sector(offset)
            .map_err(|_| Status::Storage)
    }
    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Status> {
        self.bus
            .borrow()
            .update_region()
            .map_err(|_| Status::Storage)?
            .program(offset, bytes)
            .map_err(|_| Status::Storage)
    }
    fn activate(&mut self) -> Result<(), Status> {
        if !self.available() {
            return Err(Status::Busy);
        }
        let flash = self.bus.borrow().state_region();
        let mut buffer = embassy_boot::AlignedBuffer([0u8; 4]);
        embassy_boot::BlockingFirmwareState::new(flash, &mut buffer.0)
            .mark_updated()
            .map_err(|_| Status::Storage)
    }
}

pub struct DisplayUpdate {
    local_error: bool,
    engine: Updater<DisplayStorage>,
    hardware: Hardware,
    reported_phase: Phase,
    ram: Option<ram::RamTransfer>,
    next_token: u32,
    last_upload: Option<(Peer, u32)>,
}
impl DisplayUpdate {
    pub fn local_status(&mut self) -> crate::ui::update::UpdateStatus {
        let failed = self.engine.inspect_local().is_err();
        let snapshot = self.snapshot();
        let received = u32::from_le_bytes(snapshot[4..8].try_into().unwrap());
        let phase = self.phase();
        crate::ui::update::UpdateStatus {
            identity: self
                .engine
                .manifest()
                .map_or([0; 32], |manifest| manifest.sha256),
            phase: phase as u8,
            received,
            total: self.engine.manifest().map_or(0, |manifest| {
                self.ram
                    .as_ref()
                    .map_or(manifest.image_bytes, |r| r.manifest.compressed_bytes)
            }),
            can_cancel: !failed
                && self.engine.available()
                && !matches!(phase, Phase::Idle | Phase::Activated),
            failed: failed || phase == Phase::Failed || self.local_error,
        }
    }
    pub fn cancel_local(&mut self) -> Result<(), Status> {
        let result = self.engine.cancel_local();
        if result.is_ok() {
            self.ram = None;
        }
        self.local_error = result.is_err();
        result
    }
    pub fn new(bus: FlashBus, store: SettingsStore) -> Self {
        let hardware = match crate::hardware::HARDWARE {
            crate::hardware::Hardware::Can => Hardware::Can,
            crate::hardware::Hardware::Uart => Hardware::Uart,
        };
        let build = crate::IMAGE_DESCRIPTOR[8..16].try_into().unwrap();
        Self {
            local_error: false,
            engine: Updater::new(DisplayStorage { bus, store }, hardware, build),
            hardware,
            reported_phase: Phase::Idle,
            ram: None,
            next_token: 0,
            last_upload: None,
        }
    }
    pub fn poll(&mut self) {
        if let Some(ram) = self.ram.as_mut() {
            if let Err(error) = ram.poll(&mut self.engine) {
                ram.release();
                self.engine.fail(error);
            }
        }
        self.engine.poll();
        let phase = self.phase();
        let receiving = phase == Phase::Receiving && self.last_upload.is_some_and(|(peer, tick)| {
            crate::bluetooth::rpc::peer() == Some((peer.kind, peer.address))
                && crate::soc::time::Timer::now().wrapping_sub(tick) < 5 * 128
        });
        if !receiving {
            self.last_upload = None;
        }
        crate::bluetooth::rpc::set_bulk(receiving || phase == Phase::Verifying);
        if phase != self.reported_phase {
            crate::soc::DebugUart::hex("[OTA] PHASE", phase as u32);
            if phase == Phase::Failed {
                crate::soc::DebugUart::hex("[OTA] ERROR", self.engine.error() as u32);
            }
            self.reported_phase = phase;
        }
    }
    fn phase(&self) -> Phase {
        if self.ram.as_ref().is_some_and(|r| r.expanding()) {
            Phase::Verifying
        } else {
            self.engine.phase()
        }
    }
    pub fn receive_stream(&mut self, peer: Peer, token: u32, offset: u32, bytes: &[u8]) {
        if let Some(ram) = self.ram.as_mut().filter(|r| r.peer == peer) {
            // Missing/out-of-order data is not accepted. The next barrier reports
            // the unchanged prefix, so the sender retries rather than overruns.
            let before = ram.received();
            if ram.push(token, offset, bytes).is_ok() {
                self.last_upload = Some((peer, crate::soc::time::Timer::now()));
                if before == 0 || before / 65536 != ram.received() / 65536 {
                    crate::soc::DebugUart::hex("[OTA] RAM_RECEIVED", ram.received());
                }
            }
        }
    }
    pub fn activated(&self) -> bool {
        self.engine.phase() == Phase::Activated
    }
    pub fn available(&self) -> bool {
        self.engine.available()
    }
    fn snapshot(&self) -> Vec<u8> {
        let mut bytes = alloc::vec![0; if self.ram.is_some() {72} else {64}];
        bytes[0] = if self.ram.is_some() { 2 } else { 1 };
        bytes[1] = self.phase() as u8;
        bytes[2..4].copy_from_slice(&(self.engine.error() as u16).to_le_bytes());
        let (received, committed, verified) = self.engine.progress();
        for (offset, value) in [(4, received), (8, committed), (12, verified)] {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        if let Some(manifest) = self.engine.manifest() {
            bytes[16..20].copy_from_slice(&manifest.image_bytes.to_le_bytes());
            bytes[20..52].copy_from_slice(&manifest.sha256);
            bytes[52..60].copy_from_slice(&manifest.build_id);
        }
        if let Some(ram) = &self.ram {
            bytes[4..8].copy_from_slice(&ram.received().to_le_bytes());
            bytes[8..12].fill(0); // RAM acknowledgements are not power-loss checkpoints.
            if ram.expanding() {
                bytes[12..16].copy_from_slice(&ram.written().to_le_bytes());
            }
            bytes[16..20].copy_from_slice(&ram.manifest.compressed_bytes.to_le_bytes());
            bytes[60..64].copy_from_slice(&ram.manifest.image.image_bytes.to_le_bytes());
            bytes[64..68].copy_from_slice(&ram.token.to_le_bytes());
            bytes[68] = update::STREAM_WINDOW_PACKETS as u8;
            bytes[69] = 1; // gzip
            bytes[70] = if ram.expanding() {
                1
            } else if self.engine.phase() == Phase::Verifying {
                2
            } else {
                0
            };
        }
        bytes
    }
    pub fn handle(
        &mut self,
        operation: u16,
        payload: &[u8],
        peer: Peer,
    ) -> Result<Vec<u8>, Status> {
        if operation == opcode::UPDATE_CAPABILITIES {
            if payload != [0] && payload != [0, 2] {
                return Err(Status::Unsupported);
            }
            let mut bytes =
                alloc::vec![1, 0, u8::from(self.engine.available()), self.hardware as u8];
            bytes.extend_from_slice(&update::SLOT_BYTES.to_le_bytes());
            bytes.extend_from_slice(&(update::MAX_CHUNK_BYTES as u16).to_le_bytes());
            bytes.extend_from_slice(&4u16.to_le_bytes());
            bytes.extend_from_slice(&update::CHECKPOINT_BYTES.to_le_bytes());
            if payload == [0, 2] {
                bytes[0] = 2;
                bytes.extend_from_slice(&update::MAX_COMPRESSED_BYTES.to_le_bytes());
                bytes.extend_from_slice(&(update::STREAM_WINDOW_PACKETS as u16).to_le_bytes());
                bytes.extend_from_slice(&[1, 1]); // gzip, dedicated stream characteristic
            }
            return Ok(bytes);
        }
        match operation {
            opcode::UPDATE_BEGIN => {
                if payload.len() == update::GZIP_HEADER_BYTES {
                    let manifest =
                        update::CompressedManifest::decode(payload).map_err(|_| Status::Invalid)?;
                    self.engine.inspect(peer)?;
                    if let Some(ram) = &self.ram {
                        if ram.peer != peer || ram.manifest != manifest {
                            return Err(Status::Conflict);
                        }
                    } else {
                        if self.engine.manifest().is_some_and(|m| m != manifest.image) {
                            return Err(Status::Conflict);
                        }
                        let next = self.next_token.wrapping_add(1).max(1);
                        let ram = ram::RamTransfer::new(manifest, peer, next)?;
                        if self.engine.phase() != Phase::Idle {
                            self.engine.cancel(peer, &manifest.image.sha256)?;
                        }
                        self.engine.begin(peer, manifest.image)?;
                        self.next_token = next;
                        self.ram = Some(ram);
                    }
                } else {
                    if self.ram.is_some() {
                        return Err(Status::Conflict);
                    }
                    let manifest = Manifest::decode(payload).map_err(|_| Status::Invalid)?;
                    self.engine.begin(peer, manifest)?;
                }
            }
            opcode::UPDATE_STATUS if payload == [0] => self.engine.inspect(peer)?,
            opcode::UPDATE_STATUS if payload.len() == 33 && payload[0] == 0 => {
                self.engine.check_installed(peer, payload[1..].try_into().unwrap())?;
                return Ok(alloc::vec![u8::from(boot::confirmed_this_boot())]);
            }
            opcode::UPDATE_CHUNK if payload.len() >= 41 && payload[0] == 0 => {
                if self.ram.is_some() {
                    return Err(Status::Unsupported);
                }
                let hash = payload[1..33].try_into().unwrap();
                let offset = u32::from_le_bytes(payload[33..37].try_into().unwrap());
                self.engine.chunk(peer, &hash, offset, &payload[37..])?;
            }
            opcode::UPDATE_FINISH | opcode::UPDATE_CANCEL
                if payload.len() == 33 && payload[0] == 0 =>
            {
                let hash = payload[1..33].try_into().unwrap();
                match operation {
                    opcode::UPDATE_FINISH => {
                        self.engine.inspect(peer)?;
                        if self.engine.manifest().is_none_or(|m| m.sha256 != hash) {
                            return Err(Status::Conflict);
                        }
                        if let Some(ram) = self.ram.as_mut() {
                            if let Err(error) = ram.finish() {
                                if error == Status::Conflict {
                                    return Err(error);
                                }
                                ram.release();
                                self.engine.fail(error);
                                return Err(error);
                            }
                        } else {
                            self.engine.finish(peer, &hash)?;
                        }
                    }
                    _ => {
                        self.engine.cancel(peer, &hash)?;
                        self.ram = None;
                    }
                }
            }
            _ => return Err(Status::Invalid),
        }
        if matches!(operation, opcode::UPDATE_BEGIN | opcode::UPDATE_CHUNK) {
            self.last_upload = Some((peer, crate::soc::time::Timer::now()));
        }
        Ok(self.snapshot())
    }
}

impl crate::remote::activation::Target for DisplayUpdate {
    fn validate_activation(&mut self, peer: Peer, hash: &[u8; 32]) -> Result<(), Status> {
        self.engine.validate_activation(peer, hash)
    }
    fn commit_activation(&mut self, peer: Peer, hash: &[u8; 32]) -> Result<Vec<u8>, Status> {
        self.engine.activate(peer, hash)?;
        Ok(self.snapshot())
    }
}
