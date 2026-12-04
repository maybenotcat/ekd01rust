//! Admission policy shared by the ARM IRQ-return port and native tests.

const MODE_MASK: u32 = 0x1f;
const SUPERVISOR_MODE: u32 = 0x13;
const IRQ_MASK: u32 = 0x80;

/// Layout created by platform/entry.S before calling the Rust IRQ dispatcher.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct InterruptFrame {
    pub status: u32,
    pub padding: u32,
    pub registers: [u32; 13],
    pub pc: u32,
}
const _: () = assert!(core::mem::size_of::<InterruptFrame>() == 64);
const _: () = assert!(core::mem::offset_of!(InterruptFrame, pc) == 60);

impl InterruptFrame {
    pub fn redirect(&mut self, trampoline: u32) {
        self.status &= !0x20; // The trampoline is ARM; original T is kept separately.
        self.pc = trampoline;
    }
}

#[derive(Default)]
pub struct Gate {
    enabled: bool,
    pending: bool,
    running: bool,
}
impl Gate {
    pub const fn new() -> Self {
        Self {
            enabled: false,
            pending: false,
            running: false,
        }
    }
    pub fn enable(&mut self) {
        self.enabled = true;
    }
    pub fn wake(&mut self) {
        self.pending = true;
    }
    /// Only interrupt background SVC code that had hardware IRQs enabled.
    pub fn enter(&mut self, status: u32) -> bool {
        if !self.enabled
            || !self.pending
            || self.running
            || status & MODE_MASK != SUPERVISOR_MODE
            || status & IRQ_MASK != 0
        {
            return false;
        }
        self.pending = false;
        self.running = true;
        true
    }
    pub fn finish(&mut self) {
        assert!(self.running);
        self.running = false;
    }
    pub fn is_running(&self) -> bool {
        self.running
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn irq_redirect_preserves_every_gpr_flags_and_mode() {
        let mut frame = InterruptFrame {
            status: 0xa000_0073,
            padding: 0xdead_beef,
            registers: core::array::from_fn(|i| 0x1234_0000 + i as u32),
            pc: 0x1005_0782,
        };
        let saved = frame;
        frame.redirect(0x1005_0800);
        assert_eq!(frame.registers, saved.registers);
        assert_eq!(frame.padding, saved.padding);
        assert_eq!(frame.status, saved.status & !0x20);
        assert_eq!(frame.pc, 0x1005_0800);
    }

    #[test]
    fn startup_never_polls_an_uninitialized_executor() {
        let mut gate = Gate::new();
        gate.wake();
        assert!(!gate.enter(0x53));
        gate.enable();
        assert!(gate.enter(0x53));
    }
    #[test]
    fn wake_during_poll_is_retained_without_recursive_entry() {
        let mut gate = Gate::new();
        gate.enable();
        gate.wake();
        assert!(gate.enter(0x53));
        gate.wake();
        assert!(!gate.enter(0x53));
        gate.finish();
        assert!(gate.enter(0x53));
        gate.finish();
        assert!(!gate.enter(0x53));
    }
    #[test]
    fn nested_irq_and_masked_contexts_cannot_enter() {
        let mut gate = Gate::new();
        gate.enable();
        gate.wake();
        for status in [0x12, 0x52, 0xd3, 0x11, 0x17, 0x1f] {
            assert!(!gate.enter(status));
        }
        // Thumb background code is valid; the assembly restores its T flag.
        assert!(gate.enter(0x73));
    }
}
