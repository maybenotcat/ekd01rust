//! Original EKD01 UART TSE N22 byte format; no OSF extensions.
pub const TX_HEADER: u8 = 0x59;
pub const RX_HEADER: u8 = 0x43;
pub const ASSIST_MASKS: [u8; 6] = [0x10, 0x80, 0x40, 0x02, 0x04, 0x08];
pub const ERROR_CODES: [u8; 12] = [0, 1, 2, 0x14, 4, 0x18, 6, 7, 8, 9, 0x10, 0x30];

#[derive(Default)]
pub struct SpeedDecoder {
    mean: super::super::uart_support::SampleMean<5>,
}
impl SpeedDecoder {
    pub fn update(&mut self, reply: &Reply, wheel: u16) -> u16 {
        let period_ms = reply.half_ms_period as u32 * 2;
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
            self.speed_limit,
            0,
            0,
        ];
        // 10161238 writes limit at offset FOUR. Do not use OSF's offset five.
        packet[6] = packet[..6]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        packet
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    pub battery_code: u8,
    pub power_raw: u8,
    pub error: Option<u8>,
    pub half_ms_period: u16,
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
            power_raw: packet[4],
            error: ERROR_CODES.get(packet[5] as usize).copied(),
            half_ms_period: u16::from_le_bytes([packet[6], packet[7]]),
        })
    }
    pub fn speed_x100(&self, wheel_x10: u16) -> u16 {
        // 10160E20 doubles the period and rejects zero / >= 0E00 ms.
        let period_ms = self.half_ms_period as u32 * 2;
        if period_ms == 0 || period_ms >= 0x0e00 {
            return 0;
        }
        // Original wheel conversion: tenths of an inch * 7.979645 mm.
        let circumference_x1000 = wheel_x10 as u32 * 7_979_645 / 1000;
        (circumference_x1000 as u64 * 360 / (period_ms as u64 * 1000)).min(u16::MAX as u64) as u16
    }
}

#[derive(Default)]
pub struct ReplyParser {
    bytes: [u8; 9],
    length: usize,
    pub malformed: u32,
}
impl ReplyParser {
    pub fn reset(&mut self) {
        self.length = 0;
    }
    pub fn push(&mut self, byte: u8) -> Option<Reply> {
        if self.length == 0 && byte != RX_HEADER {
            return None;
        }
        self.bytes[self.length] = byte;
        self.length += 1;
        if self.length != self.bytes.len() {
            return None;
        }
        let reply = Reply::decode(&self.bytes);
        if reply.is_some() {
            self.length = 0;
        } else {
            self.malformed = self.malformed.wrapping_add(1);
            // Preserve a possible start from a fragmented/corrupt stream.
            let next = self.bytes[1..]
                .iter()
                .position(|b| *b == RX_HEADER)
                .map(|i| i + 1);
            self.length = next.map_or(0, |offset| {
                self.bytes.copy_within(offset.., 0);
                9 - offset
            });
        }
        reply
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
