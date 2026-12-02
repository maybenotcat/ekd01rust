//! Bounded, transport-independent protocol shared by firmware and mobile clients.
#![no_std]
extern crate alloc;
pub mod replay;
pub mod update;

/// Stable display preference IDs. Motor configuration has a separate namespace.
pub mod setting {
    pub const THEME: u16 = 1;
    pub const BRIGHTNESS: u16 = 2;
    pub const IMPERIAL: u16 = 3;
    pub const ASSIST_LEVELS: u16 = 4;
    pub const AUTO_OFF_MINUTES: u16 = 5;
    pub const BLUETOOTH: u16 = 6;
    pub const LANGUAGE: u16 = 7;
    pub const FLIP_SCREEN: u16 = 8;
    pub const BATTERY_SOURCE: u16 = 9;
    pub const MOTOR_PROTOCOL: u16 = 10;
    pub const POWER_MODE: u16 = 11;
    pub const SERVICE_INTERVAL_KM: u16 = 12;
    pub const BBS_RANGE_MODE: u16 = 13;
    pub const ALL: [u16; 13] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13];
}
pub mod bonds;

pub const VERSION: u8 = 2;
pub const HEADER_BYTES: usize = 12;
pub const MAX_PAYLOAD: usize = 2048;
pub const MAX_FRAME: usize = HEADER_BYTES + MAX_PAYLOAD;
pub const FRAGMENT_HEADER: usize = 6;
pub const SERVICE_UUID: &str = "7b8d0010-6f53-4ea1-9b66-734b1dd1e001";
pub const REQUEST_UUID: &str = "7b8d0011-6f53-4ea1-9b66-734b1dd1e001";
pub const RESPONSE_UUID: &str = "7b8d0012-6f53-4ea1-9b66-734b1dd1e001";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Request = 0,
    Response = 1,
    Event = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Truncated,
    Magic,
    Version,
    Kind,
    Size,
    Offset,
    Stream,
    Conflict,
}

/// Operations retain distinct payloads for each motor backend and update target.
pub mod opcode {
    pub const IDENTITY: u16 = 1;
    pub const TELEMETRY: u16 = 2;
    pub const SETTINGS_READ: u16 = 3;
    pub const SETTINGS_WRITE: u16 = 4;
    pub const CONTROLS: u16 = 5;
    pub const BATTERY: u16 = 6;
    pub const DIAGNOSTICS: u16 = 7;
    pub const MOTOR_READ: u16 = 8;
    pub const MOTOR_WRITE: u16 = 9;
    pub const ACTION: u16 = 10;
    pub const BONDS: u16 = 11;
    pub const UPDATE_CAPABILITIES: u16 = 0x100;
    pub const UPDATE_BEGIN: u16 = 0x101;
    pub const UPDATE_CHUNK: u16 = 0x102;
    pub const UPDATE_STATUS: u16 = 0x103;
    pub const UPDATE_FINISH: u16 = 0x104;
    pub const UPDATE_ACTIVATE: u16 = 0x105;
    pub const UPDATE_CANCEL: u16 = 0x106;
}

pub mod action {
    pub const RESET_TRIP: u8 = 0;
    pub const RESET_SERVICE: u8 = 1;
    pub const CLEAR_ERROR_HISTORY: u8 = 2;
    pub const RESET_DISPLAY_SETTINGS: u8 = 3;
    pub const SET_CLOCK: u8 = 4;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Status {
    Ok = 0,
    Unsupported = 1,
    Invalid = 2,
    Busy = 3,
    Conflict = 4,
    Offline = 5,
    Timeout = 6,
    Storage = 7,
    Integrity = 8,
    Unauthorized = 9,
    Pending = 10,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum UpdateTarget {
    DisplayApplication = 0,
    Motor = 1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame<'a> {
    pub kind: Kind,
    pub request: u32,
    pub opcode: u16,
    pub payload: &'a [u8],
}
impl<'a> Frame<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() < HEADER_BYTES {
            return Err(Error::Truncated);
        }
        if &bytes[..2] != b"EK" {
            return Err(Error::Magic);
        }
        if bytes[2] != VERSION {
            return Err(Error::Version);
        }
        let kind = match bytes[3] {
            0 => Kind::Request,
            1 => Kind::Response,
            2 => Kind::Event,
            _ => return Err(Error::Kind),
        };
        let length = u16::from_le_bytes([bytes[10], bytes[11]]) as usize;
        if length > MAX_PAYLOAD || bytes.len() != HEADER_BYTES + length {
            return Err(Error::Size);
        }
        Ok(Self {
            kind,
            request: u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            opcode: u16::from_le_bytes([bytes[8], bytes[9]]),
            payload: &bytes[HEADER_BYTES..],
        })
    }
    pub fn encode(&self, out: &mut [u8]) -> Result<usize, Error> {
        let length = HEADER_BYTES + self.payload.len();
        if self.payload.len() > MAX_PAYLOAD || out.len() < length {
            return Err(Error::Size);
        }
        out[..2].copy_from_slice(b"EK");
        out[2] = VERSION;
        out[3] = self.kind as u8;
        out[4..8].copy_from_slice(&self.request.to_le_bytes());
        out[8..10].copy_from_slice(&self.opcode.to_le_bytes());
        out[10..12].copy_from_slice(&(self.payload.len() as u16).to_le_bytes());
        out[12..length].copy_from_slice(self.payload);
        Ok(length)
    }
}

