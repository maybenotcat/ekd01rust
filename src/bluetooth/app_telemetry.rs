//! v2 sample validity is independent for each measurement.
use crate::{motor::client::BikeStatus, preferences::Preferences};
pub fn encode(
    status: &BikeStatus,
    preferences: &Preferences,
    now: u32,
    assist: u8,
    lights: bool,
    protocol: crate::motor::mode::MotorProtocol,
) -> [u8; 56] {
    let t = &status.telemetry;
    let electric = t.electric_fresh(now);
    let voltage = if electric {
        Some(t.voltage as u32 * 10)
    } else if status.voltage_fresh(now) {
        Some(status.mcu_voltage_mv)
    } else {
        None
    };
    let charge = preferences.settings.battery_source.percentage(status, now);
    let flags = (t.speed_fresh(now) as u32)
        | ((electric as u32) << 1)
        | ((voltage.is_some() as u32) << 2)
        | ((electric as u32) << 3)
        | ((charge.is_some() as u32) << 4)
        | ((t.range_fresh(now) as u32) << 5)
        | ((t.cadence_fresh(now) as u32) << 6)
        | ((t.motor_temperature_fresh(now) as u32) << 7)
        | ((t.controller_temperature_fresh(now) as u32) << 8);
    let mut out = [0; 56];
    out[0] = 1;
    out[1] = status.active as u8;
    out[2] = protocol as u8;
    out[3] = preferences.settings.imperial as u8;
    out[4..8].copy_from_slice(&flags.to_le_bytes());
    out[8..12].copy_from_slice(&now.to_le_bytes());
    out[12..14].copy_from_slice(&t.speed.to_le_bytes());
    out[14] = charge.unwrap_or(255);
    out[15] = assist;
    out[16] = status.levels;
    out[17] = lights as u8;
    out[18..20].copy_from_slice(&t.current.to_le_bytes());
    out[20..24].copy_from_slice(&t.power_watts(now).unwrap_or(0).to_le_bytes());
    out[24..28].copy_from_slice(&voltage.unwrap_or(0).to_le_bytes());
    out[28..32].copy_from_slice(&t.trip_m.to_le_bytes());
    out[32..36].copy_from_slice(&preferences.odometer_m.to_le_bytes());
    out[36..38].copy_from_slice(&t.range.to_le_bytes());
    out[38] = t.cadence;
    out[40..42].copy_from_slice(&t.motor_c.to_le_bytes());
    out[42..44].copy_from_slice(&t.controller_c.to_le_bytes());
    out[44..48].copy_from_slice(&t.error.to_le_bytes());
    out[48..52].copy_from_slice(&preferences.since_service_m.to_le_bytes());
    out[52..56].copy_from_slice(&preferences.settings.service_interval_km.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn display_units_flag_does_not_change_raw_si_measurements() {
        let mut status = BikeStatus::default();
        status.telemetry.speed = 2539;
        status.telemetry.trip_m = 12349;
        let mut preferences = Preferences::default();
        let metric = encode(
            &status,
            &preferences,
            10,
            0,
            false,
            crate::motor::mode::MotorProtocol::BafangCan,
        );
        preferences.settings.imperial = true;
        let imperial = encode(
            &status,
            &preferences,
            10,
            0,
            false,
            crate::motor::mode::MotorProtocol::BafangCan,
        );
        assert_eq!(metric[3], 0);
        assert_eq!(imperial[3], 1);
        for i in 0..metric.len() {
            if i != 3 {
                assert_eq!(metric[i], imperial[i]);
            }
        }
    }
    #[test]
    fn electrical_samples_do_not_invent_cadence_range_or_temperature() {
        let mut status = BikeStatus::default();
        status.telemetry.valid = 3;
        status.telemetry.ride_tick = 10;
        status.telemetry.electric_tick = 10;
        status.telemetry.voltage = 5250;
        status.telemetry.current = 100;
        let bytes = encode(
            &status,
            &Preferences::default(),
            10,
            2,
            true,
            crate::motor::mode::MotorProtocol::BafangCan,
        );
        let flags = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        assert_ne!(flags & 2, 0);
        assert_eq!(flags & 0x1e0, 0);
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 52500);
        assert_eq!((bytes[15], bytes[17]), (2, 1));
        status.telemetry.motor_temperature_tick = Some(10);
        let zero = encode(
            &status,
            &Preferences::default(),
            10,
            0,
            false,
            crate::motor::mode::MotorProtocol::BafangCan,
        );
        assert_ne!(
            u32::from_le_bytes(zero[4..8].try_into().unwrap()) & (1 << 7),
            0
        );
        assert_eq!(&zero[40..42], &[0, 0]);
    }
    #[test]
    fn pending_restart_protocol_is_not_reported_as_the_active_backend() {
        use crate::motor::mode::MotorProtocol;
        let mut preferences = Preferences::default();
        preferences.settings.motor_protocol = MotorProtocol::BbsFw;
        let bytes = encode(
            &BikeStatus::default(),
            &preferences,
            0,
            0,
            false,
            MotorProtocol::TongshengUart,
        );
        assert_eq!(bytes[2], MotorProtocol::TongshengUart as u8);
    }
}
