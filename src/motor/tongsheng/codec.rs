//! Original EKD01 UART TSE N22 byte format; no OSF extensions.
pub const TX_HEADER: u8 = 0x59;
pub const RX_HEADER: u8 = 0x43;
pub const EXTENSION_HEADER: u8 = 0x46;
pub const WHEEL_MIN_X10: u16 = 60;
pub const WHEEL_MAX_X10: u16 = 340;
// RX stages a changed limit only above 10. Values 6..10 require a wheel
// change as well, so they cannot be reliably selected as independent settings.
pub const LIMIT_MIN_KMH: u8 = 11;
pub const LIMIT_MAX_KMH: u8 = 99;
pub const STATUS_BMS_FRESH: u8 = 1 << 1;

pub fn valid_settings(limit_x100: u16, wheel_x10: u16) -> bool {
    (LIMIT_MIN_KMH as u16 * 100..=LIMIT_MAX_KMH as u16 * 100).contains(&limit_x100)
        && limit_x100 % 100 == 0
        && (WHEEL_MIN_X10..=WHEEL_MAX_X10).contains(&wheel_x10)
        && wheel_x10 % 10 == 0
}

pub fn normalize_settings(limit: u8, wheel: u16) -> (u8, u16) {
    (
        limit.clamp(LIMIT_MIN_KMH, LIMIT_MAX_KMH),
        (wheel / 10 * 10).clamp(WHEEL_MIN_X10, WHEEL_MAX_X10),
    )
}
pub const ASSIST_MASKS: [u8; 6] = [0x10, 0x80, 0x40, 0x02, 0x04, 0x08];
pub const ERROR_CODES: [u8; 12] = [0, 1, 2, 0x14, 4, 0x18, 6, 7, 8, 9, 0x10, 0x30];

#[derive(Default)]
pub struct SpeedDecoder {
    mean: super::super::uart_support::SampleMean<5>,
}
impl SpeedDecoder {
    pub fn update(&mut self, reply: &Reply, wheel: u16) -> u16 {
        let period_ms = reply.period_ms();
        // Original 10160E20 stops immediately without feeding invalid periods
        // into the five-sample mean at 1016B5C8.
        if period_ms == 0 || period_ms >= 0x0e00 {
            return 0;
        }
        let deci_kmh = (wheel as f32 * 7.979645 * 36.0 / period_ms as f32) as u16;
        self.mean.update(deci_kmh).saturating_mul(10)
    }
}

