//! User-selected interpretation of the single BBS-FW Range word.
//! The wire value does not identify a sensor; it must never populate two sensors.
use super::{
    settings::{Configuration, Field, Parameter},
    state::RangeMode,
};

const FRESH_TICKS: u32 = 3 * 128;

#[derive(Clone, Copy)]
pub struct Context {
    pub mode: RangeMode,
    pub imperial: Option<bool>,
    pub lights: bool,
}

/// Range reports the maximum of enabled, physically supported temperature sensors.
pub fn temperature_available(config: Configuration, controller: u8) -> bool {
    let supported = match controller {
        1 => 0x03, // BBSHD: controller and motor.
        2 => 0x01, // BBS02: controller only.
        _ => 0,
    };
    config
        .get(Parameter::global(Field::TemperatureSensors))
        .is_some_and(|enabled| enabled & supported != 0)
}

/// Reverse the motor's rounded integer encoding, not display distance units.
pub fn temperature_celsius(raw: u16, imperial: bool) -> Option<i16> {
    let celsius = if imperial {
        (raw as i32 * 100 - 5050 + 145).div_euclid(290)
    } else {
        raw as i32
    };
    // app_get_temperature() clips a signed 8-bit temperature at zero.
    (0..=127).contains(&celsius).then_some(celsius as i16)
}

/// Range current is in tenths of an amp; common telemetry uses hundredths.
pub fn current_hundredths(raw: u16, imperial: bool) -> Option<i16> {
    let tenths = if imperial {
        (raw as u32 * 100).div_ceil(161)
    } else {
        raw as u32
    };
    i16::try_from(tenths * 10).ok()
}

#[derive(Clone, Copy)]
enum Value {
    ControllerTemperature(i16),
    ActualCurrent(i16),
}
#[derive(Clone, Copy)]
struct Sample {
    value: Value,
    received: u32,
}
pub struct RangeTelemetry {
    mode: RangeMode,
    sample: Option<Sample>,
    normal_current: Option<(i16, u32)>,
}
impl RangeTelemetry {
    pub const fn new(mode: RangeMode) -> Self {
        Self {
            mode,
            sample: None,
            normal_current: None,
        }
    }
    pub fn set_mode(&mut self, mode: RangeMode) {
        self.mode = mode;
        self.sample = None;
    }
    pub fn record_current(&mut self, current: i16, now: u32) {
        self.normal_current = Some((current, now));
    }
    pub fn record_range(&mut self, context: Context, raw: u16, now: u32) {
        if context.mode != self.mode {
            return;
        }
        self.sample = context.imperial.and_then(|imperial| {
            let value = match context.mode {
                RangeMode::Temperature => {
                    Value::ControllerTemperature(temperature_celsius(raw, imperial)?)
                }
                // With lights off the motor sends requested, not actual current.
                RangeMode::Current if context.lights => {
                    Value::ActualCurrent(current_hundredths(raw, imperial)?)
                }
                _ => return None,
            };
            Some(Sample {
                value,
                received: now,
            })
        });
    }
    fn fresh(&self, now: u32) -> Option<Sample> {
        self.sample
            .filter(|sample| now.wrapping_sub(sample.received) < FRESH_TICKS)
    }
    pub fn controller_temperature(&self, now: u32) -> Option<(i16, u32)> {
        match self.fresh(now)? {
            Sample {
                value: Value::ControllerTemperature(value),
                received,
            } => Some((value, received)),
            _ => None,
        }
    }
    pub fn current(&self, now: u32, lights: bool) -> Option<(i16, u32)> {
        if lights {
            if let Some(Sample {
                value: Value::ActualCurrent(value),
                received,
            }) = self.fresh(now)
            {
                return Some((value, received));
            }
        }
        self.normal_current
            .filter(|(_, tick)| now.wrapping_sub(*tick) < FRESH_TICKS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(mode: RangeMode, lights: bool) -> Context {
        Context {
            mode,
            lights,
            imperial: Some(false),
        }
    }
    #[test]
    fn temperature_requires_an_enabled_sensor_supported_by_the_controller() {
        let mut config = Configuration::decode(5, &[0; 154]).unwrap();
        for controller in [1, 2, 3, 0] {
            assert!(!temperature_available(config, controller));
        }
        config.set(Parameter::global(Field::TemperatureSensors), 1, 1);
        assert!(temperature_available(config, 1));
        assert!(temperature_available(config, 2));
        assert!(!temperature_available(config, 3));
        config.set(Parameter::global(Field::TemperatureSensors), 2, 1);
        assert!(temperature_available(config, 1));
        assert!(!temperature_available(config, 2));
    }
    #[test]
    fn temperature_has_one_destination_and_expires_across_tick_wrap() {
        let mut range = RangeTelemetry::new(RangeMode::Temperature);
        range.record_range(context(RangeMode::Temperature, false), 0, u32::MAX);
        assert_eq!(range.controller_temperature(0), Some((0, u32::MAX)));
        assert_eq!(range.current(0, false), None);
        assert_eq!(range.controller_temperature(383), None);
    }
    #[test]
    fn imperial_temperature_round_trips_every_motor_temperature() {
        for celsius in 0..=127 {
            let encoded = (290 * celsius as u32 + 5050) / 100;
            assert_eq!(temperature_celsius(encoded as u16, true), Some(celsius));
        }
        assert_eq!(temperature_celsius(u16::MAX, false), None);
    }
    #[test]
    fn imperial_current_round_trips_the_motor_integer_encoding() {
        for tenths in 0..=3276u32 {
            let raw = (tenths * 161 / 100) as u16;
            assert_eq!(current_hundredths(raw, true), Some((tenths * 10) as i16));
        }
    }
    #[test]
    fn requested_current_never_replaces_actual_current() {
        let mut range = RangeTelemetry::new(RangeMode::Current);
        range.record_current(250, 1);
        range.record_range(context(RangeMode::Current, false), 380, 2);
        assert_eq!(range.current(2, false), Some((250, 1)));
        assert_eq!(range.current(2, true), Some((250, 1)));
        range.record_range(context(RangeMode::Current, true), 123, 3);
        assert_eq!(range.current(3, true), Some((1230, 3)));
        assert_eq!(range.current(3, false), Some((250, 1)));
    }
    #[test]
    fn fresh_range_current_has_precision_without_refreshing_its_age() {
        let mut range = RangeTelemetry::new(RangeMode::Current);
        range.record_range(context(RangeMode::Current, true), 123, 1);
        range.record_current(1200, 300);
        assert_eq!(range.current(300, true), Some((1230, 1)));
        assert_eq!(range.current(385, true), Some((1200, 300)));
        assert_eq!(range.current(684, true), None);
        assert_eq!(current_hundredths(u16::MAX, false), None);
    }
    #[test]
    fn mode_change_and_unknown_units_do_not_relabel_old_data() {
        let mut range = RangeTelemetry::new(RangeMode::Temperature);
        range.record_range(context(RangeMode::Temperature, false), 45, 1);
        range.set_mode(RangeMode::Current);
        range.record_range(context(RangeMode::Temperature, false), 45, 2);
        assert_eq!(range.controller_temperature(2), None);
        assert_eq!(range.current(2, true), None);
        range.set_mode(RangeMode::Temperature);
        range.record_range(
            Context {
                imperial: None,
                ..context(RangeMode::Temperature, false)
            },
            123,
            3,
        );
        assert_eq!(range.controller_temperature(3), None);
    }
}
