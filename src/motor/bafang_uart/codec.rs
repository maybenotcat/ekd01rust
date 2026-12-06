//! Original EKD01 BF V32 command descriptors and bounded response codecs.
use super::super::uart_support::SampleMean;

pub const MAX_RESPONSE: usize = 42;
const ASSIST_3: &[u8] = &[0, 12, 2, 3];
const ASSIST_5: &[u8] = &[0, 11, 13, 21, 23, 3];
const ASSIST_9: &[u8] = &[0, 1, 11, 12, 13, 2, 21, 22, 23, 3];
fn assist_table(levels: u8) -> &'static [u8] {
    match levels {
        3 => ASSIST_3,
        9 => ASSIST_9,
        _ => ASSIST_5,
    }
}
pub fn assist(levels: u8, level: u8, walk: bool) -> [u8; 4] {
    let table = assist_table(levels);
    let value = if walk {
        6
    } else {
        table[(level as usize).min(table.len() - 1)]
    };
    [0x16, 0x0b, value, 0x21 + value]
}
pub fn lights(on: bool) -> [u8; 3] {
    [0x16, 0x1a, 0xf0 | on as u8]
}
/// 10193F30: the word is a wheel-RPM threshold, not integer km/h.
pub fn speed_limit(wheel: u16, speed: u8) -> [u8; 5] {
    let word = ((speed as f32 * 10.0) / (wheel as f32 * 7.979645 * 0.0006)) as u16;
    let [hi, lo] = word.to_be_bytes();
    [0x16, 0x1f, hi, lo, 0x35u8.wrapping_add(hi).wrapping_add(lo)]
}

