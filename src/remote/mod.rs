//! Application command boundary. Transport authentication/replay stays in BLE;
//! one endpoint executes commands on the existing application owner.
pub mod activation;
pub mod settings;

use crate::bluetooth::rpc::Request;
use alloc::vec::Vec;
use ekd01_app_protocol::{Status, opcode};

pub struct Reply {
    pub status: Status,
    pub payload: Vec<u8>,
}
impl Reply {
    pub fn new(status: Status, payload: &[u8]) -> Self {
        Self {
            status,
            payload: payload.to_vec(),
        }
    }
    pub fn error(status: Status) -> Self {
        Self::new(status, &[])
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Snapshot,
    Settings,
    Motor,
    Controls,
    Update,
    Bonds,
}
#[derive(Clone, Copy)]
pub struct State {
    pub running: bool,
    pub update_pending: bool,
}

pub trait Endpoint {
    fn remote_state(&self) -> State;
    fn may_edit(&self) -> bool;
    fn execute(&mut self, group: Group, request: &Request, now: u32) -> Reply;
}

/// Shared state barriers run before any command-specific side effect. Kept
/// independent of physical peripherals so the actual routing can be tested natively.
pub fn dispatch(endpoint: &mut impl Endpoint, request: &Request, now: u32) -> Reply {
    let state = endpoint.remote_state();
    if !state.running
        || (state.update_pending
            && !matches!(request.opcode, opcode::IDENTITY | opcode::UPDATE_STATUS))
    {
        return Reply::error(Status::Busy);
    }
    let group = match request.opcode {
        opcode::IDENTITY | opcode::TELEMETRY | opcode::BATTERY | opcode::DIAGNOSTICS => {
            Group::Snapshot
        }
        opcode::SETTINGS_READ | opcode::SETTINGS_WRITE | opcode::ACTION => Group::Settings,
        opcode::MOTOR_READ | opcode::MOTOR_WRITE => Group::Motor,
        opcode::CONTROLS => Group::Controls,
        opcode::BONDS => Group::Bonds,
        opcode::UPDATE_CAPABILITIES..=opcode::UPDATE_CANCEL => Group::Update,
        _ => return Reply::error(Status::Unsupported),
    };
    let editing = matches!(
        request.opcode,
        opcode::SETTINGS_WRITE | opcode::ACTION | opcode::MOTOR_WRITE
    ) || (request.opcode == opcode::MOTOR_READ && request.payload.get(2) == Some(&1));
    if editing && !endpoint.may_edit() {
        return Reply::error(Status::Busy);
    }
    endpoint.execute(group, request, now)
}
