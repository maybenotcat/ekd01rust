//! Single-caller admission slot, accessed under the mailbox critical section.
//! The worker runs to completion before background code can resume. Therefore
//! cancellation cannot race an executing request; it cancels only queued work.

pub enum Poll<R> {
    Waiting,
    Ready(R),
    Expired,
}

pub struct Admission<T, R> {
    queued: Option<T>,
    reply: Option<R>,
    started: u32,
    pending: bool,
}
impl<T, R> Admission<T, R> {
    pub const fn new() -> Self {
        Self {
            queued: None,
            reply: None,
            started: 0,
            pending: false,
        }
    }
    pub fn pending(&self) -> bool {
        self.pending
    }
    pub fn submit(&mut self, request: T, now: u32) -> bool {
        if self.pending {
            return false;
        }
        self.pending = true;
        self.queued = Some(request);
        self.reply = None;
        self.started = now;
        true
    }
    pub fn take(&mut self) -> Option<T> {
        self.queued.take()
    }
    pub fn complete(&mut self, reply: R) {
        if self.pending {
            self.reply = Some(reply);
        }
    }
    pub fn poll(&mut self, now: u32, deadline: u32) -> Poll<R> {
        // A completed admission wins over a late background deadline check.
        if let Some(reply) = self.reply.take() {
            self.pending = false;
            return Poll::Ready(reply);
        }
        if self.pending && now.wrapping_sub(self.started) >= deadline {
            self.pending = false;
            self.queued = None;
            return Poll::Expired;
        }
        Poll::Waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_slot_never_overwrites_an_earlier_request() {
        let mut slot = Admission::<u8, bool>::new();
        assert!(slot.submit(1, 0));
        assert!(!slot.submit(2, 1));
        assert_eq!(slot.take(), Some(1));
        assert!(slot.pending());
    }
    #[test]
    fn completed_reply_wins_even_when_background_checks_after_deadline() {
        let mut slot = Admission::<u8, bool>::new();
        slot.submit(1, 10);
        assert_eq!(slot.take(), Some(1));
        slot.complete(true);
        assert!(matches!(slot.poll(20, 2), Poll::Ready(true)));
        assert!(!slot.pending());
        assert!(slot.submit(2, 21));
        assert!(matches!(slot.poll(21, 2), Poll::Waiting));
    }
    #[test]
    fn deadline_cancels_unsent_work_and_does_not_leave_a_stale_reply() {
        let mut slot = Admission::<u8, bool>::new();
        slot.submit(1, 10);
        assert!(matches!(slot.poll(12, 2), Poll::Expired));
        assert_eq!(slot.take(), None);
        slot.complete(true);
        assert!(slot.submit(2, 13));
        assert!(matches!(slot.poll(13, 2), Poll::Waiting));
        assert_eq!(slot.take(), Some(2));
    }
    #[test]
    fn deadline_crosses_tick_counter_wrap() {
        let mut slot = Admission::<u8, bool>::new();
        slot.submit(1, u32::MAX);
        assert!(matches!(slot.poll(0, 2), Poll::Waiting));
        assert!(matches!(slot.poll(1, 2), Poll::Expired));
    }
}
