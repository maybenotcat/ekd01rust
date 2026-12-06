//! Stock battery extension validity; never treats battery data as motor temperature.
use super::codec::{Extension, Reply, STATUS_BMS_FRESH};
use crate::motor::battery_info::{BatteryInfo, BatteryMeasurements, MeasurementFields, Sample};

const LINK_LIFETIME: u32 = 384;

#[derive(Default)]
pub struct BatteryState {
    basic: Option<Sample<(u8, u8)>>,
    extension: Option<Sample<Extension>>,
}
impl BatteryState {
    pub fn basic(&mut self, reply: &Reply, percent: u8, now: u32) {
        self.basic = Some(Sample {
            value: (reply.status, percent),
            received: now,
        });
    }
    pub fn extension(&mut self, extension: Extension, now: u32) {
        self.extension = Some(Sample {
            value: extension,
            received: now,
        });
    }
    pub fn publish(&self, out: &mut BatteryInfo, now: u32) {
        out.capabilities.measurements = true;
        out.measurement_fields = Some(MeasurementFields::CHARGE | MeasurementFields::TEMPERATURE);
        let Some(basic) = self.basic.filter(|s| s.fresh(now, LINK_LIFETIME)) else {
            out.measurements = None;
            return;
        };
        // The motor supplies only aggregate BMS freshness. Individual words may
        // be old; no voltage/capacity/current units or per-field freshness are invented.
        let temperature = self
            .extension
            .filter(|s| s.fresh(now, LINK_LIFETIME) && basic.value.0 & STATUS_BMS_FRESH != 0)
            .and_then(|s| s.value.battery_temperature_tenths_c());
        out.measurements = Some(Sample {
            received: basic.received,
            value: BatteryMeasurements {
                relative_percent: Some(basic.value.1),
                temperature_tenths_c: temperature,
                ..BatteryMeasurements::default()
            },
        });
    }
}
