//! Original responses retained without inventing units or editable parameters.
use super::codec::{MAX_RESPONSE, Query};

#[derive(Clone, Copy)]
pub struct Response {
    bytes: [u8; MAX_RESPONSE],
    length: u8,
    pub received: u32,
    pub valid: bool,
}
impl Response {
    const EMPTY: Self = Self {
        bytes: [0; MAX_RESPONSE],
        length: 0,
        received: 0,
        valid: false,
    };
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.length as usize]
    }
}
pub struct OriginalResponses {
    frames: [Response; 30],
}
impl Default for OriginalResponses {
    fn default() -> Self {
        Self {
            frames: [Response::EMPTY; 30],
        }
    }
}
impl OriginalResponses {
    pub fn get(&self, query: Query) -> Option<&Response> {
        let r = &self.frames[query.id()];
        r.valid.then_some(r)
    }
    pub fn record(&mut self, query: Query, bytes: &[u8], now: u32) {
        debug_assert!(bytes.len() <= MAX_RESPONSE);
        let r = &mut self.frames[query.id()];
        r.bytes.fill(0);
        r.bytes[..bytes.len()].copy_from_slice(bytes);
        r.length = bytes.len() as u8;
        r.received = now;
        r.valid = true;
    }
}
