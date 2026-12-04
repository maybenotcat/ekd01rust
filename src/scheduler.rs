//! Two Embassy executors on ARMv5: background and IRQ-return motor service.
//! The motor executor runs in SVC mode on its own stack with IRQs enabled.
//! IRQ handlers themselves remain short and never recursively poll an executor.
mod gate;

use core::cell::RefCell;
use critical_section::Mutex;
use embassy_executor::{SendSpawner, Spawner, raw::Executor};
use gate::{Gate, InterruptFrame};

const MOTOR_CONTEXT: usize = 1;
const STACK_GUARD: u32 = 0x4d4f_544f;
const GUARD_WORDS: usize = 16;

struct State {
    gate: Gate,
    executor: usize,
    return_pc: u32,
    return_status: u32,
}
static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State {
    gate: Gate::new(),
    executor: 0,
    return_pc: 0,
    return_status: 0,
}));

unsafe extern "C" {
    static mut __motor_stack_bottom: u32;
    fn motor_executor_trampoline();
}

pub fn initialize(init: impl FnOnce(Spawner)) {
    static EXECUTOR: static_cell::StaticCell<Executor> = static_cell::StaticCell::new();
    let executor = EXECUTOR.init(Executor::new(MOTOR_CONTEXT as *mut ()));
    let bottom = core::ptr::addr_of_mut!(__motor_stack_bottom);
    for index in 0..GUARD_WORDS {
        // The linker reserves this stack exclusively for the priority executor.
        unsafe { bottom.add(index).write_volatile(STACK_GUARD) };
    }
    init(executor.spawner());
    critical_section::with(|cs| {
        let mut state = STATE.borrow(cs).borrow_mut();
        state.executor = executor as *const Executor as usize;
        state.gate.enable();
    });
}

pub fn spawner() -> SendSpawner {
    let address = critical_section::with(|cs| STATE.borrow(cs).borrow().executor);
    assert_ne!(address, 0, "motor executor not initialized");
    // The address is published only after initialization; this accessor never polls.
    unsafe { (&*(address as *const Executor)).spawner().make_send() }
}

pub fn in_motor_context() -> bool {
    critical_section::with(|cs| STATE.borrow(cs).borrow().gate.is_running())
}

#[unsafe(export_name = "__pender")]
fn pender(context: *mut ()) {
    if context as usize == MOTOR_CONTEXT {
        critical_section::with(|cs| STATE.borrow(cs).borrow_mut().gate.wake());
    }
    // Background mode spins. Motor wakeups are admitted at the next IRQ return;
    // GPT guarantees a bound of one 128 Hz tick even without UART traffic.
}

/// Called with IRQs masked, after dispatch has acknowledged its hardware source.
#[unsafe(no_mangle)]
unsafe extern "C" fn motor_executor_prepare(frame: *mut InterruptFrame) {
    // Assembly supplies a live, aligned IRQ frame; no reference escapes this call.
    let frame = unsafe { &mut *frame };
    critical_section::with(|cs| {
        let mut state = STATE.borrow(cs).borrow_mut();
        if !state.gate.enter(frame.status) {
            return;
        }
        state.return_pc = frame.pc;
        state.return_status = frame.status;
        frame.redirect(motor_executor_trampoline as *const () as u32);
    })
}

/// The assembly trampoline has already saved every background GPR and its LR.
#[unsafe(no_mangle)]
extern "C" fn motor_executor_return_pc() -> u32 {
    critical_section::with(|cs| STATE.borrow(cs).borrow().return_pc)
}

#[unsafe(no_mangle)]
extern "C" fn motor_executor_poll() {
    let address = critical_section::with(|cs| STATE.borrow(cs).borrow().executor);
    let bottom = core::ptr::addr_of!(__motor_stack_bottom);
    for index in 0..GUARD_WORDS {
        assert_eq!(
            unsafe { bottom.add(index).read_volatile() },
            STACK_GUARD,
            "motor stack overflow"
        );
    }
    // This poll site is only reachable through the trampoline. Gate remains
    // running until IRQs are masked again at return, so nested IRQs cannot poll it.
    unsafe { (&*(address as *const Executor)).poll() };
    for index in 0..GUARD_WORDS {
        assert_eq!(
            unsafe { bottom.add(index).read_volatile() },
            STACK_GUARD,
            "motor stack overflow"
        );
    }
}

/// Called with IRQs masked; the following LDM^ restores the original CPSR/PC.
#[unsafe(no_mangle)]
extern "C" fn motor_executor_finish() -> u32 {
    critical_section::with(|cs| {
        let mut state = STATE.borrow(cs).borrow_mut();
        state.gate.finish();
        state.return_status
    })
}
