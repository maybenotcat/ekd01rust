use super::*;

impl Application {
    pub(super) fn remote_bonds(&mut self, request: &Request, _now: u32) -> Reply {
        let mut reply = Reply::error(Status::Invalid);
        match request.opcode {
            opcode::BONDS if request.payload.is_empty() => {
                let snapshot = self.bonds.borrow_mut().public_snapshot();
                match snapshot {
                    Ok(bytes) => reply = Reply::new(Status::Ok, &bytes),
                    Err(_) => reply = Reply::new(Status::Storage, &[]),
                }
            }
            opcode::BONDS if request.payload.len() == 12 && request.payload[0] == 1 => {
                let generation = u32::from_le_bytes(request.payload[1..5].try_into().unwrap());
                let kind = request.payload[5];
                let address = request.payload[6..12].try_into().unwrap();
                let result = self.bonds.borrow_mut().revoke(generation, kind, address);
                match result {
                    Ok(()) => {
                        if rpc::peer() == Some((kind, address)) {
                            rpc::deny_requests();
                        }
                        reply = Reply::new(Status::Ok, &[]);
                    }
                    Err(status) => reply = Reply::new(status, &[]),
                }
            }
            _ => {}
        }
        reply
    }
}
