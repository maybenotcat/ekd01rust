//! Domain handlers execute synchronously on Application's existing owners.
use super::*;
use crate::{
    bluetooth::rpc::{self, Request},
    remote::{Endpoint, Group, Reply, State},
};
use ekd01_app_protocol::{Status, opcode};

mod bonds;
mod controls;
mod motor;
mod settings;
mod snapshots;
mod timers;
mod update;

impl Endpoint for Application {
    fn may_edit(&self) -> bool {
        self.remote_writable()
    }
    fn remote_state(&self) -> State {
        State {
            running: self.power.state == PowerState::Running,
            update_pending: self.update.activated(),
        }
    }
    fn execute(&mut self, group: Group, request: &Request, now: u32) -> Reply {
        match group {
            Group::Snapshot => self.remote_snapshots(request, now),
            Group::Settings => self.remote_settings(request, now),
            Group::Motor => self.remote_motor(request, now),
            Group::Controls => self.remote_controls(request, now),
            Group::Update => self.remote_update(request, now),
            Group::Bonds => self.remote_bonds(request, now),
        }
    }
}
impl Application {
    fn remote_writable(&self) -> bool {
        crate::remote::settings::writable(
            &self.model,
            self.motor.busy(),
            self.pending_motor_read.is_some(),
        )
    }
}
