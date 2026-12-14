//! Stock controller configuration. Group zero belongs to the local display.
use alloc::{vec, vec::Vec};
use crate::motor::{
    bafang_uart::settings::{CalibrationAction, Field, Group, Operation, State, View},
    client::MotorClient,
    mode::MotorProtocol,
};
use ekd01_app_protocol::{Status, opcode};

const STOCK: u8 = MotorProtocol::BafangUart as u8;
const CALIBRATION: u8 = 0xfe;
const PENDING: u8 = 3;

pub fn request(
    motor: &mut MotorClient,
    op: u16,
    data: &[u8],
    now: u32,
) -> Result<Vec<u8>, Status> {
    let [STOCK, group, rest @ ..] = data else {
        return Err(Status::Invalid);
    };
    let read = match *group {
        0x50 => Operation::Read(Group::Identification),
        0x51 => Operation::Read(Group::General),
        0x52 => Operation::Read(Group::Basic),
        0x53 => Operation::Read(Group::Pas),
        0x54 => Operation::Read(Group::Throttle),
        CALIBRATION => Operation::Calibrate(CalibrationAction::Read),
        _ => return Err(Status::Unsupported),
    };
    let view = *motor.stock_view().ok_or(Status::Offline)?;
    let operation = match (op, rest) {
        (opcode::MOTOR_READ, [0]) => None,
        (opcode::MOTOR_READ, [1]) => Some(read),
        (opcode::MOTOR_WRITE, _) => Some(patch(&view, *group, rest)?),
        _ => return Err(Status::Invalid),
    };
    if let Some(operation) = operation {
        if motor.busy() {
            return Err(Status::Busy);
        }
        super::uart_local::accepted(motor.stock_request(operation, now))?;
    }
    // Worker admission precedes publication of its first updated snapshot.
    snapshot(&view, *group, operation.is_some() || motor.busy())
}

fn patch(view: &View, group: u8, data: &[u8]) -> Result<Operation, Status> {
    let Some((revision, edit)) = data.split_first_chunk::<4>() else {
        return Err(Status::Invalid);
    };
    if u32::from_le_bytes(*revision) != view.revision
        || !matches!(view.state, State::Ready | State::Verified)
    {
        return Err(Status::Conflict);
    }
    if group == CALIBRATION {
        let c = view.calibration.ok_or(Status::Conflict)?;
        return Ok(Operation::Calibrate(match edit {
            [2] if c.current < 32 => CalibrationAction::Increase,
            [3] if c.current > -32 => CalibrationAction::Decrease,
            [4] if c.current != c.saved => CalibrationAction::Save,
            _ => return Err(Status::Invalid),
        }));
    }
    let [offset, value] = *edit else {
        return Err(Status::Invalid);
    };
    let mut block = view
        .block
        .filter(|b| b.group as u8 == group && b.group.writable())
        .ok_or(Status::Conflict)?;
    let field = Field::at(block.group, offset as usize).ok_or(Status::Invalid)?;
    if block.get(field) == Some(value) || !block.set(field, value, view.limits()) {
        return Err(Status::Invalid);
    }
    Ok(Operation::Write {
        block,
        revision: view.revision,
    })
}

fn snapshot(view: &View, group: u8, pending: bool) -> Result<Vec<u8>, Status> {
    let mut out = vec![0; 35];
    out[..4].copy_from_slice(&[1, STOCK, group, PENDING]);
    out[4..8].copy_from_slice(&view.revision.to_le_bytes());
    out[8] = view.current_cap.unwrap_or(0);
    out[9] = view.error_field.unwrap_or(255);
    if pending {
        return Ok(out);
    }
    out[3] = match view.state {
        State::Idle => return Err(Status::Conflict),
        State::Queued | State::Reading | State::Writing | State::Verifying => PENDING,
        State::Ready => 2,
        State::Verified => 5,
        State::Timeout => 6,
        State::Invalid => 7,
        State::Mismatch => 8,
    };
    if matches!(view.state, State::Ready | State::Verified) {
        if group == CALIBRATION {
            let c = view.calibration.ok_or(Status::Conflict)?;
            out[10..13].copy_from_slice(&[2, c.saved as u8, c.current as u8]);
        } else {
            let b = view
                .block
                .as_ref()
                .filter(|b| b.group as u8 == group && b.group != Group::Vendor)
                .ok_or(Status::Conflict)?;
            let len = b.bytes().len();
            if 11 + len > out.len() {
                out.resize(11 + len, 0);
            }
            out[10] = len as u8;
            out[11..11 + len].copy_from_slice(b.bytes());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_version_snapshot_exposes_long_string_without_truncation() {
        let version = [b'X'; 255];
        let view = View {
            state: State::Ready,
            block: Block::from_bytes(Group::Identification, &version),
            ..View::default()
        };
        let reply = snapshot(&view, 0x50, false).unwrap();
        assert_eq!(reply[10], 255);
        assert_eq!(&reply[11..], &version);
    }
    use crate::motor::bafang_uart::settings::{Block, Calibration};
    #[test]
    fn stock_patch_checks_revision_group_and_speed() {
        let view = View {
            revision: 7,
            state: State::Ready,
            block: Block::from_bytes(Group::Pas, &[88; 11]),
            ..View::default()
        };
        for (group, revision, value) in [(0x54, 7, 40), (0x53, 6, 40), (0x53, 7, 41), (0x53, 7, 14)]
        {
            assert!(patch(&view, group, &[revision, 0, 0, 0, 2, value]).is_err());
        }
        for speed in [15, 40, 255] {
            let Operation::Write { block, .. } =
                patch(&view, 0x53, &[7, 0, 0, 0, 2, speed]).unwrap()
            else {
                panic!()
            };
            assert_eq!(
                block.bytes(),
                &[88, 88, speed, 88, 88, 88, 88, 88, 88, 88, 88]
            );
        }
        assert_eq!(snapshot(&view, 0x53, true).unwrap()[10], 0);
        assert_eq!(snapshot(&view, 0x53, false).unwrap()[10], 11);
    }
    #[test]
    fn stock_calibration_is_signed_and_bounded() {
        let view = View {
            state: State::Ready,
            calibration: Some(Calibration {
                saved: 0,
                current: -32,
            }),
            ..View::default()
        };
        assert!(patch(&view, CALIBRATION, &[0, 0, 0, 0, 3]).is_err());
        assert_eq!(
            &snapshot(&view, CALIBRATION, false).unwrap()[10..13],
            &[2, 0, 224]
        );
    }
}
