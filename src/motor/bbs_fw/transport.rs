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
}
impl Default for Transport {
    fn default() -> Self {
        Self {
            active: None,
            receiver: Receiver::default(),
            quiet_until: 0,
            last_rx: 0,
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
        self.receiver.reset();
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
        self.active = None;
        self.receiver.reset();
        self.quiet_until = now.wrapping_add(40);
    }
    pub fn receive(&mut self, byte: u8, now: u32) -> Option<Outcome> {
        if !self.busy() && (now.wrapping_sub(self.quiet_until) as i32) < 0 {
            self.quiet_until = now.wrapping_add(20);
            return None;
        }
        if now.wrapping_sub(self.last_rx) > 20 {
            self.receiver.reset();
        }
        self.last_rx = now;
        let command = self.command();
        let received = self.receiver.push(byte, command)?;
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
                self.receiver.reset();
            } else {
                let command = active.command;
                self.cancel(now);
                return Some(Outcome::Timeout(command));
            }
        }
        None
    }
}
