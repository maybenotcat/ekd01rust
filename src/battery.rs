//! Display-only charge estimation; never changes controller settings.
use crate::motor::client::BikeStatus;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum BatterySource {
    #[default]
    Can = 0,
    Nmc48 = 1,
    Nmc52 = 2,
    Nmc15S = 3,
    Nmc16S = 4,
}
impl BatterySource {
    pub fn from_id(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::Can),
            1 => Some(Self::Nmc48),
            2 => Some(Self::Nmc52),
            3 => Some(Self::Nmc15S),
            4 => Some(Self::Nmc16S),
            _ => None,
        }
    }
    pub fn next(self, direction: i32) -> Self {
        Self::from_id((self as i32 + direction).rem_euclid(5) as u8).unwrap()
    }
    pub fn percentage(self, status: &BikeStatus, now: u32) -> Option<u8> {
        if self == Self::Can {
            let t = &status.telemetry;
            return (t.battery_fresh(now) && t.battery <= 100).then_some(t.battery);
        }
        let mv = if status.telemetry.electric_fresh(now) {
            status.telemetry.voltage as u32 * 10
        } else if status.voltage_fresh(now) {
            status.mcu_voltage_mv
        } else {
            return None;
        };
        let cells = match self {
            Self::Can => unreachable!(),
            Self::Nmc48 => 13,
            Self::Nmc52 => 14,
            Self::Nmc15S => 15,
            Self::Nmc16S => 16,
        };
        // Reject disconnected supplies and incompatible pack voltages.
        if !(cells * 2500..=cells * 4350).contains(&mv) {
            return None;
        }
        Some(Self::estimate(mv, cells))
    }
    fn estimate(pack_mv: u32, cells: u32) -> u8 {
        // Integer samples of VESC's Samsung 30Q voltage/capacity fit.
        // Numeric curve reference and normalization are documented in docs/battery-gauge.md.
        const CURVE: [(u32, u32); 21] = [
            (3200, 0),
            (3250, 2),
            (3300, 5),
            (3350, 8),
            (3400, 11),
            (3450, 15),
            (3500, 19),
            (3550, 23),
            (3600, 28),
            (3650, 33),
            (3700, 39),
            (3750, 45),
            (3800, 52),
            (3850, 59),
            (3900, 66),
            (3950, 73),
            (4000, 80),
            (4050, 87),
            (4100, 93),
            (4150, 98),
            (4200, 100),
        ];
        if pack_mv <= CURVE[0].0 * cells {
            return 0;
        }
        for pair in CURVE.windows(2) {
            let (low_mv, low_soc) = pair[0];
            let (high_mv, high_soc) = pair[1];
            let width = (high_mv - low_mv) * cells;
            if pack_mv <= high_mv * cells {
                return (low_soc
                    + ((pack_mv - low_mv * cells) * (high_soc - low_soc) + width / 2) / width)
                    as u8;
            }
        }
        100
    }
}
