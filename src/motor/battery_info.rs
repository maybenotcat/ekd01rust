//! Backend-neutral, read-only battery information. Missing data is not zero.
bitflags::bitflags! {
    #[derive(Clone, Copy)]
    pub struct MeasurementFields:u8 {
        const VOLTAGE=1;const CHARGE=2;const CURRENT=4;const TEMPERATURE=8;
        const REMAINING=16;const FULL=32;const ABSOLUTE=64;const CYCLES=128;
    }
}
#[derive(Clone, Copy, Default)]
pub struct BatteryCapabilities {
    pub measurements: bool,
    pub cells: bool,
    pub versions: bool,
}
#[derive(Clone, Copy)]
pub struct Sample<T> {
    pub value: T,
    pub received: u32,
}
impl<T> Sample<T> {
    pub fn fresh(&self, now: u32, lifetime: u32) -> bool {
        now.wrapping_sub(self.received) < lifetime
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BatteryMeasurements {
    pub temperature_tenths_c: Option<i16>,
    pub voltage_uv: Option<u32>,
    pub current_ma: Option<i32>,
    pub remaining_mah: Option<u32>,
    pub full_mah: Option<u32>,
    pub relative_percent: Option<u8>,
    pub absolute_percent: Option<u8>,
    pub cycles: Option<u16>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellVoltages {
    pub millivolts: [u16; 20],
    pub count: u8,
}
#[derive(Clone, Copy)]
pub struct VersionText {
    bytes: [u8; 20],
    length: u8,
}
impl VersionText {
    pub fn from_wire(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > 20 {
            return None;
        }
        let length = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
        if length == 0 {
            return None;
        }
        // Original version fields are byte strings. Reject control characters
        // and invalid UTF-8 instead of letting them alter the menu layout.
        let text = core::str::from_utf8(&bytes[..length]).ok()?;
        if text.chars().any(char::is_control) {
            return None;
        }
        let mut value = Self {
            bytes: [0; 20],
            length: length as u8,
        };
        value.bytes[..length].copy_from_slice(&bytes[..length]);
        Some(value)
    }
    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.length as usize]).unwrap_or("")
    }
}
#[derive(Clone, Copy, Default)]
pub struct BatteryInfo {
    /// None preserves full measurement support for existing backends.
    pub measurement_fields: Option<MeasurementFields>,
    pub capabilities: BatteryCapabilities,
    pub measurements: Option<Sample<BatteryMeasurements>>,
    pub cells: Option<Sample<CellVoltages>>,
    pub software: Option<VersionText>,
    pub hardware: Option<VersionText>,
}
impl BatteryInfo {
    pub const ROWS_PER_PAGE: usize = 5;
    pub fn row_count(&self) -> usize {
        (if self.capabilities.measurements {
            self.measurement_fields
                .map_or(8, |f| f.bits().count_ones() as usize)
        } else {
            2
        }) + if self.capabilities.cells {
            1 + self.cells.map_or(0, |s| s.value.count as usize)
        } else {
            0
        } + if self.capabilities.versions { 2 } else { 0 }
    }
    pub fn page_count(&self) -> usize {
        self.row_count().div_ceil(Self::ROWS_PER_PAGE).max(1)
    }
}
