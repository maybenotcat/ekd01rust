use crate::odometer::DistanceCounter;
use crate::protocol::{CanFrame, motor_reply};

#[derive(Clone, Copy, Default)]
pub struct Telemetry {
    pub valid: u32,
    pub ride_tick: u32,
    pub electric_tick: u32,
    /// Independent samples for UART protocols; CAN retains grouped timestamps.
    pub speed_tick: Option<u32>,
    pub battery_tick: Option<u32>,
    pub range_tick: Option<u32>,
    pub cadence_tick: Option<u32>,
    pub motor_temperature_tick: Option<u32>,
    pub controller_temperature_tick: Option<u32>,
    pub limit_tick: u32,
    pub trip_m: u32,
    pub travel_m: u32,
    pub speed: u16,
    pub voltage: u16,
    pub range: u16,
    pub wheel: u16,
    pub circumference: u16,
    pub limit: u16,
    pub current: i16,
    pub filtered_power: Option<u16>,
    pub controller_c: i16,
    pub motor_c: i16,
    distance: DistanceCounter,
    pub battery: u8,
    pub cadence: u8,
    pub error: u32,
    pub error_serial: u32,
    pub errors: [u32; 10],
    pub history_serial: u32,
}
impl Telemetry {
    pub fn decode(&mut self, frame: &CanFrame, now: u32) -> bool {
        let d = &frame.data;
        let source = frame.id >> 24;
        let command = (frame.id >> 8) & 255;
        let sub = frame.id & 255;
        if matches!(source, 1 | 2 | 4 | 5)
            && (frame.id >> 16) & 7 == 7
            && (1..=8).contains(&frame.length)
            && sub <= 3
            && ((0x11..=0x17).contains(&command) || command == 0x1e)
        {
            if matches!(d[0], 1 | 3 | 6) {
                return false;
            }
            let origin = (command << 8) | (sub << 16) | (source << 24);
            if d[0] == 0 && self.error & 0xffffff00 != origin {
                return true;
            }
            let error = if d[0] != 0 { origin | d[0] as u32 } else { 0 };
            if self.error != error {
                self.error = error;
                self.error_serial = self.error_serial.wrapping_add(1);
                if error != 0 && error != self.errors[0] {
                    self.errors.copy_within(0..9, 1);
                    self.errors[0] = error;
                    self.history_serial = self.history_serial.wrapping_add(1);
                }
            }
            return true;
        }
        let le = |offset: usize| u16::from_le_bytes([d[offset], d[offset + 1]]);
        match (motor_reply(frame.id), frame.length) {
            (Some((0, 0x3200)), 8) => {
                let distance = le(1);
                let previous_faults = self.distance.discontinuities;
                let metres = self.distance.observe(distance, now);
                self.trip_m = self.trip_m.saturating_add(metres);
                self.travel_m = self.travel_m.saturating_add(metres);
                if self.distance.discontinuities != previous_faults
                    && self.distance.discontinuities <= 4
                {
                    crate::soc::DebugUart::hex(
                        "[ODO] COUNTER_DISCONTINUITY",
                        self.distance.discontinuities,
                    );
                    crate::soc::DebugUart::hex("[ODO] COUNTER_RAW", distance as u32);
                }
                self.battery = d[0];
                self.cadence = d[3];
                self.range = le(6);
                self.range_tick = Some(now);
                self.cadence_tick = Some(now);
                self.ride_tick = now;
                self.valid |= 1;
            }
            (Some((0, 0x3201)), 8) => {
                self.speed = le(0);
                self.current = le(2) as i16;
                self.voltage = le(4);
                self.controller_c = d[6] as i16 - 40;
                self.motor_c = d[7] as i16 - 40;
                self.motor_temperature_tick = Some(now);
                self.controller_temperature_tick = Some(now);
                self.electric_tick = now;
                self.valid |= 2;
            }
            (Some((0, 0x3203)), 6) => {
                self.limit = le(0);
                let wheel = le(2);
                self.wheel = (wheel >> 4) * 10 + (wheel & 15);
                let reported_circumference = le(4);
                // N22 consumes only limit and wheel here (1010DE9C). Its
                // setters derive circumference from wheel (100EC000/100EC0D8).
                // Do not reject a useful status if the unused trailing word is
                // zero or outside the supported circumference range.
                use crate::protocol::basic_bounds::*;
                self.circumference = if (CIRCUMFERENCE_MIN_MM..=CIRCUMFERENCE_MAX_MM)
                    .contains(&reported_circumference)
                {
                    reported_circumference
                } else {
                    crate::protocol::wheel_circumference(self.wheel).unwrap_or(0)
                };
                self.limit_tick = now;
                self.valid |= 4;
            }
            _ => return false,
        }
        true
    }
    pub fn ride_fresh(&self, now: u32) -> bool {
        self.valid & 1 != 0 && now.wrapping_sub(self.ride_tick) < 640
    }
    pub fn range_fresh(&self, now: u32) -> bool {
        self.range_tick
            .is_some_and(|tick| now.wrapping_sub(tick) < 640)
    }
    pub fn cadence_fresh(&self, now: u32) -> bool {
        self.cadence_tick
            .is_some_and(|tick| now.wrapping_sub(tick) < 640)
    }
    pub fn motor_temperature_fresh(&self, now: u32) -> bool {
        self.motor_temperature_tick
            .is_some_and(|tick| now.wrapping_sub(tick) < 384)
    }
    pub fn controller_temperature_fresh(&self, now: u32) -> bool {
        self.controller_temperature_tick
            .is_some_and(|tick| now.wrapping_sub(tick) < 384)
    }
    pub fn electric_fresh(&self, now: u32) -> bool {
        self.valid & 2 != 0 && now.wrapping_sub(self.electric_tick) < 384
    }
    pub fn speed_fresh(&self, now: u32) -> bool {
        self.valid & (2 | 8) != 0
            && now.wrapping_sub(self.speed_tick.unwrap_or(self.electric_tick)) < 384
    }
    pub fn battery_fresh(&self, now: u32) -> bool {
        self.battery_tick
            .map_or_else(|| self.ride_fresh(now), |tick| now.wrapping_sub(tick) < 640)
    }
    pub fn power_watts(&self, now: u32) -> Option<i32> {
        self.electric_fresh(now).then(|| {
            self.filtered_power.map_or_else(
                || (self.voltage as i64 * self.current as i64 / 10000) as i32,
                |watts| watts as i32,
            )
        })
    }
    pub fn reset_trip(&mut self) {
        self.trip_m = 0;
    }
}
