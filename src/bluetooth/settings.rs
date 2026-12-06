//! Absolute preference edits. Never expose the on-flash record as a wire format.
use crate::preferences::{DashboardTheme, Settings};
use ekd01_app_protocol::{Status, setting};

pub fn value(settings: &Settings, field: u16) -> Option<i32> {
    Some(match field {
        setting::THEME => settings.theme as i32,
        setting::BRIGHTNESS => settings.brightness as i32,
        setting::IMPERIAL => settings.imperial as i32,
        setting::ASSIST_LEVELS => settings.levels as i32,
        setting::AUTO_OFF_MINUTES => settings.auto_off_minutes as i32,
        setting::BLUETOOTH => settings.bluetooth as i32,
        setting::LANGUAGE => settings.language as i32,
        setting::FLIP_SCREEN => settings.flip_screen as i32,
        setting::BATTERY_SOURCE => settings.battery_source as i32,
        setting::MOTOR_PROTOCOL => settings.motor_protocol as i32,
        setting::POWER_MODE => settings.power_mode as i32,
        setting::SERVICE_INTERVAL_KM => settings.service_interval_km as i32,
        setting::BBS_RANGE_MODE => settings.bbs_range_mode as i32,
        _ => return None,
    })
}

/// Validation finishes before modifying the candidate; rejected edits are atomic.
pub fn apply(settings: &mut Settings, field: u16, value: i32) -> Result<(), Status> {
    use crate::motor::{bbs_fw::state::RangeMode, mode::MotorProtocol};
    match field {
        setting::THEME if (0..=2).contains(&value) => {
            settings.theme = if value == 0 {
                DashboardTheme::Standard
            } else if value == 1 {
                DashboardTheme::Classic
            } else {
                DashboardTheme::Dz50
            }
        }
        setting::BRIGHTNESS if (1..=5).contains(&value) => settings.brightness = value as u8,
        setting::IMPERIAL if boolean(value) => settings.imperial = value != 0,
        setting::ASSIST_LEVELS if matches!(value, 3 | 5 | 9) => settings.levels = value as u8,
        setting::AUTO_OFF_MINUTES if (0..=10).contains(&value) => {
            settings.auto_off_minutes = value as u8
        }
        setting::BLUETOOTH if boolean(value) => settings.bluetooth = value != 0,
        setting::LANGUAGE
            if (0..=255).contains(&value)
                && crate::localization::LANGUAGES
                    .iter()
                    .any(|language| language.id == value as u8) =>
        {
            settings.language = value as u8
        }
        setting::FLIP_SCREEN if boolean(value) => settings.flip_screen = value != 0,
        setting::BATTERY_SOURCE if (0..=4).contains(&value) => {
            settings.battery_source = crate::battery::BatterySource::from_id(value as u8).unwrap()
        }
        setting::MOTOR_PROTOCOL if (0..=3).contains(&value) => {
            let protocol = MotorProtocol::from_id(value as u8).unwrap();
            if protocol.for_hardware() != protocol {
                return Err(Status::Unsupported);
            }
            settings.motor_protocol = protocol;
        }
        setting::POWER_MODE if (0..=3).contains(&value) => settings.power_mode = value as u8,
        setting::SERVICE_INTERVAL_KM if (0..=10000).contains(&value) && value % 500 == 0 => {
            settings.service_interval_km = value as u32
        }
        setting::BBS_RANGE_MODE if (0..=3).contains(&value) => {
            if settings.motor_protocol != MotorProtocol::BbsFw {
                return Err(Status::Unsupported);
            }
            settings.bbs_range_mode = RangeMode::from_id(value as u8);
        }
        _ if setting::ALL.contains(&field) => return Err(Status::Invalid),
        _ => return Err(Status::Unsupported),
    }
    Ok(())
}
fn boolean(value: i32) -> bool {
    matches!(value, 0 | 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_or_wrong_hardware_edits_preserve_settings() {
        let initial = Settings::default();
        for (field, invalid) in [
            (setting::BRIGHTNESS, 0),
            (setting::BRIGHTNESS, 6),
            (setting::ASSIST_LEVELS, 4),
            (setting::IMPERIAL, 2),
            (setting::AUTO_OFF_MINUTES, 11),
            (setting::LANGUAGE, 255),
            (setting::BATTERY_SOURCE, 5),
            (setting::SERVICE_INTERVAL_KM, 501),
        ] {
            let mut settings = initial;
            assert!(apply(&mut settings, field, invalid).is_err());
            assert_eq!(settings, initial);
        }
        let wrong = if crate::hardware::HARDWARE == crate::hardware::Hardware::Can {
            1
        } else {
            0
        };
        let mut settings = initial;
        assert_eq!(
            apply(&mut settings, setting::MOTOR_PROTOCOL, wrong),
            Err(Status::Unsupported)
        );
        assert_eq!(settings, initial);
    }
    #[test]
    fn revisions_cover_physical_and_remote_changes_but_not_identical_writes() {
        let mut settings = Settings::default();
        let mut revision = Revision::new(settings);
        assert_eq!(revision.observe(settings), 1);
        apply(&mut settings, setting::BRIGHTNESS, 5).unwrap();
        assert_eq!(revision.observe(settings), 2);
        apply(&mut settings, setting::BRIGHTNESS, 5).unwrap();
        assert_eq!(revision.observe(settings), 2);
        settings.imperial = true;
        assert_eq!(revision.observe(settings), 3);
        for field in setting::ALL {
            assert!(value(&settings, field).is_some());
        }
    }
}

/// Revision tracks actual changes from both the physical menu and BLE.
pub struct Revision {
    settings: Settings,
    serial: u32,
}
impl Revision {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            serial: 1,
        }
    }
    pub fn observe(&mut self, settings: Settings) -> u32 {
        if self.settings != settings {
            self.settings = settings;
            self.serial = self.serial.wrapping_add(1).max(1);
        }
        self.serial
    }
}
