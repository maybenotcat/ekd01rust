//! One bounded stock configuration transaction, sharing the telemetry UART owner.
use super::settings::*;
use crate::motor::bafang_can::transfer::RequestResult;

const MAX_REPLY_BYTES: usize = u8::MAX as usize + 3;

pub struct Session {
    pub view: View,
    queued: Option<Operation>,
    active: Option<Operation>,
    expected: Option<Block>,
    bytes: [u8; MAX_REPLY_BYTES],
    used: usize,
    sent: u32,
    tx_offset: usize,
    tx_length: usize,
}
impl Default for Session {
    fn default() -> Self {
        Self {
            view: View::default(),
            queued: None,
            active: None,
            expected: None,
            bytes: [0; MAX_REPLY_BYTES],
            used: 0,
            sent: 0,
            tx_offset: 0,
            tx_length: 0,
        }
    }
}
impl Session {
    pub fn busy(&self) -> bool {
        self.queued.is_some() || self.active.is_some()
    }
    pub fn receiving(&self) -> bool {
        self.active.is_some() && self.tx_offset == self.tx_length
    }
    pub fn transmitting(&self) -> bool {
        self.active.is_some() && self.tx_offset < self.tx_length
    }
    pub fn cancel(&mut self) {
        self.queued = None;
        self.active = None;
        self.expected = None;
    }
    pub fn request(&mut self, operation: Operation) -> RequestResult {
        if self.busy() {
            return RequestResult::Busy;
        }
        if let Operation::Write { block, revision } = operation {
            let Some(original) = self.view.block else {
                return self.invalid_request();
            };
            if self.view.extended_reply || revision != self.view.revision
                || !block.valid_patch(&original, self.view.limits())
            {
                return self.invalid_request();
            }
        }
        if let Operation::Calibrate(action) = operation {
            if action != CalibrationAction::Read && self.view.calibration.is_none() {
                return self.invalid_request();
            }
        }
        self.queued = Some(operation);
        self.view.state = State::Queued;
        self.view.error_field = None;
        RequestResult::Accepted
    }
    /// Called only after the previous telemetry reply and inter-frame gap.
    pub fn transmit(&mut self, now: u32, mut send: impl FnMut(&[u8]) -> bool) -> bool {
        let Some(operation) = self
            .queued
            .or(self.active.filter(|_| self.tx_offset < self.tx_length))
        else {
            return false;
        };
        let mut frame = [0; MAX_DATA + 4];
        let length = match operation {
            Operation::Read(Group::General) => {
                frame[..5].copy_from_slice(&[0x11, 0x51, 0x04, 0xb0, 0x05]);
                5
            }
            Operation::Read(group) => {
                frame[..2].copy_from_slice(&[0x11, group as u8]);
                2
            }
            Operation::Write { block, .. } => block.write_frame(&mut frame).unwrap(),
            Operation::Calibrate(action) => {
                frame[..4].copy_from_slice(&action.frame());
                4
            }
        };
        let offset = if self.queued.is_some() {
            0
        } else {
            self.tx_offset
        };
        // The hardware FIFO API admits at most 15 bytes. Do not change the HAL
        // or the working BBS-FW transport to support a stock programming frame.
        let end = (offset + 15).min(length);
        if !send(&frame[offset..end]) {
            return false;
        }
        if self.queued.is_some() {
            self.used = 0;
        }
        self.queued = None;
        self.active = Some(operation);
        self.tx_offset = end;
        self.tx_length = length;
        self.sent = now;
        self.view.state = match operation {
            Operation::Write { .. } => State::Writing,
            _ if self.expected.is_some() => State::Verifying,
            _ => State::Reading,
        };
        true
    }
    pub fn timeout(&mut self, now: u32) -> bool {
        // Includes 1200-baud wire time, EEPROM programming and slow stock service.
        // Increment/decrement and persistence requests must never be blindly retried.
        if self.active.is_some() && now.wrapping_sub(self.sent) >= 384 {
            if self.receiving() {
                if let Some(Operation::Write { block, .. }) = self.active {
                    // A missing ACK does not prove that EEPROM was not written.
                    // Read back after a drain guard instead of programming again.
                    self.active = None;
                    self.expected = Some(block);
                    self.queued = Some(Operation::Read(block.group));
                    self.view.state = State::Verifying;
                    return true;
                }
            }
            self.cancel();
            self.view.state = State::Timeout;
            return true;
        }
        false
    }
    pub fn push(&mut self, byte: u8) {
        if !self.receiving() {
            return;
        }
        let Some(operation) = self.active else {
            return;
        };
        let first = match operation {
            Operation::Read(group) => group as u8,
            Operation::Write { block, .. } => block.group as u8,
            Operation::Calibrate(_) => 0x12,
        };
        if self.used == 0 && byte != first {
            return;
        }
        self.bytes[self.used] = byte;
        self.used += 1;
        let length = match operation {
            Operation::Read(group) => {
                if self.used < 2 {
                    return;
                }
                let declared = self.bytes[1] as usize;
                if declared < group.length() {
                    self.fail(State::Invalid);
                    return;
                }
                declared + 3
            }
            Operation::Write { .. } => 3,
            Operation::Calibrate(_) => 9,
        };
        if self.used != length {
            return;
        }
        let checksum = self.bytes[..length - 1]
            .iter()
            .fold(0u8, |sum, value| sum.wrapping_add(*value));
        let received = self.bytes[length - 1];
        // Some stock replies count the two header bytes instead of adding
        // the length field. The declared length still frames the payload.
        let alternate_read = matches!(
            operation,
            Operation::Read(Group::General | Group::Basic | Group::Pas | Group::Throttle)
        ) && checksum.wrapping_sub(self.bytes[1]).wrapping_add(2) == received;
        if checksum != received && !alternate_read {
            self.fail(State::Invalid);
            return;
        }
        self.active = None;
        match operation {
            Operation::Read(group) => {
                let payload_end = if group == Group::Identification {
                    length - 1
                } else {
                    2 + group.length()
                };
                let block = Block::from_bytes(group, &self.bytes[2..payload_end]).unwrap();
                self.view.extended_reply = group != Group::Identification && length != group.length() + 3;
                if group == Group::General {
                    self.view.general = Some(block);
                    self.view.current_cap = Some(block.bytes()[15]).filter(|cap| *cap != 0);
                } else if group == Group::Identification && self.view.current_cap.is_none() {
                    // These two stock families enforce different compiled current caps.
                    self.view.current_cap = if block.bytes() == b"CRR10E4830E105001.1" {
                        Some(30)
                    } else if block.bytes() == b"CRR10E5228E105022.1" {
                        Some(28)
                    } else {
                        None
                    };
                }
                self.view.group = Some(group);
                self.view.calibration = None;
                self.view.block = Some(block);
                self.view.revision = self.view.revision.wrapping_add(1);
                self.view.state = match self.expected.take() {
                    Some(expected) if !self.view.extended_reply && expected == block => State::Verified,
                    Some(_) => State::Mismatch,
                    None => State::Ready,
                };
            }
            Operation::Write { block, .. } => {
                if self.bytes[1] as usize != block.group.length() {
                    self.view.error_field = Some(self.bytes[1]);
                    self.fail(State::Invalid);
                } else {
                    self.expected = Some(block);
                    self.queued = Some(Operation::Read(block.group));
                    self.view.state = State::Verifying;
                }
            }
            Operation::Calibrate(action) => {
                if self.bytes[1] != 0xfe || self.bytes[2] != action as u8 {
                    self.fail(State::Invalid);
                    return;
                }
                self.view.group = None;
                self.view.block = None;
                    self.view.extended_reply = false;
                self.view.revision = self.view.revision.wrapping_add(1);
                self.view.calibration = Some(Calibration {
                    saved: self.bytes[3] as i8,
                    current: self.bytes[4] as i8,
                });
                self.view.state = if action == CalibrationAction::Save {
                    if self.bytes[3] == self.bytes[4] {
                        State::Verified
                    } else {
                        State::Mismatch
                    }
                } else {
                    State::Ready
                };
            }
        }
    }
    fn fail(&mut self, state: State) {
        self.cancel();
        self.view.state = state;
    }
    fn invalid_request(&mut self) -> RequestResult {
        self.view.state = State::Invalid;
        RequestResult::Invalid
    }
}
