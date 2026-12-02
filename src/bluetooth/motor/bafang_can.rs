use crate::motor::{
    bafang_can::{
        settings::{BlockId, Parameter},
        transfer::{RequestResult, TransferStatus},
    },
    client::{BasicStatus, BikeStatus, MotorClient},
};
use alloc::vec::Vec;
use ekd01_app_protocol::Status;

#[derive(Default)]
pub struct CanSettings {
    basic: Option<[u16; 3]>,
    revision: u32,
}
impl CanSettings {
    fn observe(&mut self, status: &BikeStatus) {
        let t = &status.telemetry;
        let values = [t.limit, t.wheel, t.circumference];
        if t.valid & 4 != 0 && self.basic != Some(values) {
            self.basic = Some(values);
            self.revision = self.revision.wrapping_add(1).max(1);
        }
    }
    pub fn snapshot(
        &mut self,
        motor: &MotorClient,
        target: u8,
        levels: u8,
    ) -> Result<Vec<u8>, Status> {
        let status = motor.status();
        self.observe(status);
        let mut bytes = alloc::vec![1, 0, target, 0, 0, 0, 0, 0];
        if target == 0 {
            bytes[3] = match status.basic_state {
                BasicStatus::Idle => 0,
                BasicStatus::Reading => 1,
                BasicStatus::Loaded => 2,
                BasicStatus::Queued | BasicStatus::Sent => 3,
                BasicStatus::Verified => 5,
                BasicStatus::Timeout => 6,
                BasicStatus::BadValues | BasicStatus::Neutral => 7,
                BasicStatus::Offline => 9,
                BasicStatus::Busy => 10,
            };
            bytes[4..8].copy_from_slice(&self.revision.to_le_bytes());
            bytes.push((status.telemetry.valid & 4 != 0) as u8);
            bytes.push(levels);
            for value in [
                status.telemetry.limit,
                status.telemetry.wheel,
                status.telemetry.circumference,
            ] {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
        } else {
            let id = block(target)?;
            let view = &status.advanced;
            let snapshot = if id == BlockId::AssistLimits {
                &view.limits
            } else {
                &view.start
            };
            bytes[3] = if view.requested_block == Some(id) || view.block_id == Some(id) {
                match view.state {
                    TransferStatus::Idle => 0,
                    TransferStatus::Reading => 1,
                    TransferStatus::Ready => 2,
                    TransferStatus::Writing => 3,
                    TransferStatus::Verifying => 4,
                    TransferStatus::Verified => 5,
                    TransferStatus::Timeout => 6,
                    TransferStatus::BadBlock | TransferStatus::Neutral => 7,
                    TransferStatus::Mismatch => 8,
                    TransferStatus::Offline => 9,
                    TransferStatus::Busy => 10,
                }
            } else if motor.busy() {
                10
            } else if snapshot.valid {
                2
            } else {
                0
            };
            if motor.busy() && !matches!(bytes[3], 1 | 3 | 4) {
                bytes[3] = 10;
            }
            bytes[4..8].copy_from_slice(&snapshot.revision.to_le_bytes());
            bytes.push(snapshot.valid as u8);
            bytes.push(levels);
            bytes.extend_from_slice(&snapshot.block.bytes);
        }
        Ok(bytes)
    }
    pub fn read(
        &mut self,
        motor: &mut MotorClient,
        request: &[u8],
        levels: u8,
        now: u32,
    ) -> Result<Vec<u8>, Status> {
        if request.len() != 3 || request[0] != 0 || request[2] > 1 {
            return Err(Status::Invalid);
        }
        let target = request[1];
        if target > 2 {
            return Err(Status::Unsupported);
        }
        if request[2] == 1 {
            accepted(if target == 0 {
                motor.read_basic(now)
            } else {
                motor.read_block(block(target)?, now)
            })?;
        }
        let mut bytes = self.snapshot(motor, target, levels)?;
        if request[2] == 1 {
            bytes[3] = 1;
            bytes[8] = 0;
        }
        Ok(bytes)
    }
    pub fn write(
        &mut self,
        motor: &mut MotorClient,
        request: &[u8],
        levels: u8,
        now: u32,
    ) -> Result<Vec<u8>, Status> {
        if request.len() < 6 || request[0] != 0 {
            return Err(Status::Invalid);
        }
        if motor.busy() {
            return Err(Status::Busy);
        }
        let target = request[1];
        let revision = u32::from_le_bytes(request[2..6].try_into().unwrap());
        self.observe(motor.status());
        if target == 0 {
            if request.len() != 12 {
                return Err(Status::Invalid);
            }
            if self.basic.is_none()
                || !matches!(
                    motor.status().basic_state,
                    BasicStatus::Loaded | BasicStatus::Verified
                )
            {
                return Err(Status::Busy);
            }
            if revision != self.revision {
                return Err(Status::Conflict);
            }
            let value =
                |offset| u16::from_le_bytes(request[offset..offset + 2].try_into().unwrap());
            accepted(motor.apply_basic([value(6), value(8), value(10)], now))?;
        } else {
            let id = block(target)?;
            if request.len() != 10 || request[6] != levels {
                return Err(Status::Invalid);
            }
            let view = &motor.status().advanced;
            let snapshot = if id == BlockId::AssistLimits {
                view.limits
            } else {
                view.start
            };
            if !snapshot.valid {
                return Err(Status::Busy);
            }
            if revision != snapshot.revision {
                return Err(Status::Conflict);
            }
            let parameter = match (target, request[7]) {
                (1, 0) => Parameter::Current,
                (1, 1) => Parameter::Speed,
                (2, 0) => Parameter::Start,
                _ => return Err(Status::Invalid),
            };
            let mut draft = snapshot.block;
            if !draft.set(parameter, levels, request[8], request[9]) {
                return Err(Status::Invalid);
            }
            accepted(motor.apply_block(id, draft, revision, now))?;
        }
        let mut bytes = self.snapshot(motor, target, levels)?;
        bytes[3] = 3; // Accepted is not verified; the client must poll readback.
        Ok(bytes)
    }
}
fn block(target: u8) -> Result<BlockId, Status> {
    match target {
        1 => Ok(BlockId::AssistLimits),
        2 => Ok(BlockId::StartResponse),
        _ => Err(Status::Unsupported),
    }
}
fn accepted(result: RequestResult) -> Result<(), Status> {
    match result {
        RequestResult::Accepted => Ok(()),
        RequestResult::Busy => Err(Status::Busy),
        RequestResult::Offline => Err(Status::Offline),
        RequestResult::Invalid | RequestResult::NeedsNeutral => Err(Status::Invalid),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn basic_revisions_only_follow_valid_controller_values() {
        let mut bridge = CanSettings::default();
        let mut status = BikeStatus::default();
        bridge.observe(&status);
        assert_eq!(bridge.revision, 0);
        status.telemetry.valid |= 4;
        status.telemetry.limit = 2500;
        status.telemetry.wheel = 260;
        status.telemetry.circumference = 2075;
        bridge.observe(&status);
        assert_eq!(bridge.revision, 1);
        bridge.observe(&status);
        assert_eq!(bridge.revision, 1);
        status.telemetry.wheel = 280;
        bridge.observe(&status);
        assert_eq!(bridge.revision, 2);
        status.telemetry.valid = 0;
        bridge.observe(&status);
        assert_eq!(bridge.revision, 2);
        assert!(block(3).is_err());
        assert_eq!(accepted(RequestResult::Offline), Err(Status::Offline));
        assert_eq!(accepted(RequestResult::Busy), Err(Status::Busy));
    }
}
