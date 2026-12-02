use super::*;

impl Application {
    pub(super) fn remote_controls(&mut self, request: &Request, now: u32) -> Reply {
        let mut reply = Reply::error(Status::Invalid);
        match request.opcode {
            opcode::CONTROLS if request.payload.len() == 2 => {
                let command = request.payload[0];
                let value = request.payload[1];
                let mut action = Actions::REDRAW;
                match command {
                    0 if value
                        <= if self.model.motor_protocol
                            == crate::motor::mode::MotorProtocol::TongshengUart
                        {
                            5
                        } else {
                            self.model.preferences.settings.levels
                        } =>
                    {
                        self.model.assist = value;
                        action |= Actions::CONTROLS | Actions::ASSIST_INTENT;
                    }
                    1 if value <= 1 => {
                        self.model.lights = value != 0;
                        action |= Actions::CONTROLS;
                    }
                    2 if value == 1 => {
                        // Leave time for the acknowledged response to reach Android.
                        self.remote_shutdown = Some(now.wrapping_add(128));
                    }
                    3 if value <= 1 => {
                        self.remote_walk = if value == 1 {
                            Some((request.session, now.wrapping_add(128)))
                        } else {
                            None
                        };
                        self.motor
                            .walk(self.model.walk || self.remote_walk.is_some());
                    }
                    _ => {
                        reply = Reply::new(Status::Invalid, &[]);
                        return reply;
                    }
                }
                self.actions(action, now);
                self.last_activity = now;
                self.next_render = now;
                reply = Reply::new(Status::Ok, &[]);
            }
            _ => {}
        }
        reply
    }
}
