//! Arithmetic and fault publication shared by native UART backends only.
use crate::telemetry::Telemetry;

pub const COMMUNICATION_ERROR: u8 = 0x30;
pub const LINK_TIMEOUT_TICKS: u32 = 3 * 128;

pub struct SampleMean<const N: usize> {
    samples: [u16; N],
    sum: u32,
    count: usize,
    next: usize,
}
impl<const N: usize> Default for SampleMean<N> {
    fn default() -> Self {
        Self {
            samples: [0; N],
            sum: 0,
            count: 0,
            next: 0,
        }
    }
}
impl<const N: usize> SampleMean<N> {
    pub fn update(&mut self, sample: u16) -> u16 {
        if self.count == N {
            self.sum -= self.samples[self.next] as u32;
        } else {
            self.count += 1;
        }
        self.samples[self.next] = sample;
        self.sum += sample as u32;
        self.next = (self.next + 1) % N;
        (self.sum / self.count as u32) as u16
    }
}

/// Carry sub-tick fractions instead of rounding every 100/200 ms interval up.
pub struct Cadence {
    milliseconds: u32,
    fraction: u32,
}
impl Cadence {
    pub const fn new(milliseconds: u32) -> Self {
        Self {
            milliseconds,
            fraction: 0,
        }
    }
    pub fn after(&mut self, now: u32) -> u32 {
        self.fraction += self.milliseconds * 128;
        let ticks = self.fraction / 1000;
        self.fraction %= 1000;
        now.wrapping_add(ticks)
    }
}

pub fn circumference(wheel_tenths_inch: u16) -> u16 {
    (wheel_tenths_inch as f32 * 7.979645) as u16
}

pub fn publish_error(t: &mut Telemetry, error: u8) {
    let error = error as u32;
    if t.error == error {
        return;
    }
    t.error = error;
    t.error_serial = t.error_serial.wrapping_add(1);
    if error != 0 && t.errors[0] != error {
        t.errors.copy_within(0..9, 1);
        t.errors[0] = error;
        t.history_serial = t.history_serial.wrapping_add(1);
    }
}

/// A missing link must neither erase a motor fault nor become a permanent fault.
pub struct LinkState {
    last_activity: u32,
    disconnected: bool,
    motor_error: u8,
}
impl LinkState {
    pub const fn new(now: u32) -> Self {
        Self {
            last_activity: now,
            disconnected: false,
            motor_error: 0,
        }
    }
    pub fn activity(&mut self, now: u32, t: &mut Telemetry) {
        self.last_activity = now;
        if self.disconnected {
            self.disconnected = false;
            publish_error(t, self.motor_error);
            crate::soc::DebugUart::log("[UART MOTOR] LINK_RECOVERED\n");
        }
    }
    pub fn motor_error(&mut self, t: &mut Telemetry, error: u8) {
        self.motor_error = error;
        if !self.disconnected {
            publish_error(t, error);
        }
    }
    pub fn service(&mut self, now: u32, t: &mut Telemetry) {
        if !self.disconnected && now.wrapping_sub(self.last_activity) >= LINK_TIMEOUT_TICKS {
            self.disconnected = true;
            publish_error(t, COMMUNICATION_ERROR);
            crate::soc::DebugUart::log("[UART MOTOR] LINK_TIMEOUT; ERROR=30\n");
        }
    }
}
