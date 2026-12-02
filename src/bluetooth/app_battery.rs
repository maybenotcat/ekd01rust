//! Read-only battery snapshot, with the same lifetimes as the physical battery page.
use crate::{motor::client::BikeStatus, preferences::Preferences};

pub fn encode(status: &BikeStatus, preferences: &Preferences, now: u32) -> [u8; 120] {
    let info = &status.battery_info;
    let mut bytes = [0; 120];
    bytes[0] = 1;
    bytes[1] = info.capabilities.measurements as u8
        | ((info.capabilities.cells as u8) << 1)
        | ((info.capabilities.versions as u8) << 2);
    bytes[2] = if info.capabilities.measurements {
        info.measurement_fields.map_or(255, |fields| fields.bits())
    } else {
        3
    };
    let values = if info.capabilities.measurements {
        let measurements = info
            .measurements
            .as_ref()
            .filter(|sample| sample.fresh(now, 10 * 128))
            .map(|sample| &sample.value);
        if let Some(m) = measurements {
            [
                m.voltage_uv.map(|v| v as i32),
                m.relative_percent.filter(|v| *v <= 100).map(i32::from),
                m.current_ma,
                m.temperature_tenths_c.map(i32::from),
                m.remaining_mah.map(|v| v as i32),
                m.full_mah.map(|v| v as i32),
                m.absolute_percent.filter(|v| *v <= 100).map(i32::from),
                m.cycles.map(i32::from),
            ]
        } else {
            [None; 8]
        }
    } else {
        let voltage_mv = if status.telemetry.electric_fresh(now) {
            Some(status.telemetry.voltage as u32 * 10)
        } else if status.voltage_fresh(now) {
            Some(status.mcu_voltage_mv)
        } else {
            None
        };
        [
            voltage_mv
                .and_then(|v| v.checked_mul(1000))
                .map(|v| v as i32),
            preferences
                .settings
                .battery_source
                .percentage(status, now)
                .map(i32::from),
            None,
            None,
            None,
            None,
            None,
            None,
        ]
    };
    for (index, value) in values.iter().enumerate() {
        if let Some(value) = value.filter(|_| bytes[2] & (1 << index) != 0) {
            bytes[3] |= 1 << index;
            bytes[8 + index * 4..12 + index * 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    if info.capabilities.cells {
        if let Some(sample) = &info.cells {
            bytes[5] = sample.value.count.min(20);
            if sample.fresh(now, 15 * 128) {
                bytes[4] = 1;
                for (index, value) in sample.value.millivolts[..bytes[5] as usize]
                    .iter()
                    .enumerate()
                {
                    bytes[40 + index * 2..42 + index * 2].copy_from_slice(&value.to_le_bytes());
                }
            }
        }
    }
    if info.capabilities.versions {
        for (index, version) in [info.software.as_ref(), info.hardware.as_ref()]
            .iter()
            .enumerate()
        {
            if let Some(version) = version {
                let text = version.text().as_bytes();
                bytes[6 + index] = text.len() as u8;
                bytes[80 + index * 20..80 + index * 20 + text.len()].copy_from_slice(text);
            }
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motor::battery_info::{
        BatteryMeasurements, CellVoltages, MeasurementFields, Sample,
    };
    #[test]
    fn no_bms_uses_only_fresh_display_voltage_and_charge() {
        let mut status = BikeStatus::default();
        status.mcu_voltage_valid = true;
        status.mcu_voltage_tick = 10;
        status.mcu_voltage_mv = 52000;
        status.telemetry.battery_tick = Some(10);
        status.telemetry.battery = 0;
        let bytes = encode(&status, &Preferences::default(), 11);
        assert_eq!(bytes[1], 0);
        assert_eq!(bytes[2], 3);
        assert_eq!(bytes[3], 3);
        assert_eq!(
            u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
            52_000_000
        );
        assert_eq!(u32::from_le_bytes(bytes[12..16].try_into().unwrap()), 0);
        let stale = encode(&status, &Preferences::default(), 30 * 128);
        assert_eq!(stale[3], 0);
    }
    #[test]
    fn stale_measurements_keep_capabilities_and_cell_rows_but_blank_values() {
        let mut status = BikeStatus::default();
        status.battery_info.capabilities.measurements = true;
        status.battery_info.capabilities.cells = true;
        status.battery_info.measurement_fields =
            Some(MeasurementFields::VOLTAGE | MeasurementFields::TEMPERATURE);
        status.battery_info.measurements = Some(Sample {
            received: 10,
            value: BatteryMeasurements {
                voltage_uv: Some(52_000_000),
                temperature_tenths_c: Some(0),
                ..Default::default()
            },
        });
        status.battery_info.cells = Some(Sample {
            received: 10,
            value: CellVoltages {
                count: 2,
                millivolts: [4000; 20],
            },
        });
        let fresh = encode(&status, &Preferences::default(), 11);
        assert_eq!(fresh[2], 9);
        assert_eq!(fresh[3], 9);
        assert_eq!(fresh[4], 1);
        assert_eq!(fresh[5], 2);
        let stale = encode(&status, &Preferences::default(), 20 * 128);
        assert_eq!(stale[2], 9);
        assert_eq!(stale[3], 0);
        assert_eq!(stale[4], 0);
        assert_eq!(stale[5], 2);
        assert!(stale[8..80].iter().all(|v| *v == 0));
    }
}
