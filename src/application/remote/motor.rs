use super::*;

impl Application {
    pub(super) fn remote_motor(&mut self, request: &Request, now: u32) -> Reply {
        let mut reply = Reply::error(Status::Invalid);
        match request.opcode {
            opcode::MOTOR_READ | opcode::MOTOR_WRITE => {
                let mutating =
                    request.opcode == opcode::MOTOR_WRITE || request.payload.get(2) == Some(&1);
                if mutating && !self.remote_writable() {
                    reply = Reply::new(Status::Busy, &[]);
                    return reply;
                }
                if self.model.motor_protocol == crate::motor::mode::MotorProtocol::BafangUart
                    && request.payload.get(1).is_some_and(|group| *group != 0)
                {
                    if self.model.navigation.view == crate::ui::model::View::StockSettings {
                        return Reply::error(Status::Busy);
                    }
                    self.last_activity = now;
                    return match crate::bluetooth::motor::bafang_uart::request(
                        &mut self.motor,
                        request.opcode,
                        &request.payload,
                        now,
                    ) {
                        Ok(bytes) => Reply::new(Status::Ok, &bytes),
                        Err(status) => Reply::error(status),
                    };
                }
                if self.model.motor_protocol != crate::motor::mode::MotorProtocol::BafangCan {
                    if self.model.motor_protocol == crate::motor::mode::MotorProtocol::BbsFw {
                        let settings = self.model.preferences.settings;
                        let result = if request.opcode == opcode::MOTOR_READ {
                            self.bbs_settings.read(
                                &mut self.motor,
                                &settings,
                                &request.payload,
                                now,
                            )
                        } else {
                            self.bbs_settings.write(
                                &mut self.motor,
                                &settings,
                                &request.payload,
                                now,
                            )
                        };
                        match result {
                            Ok(bytes) => reply = Reply::new(Status::Ok, &bytes),
                            Err(status) => reply = Reply::new(status, &[]),
                        }
                        self.last_activity = now;
                        return reply;
                    }
                    match self.uart_settings(request.opcode, &request.payload, now) {
                        Ok(bytes) => reply = Reply::new(Status::Ok, &bytes),
                        Err(status) => reply = Reply::new(status, &[]),
                    }
                    self.last_activity = now;
                    return reply;
                }
                let levels = self.model.preferences.settings.levels;
                let result = if request.opcode == opcode::MOTOR_READ {
                    self.can_settings
                        .read(&mut self.motor, &request.payload, levels, now)
                } else {
                    self.can_settings
                        .write(&mut self.motor, &request.payload, levels, now)
                };
                match result {
                    Ok(bytes) => reply = Reply::new(Status::Ok, &bytes),
                    Err(status) => reply = Reply::new(status, &[]),
                }
                self.last_activity = now;
            }
            _ => {}
        }
        reply
    }
}

impl Application {
    fn uart_settings(
        &mut self,
        opcode: u16,
        payload: &[u8],
        now: u32,
    ) -> Result<[u8; 16], ekd01_app_protocol::Status> {
        use crate::bluetooth::motor::uart_local::UartSettings;
        use ekd01_app_protocol::{Status, opcode as operation};
        let adapter = UartSettings::new(self.model.motor_protocol)?;
        let revision = self
            .settings_revision
            .observe(self.model.preferences.settings);
        if opcode == operation::MOTOR_READ {
            adapter.read(&mut self.motor, payload, now)?;
        } else {
            let values = adapter.values(payload, revision)?;
            let old = self.model.preferences.settings;
            if old.uart_wheel_x10 != values.wheel_x10 || old.uart_speed_limit != values.speed_limit
            {
                adapter.apply(&mut self.motor, values, now)?;
                self.model.preferences.settings.uart_wheel_x10 = values.wheel_x10;
                self.model.preferences.settings.uart_speed_limit = values.speed_limit;
            }
            // UART protocols have no write acknowledgement. Runtime application
            // and durable display storage are reported separately, never as motor verification.
            if !self.save() {
                return Err(Status::Storage);
            }
            self.next_render = now;
        }
        let settings = self.model.preferences.settings;
        let revision = self.settings_revision.observe(settings);
        Ok(adapter.snapshot(
            &self.motor,
            &settings,
            revision,
            self.settings.persisted_settings_match(&settings),
        ))
    }
}
