//! Original V32 BMS responses, kept separate from motor riding telemetry.
use super::codec::{Block, Query};
use crate::motor::battery_info::*;

pub fn accept(info: &mut BatteryInfo, query: Query, block: Block, now: u32) {
    let data = block.bytes();
    match query {
        Query::Block60 if data.len() == 26 => {
            let word = |i| u16::from_le_bytes([data[i], data[i + 1]]);
            info.measurements = Some(Sample {
                received: now,
                value: BatteryMeasurements {
                    temperature_tenths_c: Some(word(0) as i16),
                    voltage_uv: Some(word(6) as u32 * 2500),
                    current_ma: Some((word(8) as i16) as i32 * 2),
                    remaining_mah: Some(word(12) as u32 * 2),
                    full_mah: Some(word(14) as u32 * 2),
                    relative_percent: (data[16] <= 100).then_some(data[16]),
                    absolute_percent: (data[17] <= 100).then_some(data[17]),
                    cycles: Some(word(18)),
                },
            });
        }
        Query::Block61 if data.len() <= 40 && data.len() % 2 == 0 => {
            let mut cells = CellVoltages {
                millivolts: [0; 20],
                count: (data.len() / 2) as u8,
            };
            for (destination, pair) in cells.millivolts.iter_mut().zip(data.chunks_exact(2)) {
                *destination = u16::from_le_bytes([pair[0], pair[1]]);
            }
            info.cells = Some(Sample {
                received: now,
                value: cells,
            });
        }
        Query::Block63 => {
            if let Some(value) = VersionText::from_wire(data) {
                info.software = Some(value);
            }
        }
        Query::Block64 => {
            if let Some(value) = VersionText::from_wire(data) {
                info.hardware = Some(value);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::super::codec::Reply;
    use super::*;
    fn deliver(info: &mut BatteryInfo, query: Query, bytes: &[u8], now: u32) {
        let Some(Reply::Block(_, block)) = query.decode(bytes, 260) else {
            panic!("Invalid fixture")
        };
        accept(info, query, block, now);
    }
    #[test]
    fn original_bms_units_signed_fields_empty_cells_and_versions() {
        let mut info = BatteryInfo::default();
        let mut data = [0u8; 27];
        let fields = [
            (0, (-123i16) as u16),
            (6, 20800),
            (8, (-1500i16) as u16),
            (12, 3500),
            (14, 5000),
            (18, 321),
        ];
        for (offset, value) in fields {
            data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        }
        data[16] = 70;
        data[17] = 65;
        deliver(&mut info, Query::Block60, &data, u32::MAX - 20);
        let sample = info.measurements.unwrap();
        let m = sample.value;
        assert_eq!(m.temperature_tenths_c, Some(-123));
        assert_eq!(m.voltage_uv, Some(52_000_000));
        assert_eq!(m.current_ma, Some(-3000));
        assert_eq!(m.remaining_mah, Some(7000));
        assert_eq!(m.full_mah, Some(10000));
        assert_eq!(m.relative_percent, Some(70));
        assert_eq!(m.absolute_percent, Some(65));
        assert_eq!(m.cycles, Some(321));
        assert!(sample.fresh(10, 640));
        assert!(!sample.fresh(620, 640));
        data[16] = 255;
        data[17] = 101;
        deliver(&mut info, Query::Block60, &data, 0);
        assert_eq!(info.measurements.unwrap().value.relative_percent, None);
        assert_eq!(
            info.measurements.unwrap().value.voltage_uv,
            Some(52_000_000)
        );
        deliver(
            &mut info,
            Query::Block61,
            &[2, 0x68, 0x10, 0x5e, 0x10, 0xe8],
            1,
        );
        assert_eq!(&info.cells.unwrap().value.millivolts[..2], &[4200, 4190]);
        deliver(&mut info, Query::Block61, &[0, 0], 2);
        assert_eq!(info.cells.unwrap().value.count, 0);
        deliver(&mut info, Query::Block63, &[3, b'1', b'.', b'2', 0], 3);
        deliver(&mut info, Query::Block64, &[2, b'A', b'1', 0], 3);
        assert_eq!(info.software.unwrap().text(), "1.2");
        assert_eq!(info.hardware.unwrap().text(), "A1");
        deliver(&mut info, Query::Block63, &[1, b'\n', 0], 4);
        assert_eq!(info.software.unwrap().text(), "1.2");
    }
    #[test]
    fn monitor_reads_on_entry_refreshes_only_while_open_and_does_not_identify_bms() {
        let mut monitor = Monitor::default();
        let mut queries = Vec::new();
        monitor.service(false, 0, |q| queries.push(q));
        assert!(queries.is_empty());
        monitor.service(true, 10, |q| queries.push(q));
        assert_eq!(
            queries,
            vec![
                Query::Block60,
                Query::Block61,
                Query::Block63,
                Query::Block64
            ]
        );
        queries.clear();
        monitor.service(true, 137, |q| queries.push(q));
        assert!(queries.is_empty());
        monitor.service(true, 138, |q| queries.push(q));
        assert!(queries.is_empty());
        queries.clear();
        monitor.service(true, 650, |q| queries.push(q));
        assert_eq!(queries, vec![Query::Block60, Query::Block61]);
        queries.clear();
        monitor.service(false, 1000, |q| queries.push(q));
        assert!(queries.is_empty());
        monitor.service(true, 1100, |q| queries.push(q));
        assert_eq!(queries.len(), 4);
        assert!(!queries.contains(&Query::Block62));
    }
}

/// Enabling the page schedules immediate reads; background riding traffic
/// remains owned by the same client and cannot interleave response bytes.
#[derive(Default)]
pub struct Monitor {
    active: bool,
    next_refresh: u32,
}
impl Monitor {
    pub fn service(&mut self, active: bool, now: u32, mut request: impl FnMut(Query)) {
        let entering = active && !self.active;
        self.active = active;
        if !active {
            return;
        }
        if entering || (now.wrapping_sub(self.next_refresh) as i32) >= 0 {
            request(Query::Block60);
            request(Query::Block61);
            // Match V32's five-second BMS cadence; UART is only 1200 baud
            // and must keep room for assist, speed and fault traffic.
            self.next_refresh = now.wrapping_add(5 * 128);
        }
        if entering {
            request(Query::Block63);
            request(Query::Block64);
        }
    }
}
