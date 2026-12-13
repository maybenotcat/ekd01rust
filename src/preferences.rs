use crate::{crc::crc32, soc::DebugUart, storage::SettingsStore};
use littlefs_rust::Error;

const RECORD_VERSION: u32 = 13;
const DZ50_THEME_MASK: u32 = 1 << 15;
const LEGACY_BATTERY_SOURCE_SHIFT: u32 = 14;
const LEGACY_BATTERY_SOURCE_MASK: u32 = 3 << LEGACY_BATTERY_SOURCE_SHIFT;
const BATTERY_SOURCE_SHIFT: u32 = 24;
const BATTERY_SOURCE_MASK: u32 = 7 << BATTERY_SOURCE_SHIFT;
const DISPLAY_FLIP_MASK: u32 = 1 << 13;
const LANGUAGE_SHIFT: u32 = 16;
const LANGUAGE_MASK: u32 = 0xff << LANGUAGE_SHIFT;

#[cfg(test)]
mod protocol_record_tests {
    use super::*;
    #[test]
    fn uart_extended_limit_persists_without_expanding_other_protocol_records() {
        use crate::motor::mode::MotorProtocol;
        let mut prefs = Preferences::default();
        prefs.settings.motor_protocol = MotorProtocol::TongshengUart;
        prefs.settings.uart_speed_limit = 99;
        prefs.settings.uart_wheel_x10 = 340;
        let record = Record::encode(&prefs, 1);
        assert_eq!(Record::decode(&record.bytes).unwrap().preferences(), prefs);
        prefs.settings.motor_protocol = MotorProtocol::BafangUart;
        let record = Record::encode(&prefs, 2);
        assert_eq!(Record::decode(&record.bytes).unwrap().preferences(), prefs);
        for protocol in [MotorProtocol::BafangCan, MotorProtocol::BbsFw] {
            prefs.settings.motor_protocol = protocol;
            let record = Record::encode(&prefs, 2);
            assert!(Record::decode(&record.bytes).is_none());
            prefs.settings.uart_speed_limit = 60;
            prefs.settings.uart_wheel_x10 = 350;
            let record = Record::encode(&prefs, 3);
            assert_eq!(Record::decode(&record.bytes).unwrap().preferences(), prefs);
            prefs.settings.uart_speed_limit = 99;
        }
    }
    #[test]
    #[cfg(feature = "board-uart")]
    fn old_tongsheng_invalid_pair_is_normalized_without_resetting_preferences() {
        let mut prefs = Preferences::default();
        prefs.settings.motor_protocol = crate::motor::mode::MotorProtocol::TongshengUart;
        prefs.settings.uart_speed_limit = 10;
        prefs.settings.uart_wheel_x10 = 50;
        prefs.settings.language = 1;
        let record = Record::encode(&prefs, 1);
        let loaded = Record::decode(&record.bytes).unwrap().preferences();
        prefs.settings.uart_speed_limit = 11;
        prefs.settings.uart_wheel_x10 = 60;
        assert_eq!(loaded, prefs);
    }
    #[test]
    fn previous_protocol_record_still_decodes_without_changing_display_preferences() {
        let mut prefs = Preferences::default();
        prefs.settings.motor_protocol = crate::motor::mode::MotorProtocol::TongshengUart;
        prefs.settings.language = 1;
        let mut record = Record::encode(&prefs, 7);
        record.put(4, 10);
        record.put(28, crc32(&record.bytes[..28]));
        record.put(96, crc32(&record.bytes[..96]));
        assert_eq!(Record::decode(&record.bytes).unwrap().preferences(), prefs);
    }

