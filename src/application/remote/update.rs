use super::*;

impl Application {
    pub(super) fn remote_update(&mut self, request: &Request, now: u32) -> Reply {
        let mut reply = Reply::error(Status::Invalid);
        match request.opcode {
            opcode::UPDATE_CAPABILITIES..=opcode::UPDATE_CANCEL => {
                let Some((kind, address)) = rpc::peer() else {
                    reply = Reply::new(Status::Unauthorized, &[]);
                    return reply;
                };
                let peer = crate::update::engine::Peer { kind, address };
                let result = if request.opcode == opcode::UPDATE_ACTIVATE {
                    let manager = &mut self.settings;
                    let checkpoint = &mut self.distance_checkpoint;
                    let model = &mut self.model;
                    crate::remote::activation::activate(
                        &mut self.update,
                        &request.payload,
                        peer,
                        || Self::persist_model(manager, checkpoint, model),
                    )
                } else {
                    self.update.handle(request.opcode, &request.payload, peer)
                };
                match result {
                    Ok(bytes) => {
                        reply = Reply::new(Status::Ok, &bytes);
                        self.last_activity = now;
                        if self.update.activated() && self.remote_reboot.is_none() {
                            self.remote_walk = None;
                            self.model.walk = false;
                            self.motor.walk(false);
                            self.motor.stop();
                            self.remote_reboot = Some(now.wrapping_add(128));
                        }
                    }
                    Err(status) => reply = Reply::new(status, &[]),
                }
            }
            _ => {}
        }
        reply
    }
}