pub struct Command {
    pub assist: u8,
    pub lights: bool,
    pub walk: bool,
    pub wheel_x10: u16,
    pub speed_limit: u8,
}
impl Command {
    pub fn encode(&self) -> [u8; 7] {
        // 10160CDC/101610D4: walk clears all normal assist bits.
        let assist = if self.walk {
            0x20
        } else {
            ASSIST_MASKS[self.assist.min(5) as usize]
        };
        let mut packet = [
            TX_HEADER,
            assist | self.lights as u8,
            0,
            (self.wheel_x10 / 10) as u8,
            0,
            self.speed_limit,
            0,
        ];
        // Raw 0x7160 at original 1016126C is STRB R0,[R4,#5]. Keep byte 4
        // zero: AA there requests a special demand override in the stock motor.
        packet[6] = packet[..6]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        packet
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    pub battery_code: u8,
    pub current_raw: u8,
    pub status: u8,
    pub torque_adc_div8: u8,
    pub error: Option<u8>,
    pub period_2ms: u16,
}
impl Reply {
    pub fn decode(packet: &[u8; 9]) -> Option<Self> {
        let checksum = packet[..8]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        if packet[0] != RX_HEADER || checksum != packet[8] {
            return None;
        }
        Some(Self {
            battery_code: packet[1].min(12),
            current_raw: packet[4],
            status: packet[2],
            torque_adc_div8: packet[3],
            error: ERROR_CODES.get(packet[5] as usize).copied(),
            period_2ms: u16::from_le_bytes([packet[6], packet[7]]),
        })
    }
    pub fn period_ms(&self) -> u32 {
        self.period_2ms as u32 * 2
    }
    pub fn speed_x100(&self, wheel_x10: u16) -> u16 {
        // 10160E20 doubles the period and rejects zero / >= 0E00 ms.
        let period_ms = self.period_ms();
        if period_ms == 0 || period_ms >= 0x0e00 {
            return 0;
        }
        // Original wheel conversion: tenths of an inch * 7.979645 mm.
        let circumference_x1000 = wheel_x10 as u32 * 7_979_645 / 1000;
        (circumference_x1000 as u64 * 360 / (period_ms as u64 * 1000)).min(u16::MAX as u64) as u16
    }
}

/// Stock 46 extension. Raw words deliberately do not claim unverified BMS
/// units (capacity, voltage, cycles or current). BMS fields may be retained by
/// the motor after its battery link becomes stale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extension {
    pub charge_raw: u8,
    pub absolute_raw: u8,
    pub capacity_raw: u16,
    pub temperature_raw: u16,
    pub cycles_raw: u16,
    pub current_raw: u16,
    pub voltage_raw: u16,
    pub torque_difference_div16: u8,
}
impl Extension {
    fn decode(b: &[u8]) -> Self {
        Self {
            charge_raw: b[1],
            absolute_raw: b[2],
            capacity_raw: u16::from_le_bytes([b[3], b[4]]),
            temperature_raw: u16::from_le_bytes([b[5], b[6]]),
            cycles_raw: u16::from_le_bytes([b[7], b[8]]),
            current_raw: u16::from_le_bytes([b[9], b[10]]),
            voltage_raw: u16::from_le_bytes([b[11], b[12]]),
            torque_difference_div16: b[13],
        }
    }
    pub fn battery_temperature_tenths_c(&self) -> Option<i16> {
        // Stock producer: 10 * unsigned BMS temperature byte + 2731.
        // Initial zero is unavailable, rather than a real subzero measurement.
        let value = self.temperature_raw.checked_sub(2731)?;
        (value <= 2550 && value % 10 == 0).then_some(value as i16)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packet {
    Basic(Reply),
    Extension(Extension),
}

#[derive(Default)]
pub struct ReplyParser {
    bytes: [u8; 15],
    length: usize,
    pub malformed: u32,
}
impl ReplyParser {
    pub fn reset(&mut self) {
        self.length = 0;
    }
    pub fn push(&mut self, byte: u8) -> Option<Packet> {
        self.bytes[self.length] = byte;
        self.length += 1;
        while self.length != 0 {
            let needed = match self.bytes[0] {
                RX_HEADER => 9,
                EXTENSION_HEADER => 15,
                _ => {
                    self.discard(1);
                    continue;
                }
            };
            if self.length < needed {
                return None;
            }
            let checksum = self.bytes[..needed - 1]
                .iter()
                .copied()
                .fold(0u8, u8::wrapping_add);
            if checksum != self.bytes[needed - 1] {
                self.malformed = self.malformed.wrapping_add(1);
                self.discard(1);
                continue;
            }
            let packet = if needed == 9 {
                Packet::Basic(Reply::decode(self.bytes[..9].try_into().unwrap()).unwrap())
            } else {
                Packet::Extension(Extension::decode(&self.bytes[..15]))
            };
            self.discard(needed);
            return Some(packet);
        }
        None
    }
    fn discard(&mut self, count: usize) {
        self.bytes.copy_within(count..self.length, 0);
        self.length -= count;
    }
}

/// Original 500-sample battery-code average, followed by 100/12 scaling.
pub struct BatteryFilter {
    codes: [u8; 500],
    sum: u32,
    count: usize,
    next: usize,
}
impl Default for BatteryFilter {
    fn default() -> Self {
        Self {
            codes: [0; 500],
            sum: 0,
            count: 0,
            next: 0,
        }
    }
}
impl BatteryFilter {
    pub fn update(&mut self, code: u8) -> u8 {
        if self.count == 500 {
            self.sum -= self.codes[self.next] as u32;
        } else {
            self.count += 1;
        }
        self.codes[self.next] = code.min(12);
        self.sum += self.codes[self.next] as u32;
        self.next = (self.next + 1) % 500;
        let rounded_code = (self.sum + self.count as u32 / 2) / self.count as u32;
        ((rounded_code * 100 + 6) / 12) as u8
    }
}

#[derive(Default)]
pub struct TravelIntegrator {
    tick: Option<u32>,
    speed: u16,
    remainder: u64,
}
impl TravelIntegrator {
    pub fn observe(&mut self, speed: u16, now: u32) -> u32 {
        let elapsed = self.tick.map_or(0, |old| now.wrapping_sub(old));
        self.tick = Some(now);
        let previous = self.speed;
        self.speed = speed;
        if elapsed >= 384 {
            return 0;
        } // Never integrate an unobserved link outage.
        self.remainder += previous as u64 * elapsed as u64;
        let metres = self.remainder / (360 * 128);
        self.remainder %= 360 * 128;
        metres as u32
    }
}

/// 10160D94/1016B544: raw current * pack decivolts * 0.02,
/// truncated before the ten-sample, nearest-integer moving average.
#[derive(Default)]
pub struct PowerFilter {
    samples: [u16; 10],
    sum: u32,
    count: usize,
    next: usize,
}
impl PowerFilter {
    pub fn update(&mut self, raw: u8, decivolts: u16) -> u16 {
        let watts = (raw as u32 * decivolts as u32 / 50).min(u16::MAX as u32) as u16;
        if self.count == 10 {
            self.sum -= self.samples[self.next] as u32;
        } else {
            self.count += 1;
        }
        self.samples[self.next] = watts;
        self.sum += watts as u32;
        self.next = (self.next + 1) % 10;
        ((self.sum + self.count as u32 / 2) / self.count as u32) as u16
    }
}
