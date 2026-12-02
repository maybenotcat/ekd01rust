//! Persistent authenticated LESC bonds. Secret fields intentionally have no Debug.
pub const CAPACITY: usize = 10;
pub const RECORD_BYTES: usize = 416;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientIdentity {
    pub kind: u8,
    pub address: [u8; 6],
}
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ClientList {
    pub generation: u32,
    pub entries: alloc::vec::Vec<ClientIdentity>,
}
impl ClientList {
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 5
            || bytes[4] as usize > CAPACITY
            || bytes.len() != 5 + bytes[4] as usize * 7
        {
            return None;
        }
        let mut list = Self {
            generation: u32::from_le_bytes(bytes[..4].try_into().ok()?),
            entries: alloc::vec::Vec::new(),
        };
        for bytes in bytes[5..].chunks_exact(7) {
            let entry = ClientIdentity {
                kind: bytes[0],
                address: bytes[1..7].try_into().ok()?,
            };
            if entry.kind > 1 || list.entries.contains(&entry) {
                return None;
            }
            list.entries.push(entry);
        }
        Some(list)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Bond {
    pub address_kind: u8,
    pub address: [u8; 6],
    pub ltk: [u8; 16],
    pub irk: Option<[u8; 16]>,
}

#[derive(Clone, Default)]
pub struct BondTable {
    entries: [Option<Bond>; CAPACITY],
    pub generation: u32,
}
impl BondTable {
    /// Public management data excludes both encryption and identity-resolving keys.
    pub fn public_snapshot(&self) -> alloc::vec::Vec<u8> {
        let mut bytes = alloc::vec::Vec::with_capacity(75);
        bytes.extend_from_slice(&self.generation.to_le_bytes());
        bytes.push(self.len() as u8);
        for bond in self.entries() {
            bytes.push(bond.address_kind);
            bytes.extend_from_slice(&bond.address);
        }
        bytes
    }
    pub fn removing_identity(
        &self,
        generation: u32,
        kind: u8,
        address: [u8; 6],
    ) -> Result<Self, crate::Status> {
        if generation != self.generation {
            return Err(crate::Status::Conflict);
        }
        let index = self
            .entries()
            .position(|bond| bond.address_kind == kind && bond.address == address)
            .ok_or(crate::Status::Invalid)?;
        self.removing(index).ok_or(crate::Status::Invalid)
    }
    pub fn entries(&self) -> impl Iterator<Item = &Bond> {
        self.entries.iter().flatten()
    }
    pub fn len(&self) -> usize {
        self.entries().count()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Call only after authenticated pairing succeeds. Reconnects do not call this.
    /// Persist the candidate before replacing the live table.
    pub fn adding(&self, bond: Bond) -> Self {
        let mut next = self.clone();
        if let Some(index) = next.entries.iter().position(|v| {
            v.is_some_and(|b| b.address_kind == bond.address_kind && b.address == bond.address)
        }) {
            next.entries[index] = Some(bond);
        } else {
            let count = next.len();
            if count == CAPACITY {
                next.entries.copy_within(1..CAPACITY, 0);
                next.entries[CAPACITY - 1] = Some(bond);
            } else {
                next.entries[count] = Some(bond);
            }
        }
        next.generation = next.generation.wrapping_add(1);
        next
    }
    pub fn removing(&self, index: usize) -> Option<Self> {
        if index >= self.len() {
            return None;
        }
        let mut next = self.clone();
        next.entries.copy_within(index + 1..CAPACITY, index);
        next.entries[CAPACITY - 1] = None;
        next.generation = next.generation.wrapping_add(1);
        Some(next)
    }
    pub fn encode(&self) -> [u8; RECORD_BYTES] {
        let mut out = [0; RECORD_BYTES];
        out[..4].copy_from_slice(b"EKB2");
        out[4] = 1;
        out[5] = self.len() as u8;
        out[8..12].copy_from_slice(&self.generation.to_le_bytes());
        for (index, bond) in self.entries().enumerate() {
            let record = &mut out[12 + index * 40..12 + (index + 1) * 40];
            record[0] = bond.address_kind;
            record[1..7].copy_from_slice(&bond.address);
            record[7..23].copy_from_slice(&bond.ltk);
            if let Some(irk) = bond.irk {
                record[23] = 1;
                record[24..40].copy_from_slice(&irk);
            }
        }
        let crc = crc32(&out[..412]);
        out[412..].copy_from_slice(&crc.to_le_bytes());
        out
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != RECORD_BYTES
            || &bytes[..4] != b"EKB2"
            || bytes[4] != 1
            || bytes[5] as usize > CAPACITY
            || bytes[6..8] != [0, 0]
            || crc32(&bytes[..412]) != u32::from_le_bytes(bytes[412..].try_into().ok()?)
        {
            return None;
        }
        let mut table = Self {
            generation: u32::from_le_bytes(bytes[8..12].try_into().ok()?),
            ..Self::default()
        };
        for index in 0..bytes[5] as usize {
            let r = &bytes[12 + index * 40..12 + (index + 1) * 40];
            if r[0] > 1 || r[23] > 1 {
                return None;
            }
            let bond = Bond {
                address_kind: r[0],
                address: r[1..7].try_into().ok()?,
                ltk: r[7..23].try_into().ok()?,
                irk: if r[23] == 1 {
                    Some(r[24..40].try_into().ok()?)
                } else {
                    None
                },
            };
            if bond.irk.is_some_and(|irk| irk == [0; 16])
                || table
                    .entries()
                    .any(|b| b.address_kind == bond.address_kind && b.address == bond.address)
            {
                return None;
            }
            table.entries[index] = Some(bond);
        }
        Some(table)
    }
    pub fn newer_than(&self, other: &Self) -> bool {
        self.generation.wrapping_sub(other.generation) as i32 > 0
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bond(id: u8) -> Bond {
        Bond {
            address_kind: 0,
            address: [id; 6],
            ltk: [id; 16],
            irk: None,
        }
    }
    #[test]
    fn eleventh_successful_pairing_evicts_oldest_without_mutating_current_table() {
        let mut table = BondTable::default();
        for id in 1..=10 {
            table = table.adding(bond(id));
        }
        let next = table.adding(bond(11));
        assert_eq!(table.entries().next().unwrap().address, [1; 6]);
        assert_eq!(next.entries().next().unwrap().address, [2; 6]);
        assert_eq!(next.len(), 10);
        let restored = BondTable::decode(&next.encode()).unwrap();
        assert_eq!(restored.entries().last().unwrap().address, [11; 6]);
    }
    #[test]
    fn replacing_existing_keys_preserves_fifo_and_corruption_is_rejected() {
        let table = BondTable::default().adding(bond(1)).adding(bond(2));
        let mut changed = bond(1);
        changed.ltk = [77; 16];
        let next = table.adding(changed);
        assert_eq!(next.len(), 2);
        assert_eq!(next.entries().next().unwrap().address, [1; 6]);
        let bytes = next.encode();
        for n in 0..bytes.len() {
            assert!(BondTable::decode(&bytes[..n]).is_none());
        }
        let mut bad = bytes;
        bad[23] ^= 1;
        assert!(BondTable::decode(&bad).is_none());
        assert!(next.removing(2).is_none());
        assert_eq!(
            next.removing(0).unwrap().entries().next().unwrap().address,
            [2; 6]
        );
    }
    #[test]
    fn public_list_excludes_keys_and_revocation_requires_the_same_generation_and_identity() {
        let mut secret = bond(1);
        secret.ltk = [0xa5; 16];
        secret.irk = Some([0x5a; 16]);
        let table = BondTable::default().adding(secret).adding(bond(2));
        let public = table.public_snapshot();
        assert_eq!(public.len(), 5 + 2 * 7);
        assert_eq!(public[4], 2);
        let decoded = ClientList::decode(&public).unwrap();
        assert_eq!(decoded.generation, table.generation);
        assert_eq!(decoded.entries.len(), 2);
        assert_eq!(decoded.entries[0].address, secret.address);
        for length in 0..public.len() {
            assert!(ClientList::decode(&public[..length]).is_none());
        }
        let mut bad = public.clone();
        bad[5] = 2;
        assert!(ClientList::decode(&bad).is_none());
        assert!(
            !public
                .windows(16)
                .any(|bytes| bytes == [0xa5; 16] || bytes == [0x5a; 16])
        );
        assert!(matches!(
            table.removing_identity(table.generation - 1, secret.address_kind, secret.address),
            Err(crate::Status::Conflict)
        ));
        assert!(matches!(
            table.removing_identity(table.generation, secret.address_kind ^ 1, secret.address),
            Err(crate::Status::Invalid)
        ));
        let next = table
            .removing_identity(table.generation, secret.address_kind, secret.address)
            .unwrap();
        assert_eq!(table.len(), 2);
        assert_eq!(next.len(), 1);
        assert_eq!(next.entries().next().unwrap().address, [2; 6]);
        assert_eq!(BondTable::decode(&next.encode()).unwrap().len(), 1);
    }
}