/// Reassembly belongs to one authenticated connection and is cleared on disconnect.
pub struct Reassembler {
    bytes: [u8; MAX_FRAME],
    stream: Option<u16>,
    total: usize,
    received: usize,
}
impl Default for Reassembler {
    fn default() -> Self {
        Self {
            bytes: [0; MAX_FRAME],
            stream: None,
            total: 0,
            received: 0,
        }
    }
}
impl Reassembler {
    pub fn reset(&mut self) {
        self.bytes.fill(0);
        self.stream = None;
        self.total = 0;
        self.received = 0;
    }
    pub fn push(&mut self, packet: &[u8]) -> Result<Option<&[u8]>, Error> {
        if packet.len() <= FRAGMENT_HEADER {
            return Err(Error::Truncated);
        }
        let stream = u16::from_le_bytes([packet[0], packet[1]]);
        let offset = u16::from_le_bytes([packet[2], packet[3]]) as usize;
        let total = u16::from_le_bytes([packet[4], packet[5]]) as usize;
        let data = &packet[6..];
        if !(HEADER_BYTES..=MAX_FRAME).contains(&total)
            || offset > total
            || data.len() > total - offset
        {
            return Err(Error::Size);
        }
        if self.stream.is_none() || (self.received == self.total && self.stream != Some(stream)) {
            if offset != 0 {
                return Err(Error::Offset);
            }
            self.stream = Some(stream);
            self.total = total;
            self.received = 0;
        }
        if self.stream != Some(stream) || self.total != total {
            return Err(Error::Stream);
        }
        let end = offset + data.len();
        if offset < self.received {
            if end > self.received || self.bytes[offset..end] != *data {
                return Err(Error::Conflict);
            }
        } else {
            if offset != self.received {
                return Err(Error::Offset);
            }
            self.bytes[offset..end].copy_from_slice(data);
            self.received = end;
        }
        Ok((self.received == self.total).then_some(&self.bytes[..self.total]))
    }
}

pub fn fragment<'a>(
    frame: &[u8],
    stream: u16,
    offset: usize,
    out: &'a mut [u8],
) -> Result<&'a [u8], Error> {
    if !(HEADER_BYTES..=MAX_FRAME).contains(&frame.len())
        || offset >= frame.len()
        || out.len() <= FRAGMENT_HEADER
    {
        return Err(Error::Size);
    }
    let count = (out.len() - FRAGMENT_HEADER).min(frame.len() - offset);
    out[..2].copy_from_slice(&stream.to_le_bytes());
    out[2..4].copy_from_slice(&(offset as u16).to_le_bytes());
    out[4..6].copy_from_slice(&(frame.len() as u16).to_le_bytes());
    out[6..6 + count].copy_from_slice(&frame[offset..offset + count]);
    Ok(&out[..6 + count])
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOLDEN: &[u8] = &[
        0x45, 0x4b, 2, 0, 0x78, 0x56, 0x34, 0x12, 4, 0, 3, 0, 1, 2, 3,
    ];
    #[test]
    fn wire_fixture_and_invalid_headers() {
        let frame = Frame {
            kind: Kind::Request,
            request: 0x12345678,
            opcode: 4,
            payload: &[1, 2, 3],
        };
        let mut out = [0; 15];
        assert_eq!(frame.encode(&mut out), Ok(15));
        assert_eq!(&out, GOLDEN);
        assert_eq!(Frame::decode(GOLDEN), Ok(frame));
        for n in 0..15 {
            assert!(Frame::decode(&GOLDEN[..n]).is_err());
        }
        for (index, value) in [(0, 0), (2, 1), (3, 3), (10, 4)] {
            let mut bad = out;
            bad[index] = value;
            assert!(Frame::decode(&bad).is_err());
        }
    }
    #[test]
    fn mtu20_duplicate_and_next_stream() {
        let mut r = Reassembler::default();
        let mut packet = [0; 20];
        let first = fragment(GOLDEN, 1, 0, &mut packet).unwrap();
        assert_eq!(r.push(first), Ok(None));
        assert_eq!(r.push(first), Ok(None));
        let last = fragment(GOLDEN, 1, 14, &mut packet).unwrap();
        assert_eq!(r.push(last), Ok(Some(GOLDEN)));
        assert_eq!(r.push(last), Ok(Some(GOLDEN)));
        assert_eq!(
            r.push(fragment(GOLDEN, 2, 0, &mut packet).unwrap()),
            Ok(None)
        );
        r.reset();
        assert_eq!(
            r.push(fragment(GOLDEN, 2, 14, &mut packet).unwrap()),
            Err(Error::Offset)
        );
    }
    #[test]
    fn gaps_overlaps_and_cross_session_fragments_are_rejected() {
        let mut r = Reassembler::default();
        let mut packet = [0; 13];
        r.push(fragment(GOLDEN, 1, 0, &mut packet).unwrap())
            .unwrap();
        assert_eq!(
            r.push(fragment(GOLDEN, 2, 7, &mut packet).unwrap()),
            Err(Error::Stream)
        );
        assert_eq!(
            r.push(fragment(GOLDEN, 1, 8, &mut packet).unwrap()),
            Err(Error::Offset)
        );
        let mut bad = [0; 13];
        fragment(GOLDEN, 1, 0, &mut bad).unwrap();
        bad[6] ^= 1;
        assert_eq!(r.push(&bad), Err(Error::Conflict));
    }

    #[test]
    fn maximum_frames_support_mandatory_and_negotiated_att_payloads() {
        let frame = [0x5a; MAX_FRAME];
        for size in [20, 244] {
            let mut receiver = Reassembler::default();
            let mut packet = [0; 244];
            let mut offset = 0;
            while offset < frame.len() {
                let part = fragment(&frame, u16::MAX, offset, &mut packet[..size]).unwrap();
                let received = receiver.push(part).unwrap();
                offset += part.len() - FRAGMENT_HEADER;
                assert_eq!(received, (offset == frame.len()).then_some(&frame[..]));
            }
        }
    }
}
