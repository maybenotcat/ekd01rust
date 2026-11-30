//! Cooperative FIFO transmission: MT2502 UART3 accepts at most 15 bytes at once.
use super::codec::{Command, Packet, Received, Receiver};
use crate::soc::bridge_uart::BridgeUart;
pub enum Outcome {
    Received(Received),
    Timeout(Command),
    Sent(Command),
}
struct Transaction {
    command: Command,
    packet: Packet,
    offset: usize,
    sent: u32,
    attempts: u8,
}
pub struct Transport {
    active: Option<Transaction>,
    receiver: Receiver,
    quiet_until: u32,
    last_rx: u32,
    draining: bool,
    abandoned: Option<Command>,
}
impl Default for Transport {
    fn default() -> Self {
        Self {
            active: None,
            receiver: Receiver::default(),
            quiet_until: 0,
            last_rx: 0,
            draining: false,
            abandoned: None,
        }
    }
}
impl Transport {
    pub fn busy(&self) -> bool {
        self.active.is_some()
    }
    pub fn command(&self) -> Option<Command> {
        self.active.as_ref().map(|a| a.command)
    }
    pub fn start(&mut self, command: Command, now: u32) -> bool {
        if self.busy() || (now.wrapping_sub(self.quiet_until) as i32) < 0 {
            return false;
        }
        // An unsolicited event may span the end of the TX guard. Its tail
        // still precedes the next reply on the motor's single TX stream.
        if !self.receiver.is_event_frame() || now.wrapping_sub(self.last_rx) > 20 {
            self.receiver.reset();
        }
        self.draining = false;
        self.abandoned = None;
        self.active = Some(Transaction {
            command,
            packet: command.packet(),
            offset: 0,
            sent: now,
            attempts: 1,
        });
        true
    }
    pub fn cancel(&mut self, now: u32) {
        if let Some(active) = &self.active {
            self.abandoned = (active.offset == active.packet.bytes().len()
                && active.command.expects_reply())
            .then_some(active.command);
        }
        self.active = None;
        // Retain framing of a late reply, including a partially received
        // configuration. ED/EE bytes inside its payload are not log headers.
        if self.abandoned.is_none() && !self.receiver.is_event_frame() {
            self.receiver.reset();
        }
        self.draining = true;
        self.quiet_until = now.wrapping_add(40);
    }
    pub fn receive(&mut self, byte: u8, now: u32) -> Option<Outcome> {
        if now.wrapping_sub(self.last_rx) > 20 {
            self.receiver.reset();
        }
        self.last_rx = now;
        let guarded = !self.busy() && (now.wrapping_sub(self.quiet_until) as i32) < 0;
        let draining = guarded && self.draining;
        let event = self.receiver.is_event_frame()
            || (self.receiver.is_empty() && matches!(byte, 0xed | 0xee));
        if guarded && !draining && !event {
            return None;
        }
        let command = self
            .command()
            .or(if draining { self.abandoned } else { None });
        let received = self.receiver.push(byte, command);
        if draining && !event {
            // Only late reply/noise bytes prolong recovery. Valid event traffic
            // must not indefinitely postpone the next outgoing request.
            let until = now.wrapping_add(20);
            if until.wrapping_sub(self.quiet_until) as i32 > 0 {
                self.quiet_until = until;
            }
            if matches!(received, Some(Received::Reply(_))) {
                self.abandoned = None;
            }
            return None;
        }
        let received = received?;
        if matches!(received, Received::Reply(_)) {
            self.active = None;
            self.quiet_until = now.wrapping_add(2);
        }
        Some(Outcome::Received(received))
    }
    pub fn service(&mut self, uart: &mut BridgeUart, now: u32) -> Option<Outcome> {
        let active = self.active.as_mut()?;
        if active.offset < active.packet.bytes().len() {
            let end = (active.offset + 15).min(active.packet.bytes().len());
            if uart.send(&active.packet.bytes()[active.offset..end]) {
                active.offset = end;
                active.sent = now;
                if end == active.packet.bytes().len() && !active.command.expects_reply() {
                    let command = active.command;
                    self.active = None;
                    self.quiet_until = now.wrapping_add(13);
                    return Some(Outcome::Sent(command));
                }
            } else if now.wrapping_sub(active.sent) >= 512 {
                let command = active.command;
                self.cancel(now);
                return Some(Outcome::Timeout(command));
            }
        } else if now.wrapping_sub(active.sent) >= active.command.timeout() {
            if active.command.retryable() && active.attempts < 2 {
                active.offset = 0;
                active.attempts += 1;
                active.sent = now;
                if !self.receiver.is_event_frame() || now.wrapping_sub(self.last_rx) > 20 {
                    self.receiver.reset();
                }
            } else {
                let command = active.command;
                self.cancel(now);
                return Some(Outcome::Timeout(command));
            }
        }
        None
    }
}
