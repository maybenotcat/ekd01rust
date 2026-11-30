//! Versioned bbs-fw configuration. Wire offsets follow its Configuration.cs.
//! Keep the complete original blob: editing one field must preserve all others.
pub const MAX_CONFIG: usize = 154;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Configuration {
    pub version: u8,
    bytes: [u8; MAX_CONFIG],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Field {
    Units,
    MaxCurrent,
    CurrentRamp,
    MaxVoltage,
    LowVoltage,
    MaxSpeed,
    SpeedSensor,
    ShiftSensor,
    WalkEnabled,
    TemperatureSensors,
    LightsMode,
    Pretension,
    PretensionCutoff,
    Wheel,
    WheelSignals,
    PasStart,
    PasStop,
    KeepCurrent,
    KeepCadence,
    ThrottleStart,
    ThrottleEnd,
    ThrottleStartPercent,
    ThrottleSpeedMode,
    ThrottleSpeedPercent,
    ShiftDuration,
    ShiftThreshold,
    WalkData,
    ModeSelection,
    StartupLevel,
    LegacyDisplay,
    Pas,
    Throttle,
    Cruise,
    VariablePas,
    TorquePas,
    OverrideCadence,
    OverrideSpeed,
    LevelCurrent,
    LevelThrottle,
    LevelCadence,
    LevelSpeed,
    TorqueAmplification,
}
impl Field {
    pub const GLOBAL: [Self; 30] = [
        Self::Units,
        Self::MaxCurrent,
        Self::CurrentRamp,
        Self::MaxVoltage,
        Self::LowVoltage,
        Self::MaxSpeed,
        Self::SpeedSensor,
        Self::ShiftSensor,
        Self::WalkEnabled,
        Self::TemperatureSensors,
        Self::LightsMode,
        Self::Pretension,
        Self::PretensionCutoff,
        Self::Wheel,
        Self::WheelSignals,
        Self::PasStart,
        Self::PasStop,
        Self::KeepCurrent,
        Self::KeepCadence,
        Self::ThrottleStart,
        Self::ThrottleEnd,
        Self::ThrottleStartPercent,
        Self::ThrottleSpeedMode,
        Self::ThrottleSpeedPercent,
        Self::ShiftDuration,
        Self::ShiftThreshold,
        Self::WalkData,
        Self::ModeSelection,
        Self::StartupLevel,
        Self::LegacyDisplay,
    ];
    pub const LEVEL: [Self; 12] = [
        Self::Pas,
        Self::Throttle,
        Self::Cruise,
        Self::VariablePas,
        Self::TorquePas,
        Self::OverrideCadence,
        Self::OverrideSpeed,
        Self::LevelCurrent,
        Self::LevelThrottle,
        Self::LevelCadence,
        Self::LevelSpeed,
        Self::TorqueAmplification,
    ];
    pub fn from_id(id: u8) -> Option<Self> {
        Self::GLOBAL
            .into_iter()
            .chain(Self::LEVEL)
            .find(|f| *f as u8 == id)
    }
    pub fn bounds(self, controller: u8) -> (u16, u16) {
        use Field::*;
        match self {
            MaxCurrent => (
                5,
                match controller {
                    // BBSHD allows the rider-tested 38 A configuration value.
                    1 => 38,
                    2 => 46,
                    3 => 20,
                    _ => 50,
                },
            ),
            CurrentRamp => (1, 255),
            MaxVoltage => (100, 10000),
            LowVoltage => (1, 100),
            MaxSpeed => (0, 180),
            TemperatureSensors | LightsMode | WalkData => (0, 3),
            PretensionCutoff => (0, 100),
            Wheel => (100, 400),
            WheelSignals => (1, 10),
            PasStart => (0, 24),
            PasStop => (5, 100),
            KeepCurrent => (10, 100),
            KeepCadence | TorqueAmplification => (0, 255),
            ThrottleStart => (200, 2500),
            ThrottleEnd => (2500, 5000),
            ThrottleSpeedMode => (0, 2),
            ShiftDuration => (50, 2000),
            ModeSelection => (0, 13),
            StartupLevel => (0, 9),
            ThrottleStartPercent | ThrottleSpeedPercent | ShiftThreshold | LevelCurrent
            | LevelThrottle | LevelCadence | LevelSpeed => (0, 100),
            _ => (0, 1),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parameter {
    pub field: Field,
    pub bank: u8,
    pub level: u8,
}
impl Parameter {
    pub const fn global(field: Field) -> Self {
        Self {
            field,
            bank: 0,
            level: 0,
        }
    }
    pub const fn level(field: Field, bank: u8, level: u8) -> Self {
        Self { field, bank, level }
    }
}
#[derive(Clone, Copy)]
struct Location {
    offset: usize,
    wide: bool,
    bit: Option<u8>,
}
impl Configuration {
    pub const fn wire_size(version: u8) -> Option<usize> {
        match version {
            1 => Some(120),
            2 => Some(124),
            3 => Some(149),
            4 => Some(152),
            5 => Some(154),
            _ => None,
        }
    }
    pub fn decode(version: u8, bytes: &[u8]) -> Option<Self> {
        if bytes.len() != Self::wire_size(version)? {
            return None;
        }
        let mut config = Self {
            version,
            bytes: [0; MAX_CONFIG],
        };
        config.bytes[..bytes.len()].copy_from_slice(bytes);
        Some(config)
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..Self::wire_size(self.version).unwrap_or(0)]
    }
    fn location(&self, p: Parameter) -> Option<Location> {
        use Field::*;
        let version = self.version;
        if !(1..=5).contains(&version) {
            return None;
        }
        let v = version as usize - 1;
        let offsets: Option<([u8; 5], bool)> = match p.field {
            Units => Some(([0; 5], false)),
            MaxCurrent => Some(([1; 5], false)),
            CurrentRamp => Some(([2; 5], false)),
            MaxVoltage => Some(([255, 3, 3, 3, 3], true)),
            LowVoltage => Some(([3, 5, 5, 5, 5], false)),
            MaxSpeed => Some(([4, 6, 6, 6, 6], false)),
            SpeedSensor => Some(([5, 7, 7, 7, 7], false)),
            LegacyDisplay => Some(([6, 8, 255, 255, 255], false)),
            ShiftSensor => Some(([255, 255, 8, 8, 8], false)),
            WalkEnabled => Some(([7, 9, 9, 9, 9], false)),
            TemperatureSensors => Some(([255, 10, 10, 10, 10], false)),
            LightsMode => Some(([255, 255, 255, 11, 11], false)),
            Pretension => Some(([255, 255, 255, 255, 12], false)),
            PretensionCutoff => Some(([255, 255, 255, 255, 13], false)),
            Wheel => Some(([8, 11, 11, 12, 14], true)),
            WheelSignals => Some(([10, 13, 13, 14, 16], false)),
            PasStart => Some(([11, 14, 14, 15, 17], false)),
            PasStop => Some(([12, 15, 15, 16, 18], false)),
            KeepCurrent => Some(([255, 255, 16, 17, 19], false)),
            KeepCadence => Some(([255, 255, 17, 18, 20], false)),
            ThrottleStart => Some(([13, 16, 18, 19, 21], true)),
            ThrottleEnd => Some(([15, 18, 20, 21, 23], true)),
            ThrottleStartPercent => Some(([17, 20, 22, 23, 25], false)),
            ThrottleSpeedMode => Some(([255, 255, 255, 24, 26], false)),
            ThrottleSpeedPercent => Some(([255, 255, 255, 25, 27], false)),
            ShiftDuration => Some(([255, 255, 23, 26, 28], true)),
            ShiftThreshold => Some(([255, 255, 25, 28, 30], false)),
            WalkData => Some(([255, 21, 26, 29, 31], false)),
            ModeSelection => Some(([18, 22, 27, 30, 32], false)),
            StartupLevel => Some(([19, 23, 28, 31, 33], false)),
            _ => None,
        };
        if let Some((offsets, wide)) = offsets {
            return (offsets[v] != 255).then_some(Location {
                offset: offsets[v] as usize,
                wide,
                bit: None,
            });
        }
        if p.bank > 1 || p.level > 9 {
            return None;
        }
        let base = [20, 24, 29, 32, 34][v];
        let stride = if version < 3 { 5 } else { 6 };
        let offset = base + (p.bank as usize * 10 + p.level as usize) * stride;
        let (extra, bit) = match p.field {
            Pas => (0, Some(0)),
            Throttle => (0, Some(1)),
            Cruise => (0, Some(2)),
            VariablePas => (0, Some(3)),
            TorquePas if version >= 3 => (0, Some(4)),
            OverrideCadence if version >= 3 => (0, Some(5)),
            OverrideSpeed if version >= 3 => (0, Some(6)),
            LevelCurrent => (1, None),
            LevelThrottle => (2, None),
            LevelCadence => (3, None),
            LevelSpeed => (4, None),
            TorqueAmplification if version >= 3 => (5, None),
            _ => return None,
        };
        Some(Location {
            offset: offset + extra,
            wide: false,
            bit,
        })
    }
    pub fn get(&self, p: Parameter) -> Option<u16> {
        let loc = self.location(p)?;
        Some(if let Some(bit) = loc.bit {
            (self.bytes[loc.offset] >> bit & 1) as u16
        } else if loc.wide {
            u16::from_le_bytes([self.bytes[loc.offset], self.bytes[loc.offset + 1]])
        } else {
            self.bytes[loc.offset] as u16
        })
    }
    pub fn set(&mut self, p: Parameter, value: u16, controller: u8) -> bool {
        let Some(loc) = self.location(p) else {
            return false;
        };
        let (min, max) = p.field.bounds(controller);
        if !(min..=max).contains(&value) {
            return false;
        }
        if let Some(bit) = loc.bit {
            self.bytes[loc.offset] =
                (self.bytes[loc.offset] & !(1 << bit)) | ((value as u8) << bit);
        } else if loc.wide {
            self.bytes[loc.offset..loc.offset + 2].copy_from_slice(&value.to_le_bytes());
        } else {
            self.bytes[loc.offset] = value as u8;
        }
        true
    }
    pub fn valid(&self, controller: u8) -> bool {
        for field in Field::GLOBAL {
            if let Some(value) = self.get(Parameter::global(field)) {
                let (min, max) = field.bounds(controller);
                if !(min..=max).contains(&value) {
                    return false;
                }
            }
        }
        for bank in 0..2 {
            for level in 0..10 {
                for field in Field::LEVEL {
                    if let Some(value) = self.get(Parameter::level(field, bank, level)) {
                        let (min, max) = field.bounds(controller);
                        if !(min..=max).contains(&value) {
                            return false;
                        }
                    }
                }
            }
        }
        let get = |f| self.get(Parameter::global(f));
        if get(Field::ThrottleStart) >= get(Field::ThrottleEnd) {
            return false;
        }
        if let (Some(full), Some(cutoff)) = (get(Field::MaxVoltage), get(Field::LowVoltage)) {
            if full <= cutoff * 100 {
                return false;
            }
        }
        true
    }
}
