use super::bafang_can::transfer::{AdvancedView, RequestResult};
use crate::{protocol::CanFrame, telemetry::Telemetry};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BasicStatus {
    #[default]
    Idle,
    Reading,
    Loaded,
    Queued,
    Sent,
    Verified,
    Timeout,
    BadValues,
    Offline,
    Busy,
    Neutral,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_check_keeps_link_and_busy_guards_without_assist_restrictions() {
        let mut status = BikeStatus {
            active: true,
            motor_rx: 1,
            last_motor_rx: 100,
            assist: 5,
            ..Default::default()
        };
        assert_eq!(
            status.request_check(100, false, true),
            RequestResult::Accepted
        );
        assert_eq!(status.request_check(100, true, true), RequestResult::Busy);
        assert_eq!(
            status.request_check(500, false, true),
            RequestResult::Offline
        );
        status.stop_requested = true;
        assert_eq!(
            status.request_check(100, false, true),
            RequestResult::Offline
        );
    }
}
#[derive(Clone, Copy, Default)]
pub struct BikeStatus {
    pub battery_info: super::battery_info::BatteryInfo,
    pub rx: u32,
    pub tx: u32,
    pub malformed: u32,
    pub uart_errors: u32,
    pub last_id: u32,
    pub last_rx: u32,
    pub motor_rx: u32,
    pub last_motor_rx: u32,
    pub mcu_rx: u32,
    pub mcu_voltage_mv: u32,
    pub mcu_voltage_tick: u32,
    pub mcu_voltage_valid: bool,
    pub mcu_version: [u8; 5],
    pub mcu_version_valid: bool,
    pub basic_state: BasicStatus,
    pub requested_basic: [u16; 3],
    pub basic_sent: u32,
    pub levels: u8,
    pub assist: u8,
    pub lights: bool,
    pub active: bool,
    pub stop_requested: bool,
    pub stopped: bool,
    pub last_frame: CanFrame,
    pub telemetry: Telemetry,
    pub advanced: AdvancedView,
    pub power_mode: u8,
    pub basic_result: RequestResult,
}
impl BikeStatus {
    pub fn can_online(&self, now: u32) -> bool {
        self.rx != 0 && now.wrapping_sub(self.last_rx) < 384
    }
    pub fn motor_online(&self, now: u32) -> bool {
        self.motor_rx != 0 && now.wrapping_sub(self.last_motor_rx) < 384
    }
    pub fn voltage_fresh(&self, now: u32) -> bool {
        self.mcu_voltage_valid && now.wrapping_sub(self.mcu_voltage_tick) < 384
    }
    pub(super) fn request_check(
        &self,
        now: u32,
        busy: bool,
        require_motor_online: bool,
    ) -> RequestResult {
        if busy {
            RequestResult::Busy
        } else if !self.active
            || self.stop_requested
            || self.stopped
            || require_motor_online && !self.motor_online(now)
        {
            RequestResult::Offline
        } else {
            RequestResult::Accepted
        }
    }
}