/// Physical semantics of these original setters are deliberately not guessed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ByteSetting {
    Value0c = 0x0c,
    Value0d = 0x0d,
    Value1c = 0x1c,
}
impl ByteSetting {
    pub fn encode(self, value: u8) -> ([u8; 4], usize) {
        let opcode = self as u8;
        (
            [
                0x16,
                opcode,
                value,
                0x16u8.wrapping_add(opcode).wrapping_add(value),
            ],
            if self == Self::Value1c { 3 } else { 4 },
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Query {
    AlternateSpeed = 0,
    Range = 4,
    Error = 5,
    Motion = 6,
    Assist = 7,
    LightState = 8,
    Settings = 9,
    SettingsAck = 10,
    Current = 11,
    WheelRate = 12,
    Word28 = 13,
    Battery = 14,
    Range30 = 15,
    Block60 = 16,
    Block61 = 17,
    Block62 = 18,
    Block63 = 19,
    Block64 = 20,
    Block65 = 21,
    Block66 = 22,
    Block67 = 23,
    State90 = 24,
    State06 = 25,
    Word21 = 27,
}
impl Query {
    /// Present in both stock CRR10E dispatch tables (24CF).
    pub const fn supported_by_stock(self) -> bool {
        !matches!(
            self,
            Self::AlternateSpeed
                | Self::LightState
                | Self::Settings
                | Self::SettingsAck
                | Self::Word28
                | Self::Range30
        )
    }
    pub const ALL: [Self; 24] = [
        Self::AlternateSpeed,
        Self::Range,
        Self::Error,
        Self::Motion,
        Self::Assist,
        Self::LightState,
        Self::Settings,
        Self::SettingsAck,
        Self::Current,
        Self::WheelRate,
        Self::Word28,
        Self::Battery,
        Self::Range30,
        Self::Block60,
        Self::Block61,
        Self::Block62,
        Self::Block63,
        Self::Block64,
        Self::Block65,
        Self::Block66,
        Self::Block67,
        Self::State90,
        Self::State06,
        Self::Word21,
    ];
    pub const fn id(self) -> usize {
        self as usize
    }
    pub const fn request(self) -> &'static [u8] {
        match self {
            Self::AlternateSpeed => &[0x11, 0x29, 0x3a],
            Self::Range => &[0x11, 0x22, 0x33],
            Self::Error => &[0x11, 0x08],
            Self::Motion => &[0x11, 0x31],
            Self::Assist => &[0x11, 0x0b],
            Self::LightState => &[0x11, 0x1b],
            Self::Settings => &[0x11, 0x23, 0x34],
            Self::SettingsAck => &[0x16, 0x23, 0x39],
            Self::Current => &[0x11, 0x0a, 0x1b],
            Self::WheelRate => &[0x11, 0x20],
            Self::Word28 => &[0x11, 0x28, 0x39],
            Self::Battery => &[0x11, 0x11],
            Self::Range30 => &[0x11, 0x30, 0x41],
            Self::Block60 => &[0x11, 0x60, 0x71],
            Self::Block61 => &[0x11, 0x61, 0x72],
            Self::Block62 => &[0x11, 0x62, 0x73],
            Self::Block63 => &[0x11, 0x63, 0x74],
            Self::Block64 => &[0x11, 0x64, 0x75],
            Self::Block65 => &[0x11, 0x65, 0x76],
            Self::Block66 => &[0x11, 0x66, 0x77],
            Self::Block67 => &[0x11, 0x67, 0x78],
            Self::State90 => &[0x11, 0x90, 0xa1],
            Self::State06 => &[0x11, 0x06, 0x17],
            Self::Word21 => &[0x11, 0x21, 0x32],
        }
    }
    /// Zero denotes a counted response. V32's LightState table says 2, but its
    /// handler at 100881E2 requires 3; wait for all validated bytes, never invent one.
    pub const fn response_length(self) -> usize {
        match self {
            Self::Error | Self::Assist => 1,
            Self::Motion | Self::SettingsAck | Self::Current | Self::Battery | Self::State06 => 2,
            Self::Settings => 11,
            Self::Block60 => 27,
            Self::Block61
            | Self::Block62
            | Self::Block63
            | Self::Block64
            | Self::Block65
            | Self::Block66
            | Self::Block67 => 0,
            _ => 3,
        }
    }
    pub const fn timeout_ticks(self) -> u32 {
        match self {
            Self::Range | Self::Settings | Self::Current | Self::WheelRate => 26,
            Self::Block60
            | Self::Block61
            | Self::Block62
            | Self::Block63
            | Self::Block64
            | Self::Block65
            | Self::Block66
            | Self::Block67 => 45,
            _ => 13,
        }
    }
    pub fn expected_length(self, first: u8) -> Option<usize> {
        let fixed = self.response_length();
        if fixed != 0 {
            return Some(fixed);
        }
        let maximum = if matches!(self, Self::Block62 | Self::Block65) {
            40
        } else {
            20
        };
        if (first == 0 && self != Self::Block61) || first > maximum {
            return None;
        }
        Some(if self == Self::Block61 {
            first as usize * 2 + 2
        } else {
            first as usize + 2
        })
    }
    pub fn decode(self, data: &[u8], wheel: u16) -> Option<Reply> {
        self.decode_with_levels(data, wheel, 5)
    }
    pub fn decode_with_levels(self, data: &[u8], wheel: u16, levels: u8) -> Option<Reply> {
        if data.is_empty() || data.len() != self.expected_length(data[0])? {
            return None;
        }
        let be = || u16::from_be_bytes([data[0], data[1]]);
        match self {
            Self::Current if data[0] == data[1] => Some(Reply::Current(data[0] as i16 * 50)),
            Self::Battery if data[0] == data[1] && data[0] <= 100 => Some(Reply::Battery(data[0])),
            Self::Motion if data[0] == data[1] => Some(Reply::State(self, data[0])),
            Self::Current | Self::Battery | Self::Motion => None,
            Self::WheelRate => {
                if data[0].wrapping_add(data[1]).wrapping_add(0x20) != data[2] {
                    return None;
                }
                let deci = (wheel as f32 * 7.979645 * be() as f32 * 0.0006) as u16;
                Some(Reply::Speed(deci.saturating_mul(10)))
            }
            Self::AlternateSpeed => Some(Reply::Speed(be().saturating_mul(10))),
            Self::Error => {
                const MAP: [u8; 49] = [
                    0, 1, 0, 3, 4, 5, 6, 7, 8, 9, 0, 0, 0, 0, 0, 0, 16, 17, 18, 19, 20, 0, 0, 0, 0,
                    0, 0, 0, 0, 0, 0, 0, 0, 33, 34, 35, 36, 37, 38, 0, 0, 0, 0, 0, 0, 0, 0, 0, 48,
                ];
                let raw = data[0];
                Some(Reply::Error(if matches!(raw, 1 | 3 | 6) {
                    0
                } else {
                    *MAP.get(raw as usize)?
                }))
            }
            Self::Range | Self::Range30 | Self::Word28 | Self::Word21 => {
                Some(Reply::Word(self, be()))
            }
            Self::Assist => {
                let wire = data[0];
                let level = if matches!(wire, 6 | 10) {
                    wire
                } else {
                    assist_table(levels)
                        .iter()
                        .position(|x| *x == wire)
                        .unwrap_or(0) as u8
                };
                Some(Reply::Assist { level, wire })
            }
            Self::LightState => {
                if data[0].wrapping_add(data[1]).wrapping_add(0x1b) != data[2] {
                    return None;
                }
                Some(Reply::State(self, data[1]))
            }
            Self::SettingsAck => Some(Reply::SettingsAck(data[0] == 0x23)),
            Self::State90 => {
                if data[0] as u16 + data[1] as u16 != data[2] as u16 {
                    return None;
                }
                Some(Reply::State(self, data[1]))
            }
            Self::State06 => Some(Reply::State(self, data[0])),
            Self::Block61 => {
                if data[..data.len() - 1]
                    .iter()
                    .fold(0u8, |s, b| s.wrapping_add(*b))
                    != data[data.len() - 1]
                {
                    return None;
                }
                Some(Reply::Block(self, Block::new(&data[1..data.len() - 1])))
            }
            Self::Settings | Self::Block60 => {
                Some(Reply::Block(self, Block::new(&data[..data.len() - 1])))
            }
            _ => Some(Reply::Block(self, Block::new(&data[1..data.len() - 1]))),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    bytes: [u8; 40],
    length: u8,
}
impl Default for Block {
    fn default() -> Self {
        Self {
            bytes: [0; 40],
            length: 0,
        }
    }
}
impl Block {
    fn new(data: &[u8]) -> Self {
        let mut out = Self::default();
        out.bytes[..data.len()].copy_from_slice(data);
        out.length = data.len() as u8;
        out
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.length as usize]
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    Speed(u16),
    Current(i16),
    Battery(u8),
    Error(u8),
    Word(Query, u16),
    State(Query, u8),
    Assist { level: u8, wire: u8 },
    SettingsAck(bool),
    Block(Query, Block),
}
#[derive(Default)]
pub struct SpeedDecoder {
    mean: SampleMean<4>,
}
impl SpeedDecoder {
    pub fn update(&mut self, centi_kmh: u16) -> u16 {
        self.mean.update(centi_kmh / 10).saturating_mul(10)
    }
}
/// One descriptor owns a bounded fragmented response until completion/timeout.
pub struct Pending {
    pub query: Query,
    bytes: [u8; MAX_RESPONSE],
    length: usize,
    invalid: bool,
    pub sent: u32,
    pub attempts: u8,
}
impl Pending {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.length]
    }
    pub fn distance_speed(&self, wheel: u16) -> Option<u16> {
        if self.length < 2 {
            return None;
        }
        let word = u16::from_be_bytes([self.bytes[0], self.bytes[1]]);
        match self.query {
            Query::WheelRate => Some((wheel as f32 * 7.979645 * word as f32 * 0.006) as u16),
            Query::AlternateSpeed => Some(word.saturating_mul(10)),
            _ => None,
        }
    }
    pub fn new(query: Query, now: u32) -> Self {
        Self {
            query,
            bytes: [0; MAX_RESPONSE],
            length: 0,
            invalid: false,
            sent: now,
            attempts: 1,
        }
    }
    pub fn push(&mut self, byte: u8) -> bool {
        if self.length >= MAX_RESPONSE {
            self.invalid = true;
            return true;
        }
        self.bytes[self.length] = byte;
        self.length += 1;
        let Some(expected) = self.query.expected_length(self.bytes[0]) else {
            self.invalid = true;
            return true;
        };
        self.length == expected
    }
    pub fn reply(&self, wheel: u16) -> Option<Reply> {
        self.reply_with_levels(wheel, 5)
    }
    pub fn reply_with_levels(&self, wheel: u16, levels: u8) -> Option<Reply> {
        if self.invalid {
            return None;
        }
        self.query
            .decode_with_levels(&self.bytes[..self.length], wheel, levels)
    }
    pub fn retry(&mut self, now: u32) {
        self.length = 0;
        self.invalid = false;
        self.sent = now;
        self.attempts += 1;
    }
}
