//! The activation boundary validates the complete request before persistence.
use crate::update::engine::Peer;
use alloc::vec::Vec;
use ekd01_app_protocol::Status;

pub trait Target {
    fn validate_activation(&mut self, peer: Peer, hash: &[u8; 32]) -> Result<(), Status>;
    fn commit_activation(&mut self, peer: Peer, hash: &[u8; 32]) -> Result<Vec<u8>, Status>;
}

pub fn activate(
    target: &mut impl Target,
    payload: &[u8],
    peer: Peer,
    save: impl FnOnce() -> bool,
) -> Result<Vec<u8>, Status> {
    if payload.len() != 33 || payload[0] != 0 {
        return Err(Status::Invalid);
    }
    let hash = payload[1..33].try_into().unwrap();
    target.validate_activation(peer, &hash)?;
    if !save() {
        return Err(Status::Storage);
    }
    // The target rechecks before writing its pending marker. No await or second
    // command owner is introduced between preparation and commit.
    target.commit_activation(peer, &hash)
}
