//! V32 F00D2BB8: staggered 200 ms polls and per-descriptor failure limits.
use super::codec::Query;
use crate::motor::uart_support::Cadence;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollCommand {
    Read(Query),
    Assist,
    Limit,
}
/// One outstanding transaction and coalesced FIFO requests prevent poll starvation.
pub struct RequestQueue {
    entries: [Option<Query>; 24],
}
impl Default for RequestQueue {
    fn default() -> Self {
        Self {
            entries: [None; 24],
        }
    }
}
impl RequestQueue {
    pub fn push(&mut self, query: Query) {
        if self.entries.contains(&Some(query)) {
            return;
        }
        if let Some(entry) = self.entries.iter_mut().find(|e| e.is_none()) {
            *entry = Some(query);
        }
    }
    pub fn front(&self) -> Option<Query> {
        self.entries[0]
    }
    pub fn pop(&mut self) {
        self.entries.copy_within(1.., 0);
        self.entries[23] = None;
    }
}
struct Entry {
    command: PollCommand,
    phase: u8,
    period: u8,
    failures: u8,
    maximum: u8,
    enabled: bool,
}
impl Entry {
    const fn new(command: PollCommand, phase: u8, period: u8, maximum: u8) -> Self {
        Self {
            command,
            phase,
            period,
            failures: 0,
            maximum,
            enabled: true,
        }
    }
}
pub struct Poller {
    entries: [Entry; 11],
    next: u32,
    cadence: Cadence,
}
impl Poller {
    pub fn new(now: u32) -> Self {
        use PollCommand::*;
        let mut cadence = Cadence::new(200);
        let next = cadence.after(now);
        Self {
            entries: [
                Entry::new(Read(Query::WheelRate), 0, 1, 12),
                Entry::new(Read(Query::Error), 1, 2, 12),
                Entry::new(Read(Query::Battery), 2, 5, 12),
                Entry::new(Read(Query::Motion), 3, 10, 9),
                Entry::new(Read(Query::Range), 4, 10, 9),
                Entry::new(Read(Query::Block60), 5, 25, 6),
                Entry::new(Read(Query::Range30), 2, 5, 12),
                Entry::new(Read(Query::Current), 2, 5, 12),
                Entry::new(Read(Query::Word21), 2, 5, 12),
                Entry::new(Assist, 3, 6, 12),
                Entry::new(Limit, 4, 6, 12),
            ],
            next,
            cadence,
        }
    }
    pub fn service(&mut self, now: u32, mut due: impl FnMut(PollCommand)) {
        if (now.wrapping_sub(self.next) as i32) < 0 {
            return;
        }
        self.next = self.cadence.after(now);
        for entry in &mut self.entries {
            if !entry.enabled {
                continue;
            }
            entry.phase += 1;
            if entry.phase >= entry.period {
                entry.phase = 0;
                due(entry.command);
            }
        }
    }
    pub fn failed(&mut self, query: Query) -> bool {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|e| e.command == PollCommand::Read(query))
        else {
            return false;
        };
        entry.failures = entry.failures.saturating_add(1);
        if entry.failures >= entry.maximum && entry.enabled {
            entry.enabled = false;
            return true;
        }
        false
    }
    pub fn success(&mut self, query: Query) {
        if let Some(e) = self
            .entries
            .iter_mut()
            .find(|e| e.command == PollCommand::Read(query))
        {
            e.failures = 0;
        }
    }
    #[cfg(test)]
    pub fn enabled(&self, query: Query) -> bool {
        self.entries
            .iter()
            .any(|e| e.command == PollCommand::Read(query) && e.enabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_poll_order_failures_and_fifo_coalescing() {
        let mut p = Poller::new(0);
        let mut due = Vec::new();
        p.service(24, |q| due.push(q));
        assert!(due.is_empty());
        p.service(25, |q| due.push(q));
        assert_eq!(
            due,
            vec![
                PollCommand::Read(Query::WheelRate),
                PollCommand::Read(Query::Error)
            ]
        );
        for _ in 0..11 {
            assert!(!p.failed(Query::WheelRate));
        }
        p.success(Query::WheelRate);
        for _ in 0..11 {
            assert!(!p.failed(Query::WheelRate));
        }
        assert!(p.failed(Query::WheelRate));
        assert!(!p.enabled(Query::WheelRate));
        p.success(Query::WheelRate);
        assert!(!p.enabled(Query::WheelRate));
        let mut queue = RequestQueue::default();
        for query in Query::ALL {
            queue.push(query);
            queue.push(query);
        }
        for query in Query::ALL {
            assert_eq!(queue.front(), Some(query));
            queue.pop();
        }
        assert_eq!(queue.front(), None);
    }
}
