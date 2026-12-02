//! Session-local duplicate suppression, independent of BLE transport callbacks.
use alloc::{collections::VecDeque, vec::Vec};

const REPLIES: usize = 8;
struct Entry {
    id: u32,
    opcode: u16,
    payload: Vec<u8>,
    response: Vec<u8>,
}
pub enum Decision<'a> {
    Execute,
    Replay(&'a [u8]),
    Conflict,
}
pub struct ReplayWindow {
    highest: u32,
    seen: u64,
    replies: VecDeque<Entry>,
}
impl ReplayWindow {
    pub const fn new() -> Self {
        Self {
            highest: 0,
            seen: 0,
            replies: VecDeque::new(),
        }
    }
    pub fn clear(&mut self) {
        *self = Self::new();
    }
    pub fn inspect(&mut self, id: u32, opcode: u16, payload: &[u8]) -> Decision<'_> {
        if id == 0 {
            return Decision::Conflict;
        }
        if let Some(entry) = self.replies.iter().find(|entry| entry.id == id) {
            return if entry.opcode == opcode && entry.payload == payload {
                Decision::Replay(&entry.response)
            } else {
                Decision::Conflict
            };
        }
        if id > self.highest {
            let shift = id - self.highest;
            self.seen = if shift >= 64 {
                1
            } else {
                (self.seen << shift) | 1
            };
            self.highest = id;
            Decision::Execute
        } else {
            let distance = self.highest - id;
            if distance >= 64 || self.seen & (1u64 << distance) != 0 {
                return Decision::Conflict;
            }
            self.seen |= 1u64 << distance;
            Decision::Execute
        }
    }
    pub fn remember(&mut self, id: u32, opcode: u16, payload: &[u8], response: &[u8]) {
        if payload.len() > crate::MAX_PAYLOAD || response.len() > crate::MAX_FRAME {
            return;
        }
        if self.replies.len() == REPLIES {
            self.replies.pop_front();
        }
        self.replies.push_back(Entry {
            id,
            opcode,
            payload: payload.into(),
            response: response.into(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeats_replay_without_executing_and_different_payloads_conflict() {
        let mut window = ReplayWindow::new();
        assert!(matches!(window.inspect(1, 4, &[2]), Decision::Execute));
        window.remember(1, 4, &[2], &[0, 7]);
        assert!(matches!(
            window.inspect(1, 4, &[2]),
            Decision::Replay([0, 7])
        ));
        assert!(matches!(window.inspect(1, 4, &[3]), Decision::Conflict));
        assert!(matches!(window.inspect(1, 5, &[2]), Decision::Conflict));
    }
    #[test]
    fn evicted_replies_never_execute_again_and_reconnect_starts_a_new_window() {
        let mut window = ReplayWindow::new();
        for id in 1..=12 {
            assert!(matches!(window.inspect(id, 4, &[]), Decision::Execute));
            window.remember(id, 4, &[], &[]);
        }
        assert!(matches!(window.inspect(1, 4, &[]), Decision::Conflict));
        assert!(matches!(window.inspect(11, 4, &[]), Decision::Replay(_)));
        window.clear();
        assert!(matches!(window.inspect(1, 4, &[]), Decision::Execute));
    }
    #[test]
    fn concurrent_new_requests_can_arrive_out_of_order_but_old_ids_do_not_wrap() {
        let mut window = ReplayWindow::new();
        for id in [3, 1, 2, 70] {
            assert!(matches!(window.inspect(id, 4, &[]), Decision::Execute));
        }
        assert!(matches!(window.inspect(1, 4, &[]), Decision::Conflict));
        assert!(matches!(window.inspect(69, 4, &[]), Decision::Execute));
        assert!(matches!(window.inspect(69, 4, &[]), Decision::Conflict));
        assert!(matches!(
            window.inspect(u32::MAX, 4, &[]),
            Decision::Execute
        ));
        assert!(matches!(window.inspect(1, 4, &[]), Decision::Conflict));
    }
}
