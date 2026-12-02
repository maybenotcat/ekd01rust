use super::*;
use crate::remote::settings::{self as policy, Action, ActionRequest, WriteRequest};

impl Application {
    pub(super) fn remote_settings(&mut self, request: &Request, now: u32) -> Reply {
        match request.opcode {
            opcode::SETTINGS_READ if request.payload.is_empty() => {
                let revision = self
                    .settings_revision
                    .observe(self.model.preferences.settings);
                let mut data = alloc::vec::Vec::with_capacity(84);
                data.extend_from_slice(&revision.to_le_bytes());
                data.extend_from_slice(
                    &(ekd01_app_protocol::setting::ALL.len() as u16).to_le_bytes(),
                );
                for field in ekd01_app_protocol::setting::ALL {
                    data.extend_from_slice(&field.to_le_bytes());
                    data.extend_from_slice(
                        &crate::bluetooth::settings::value(&self.model.preferences.settings, field)
                            .unwrap()
                            .to_le_bytes(),
                    );
                }
                Reply::new(Status::Ok, &data)
            }
            opcode::SETTINGS_WRITE => self.remote_write_setting(&request.payload, now),
            opcode::ACTION => self.remote_action(&request.payload, now),
            _ => Reply::error(Status::Invalid),
        }
    }
    fn remote_write_setting(&mut self, payload: &[u8], now: u32) -> Reply {
        let request = match WriteRequest::decode(payload) {
            Ok(request) => request,
            Err(status) => return Reply::error(status),
        };
        let candidate = match policy::prepare_write(
            &self.model,
            &mut self.settings_revision,
            &request,
            self.motor.busy(),
            self.pending_motor_read.is_some(),
        ) {
            Ok(candidate) => candidate,
            Err(reply) => return reply,
        };
        let old = self.model.preferences.settings;
        let durable = self.settings.persisted_settings_match(&candidate);
        let manager = &mut self.settings;
        let checkpoint = &mut self.distance_checkpoint;
        if let Err(status) = policy::commit_write(&mut self.model, candidate, durable, |model| {
            Self::persist_model(manager, checkpoint, model)
        }) {
            return Reply::error(status);
        }
        let mut actions = Actions::REDRAW;
        if old.brightness != candidate.brightness {
            actions |= Actions::BRIGHTNESS;
        }
        if old.levels != candidate.levels {
            self.model.assist = 0;
            actions |= Actions::CONTROLS;
        }
        if old.power_mode != candidate.power_mode {
            actions |= Actions::CONTROLS;
        }
        if old.bbs_range_mode != candidate.bbs_range_mode {
            self.motor.bbs_range_mode(candidate.bbs_range_mode);
        }
        if old.bluetooth != candidate.bluetooth {
            if candidate.bluetooth {
                actions |= Actions::BLUETOOTH;
            } else {
                self.remote_radio_off = Some(now.wrapping_add(128));
            }
        }
        self.actions(actions, now);
        self.next_render = now;
        self.last_activity = now;
        let next = self.settings_revision.observe(candidate);
        Reply::new(Status::Ok, &next.to_le_bytes())
    }
    fn remote_action(&mut self, payload: &[u8], now: u32) -> Reply {
        let request = match ActionRequest::decode(payload) {
            Ok(request) => request,
            Err(status) => return Reply::error(status),
        };
        if let Err(reply) = policy::validate_edit(
            &self.model,
            &mut self.settings_revision,
            request.expected,
            self.motor.busy(),
            self.pending_motor_read.is_some(),
        ) {
            return reply;
        }
        if let Action::Clock { hour, minute } = request.action {
            if !self.rtc.set(ClockTime { hour, minute }) {
                return Reply::error(Status::Storage);
            }
            self.model.hour = hour;
            self.model.minute = minute;
            self.model.clock_valid = true;
        } else {
            let manager = &mut self.settings;
            let checkpoint = &mut self.distance_checkpoint;
            if let Err(status) = policy::commit_action(&mut self.model, request.action, |model| {
                Self::persist_model(manager, checkpoint, model)
            }) {
                return Reply::error(status);
            }
            match request.action {
                Action::ResetTrip => self.motor.clear_trip(),
                Action::ResetSettings => {
                    self.actions(
                        Actions::BRIGHTNESS | Actions::CONTROLS | Actions::BLUETOOTH,
                        now,
                    );
                    self.motor
                        .bbs_range_mode(self.model.preferences.settings.bbs_range_mode);
                }
                _ => {}
            }
        }
        self.next_render = now;
        self.last_activity = now;
        let revision = self
            .settings_revision
            .observe(self.model.preferences.settings);
        Reply::new(Status::Ok, &revision.to_le_bytes())
    }
}
