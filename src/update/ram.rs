//! Volatile compressed upload. Only complete, hash-checked gzip reaches the spare slot.
use crate::update::engine::{Peer, Storage, Updater};
use alloc::{boxed::Box, vec::Vec};
use ekd01_app_protocol::{Status, update::CompressedManifest};
use miniz_oxide::{
    DataFormat, MZFlush, MZStatus,
    inflate::stream::{InflateState, inflate},
};
use sha2::{Digest, Sha256};

pub struct RamTransfer {
    pub manifest: CompressedManifest,
    pub peer: Peer,
    pub token: u32,
    buffer: Vec<u8>,
    received: usize,
    input: usize,
    written: u32,
    crc: u32,
    hash: Sha256,
    decoder: Option<Box<InflateState>>,
    expanding: bool,
}
impl RamTransfer {
    pub fn new(manifest: CompressedManifest, peer: Peer, token: u32) -> Result<Self, Status> {
        manifest.validate().map_err(|_| Status::Invalid)?;
        let mut buffer = Vec::new();
        buffer
            .try_reserve_exact(manifest.compressed_bytes as usize)
            .map_err(|_| Status::Busy)?;
        buffer.resize(manifest.compressed_bytes as usize, 0);
        Ok(Self {
            manifest,
            peer,
            token,
            buffer,
            received: 0,
            input: 10,
            written: 0,
            crc: !0,
            hash: Sha256::new(),
            decoder: None,
            expanding: false,
        })
    }
    pub fn received(&self) -> u32 {
        self.received as u32
    }
    pub fn expanding(&self) -> bool {
        self.expanding
    }
    pub fn written(&self) -> u32 {
        self.written
    }
    pub fn release(&mut self) {
        self.expanding = false;
        self.decoder = None;
        self.buffer = Vec::new();
    }
    pub fn push(&mut self, token: u32, offset: u32, bytes: &[u8]) -> Result<(), Status> {
        if self.expanding
            || self.decoder.is_some()
            || self.written != 0
            || token != self.token
            || bytes.is_empty()
            || bytes.len() > ekd01_app_protocol::update::STREAM_DATA_BYTES
        {
            return Err(Status::Conflict);
        }
        let offset = offset as usize;
        if offset > self.received
            || offset > self.buffer.len()
            || bytes.len() > self.buffer.len() - offset
        {
            return Err(Status::Conflict);
        }
        if offset < self.received {
            return if offset + bytes.len() <= self.received
                && self.buffer[offset..offset + bytes.len()] == *bytes
            {
                Ok(())
            } else {
                Err(Status::Conflict)
            };
        }
        self.buffer[offset..offset + bytes.len()].copy_from_slice(bytes);
        self.hash.update(bytes);
        self.received += bytes.len();
        Ok(())
    }
    pub fn finish(&mut self) -> Result<(), Status> {
        if self.expanding || self.written == self.manifest.image.image_bytes {
            return Ok(());
        }
        if self.received != self.buffer.len() {
            return Err(Status::Conflict);
        }
        let hash: [u8; 32] = self.hash.clone().finalize().into();
        if hash != self.manifest.compressed_sha256
            || self.buffer[..4] != [0x1f, 0x8b, 8, 0]
            || self.buffer[self.buffer.len() - 4..] != self.manifest.image.image_bytes.to_le_bytes()
        {
            return Err(Status::Integrity);
        }
        self.decoder = Some(InflateState::new_boxed(DataFormat::Raw));
        self.expanding = true;
        Ok(())
    }
    /// One output block per turn, followed by the existing flash verification path.
    pub fn poll<S: Storage>(&mut self, engine: &mut Updater<S>) -> Result<(), Status> {
        if !self.expanding {
            return Ok(());
        }
        let end = self.buffer.len() - 8;
        let mut output = [0; 1024];
        let mut filled = 0;
        let mut done = false;
        while filled < output.len() && !done {
            let result = inflate(
                self.decoder.as_mut().ok_or(Status::Integrity)?,
                &self.buffer[self.input..end],
                &mut output[filled..],
                MZFlush::None,
            );
            self.input += result.bytes_consumed;
            filled += result.bytes_written;
            done = result.status.map_err(|_| Status::Integrity)? == MZStatus::StreamEnd;
            if !done && result.bytes_consumed == 0 && result.bytes_written == 0 {
                return Err(Status::Integrity);
            }
        }
        if self.written + filled as u32 > self.manifest.image.image_bytes || filled % 4 != 0 {
            return Err(Status::Integrity);
        }
        for &byte in &output[..filled] {
            self.crc ^= byte as u32;
            for _ in 0..8 {
                self.crc = (self.crc >> 1) ^ (0xedb88320 & (0u32.wrapping_sub(self.crc & 1)));
            }
        }
        if done
            && (self.input != end
                || self.written + filled as u32 != self.manifest.image.image_bytes
                || (!self.crc).to_le_bytes() != self.buffer[end..end + 4])
        {
            return Err(Status::Integrity);
        }
        if filled != 0 {
            engine.chunk(
                self.peer,
                &self.manifest.image.sha256,
                self.written,
                &output[..filled],
            )?;
            self.written += filled as u32;
        }
        if done {
            engine.finish(self.peer, &self.manifest.image.sha256)?;
            self.expanding = false;
            self.decoder = None;
            self.buffer = Vec::new();
        }
        Ok(())
    }
}
