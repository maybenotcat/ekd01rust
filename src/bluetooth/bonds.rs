//! Alternating verified bond records share the application's littlefs mount.
use crate::storage::SettingsStore;
use alloc::{rc::Rc, vec::Vec};
use core::cell::RefCell;
use ekd01_app_protocol::bonds::{Bond, BondTable};
use littlefs_rust::Error;
use trouble_host::prelude::{
    Address, BondInformation, Identity, IdentityResolvingKey, LongTermKey, SecurityLevel,
};

pub struct BondJournal {
    store: SettingsStore,
    table: BondTable,
}

/// One in-memory bond table shared by the application and BLE task.
/// No RefCell borrow may be held across an await.
pub type BondOwner = Rc<RefCell<BondRepository>>;
pub struct BondRepository {
    store: SettingsStore,
    journal: Option<BondJournal>,
}
impl BondRepository {
    pub(super) fn shared_store(&self) -> SettingsStore {
        self.store.clone()
    }
    pub fn new(store: SettingsStore) -> Self {
        Self {
            store,
            journal: None,
        }
    }
    fn loaded(&mut self) -> Result<&mut BondJournal, Error> {
        if self.journal.is_none() {
            self.journal = Some(BondJournal::load(self.store.clone())?);
        }
        Ok(self.journal.as_mut().unwrap())
    }
    pub fn bonds(&mut self) -> Result<Vec<BondInformation>, Error> {
        Ok(self.loaded()?.bonds().collect())
    }
    pub fn contains(&mut self, identity: &Identity) -> bool {
        self.loaded()
            .is_ok_and(|journal| journal.contains(identity))
    }
    pub fn save(&mut self, information: &BondInformation) -> Result<(), Error> {
        self.loaded()?.save(information)
    }
    /// Only identity addresses and generation are exported. Never LTK or IRK.
    pub fn public_snapshot(&mut self) -> Result<Vec<u8>, Error> {
        Ok(self.loaded()?.table.public_snapshot())
    }
    pub fn generation(&mut self) -> Result<u32, Error> {
        Ok(self.loaded()?.table.generation)
    }
    pub fn revoke(
        &mut self,
        generation: u32,
        kind: u8,
        address: [u8; 6],
    ) -> Result<(), ekd01_app_protocol::Status> {
        use ekd01_app_protocol::Status;
        let journal = self.loaded().map_err(|_| Status::Storage)?;
        let next = journal.table.removing_identity(generation, kind, address)?;
        journal.commit(next).map_err(|error| {
            use core::fmt::Write;
            let _ = writeln!(crate::soc::DebugUart, "[BLE] CLIENT_REVOKE_STORAGE_FAILED: {error:?}");
            Status::Storage
        })
    }
}
impl BondJournal {
    pub fn load(mut store: SettingsStore) -> Result<Self, Error> {
        let mut table: Option<BondTable> = None;
        let mut found = false;
        for path in ["/ble-bonds-a", "/ble-bonds-b"] {
            match store.read(path) {
                Ok(bytes) => {
                    found = true;
                    if let Some(candidate) = BondTable::decode(&bytes) {
                        if table.as_ref().is_none_or(|old| candidate.newer_than(old)) {
                            table = Some(candidate);
                        }
                    }
                }
                Err(Error::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        if found && table.is_none() {
            return Err(Error::Corrupt);
        }
        Ok(Self {
            store,
            table: table.unwrap_or_default(),
        })
    }
    pub fn bonds(&self) -> impl Iterator<Item = BondInformation> + '_ {
        self.table.entries().map(to_host)
    }
    pub fn contains(&self, identity: &Identity) -> bool {
        self.bonds().any(|b| b.identity.match_identity(identity))
    }
    pub fn save(&mut self, information: &BondInformation) -> Result<(), Error> {
        if !information.is_bonded || !information.security_level.authenticated() {
            return Err(Error::Corrupt);
        }
        let bond = Bond {
            address_kind: information.identity.addr.kind.into_inner() & 1,
            address: information.identity.addr.addr.into_inner(),
            ltk: information.ltk.to_le_bytes(),
            irk: information.identity.irk.map(|key| key.to_le_bytes()),
        };
        self.commit(self.table.adding(bond))
    }
    fn commit(&mut self, next: BondTable) -> Result<(), Error> {
        let path = if next.generation & 1 == 0 {
            "/ble-bonds-a"
        } else {
            "/ble-bonds-b"
        };
        self.store.write_verified(path, &next.encode())?;
        self.table = next;
        Ok(())
    }
}
fn to_host(bond: &Bond) -> BondInformation {
    let address = if bond.address_kind == 0 {
        Address::new(
            bt_hci::param::AddrKind::PUBLIC,
            bt_hci::param::BdAddr::new(bond.address),
        )
    } else {
        Address::random(bond.address)
    };
    BondInformation::new(
        Identity {
            addr: address,
            irk: bond.irk.and_then(IdentityResolvingKey::from_le_bytes),
        },
        LongTermKey::from_le_bytes(bond.ltk),
        SecurityLevel::EncryptedAuthenticated,
        true,
    )
}