    #[test]
    fn bbs_protocol_and_range_modes_round_trip_without_reusing_legacy_reserved_ids() {
        use crate::motor::{bbs_fw::state::RangeMode, mode::MotorProtocol};
        for range in [
            RangeMode::Unknown,
            RangeMode::Temperature,
            RangeMode::Current,
            RangeMode::Disabled,
        ] {
            let mut prefs = Preferences::default();
            prefs.settings.motor_protocol = MotorProtocol::BbsFw;
            prefs.settings.bbs_range_mode = range;
            let record = Record::encode(&prefs, 8);
            assert_eq!(Record::decode(&record.bytes).unwrap().preferences(), prefs);
        }
        let mut prefs = Preferences::default();
        prefs.settings.motor_protocol = MotorProtocol::BbsFw;
        let mut record = Record::encode(&prefs, 8);
        record.put(4, 11);
        record.put(28, crc32(&record.bytes[..28]));
        record.put(96, crc32(&record.bytes[..96]));
        assert!(Record::decode(&record.bytes).is_none());
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum DashboardTheme {
    #[default]
    Standard,
    Classic,
    Dz50,
}
impl DashboardTheme {
    pub fn toggle(&mut self) {
        self.step(1);
    }
    pub fn step(&mut self, direction: i32) {
        *self = match (*self as i32 + direction).rem_euclid(3) {
            1 => Self::Classic,
            2 => Self::Dz50,
            _ => Self::Standard,
        };
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub theme: DashboardTheme,
    pub brightness: u8,
    pub imperial: bool,
    pub levels: u8,
    pub auto_off_minutes: u8,
    pub bluetooth: bool,
    pub language: u8,
    pub flip_screen: bool,
    pub battery_source: crate::battery::BatterySource,
    pub motor_protocol: crate::motor::mode::MotorProtocol,
    pub uart_wheel_x10: u16,
    pub uart_speed_limit: u8,
    pub bbs_range_mode: crate::motor::bbs_fw::state::RangeMode,
    pub power_mode: u8,
    pub service_interval_km: u32,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: DashboardTheme::Standard,
            brightness: 3,
            imperial: false,
            levels: 5,
            auto_off_minutes: 0,
            bluetooth: true,
            language: 0,
            flip_screen: true,
            battery_source: crate::battery::BatterySource::Can,
            motor_protocol: crate::motor::mode::MotorProtocol::hardware_default(),
            uart_wheel_x10: 260,
            uart_speed_limit: 25,
            bbs_range_mode: crate::motor::bbs_fw::state::RangeMode::Unknown,
            power_mode: 0,
            service_interval_km: 0,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Preferences {
    pub settings: Settings,
    pub since_service_m: u32,
    pub odometer_m: u32,
    pub trip_m: u32,
    pub errors: [u32; 10],
}
impl Preferences {
    pub fn record_distance(&mut self, metres: u32) {
        self.since_service_m = self.since_service_m.saturating_add(metres);
        self.odometer_m = self.odometer_m.saturating_add(metres);
    }
    pub fn record_error(&mut self, error: u32) {
        if error != 0 && self.errors[0] != error {
            self.errors.copy_within(0..9, 1);
            self.errors[0] = error;
        }
    }
    pub fn factory_reset(&mut self) {
        self.settings = Settings::default();
    }
}

#[derive(Clone)]
struct Record {
    bytes: [u8; 100],
}
impl Record {
    fn word(&self, offset: usize) -> u32 {
        u32::from_le_bytes(self.bytes[offset..offset + 4].try_into().unwrap())
    }
    fn put(&mut self, offset: usize, value: u32) {
        self.bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn decode(bytes: &[u8]) -> Option<Self> {
        if !matches!(bytes.len(), 88 | 92 | 100) {
            return None;
        }
        let mut record = Self { bytes: [0; 100] };
        record.bytes[..bytes.len()].copy_from_slice(bytes);
        let version = record.word(4);
        if bytes.len()
            != if version >= 10 {
                100
            } else if version >= 5 {
                92
            } else {
                88
            }
        {
            return None;
        }
        let flags = record.word(24);
        let mask = (if version >= 13 { DZ50_THEME_MASK } else { 0 })
            | (if version >= 12 { 3 << 29 } else { 0 })
            | (if version >= 11 {
                3 << 27
            } else if version >= 10 {
                1 << 27
            } else {
                0
            })
            | (if version >= 6 { LANGUAGE_MASK } else { 0 })
            | (if version >= 7 { DISPLAY_FLIP_MASK } else { 0 })
            | (if version >= 9 {
                BATTERY_SOURCE_MASK
            } else if version == 8 {
                LEGACY_BATTERY_SOURCE_MASK
            } else {
                0
            })
            | (if version >= 4 { 1 << 12 } else { 0 })
            | 255
            | if version >= 2 { 1 << 8 } else { 0 }
            | if version >= 3 {
                (1 << 9) | (3 << 10)
            } else {
                0
            };
        if record.word(0) != 0x46504b45
            || !(1..=RECORD_VERSION).contains(&version)
            || !(1..=5).contains(&record.word(12))
            || record.word(16) > 1
            || !matches!(record.word(20), 3 | 5 | 9)
            || flags & 255 > 10
            || flags & !mask != 0
            || (version == 11 && (flags >> 27) & 3 == 3)
            || (version == 8
                && ((flags & LEGACY_BATTERY_SOURCE_MASK) >> LEGACY_BATTERY_SOURCE_SHIFT) > 2)
            || (version >= 9 && ((flags & BATTERY_SOURCE_MASK) >> BATTERY_SOURCE_SHIFT) > 4)
            || record.word(28) != crc32(&record.bytes[..28])
        {
            return None;
        }
        let crc_offset = if version >= 10 {
            96
        } else if version >= 5 {
            88
        } else {
            84
        };
        // Keep accepting legacy Tongsheng records so an old out-of-range
        // wheel/limit can be normalized without discarding all preferences.
        let protocol = (flags >> 27) & if version >= 11 { 3 } else { 1 };
        if version >= 10
            && (!(50..=350).contains(&(record.word(92) & 0xffff))
                || !(10..=if matches!(protocol, 1 | 2) { 99 } else { 60 }).contains(&(record.word(92) >> 16)))
        {
            return None;
        }
        if version >= 3
            && (record.word(32) > 10000
                || record.word(32) % 500 != 0
                || record.word(crc_offset) != crc32(&record.bytes[..crc_offset]))
        {
            return None;
        }
        Some(record)
    }
    fn preferences(&self) -> Preferences {
        let version = self.word(4);
        let flags = self.word(24);
        let mut out = Preferences::default();
        out.settings = Settings {
            brightness: self.word(12) as u8,
            imperial: self.word(16) != 0,
            levels: self.word(20) as u8,
            auto_off_minutes: (flags & 255) as u8,
            bluetooth: version == 1 || flags & (1 << 8) != 0,
            ..Settings::default()
        };
        if version >= 3 {
            out.settings.theme = if version >= 13 && flags & DZ50_THEME_MASK != 0 {
                DashboardTheme::Dz50
            } else if version >= 4 && flags & (1 << 12) != 0 {
                DashboardTheme::Classic
            } else {
                DashboardTheme::Standard
            };
            out.settings.language = if version >= 6 {
                ((flags & LANGUAGE_MASK) >> LANGUAGE_SHIFT) as u8
            } else {
                ((flags >> 9) & 1) as u8
            };
            out.settings.power_mode = ((flags >> 10) & 3) as u8;
            out.settings.service_interval_km = self.word(32);
            out.since_service_m = self.word(36);
            out.odometer_m = self.word(40);
            if version >= 5 {
                out.trip_m = self.word(84);
            }
            for (index, error) in out.errors.iter_mut().enumerate() {
                *error = self.word(44 + index * 4);
            }
        }
        if version >= 7 {
            out.settings.flip_screen = flags & DISPLAY_FLIP_MASK != 0;
        }
        if version >= 8 {
            out.settings.battery_source = crate::battery::BatterySource::from_id(if version == 8 {
                ((flags & LEGACY_BATTERY_SOURCE_MASK) >> LEGACY_BATTERY_SOURCE_SHIFT) as u8
            } else {
                ((flags & BATTERY_SOURCE_MASK) >> BATTERY_SOURCE_SHIFT) as u8
            })
            .unwrap_or_default();
        }
        if version >= 10 {
            out.settings.motor_protocol = crate::motor::mode::MotorProtocol::from_id(
                ((flags >> 27) & if version >= 11 { 3 } else { 1 }) as u8,
            )
            .unwrap();
            out.settings.uart_wheel_x10 = self.word(92) as u16;
            out.settings.uart_speed_limit = (self.word(92) >> 16) as u8;
            if out.settings.motor_protocol == crate::motor::mode::MotorProtocol::TongshengUart {
                (out.settings.uart_speed_limit, out.settings.uart_wheel_x10) =
                    crate::motor::tongsheng::codec::normalize_settings(
                        out.settings.uart_speed_limit,
                        out.settings.uart_wheel_x10,
                    );
            }
        }
        if version >= 12 {
            out.settings.bbs_range_mode =
                crate::motor::bbs_fw::state::RangeMode::from_id(((flags >> 29) & 3) as u8);
        }
        out
    }
    fn encode(preferences: &Preferences, sequence: u32) -> Self {
        let mut record = Self { bytes: [0; 100] };
        let settings = &preferences.settings;
        let flags = ((settings.bbs_range_mode as u32) << 29) | ((settings.motor_protocol as u32) << 27)
            | settings.auto_off_minutes as u32
            | ((settings.bluetooth as u32) << 8)
            // Keep the legacy Russian bit separate from the full locale ID.
            | (((settings.language == 1) as u32) << 9)
            | ((settings.language as u32) << LANGUAGE_SHIFT)
            | if settings.flip_screen { DISPLAY_FLIP_MASK } else { 0 }
            | ((settings.battery_source as u32) << BATTERY_SOURCE_SHIFT)
            | ((settings.power_mode as u32) << 10)
            | if settings.theme == DashboardTheme::Dz50 { DZ50_THEME_MASK }
              else { (settings.theme as u32) << 12 };
        for (offset, value) in [
            (0, 0x46504b45),
            (4, RECORD_VERSION),
            (8, sequence),
            (12, settings.brightness as u32),
            (16, settings.imperial as u32),
            (20, settings.levels as u32),
            (24, flags),
            (32, settings.service_interval_km),
            (36, preferences.since_service_m),
            (40, preferences.odometer_m),
            (84, preferences.trip_m),
        ] {
            record.put(offset, value);
        }
        record.put(28, crc32(&record.bytes[..28]));
        for (index, error) in preferences.errors.iter().enumerate() {
            record.put(44 + index * 4, *error);
        }
        record.put(
            92,
            settings.uart_wheel_x10 as u32 | ((settings.uart_speed_limit as u32) << 16),
        );
        record.put(96, crc32(&record.bytes[..96]));
        record
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveResult {
    Saved,
    Unchanged,
}
pub struct SettingsManager {
    store: SettingsStore,
    sequence: u32,
    last: Option<Preferences>,
    file_source: bool,
    last_current: bool,
    slot: usize,
}
impl SettingsManager {
    pub fn persisted_settings_match(&self, settings: &Settings) -> bool {
        self.file_source
            && self.last_current
            && self
                .last
                .as_ref()
                .is_some_and(|last| last.settings == *settings)
    }
    pub fn new(store: SettingsStore) -> Self {
        Self {
            store,
            sequence: 0,
            last: None,
            file_source: false,
            last_current: false,
            slot: 0,
        }
    }
    fn newer(a: u32, b: u32) -> bool {
        a.wrapping_sub(b) as i32 > 0
    }
    pub fn load(&mut self) -> Preferences {
        self.file_source = false;
        self.last_current = false;
        self.last = None;
        self.sequence = 0;
        self.slot = 0;
        let mut newest: Option<Record> = None;
        for (slot, path) in [
            (1, "/settings"),
            (0, "/settings.a"),
            (1, "/settings.b"),
            (0, "/prefs/a"),
            (1, "/prefs/b"),
        ] {
            if let Ok(bytes) = self.store.read(path) {
                if let Some(record) = Record::decode(&bytes) {
                    if newest
                        .as_ref()
                        .is_none_or(|old| Self::newer(record.word(8), old.word(8)))
                    {
                        self.last_current = record.word(4) == RECORD_VERSION;
                        newest = Some(record);
                        self.slot = slot;
                        self.file_source = true;
                    }
                }
            }
        }
        if newest.is_none() {
            for address in [0x7fe000, 0x7ff000] {
                let mut bytes = [0; 88];
                if self.store.read_legacy(address, &mut bytes).is_ok() {
                    if let Some(record) = Record::decode(&bytes) {
                        if newest
                            .as_ref()
                            .is_none_or(|old| Self::newer(record.word(8), old.word(8)))
                        {
                            newest = Some(record);
                        }
                    }
                }
            }
        }
        if let Some(record) = newest {
            self.sequence = record.word(8);
            let out = record.preferences();
            self.last = Some(out);
            DebugUart::log(if self.file_source {
                "[SETTINGS] LOADED_LITTLEFS\n"
            } else {
                "[SETTINGS] LOADED_LEGACY\n"
            });
            out
        } else {
            Preferences::default()
        }
    }
    pub fn save(&mut self, preferences: &Preferences) -> Result<SaveResult, Error> {
        if self.file_source && self.last_current && self.last.as_ref() == Some(preferences) {
            return Ok(SaveResult::Unchanged);
        }
        let record = Record::encode(preferences, self.sequence.wrapping_add(1));
        if Record::decode(&record.bytes).is_none() {
            return Err(Error::InvalidConfig);
        }
        let target = 1 - self.slot;
        let path = if target == 0 { "/prefs/a" } else { "/prefs/b" };
        // Keep the other CRC-valid file untouched. This avoids relying on the
        // Rust filesystem's non-atomic rename fallback for durable settings.
        self.store.write_verified(path, &record.bytes)?;
        self.slot = target;
        self.sequence = record.word(8);
        self.last = Some(*preferences);
        self.file_source = true;
        self.last_current = true;
        DebugUart::log("[SETTINGS] SAVE_RESULT=00000000\n");
        Ok(SaveResult::Saved)
    }
}
