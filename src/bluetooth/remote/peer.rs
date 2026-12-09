//! Address-only remote selection, separate from authenticated phone bonds.
use crate::{crc::crc32, storage::SettingsStore};
use littlefs_rust::Error;

const PATHS: [&str; 2] = ["/prefs/remote0", "/prefs/remote1"];

pub struct PeerStore {
    store: SettingsStore,
    record: Record,
}
impl PeerStore {
    pub fn load(mut store: SettingsStore) -> Self {
        let record = Record::newest(
            store.read(PATHS[0]).ok().and_then(|b| Record::decode(&b)),
            store.read(PATHS[1]).ok().and_then(|b| Record::decode(&b)),
        );
        Self { store, record }
    }
    pub fn selected(&self) -> Option<Peer> {
        self.record.peer
    }
    pub fn reload(&mut self) {
        *self = Self::load(self.store.clone());
    }
    pub fn save(&mut self, peer: Option<Peer>) -> Result<(), Error> {
        if self.record.peer == peer {
            return Ok(());
        }
        let next = Record {
            generation: self.record.generation.wrapping_add(1),
            peer,
        };
        self.store
            .write_verified(PATHS[next.generation as usize & 1], &next.encode())?;
        self.record = next;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peer {
    pub kind: u8,
    pub address: [u8; 6],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub generation: u32,
    pub peer: Option<Peer>,
}
impl Record {
    pub fn encode(self) -> [u8; 24] {
        let mut bytes = [0; 24];
        bytes[..4].copy_from_slice(b"RMT1");
        bytes[4..8].copy_from_slice(&self.generation.to_le_bytes());
        if let Some(peer) = self.peer {
            bytes[8] = 1;
            bytes[9] = peer.kind;
            bytes[10..16].copy_from_slice(&peer.address);
        }
        let crc = crc32(&bytes[..20]);
        bytes[20..].copy_from_slice(&crc.to_le_bytes());
        bytes
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != 24
            || &bytes[..4] != b"RMT1"
            || bytes[8] > 1
            || bytes[9] > 1
            || bytes[16..20] != [0; 4]
            || u32::from_le_bytes(bytes[20..24].try_into().ok()?) != crc32(&bytes[..20])
        {
            return None;
        }
        Some(Self {
            generation: u32::from_le_bytes(bytes[4..8].try_into().ok()?),
            peer: (bytes[8] == 1).then(|| Peer {
                kind: bytes[9],
                address: bytes[10..16].try_into().unwrap(),
            }),
        })
    }
    pub fn newest(a: Option<Self>, b: Option<Self>) -> Self {
        match (a, b) {
            (Some(a), Some(b)) => {
                if (b.generation.wrapping_sub(a.generation) as i32) > 0 {
                    b
                } else {
                    a
                }
            }
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => Self {
                generation: 0,
                peer: None,
            },
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_record_detects_corruption_and_persists_forgetting_across_wrap() {
        let old = Record {
            generation: u32::MAX,
            peer: Some(Peer {
                kind: 1,
                address: [2; 6],
            }),
        };
        assert_eq!(Record::decode(&old.encode()), Some(old));
        let mut corrupt = old.encode();
        corrupt[10] ^= 1;
        assert!(Record::decode(&corrupt).is_none());
        let forgotten = Record {
            generation: 0,
            peer: None,
        };
        assert_eq!(Record::newest(Some(old), Some(forgotten)), forgotten);
    }
}
