//! Stock CRR10E configuration. This schema is unrelated to BBS-FW.
pub const MAX_DATA: usize = u8::MAX as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Group {
    Identification = 0x50,
    General = 0x51,
    Basic = 0x52,
    Pas = 0x53,
    Throttle = 0x54,
    Vendor = 0x55,
}
impl Group {
    pub const fn length(self) -> usize {
        match self {
            Self::Identification => 0, // No fixed payload size.
            Self::General => 16,
            Self::Basic => 24,
            Self::Pas => 11,
            Self::Throttle => 6,
            Self::Vendor => 71,
        }
    }
    pub const fn writable(self) -> bool {
        matches!(self, Self::Basic | Self::Pas | Self::Throttle)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub group: Group,
    length: u8,
    bytes: [u8; MAX_DATA],
}
impl Block {
    pub fn from_bytes(group: Group, bytes: &[u8]) -> Option<Self> {
        let length = u8::try_from(bytes.len()).ok()?;
        if group != Group::Identification && bytes.len() != group.length() {
            return None;
        }
        let mut block = Self {
            group,
            length,
            bytes: [0; MAX_DATA],
        };
        block.bytes[..bytes.len()].copy_from_slice(bytes);
        Some(block)
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.length)]
    }
    pub fn get(&self, field: Field) -> Option<u8> {
        (field.group() == self.group && field.valid_index()).then(|| {
            let value = self.bytes[field.offset()];
            if field == Field::SensorPulses { value & 0x3f } else { value }
        })
    }
    pub fn set(&mut self, field: Field, value: u8, limits: impl Into<Limits>) -> bool {
        if field.group() != self.group || !field.valid_index() || !field.accepts(value, limits)
        {
            return false;
        }
        let slot = &mut self.bytes[field.offset()];
        *slot = if field == Field::SensorPulses { (*slot & 0xc0) | value } else { value };
        true
    }
    /// Validate only edited bytes, preserving unknown/out-of-range readback.
    pub fn valid_patch(&self, original: &Self, limits: impl Into<Limits>) -> bool {
        let limits = limits.into();
        self.group == original.group
            && self.group.writable()
            && (0..self.group.length()).all(|offset| {
                self.bytes[offset] == original.bytes[offset]
                    || Field::at(self.group, offset)
                        .is_some_and(|field| {
                            (field != Field::SensorPulses
                                || (self.bytes[offset] ^ original.bytes[offset]) & 0xc0 == 0)
                                && self.get(field).is_some_and(|value| field.accepts(value, limits))
                        })
            })
    }
    pub fn write_frame(&self, output: &mut [u8; MAX_DATA + 4]) -> Option<usize> {
        if !self.group.writable() {
            return None;
        }
        let length = self.group.length();
        output[0] = 0x16;
        output[1] = self.group as u8;
        output[2] = length as u8;
        output[3..3 + length].copy_from_slice(self.bytes());
        output[3 + length] = output[1..3 + length]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        Some(length + 4)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    LowVoltage,
    MaximumCurrent,
    LevelCurrent(u8),
    LevelSpeed(u8),
    Wheel,
    SensorPulses,
    PasSensor,
    PasLevel,
    PasSpeed,
    PasStartCurrent,
    SlowStart,
    StartPulses,
    WorkMode,
    StopDelay,
    CurrentDecay,
    StopDecay,
    KeepCurrent,
    ThrottleStartVoltage,
    ThrottleEndVoltage,
    ThrottleMode,
    ThrottleLevel,
    ThrottleSpeed,
    ThrottleStartCurrent,
}
impl Field {
    pub const fn valid_index(self) -> bool {
        match self {
            Self::LevelCurrent(level) | Self::LevelSpeed(level) => level < 10,
            _ => true,
        }
    }
    pub const fn group(self) -> Group {
        use Field::*;
        match self {
            LowVoltage | MaximumCurrent | LevelCurrent(_) | LevelSpeed(_) | Wheel
            | SensorPulses => Group::Basic,
            PasSensor | PasLevel | PasSpeed | PasStartCurrent | SlowStart | StartPulses
            | WorkMode | StopDelay | CurrentDecay | StopDecay | KeepCurrent => Group::Pas,
            _ => Group::Throttle,
        }
    }
    pub const fn offset(self) -> usize {
        use Field::*;
        match self {
            LowVoltage | PasSensor | ThrottleStartVoltage => 0,
            MaximumCurrent | PasLevel | ThrottleEndVoltage => 1,
            LevelCurrent(level) => 2 + level as usize,
            LevelSpeed(level) => 12 + level as usize,
            Wheel => 22,
            SensorPulses => 23,
            PasSpeed | ThrottleMode => 2,
            PasStartCurrent | ThrottleLevel => 3,
            SlowStart | ThrottleSpeed => 4,
            StartPulses | ThrottleStartCurrent => 5,
            WorkMode => 6,
            StopDelay => 7,
            CurrentDecay => 8,
            StopDecay => 9,
            KeepCurrent => 10,
        }
    }
    pub fn at(group: Group, offset: usize) -> Option<Self> {
        use Field::*;
        Some(match (group, offset) {
            (Group::Basic, 0) => LowVoltage,
            (Group::Basic, 1) => MaximumCurrent,
            (Group::Basic, 2..=11) => LevelCurrent((offset - 2) as u8),
            (Group::Basic, 12..=21) => LevelSpeed((offset - 12) as u8),
            (Group::Basic, 22) => Wheel,
            (Group::Basic, 23) => SensorPulses,
            (Group::Pas, 0) => PasSensor,
            (Group::Pas, 1) => PasLevel,
            (Group::Pas, 2) => PasSpeed,
            (Group::Pas, 3) => PasStartCurrent,
            (Group::Pas, 4) => SlowStart,
            (Group::Pas, 5) => StartPulses,
            (Group::Pas, 6) => WorkMode,
            (Group::Pas, 7) => StopDelay,
            (Group::Pas, 8) => CurrentDecay,
            (Group::Pas, 9) => StopDecay,
            (Group::Pas, 10) => KeepCurrent,
            (Group::Throttle, 0) => ThrottleStartVoltage,
            (Group::Throttle, 1) => ThrottleEndVoltage,
            (Group::Throttle, 2) => ThrottleMode,
            (Group::Throttle, 3) => ThrottleLevel,
            (Group::Throttle, 4) => ThrottleSpeed,
            (Group::Throttle, 5) => ThrottleStartCurrent,
            _ => return None,
        })
    }
    pub fn bounds(self, limits: impl Into<Limits>) -> (u8, u8) {
        let limits = limits.into();
        use Field::*;
        match self {
            LowVoltage => match limits.voltage_class {
                Some(0) => (18, 22),
                Some(1) => (28, 32),
                None | Some(2) => (38, 43),
                Some(3) => (48, 55),
                Some(4) => (18, 43),
                Some(_) => (18, 55),
            },
            MaximumCurrent => (0, limits.current_cap),
            LevelCurrent(_) | LevelSpeed(_) | PasStartCurrent | ThrottleStartCurrent => (0, 100),
            Wheel => (32, 60),
            SensorPulses => (1, 63),
            PasSensor => (0, 3),
            PasLevel | ThrottleLevel => (0, 9),
            PasSpeed | ThrottleSpeed => (15, 40),
            SlowStart | CurrentDecay => (1, 8),
            StartPulses => (1, 20),
            WorkMode => (10, 80),
            StopDelay => (1, 255),
            StopDecay => (0, 255),
            KeepCurrent => (1, 100),
            ThrottleStartVoltage | ThrottleEndVoltage => (0, 50),
            ThrottleMode => (0, 1),
        }
    }
    pub const fn display_option(self) -> bool {
        matches!(
            self,
            Self::PasLevel
                | Self::PasSpeed
                | Self::WorkMode
                | Self::ThrottleLevel
                | Self::ThrottleSpeed
        )
    }
    pub fn accepts(self, value: u8, limits: impl Into<Limits>) -> bool {
        let (min, max) = self.bounds(limits);
        (min..=max).contains(&value) || self.display_option() && value == 255
    }
    pub fn adjusted(self, value: u8, direction: i32, limits: impl Into<Limits>) -> u8 {
        let (min, max) = self.bounds(limits);
        if self.display_option() {
            if value == 255 {
                return if direction > 0 { min } else { max };
            }
            if direction > 0 && value >= max || direction < 0 && value <= min {
                return 255;
            }
        }
        (value as i32 + direction.signum()).clamp(min as i32, max as i32) as u8
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CalibrationAction {
    Read = 1,
    Increase = 2,
    Decrease = 3,
    Save = 4,
}
impl CalibrationAction {
    pub const fn frame(self) -> [u8; 4] {
        [0x12, 0xfe, self as u8, 0x10 + self as u8]
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calibration {
    pub saved: i8,
    pub current: i8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Read(Group),
    Write { block: Block, revision: u32 },
    Calibrate(CalibrationAction),
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Idle,
    Queued,
    Reading,
    Writing,
    Verifying,
    Ready,
    Verified,
    Timeout,
    Invalid,
    Mismatch,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// Unknown trailing fields make the decoded prefix read-only.
    pub extended_reply: bool,
    pub state: State,
    pub group: Option<Group>,
    pub block: Option<Block>,
    pub calibration: Option<Calibration>,
    pub current_cap: Option<u8>,
    pub general: Option<Block>,
    pub revision: u32,
    pub error_field: Option<u8>,
}

#[derive(Clone, Copy)]
pub struct Limits {
    current_cap: u8,
    voltage_class: Option<u8>,
}

impl From<u8> for Limits {
    fn from(current_cap: u8) -> Self {
        Self { current_cap, voltage_class: None }
    }
}

impl View {
    pub fn limits(&self) -> Limits {
        Limits {
            current_cap: self.current_cap.unwrap_or(28),
            voltage_class: self.general.map(|block| block.bytes()[14]),
        }
    }
}
