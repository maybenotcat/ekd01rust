//! bbs-fw wire protocol, independent of the stock EKD01 descriptor table.
use super::settings::Configuration;
pub const MAX_PACKET: usize = 160;
pub fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Firmware {
    pub major: u8,
    pub minor: u8,
    pub patch: u8,
    pub config_version: u8,
    pub controller: u8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Query {
    Version,
    Config,
    LogEnabled,
    Current,
    Charge,
    Speed,
    Error,
    Voltage,
    Range,
    Moving,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Read(Query),
    WriteConfig(Configuration),
    ResetConfig,
    Calibrate(u16),
    Log(bool),
    Assist { levels: u8, level: u8, walk: bool },
    Lights(bool),
    Mode(bool),
}
pub struct Packet {
    bytes: [u8; MAX_PACKET],
    length: usize,
}
impl Packet {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.length]
    }
    fn from(bytes: &[u8]) -> Self {
        let mut p = Self {
            bytes: [0; MAX_PACKET],
            length: bytes.len(),
        };
        p.bytes[..bytes.len()].copy_from_slice(bytes);
        p
    }
}
impl Command {
    pub fn packet(self) -> Packet {
        match self {
            Self::Read(q) => Packet::from(match q {
                Query::Version => &[1, 1, 2],
                Query::Config => &[1, 3, 4],
                Query::LogEnabled => &[1, 2, 3],
                Query::Current => &[0x11, 0x0a],
                Query::Charge => &[0x11, 0x11],
                Query::Speed => &[0x11, 0x20],
                Query::Error => &[0x11, 8],
                Query::Voltage => &[0x11, 0x24, 0x35],
                Query::Range => &[0x11, 0x22, 0x33],
                Query::Moving => &[0x11, 0x31],
            }),
            Self::WriteConfig(config) => {
                let mut packet =
                    Packet::from(&[2, 0xf1, config.version, config.bytes().len() as u8]);
                let length = config.bytes().len();
                packet.bytes[4..4 + length].copy_from_slice(config.bytes());
                packet.bytes[4 + length] = sum(&packet.bytes[..4 + length]);
                packet.length = length + 5;
                packet
            }
            Self::ResetConfig => Packet::from(&[2, 0xf2, 0xf4]),
            Self::Calibrate(value) => {
                let [hi, lo] = value.to_be_bytes();
                Packet::from(&[2, 0xf3, hi, lo, 0xf5u8.wrapping_add(hi).wrapping_add(lo)])
            }
            Self::Log(enabled) => {
                Packet::from(&[2, 0xf0, enabled as u8, 0xf2u8.wrapping_add(enabled as u8)])
            }
            Self::Lights(on) => Packet::from(&[0x16, 0x1a, 0xf0 | on as u8]),
            Self::Mode(sport) => {
                let value = if sport { 4 } else { 2 };
                Packet::from(&[0x16, 0x0c, value, 0x22 + value])
            }
            Self::Assist {
                levels,
                level,
                walk,
            } => {
                let table: &[u8] = match levels {
                    3 => &[0, 12, 2, 3],
                    9 => &[0, 1, 11, 12, 13, 2, 21, 22, 23, 3],
                    _ => &[0, 11, 13, 21, 23, 3],
                };
                let value = if walk {
                    6
                } else {
                    table[(level as usize).min(table.len() - 1)]
                };
                Packet::from(&[0x16, 0x0b, value, 0x21 + value])
            }
        }
    }
    pub fn expects_reply(self) -> bool {
        !matches!(self, Self::Assist { .. } | Self::Lights(_) | Self::Mode(_))
    }
    pub fn timeout(self) -> u32 {
        if matches!(
            self,
            Self::Read(Query::Config)
                | Self::WriteConfig(_)
                | Self::ResetConfig
                | Self::Calibrate(_)
        ) {
            512
        } else {
            64
        }
    }
    pub fn retryable(self) -> bool {
        matches!(self, Self::Read(_))
    }
    fn expected(self, bytes: &[u8]) -> Result<Option<usize>, ()> {
        if bytes.is_empty() {
            return Ok(None);
        }
        match self {
            Self::Read(Query::Version) => {
                if bytes[0] != 1 || bytes.get(1).is_some_and(|b| *b != 1) {
                    return Err(());
                }
                if bytes.len() < 4 {
                    return Ok(None);
                }
                Ok(Some(if bytes[2] > 1 || bytes[3] > 0 { 8 } else { 7 }))
            }
            Self::Read(Query::Config) => {
                if bytes[0] != 1 || bytes.get(1).is_some_and(|b| *b != 3) {
                    return Err(());
                }
                if bytes.len() < 4 {
                    return Ok(None);
                }
                if bytes[3] as usize > 154 {
                    return Err(());
                }
                // Retain unknown schema replies as an error, never as v5 bytes.
                Ok(Some(bytes[3] as usize + 5))
            }
            Self::Read(Query::LogEnabled)
            | Self::Log(_)
            | Self::ResetConfig
            | Self::WriteConfig(_) => Ok(Some(4)),
            Self::Calibrate(_) => Ok(Some(5)),
            Self::Read(Query::Error) => Ok(Some(1)),
            Self::Read(Query::Current | Query::Charge | Query::Moving) => Ok(Some(2)),
            Self::Read(Query::Speed | Query::Voltage | Query::Range) => Ok(Some(3)),
            _ => Err(()),
        }
    }
    pub fn decode(self, b: &[u8]) -> Option<Reply> {
        if b.len() != self.expected(b).ok()?? {
            return None;
        }
        let checksum = || sum(&b[..b.len() - 1]) == b[b.len() - 1];
        match self {
            Self::Read(Query::Version) if checksum() => Some(Reply::Firmware(Firmware {
                major: b[2],
                minor: b[3],
                patch: b[4],
                config_version: b[5],
                controller: if b.len() == 8 { b[6] } else { 0 },
            })),
            Self::Read(Query::Config) if checksum() => Some(Reply::Configuration(
                Configuration::decode(b[2], &b[4..b.len() - 1])?,
            )),
            Self::Read(Query::LogEnabled) if b[..2] == [1, 2] && b[2] <= 1 && checksum() => {
                Some(Reply::LogEnabled(b[2] != 0))
            }
            Self::Log(_) if b[..2] == [2, 0xf0] && b[2] <= 1 && checksum() => {
                Some(Reply::LogEnabled(b[2] != 0))
            }
            Self::WriteConfig(_) if b[..2] == [2, 0xf1] && b[2] <= 1 && checksum() => {
                Some(Reply::Saved(b[2] != 0))
            }
            Self::ResetConfig if b[..2] == [2, 0xf2] && b[2] <= 1 && checksum() => {
                Some(Reply::Reset(b[2] != 0))
            }
            Self::Calibrate(value)
                if b[..2] == [2, 0xf3]
                    && u16::from_be_bytes([b[2], b[3]]) == value
                    && checksum() =>
            {
                Some(Reply::Calibrated(value))
            }
            Self::Read(Query::Current) if b[0] == b[1] => Some(Reply::Current(b[0] as i16 * 50)),
            Self::Read(Query::Charge) if b[0] == b[1] && b[0] <= 100 => Some(Reply::Charge(b[0])),
            Self::Read(Query::Error) => Some(Reply::Error(b[0])),
            Self::Read(Query::Moving) if b[0] == b[1] && matches!(b[0], 0x30 | 0x31) => {
                Some(Reply::Moving(b[0] == 0x31))
            }
            Self::Read(Query::Speed) if sum(&b[..2]).wrapping_add(0x20) == b[2] => {
                Some(Reply::Speed(u16::from_be_bytes([b[0], b[1]])))
            }
            Self::Read(Query::Voltage) if checksum() => {
                Some(Reply::Voltage(u16::from_be_bytes([b[0], b[1]])))
            }
            Self::Read(Query::Range) if checksum() => {
                Some(Reply::Range(u16::from_be_bytes([b[0], b[1]])))
            }
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    Firmware(Firmware),
    Configuration(Configuration),
    LogEnabled(bool),
    Saved(bool),
    Reset(bool),
    Calibrated(u16),
    Current(i16),
    Charge(u8),
    Error(u8),
    Moving(bool),
    Speed(u16),
    Voltage(u16),
    Range(u16),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub code: u8,
    pub value: Option<i16>,
}
pub enum Received {
    Reply(Reply),
    Event(Event),
    Invalid,
}
pub struct Receiver {
    bytes: [u8; MAX_PACKET],
    length: usize,
}
impl Default for Receiver {
    fn default() -> Self {
        Self {
            bytes: [0; MAX_PACKET],
            length: 0,
        }
    }
}
impl Receiver {
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }
    pub fn is_event_frame(&self) -> bool {
        self.length != 0 && matches!(self.bytes[0], 0xed | 0xee)
    }
    pub fn reset(&mut self) {
        self.length = 0;
    }
    pub fn push(&mut self, byte: u8, command: Option<Command>) -> Option<Received> {
        if self.length == MAX_PACKET {
            self.reset();
            return Some(Received::Invalid);
        }
        self.bytes[self.length] = byte;
        self.length += 1;
        let bytes = &self.bytes[..self.length];
        let event = matches!(bytes[0], 0xed | 0xee);
        let expected = if event {
            Some(if bytes[0] == 0xed { 5 } else { 3 })
        } else if let Some(command) = command {
            match command.expected(bytes) {
                Ok(length) => length,
                Err(()) => {
                    self.reset();
                    return Some(Received::Invalid);
                }
            }
        } else {
            self.reset();
            return Some(Received::Invalid);
        };
        if expected.is_none_or(|size| size != self.length) {
            return None;
        }
        let received = if event {
            if sum(&bytes[..bytes.len() - 1]) != bytes[bytes.len() - 1] {
                Received::Invalid
            } else {
                Received::Event(Event {
                    code: bytes[1],
                    value: if bytes[0] == 0xed {
                        Some(i16::from_be_bytes([bytes[2], bytes[3]]))
                    } else {
                        None
                    },
                })
            }
        } else {
            command
                .unwrap()
                .decode(bytes)
                .map_or(Received::Invalid, Received::Reply)
        };
        self.reset();
        Some(received)
    }
}
