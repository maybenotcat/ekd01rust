//! Local pairing window. Passkeys never enter UART logs.
use core::cell::RefCell;
use critical_section::Mutex;
#[derive(Clone, Copy, Default)]
struct State {
    generation: u32,
    opened: Option<u32>,
    passkey: Option<u32>,
}
static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State {
    generation: 0,
    opened: None,
    passkey: None,
}));
impl State {
    fn open(&mut self, now: u32) {
        self.generation = self.generation.wrapping_add(1).max(1);
        self.opened = Some(now);
        self.passkey = None;
    }
    fn window(&self, now: u32) -> Option<u32> {
        self.opened
            .filter(|start| now.wrapping_sub(*start) < 120 * 128)
            .map(|_| self.generation)
    }
    fn clear(&mut self, token: u32, close: bool) {
        if self.generation == token {
            self.passkey = None;
            if close {
                self.opened = None;
            }
        }
    }
}
pub struct PairingControl;
/// Connection-local window ownership, independent of HCI event scheduling.
#[derive(Clone, Copy)]
pub struct PairingSession {
    window: Option<u32>,
}
impl PairingSession {
    pub fn new(window: Option<u32>) -> Self {
        Self { window }
    }
    pub fn accepts_passkey(self, current: Option<u32>) -> bool {
        self.window.is_some() && self.window == current
    }
    pub fn releases_slot(self, current: Option<u32>, authorized: bool) -> bool {
        !authorized && current != self.window
    }
    pub fn authorized_encryption(
        authenticated: bool,
        fresh_pairing: bool,
        persisted: bool,
        already_authorized: bool,
    ) -> bool {
        authenticated && (already_authorized || (!fresh_pairing && persisted))
    }
}
impl PairingControl {
    pub fn open(now: u32) {
        critical_section::with(|cs| {
            STATE.borrow(cs).borrow_mut().open(now);
        });
    }
    pub fn close() {
        critical_section::with(|cs| {
            let mut state = STATE.borrow(cs).borrow_mut();
            state.opened = None;
            state.passkey = None;
        });
    }
    pub fn enabled(now: u32) -> bool {
        Self::window(now).is_some()
    }
    pub fn window(now: u32) -> Option<u32> {
        critical_section::with(|cs| STATE.borrow(cs).borrow().window(now))
    }
    pub fn finish(token: u32) {
        critical_section::with(|cs| STATE.borrow(cs).borrow_mut().clear(token, true));
    }
    pub fn clear_passkey(token: u32) {
        critical_section::with(|cs| STATE.borrow(cs).borrow_mut().clear(token, false));
    }
    pub fn display(passkey: u32) {
        critical_section::with(|cs| STATE.borrow(cs).borrow_mut().passkey = Some(passkey));
    }
    pub fn passkey(now: u32) -> Option<u32> {
        if !Self::enabled(now) {
            return None;
        }
        critical_section::with(|cs| STATE.borrow(cs).borrow().passkey)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_old_connection_cannot_close_a_new_pairing_window() {
        let mut state = State::default();
        state.open(u32::MAX - 100);
        let first = state.window(20).unwrap();
        state.passkey = Some(123456);
        state.clear(first, false);
        assert!(state.passkey.is_none());
        assert_eq!(state.window(20), Some(first));
        state.open(50);
        let second = state.window(51).unwrap();
        assert_ne!(first, second);
        state.passkey = Some(654321);
        state.clear(first, true);
        assert_eq!(state.window(51), Some(second));
        assert_eq!(state.passkey, Some(654321));
        assert_eq!(state.window(50 + 120 * 128), None);
        state.clear(second, true);
        assert_eq!(state.window(51), None);
    }
    #[test]
    fn reconnect_and_fresh_pairing_have_distinct_authorization_and_slot_rules() {
        let reconnect = PairingSession::new(None);
        assert!(!reconnect.releases_slot(None, true));
        assert!(!reconnect.releases_slot(Some(1), true));
        assert!(reconnect.releases_slot(Some(1), false));
        assert!(!reconnect.accepts_passkey(None));
        let pairing = PairingSession::new(Some(1));
        assert!(pairing.accepts_passkey(Some(1)));
        assert!(!pairing.accepts_passkey(Some(2)));
        assert!(!pairing.accepts_passkey(None));
        assert!(!pairing.releases_slot(Some(1), false));
        assert!(pairing.releases_slot(None, false));
        assert!(!pairing.releases_slot(None, true)); // Successful pairing keeps its connection.
        assert!(!pairing.releases_slot(Some(2), true));
        assert!(pairing.releases_slot(Some(2), false));
        assert!(PairingSession::authorized_encryption(
            true, false, true, false
        ));
        assert!(!PairingSession::authorized_encryption(
            true, true, true, false
        )); // An old journal key cannot authorize new SMP.
        assert!(!PairingSession::authorized_encryption(
            true, false, false, false
        ));
        assert!(!PairingSession::authorized_encryption(
            false, true, true, true
        ));
        assert!(PairingSession::authorized_encryption(
            true, true, true, true
        ));
    }
}
