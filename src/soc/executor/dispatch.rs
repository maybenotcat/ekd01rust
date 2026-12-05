//! Hardware-independent admission and nesting rules for IRQ-return executors.
const MODE_MASK: u32 = 0x1f;
const SUPERVISOR_MODE: u32 = 0x13;
const IRQ_MASK: u32 = 0x80;

/// Layout saved by the common hardware IRQ entry.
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
        // Enter ARM with IRQs masked until the new stack is installed. The
        // original status, including Thumb and IRQ state, is saved separately.
        self.status = (self.status & !0x20) | IRQ_MASK;
        self.pc = trampoline;
    }
}

/// Fields read by platform/executor.S before it enables hardware IRQs.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Context {
    pub stack_top: u32,
    pub return_pc: u32,
    pub return_status: u32,
}
impl Context {
    pub const EMPTY: Self = Self {
        stack_top: 0,
        return_pc: 0,
        return_status: 0,
    };
}
const _: () = assert!(core::mem::offset_of!(Context, stack_top) == 0);
const _: () = assert!(core::mem::offset_of!(Context, return_pc) == 4);
const _: () = assert!(core::mem::size_of::<Context>() == 12);

/// One executor per priority; larger indices have higher priority.
pub struct Dispatcher<const N: usize> {
    enabled: u32,
    pending: u32,
    current: Option<usize>,
    previous: [Option<usize>; N],
}
impl<const N: usize> Dispatcher<N> {
    pub const fn new() -> Self {
        assert!(N > 0 && N <= 32);
        Self {
            enabled: 0,
            pending: 0,
            current: None,
            previous: [None; N],
        }
    }
    pub fn enable(&mut self, index: usize) {
        assert!(index < N);
        assert!(
            self.enabled & (1 << index) == 0,
            "executor priority already registered"
        );
        self.enabled |= 1 << index;
    }
    pub fn wake(&mut self, index: usize) {
        assert!(
            index < N && self.enabled & (1 << index) != 0,
            "executor not registered"
        );
        self.pending |= 1 << index;
    }
    pub fn current(&self) -> Option<usize> {
        self.current
    }
    pub fn enter(&mut self, status: u32) -> Option<usize> {
        if status & MODE_MASK != SUPERVISOR_MODE || status & IRQ_MASK != 0 {
            return None;
        }
        let next = (0..N).rev().find(|&index| {
            self.enabled & self.pending & (1 << index) != 0
                && self.current.is_none_or(|active| index > active)
        })?;
        self.pending &= !(1 << next);
        self.previous[next] = self.current;
        self.current = Some(next);
        Some(next)
    }
    pub fn finish(&mut self) -> usize {
        let index = self.current.expect("no active priority executor");
        self.current = self.previous[index].take();
        index
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn irq_redirect_preserves_gprs_flags_and_masks_only_transition() {
        let mut frame = InterruptFrame {
            status: 0xa000_0073,
            padding: 0xdead_beef,
            registers: core::array::from_fn(|i| 0x1234_0000 + i as u32),
            pc: 0x1005_0782,
        };
        let original = frame;
        frame.redirect(0x1005_0800);
        assert_eq!(frame.registers, original.registers);
        assert_eq!(frame.padding, original.padding);
        assert_eq!(frame.status, (original.status & !0x20) | IRQ_MASK);
        assert_eq!(frame.pc, 0x1005_0800);
        let mut d = Dispatcher::<3>::new();
        d.enable(2);
        d.wake(2);
        assert_eq!(
            d.enter(frame.status),
            None,
            "no nesting before stack switch"
        );
        assert_eq!(d.enter(original.status), Some(2));
    }
    #[test]
    fn highest_ready_priority_wins_and_lower_work_is_retained() {
        let mut d = Dispatcher::<3>::new();
        for i in 0..3 {
            d.enable(i);
            d.wake(i);
        }
        for expected in [2, 1, 0] {
            assert_eq!(d.enter(0x53), Some(expected));
            assert_eq!(d.enter(0x53), None);
            assert_eq!(d.finish(), expected);
            assert_eq!(d.current(), None);
        }
        assert_eq!(d.enter(0x53), None);
    }
    #[test]
    fn higher_priorities_preempt_and_unwind_to_the_interrupted_executor() {
        let mut d = Dispatcher::<3>::new();
        for i in 0..3 {
            d.enable(i);
        }
        for i in 0..3 {
            d.wake(i);
            assert_eq!(d.enter(0x73), Some(i));
        }
        d.wake(0);
        d.wake(1);
        for expected in [2, 1, 0] {
            assert_eq!(d.current(), Some(expected));
            if expected != 0 {
                assert_eq!(d.enter(0x53), None);
            }
            assert_eq!(d.finish(), expected);
        }
        assert_eq!(d.enter(0x53), Some(1));
        d.finish();
        assert_eq!(d.enter(0x53), Some(0));
    }
    #[test]
    fn wake_during_poll_never_recurses_and_is_not_lost() {
        let mut d = Dispatcher::<2>::new();
        d.enable(1);
        d.wake(1);
        assert_eq!(d.enter(0x53), Some(1));
        d.wake(1);
        assert_eq!(d.enter(0x53), None);
        d.finish();
        assert_eq!(d.enter(0x53), Some(1));
        d.finish();
        assert_eq!(d.enter(0x53), None);
    }
    #[test]
    fn startup_masked_code_and_nested_hardware_irqs_cannot_enter() {
        let mut d = Dispatcher::<2>::new();
        assert_eq!(d.enter(0x53), None);
        d.enable(0);
        d.wake(0);
        for status in [0x12, 0x52, 0xd3, 0x11, 0x17, 0x1f] {
            assert_eq!(d.enter(status), None);
        }
        assert_eq!(d.enter(0x73), Some(0));
    }
    #[test]
    #[should_panic(expected = "already registered")]
    fn duplicate_priority_is_rejected() {
        let mut d = Dispatcher::<2>::new();
        d.enable(0);
        d.enable(0);
    }
    #[test]
    fn nested_executors_keep_independent_return_addresses_and_status() {
        let mut d = Dispatcher::<3>::new();
        let mut contexts = [Context::EMPTY; 3];
        for i in 0..3 {
            d.enable(i);
            d.wake(i);
            let slot = d.enter(0x53).unwrap();
            contexts[slot] = Context {
                stack_top: 0x100000 + (i as u32 + 1) * 0x8000,
                return_pc: 0x10050000 + i as u32 * 4,
                return_status: 0xa0000053 ^ ((i as u32) << 28),
            };
        }
        for i in (0..3).rev() {
            let slot = d.finish();
            assert_eq!(slot, i);
            assert_eq!(contexts[slot].return_pc, 0x10050000 + i as u32 * 4);
            assert_eq!(
                contexts[slot].return_status,
                0xa0000053 ^ ((i as u32) << 28)
            );
        }
    }
}
