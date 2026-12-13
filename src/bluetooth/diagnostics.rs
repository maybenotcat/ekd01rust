//! Last Bluetooth startup attempt. Never retain command payloads, addresses or keys.
use core::cell::RefCell;
use critical_section::Mutex;

#[derive(Clone, Copy, Default)]
pub enum Patch {
    #[default]
    Pending,
    Transfer {
        acknowledged: usize,
        total: usize,
    },
}

#[derive(Clone, Copy, Default)]
pub struct Diagnostics {
    pub stage: &'static str,
    pub error: [u8; 28],
    pub revision_warning: bool,
    pub hardware: Option<u16>,
    pub rom: Option<u8>,
    pub patch: Patch,
    pub native: Option<[u8; 8]>,
    pub opcode: Option<u16>,
    pub status: Option<u8>,
    pub registers: [Option<u32>; 2],
    pub block: [Option<u32>; 2],
}

static LAST: Mutex<RefCell<Option<Diagnostics>>> = Mutex::new(RefCell::new(None));

pub fn snapshot() -> Diagnostics {
    critical_section::with(|cs| LAST.borrow(cs).borrow().unwrap_or_default())
}

pub(super) fn update(f: impl FnOnce(&mut Diagnostics)) {
    critical_section::with(|cs| {
        let mut slot = LAST.borrow(cs).borrow_mut();
        let d = slot.get_or_insert_default();
        if d.error[0] == 0 {
            f(d);
        }
    });
}

pub(super) fn start() {
    critical_section::with(|cs| {
        LAST.borrow(cs).replace(Some(Diagnostics {
            stage: "Bonds",
            ..Default::default()
        }))
    });
}

/// Latch mismatches across controller resets without freezing the error snapshot.
pub(super) fn warn_revision() {
    update(|d| d.revision_warning = true);
}

pub(super) fn stage(name: &'static str) {
    update(|d| d.stage = name);
}

pub(super) fn command(opcode: u16) {
    update(|d| {
        d.opcode = Some(opcode);
        d.status = None;
    });
}

pub(super) fn completion(opcode: u16, status: u8) {
    update(|d| {
        if d.opcode == Some(opcode) {
            d.status = Some(status);
        }
    });
}

pub(super) fn fail(reason: &str) {
    update(|d| {
        for (out, byte) in d.error.iter_mut().zip(reason.bytes()) {
            *out = if byte.is_ascii() { byte } else { b'?' };
        }
    });
}

pub(super) fn failure(error: &impl core::fmt::Debug) {
    let text = alloc::format!("{error:?}");
    let reason = text
        .strip_prefix("BleHost(")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(&text);
    fail(reason);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retain_first_failure_until_restart() {
        start();
        command(0x1001);
        completion(0x1001, 0);
        command(0xfcd1);
        completion(0x1001, 1);
        assert_eq!(snapshot().status, None);
        completion(0xfcd1, 2);
        warn_revision();
        stage("Patch");
        assert_eq!(snapshot().stage, "Patch");
        assert_eq!(snapshot().error[0], 0);
        fail("Version layout");
        fail("Host");
        command(0x0c03);
        assert!(snapshot().revision_warning);
        assert!(snapshot().error.starts_with(b"Version layout"));
        assert_eq!(snapshot().opcode, Some(0xfcd1));
        assert_eq!(snapshot().status, Some(2));
        start();
        assert!(!snapshot().revision_warning);
        assert_eq!(snapshot().error[0], 0);
        assert_eq!(snapshot().opcode, None);
    }
}
