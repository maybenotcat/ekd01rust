//! Embassy ARMv5 port: a thread executor and reusable IRQ-return priority executors.
//! Hardware IRQ handlers only enqueue work. Tasks run in SVC with IRQs enabled.
mod dispatch;
use core::{cell::RefCell, mem::MaybeUninit};
use critical_section::Mutex;
use dispatch::{Context, Dispatcher, InterruptFrame};
use embassy_executor::{SendSpawner, Spawner, raw};

core::arch::global_asm!(include_str!("../../platform/executor.S"), options(raw));

const PRIORITY_LEVELS: usize = 8;
const STACK_GUARD: u32 = 0x4558_4543;
const GUARD_WORDS: usize = 16;

/// Larger numbers preempt smaller numbers. Zero is reserved for thread mode.
#[derive(Clone, Copy)]
pub struct Priority(u8);
impl Priority {
    pub const fn new(value: u8) -> Self {
        assert!(value > 0 && value as usize <= PRIORITY_LEVELS);
        Self(value)
    }
    const fn index(self) -> usize {
        self.0 as usize - 1
    }
}

#[derive(Clone, Copy)]
struct Entry {
    executor: usize,
    guard: usize,
    context: Context,
}
impl Entry {
    const EMPTY: Self = Self {
        executor: 0,
        guard: 0,
        context: Context::EMPTY,
    };
    fn check_guard(self) {
        for index in 0..GUARD_WORDS {
            assert_eq!(
                unsafe { (self.guard as *const u32).add(index).read_volatile() },
                STACK_GUARD,
                "priority executor stack overflow"
            );
        }
    }
}
struct State {
    dispatcher: Dispatcher<PRIORITY_LEVELS>,
    entries: [Entry; PRIORITY_LEVELS],
}
static STATE: Mutex<RefCell<State>> = Mutex::new(RefCell::new(State {
    dispatcher: Dispatcher::new(),
    entries: [Entry::EMPTY; PRIORITY_LEVELS],
}));

#[repr(align(8))]
struct Stack<const BYTES: usize>([u8; BYTES]);

/// Statically allocated executor with its own stack; tasks on it remain cooperative.
/// Register once, then use its SendSpawner to transfer owned Send tasks to it.
pub struct PriorityExecutor<const STACK_BYTES: usize> {
    executor: MaybeUninit<raw::Executor>,
    stack: Stack<STACK_BYTES>,
}
impl<const STACK_BYTES: usize> PriorityExecutor<STACK_BYTES> {
    pub const fn new() -> Self {
        assert!(STACK_BYTES >= 1024 && STACK_BYTES % 8 == 0);
        Self {
            executor: MaybeUninit::uninit(),
            stack: Stack([0; STACK_BYTES]),
        }
    }
    pub fn start(&'static mut self, priority: Priority) -> SendSpawner {
        let index = priority.index();
        // The exclusive static borrow prevents restarting or moving this storage.
        // No task can wake the executor until its spawner has been published.
        let executor = self
            .executor
            .write(raw::Executor::new((index + 1) as *mut ()));
        let bottom = self.stack.0.as_mut_ptr().cast::<u32>();
        for offset in 0..GUARD_WORDS {
            unsafe { bottom.add(offset).write_volatile(STACK_GUARD) };
        }
        critical_section::with(|cs| {
            let mut state = STATE.borrow(cs).borrow_mut();
            state.dispatcher.enable(index);
            state.entries[index] = Entry {
                executor: executor as *const raw::Executor as usize,
                guard: bottom as usize,
                context: Context {
                    stack_top: unsafe { self.stack.0.as_mut_ptr().add(STACK_BYTES) } as u32,
                    ..Context::EMPTY
                },
            };
        });
        executor.spawner().make_send()
    }
}

/// Lowest-priority executor. Its pending tasks are polled from the main loop only.
pub struct ThreadExecutor {
    executor: raw::Executor,
}
impl ThreadExecutor {
    pub fn new() -> Self {
        Self {
            executor: raw::Executor::new(core::ptr::null_mut()),
        }
    }
    pub fn run(&'static mut self, init: impl FnOnce(Spawner), mut idle: impl FnMut()) -> ! {
        let executor = &self.executor;
        init(executor.spawner());
        loop {
            idle();
            unsafe { executor.poll() };
        }
    }
}

pub fn in_priority_context() -> bool {
    critical_section::with(|cs| STATE.borrow(cs).borrow().dispatcher.current().is_some())
}

#[unsafe(export_name = "__pender")]
fn pender(context: *mut ()) {
    if let Some(index) = (context as usize).checked_sub(1) {
        critical_section::with(|cs| STATE.borrow(cs).borrow_mut().dispatcher.wake(index));
    }
    // Thread mode spins. A priority wake is admitted at the next IRQ return;
    // the existing GPT provides an opportunity at least every 1/128 second.
}

unsafe extern "C" {
    fn platform_executor_trampoline();
}

/// Called only from IRQ entry, after its hardware source has been acknowledged.
#[unsafe(no_mangle)]
unsafe extern "C" fn platform_executor_prepare(frame: *mut InterruptFrame) {
    let frame = unsafe { &mut *frame };
    critical_section::with(|cs| {
        let mut state = STATE.borrow(cs).borrow_mut();
        if let Some(index) = state.dispatcher.enter(frame.status) {
            let context = &mut state.entries[index].context;
            context.return_pc = frame.pc;
            context.return_status = frame.status;
            frame.redirect(platform_executor_trampoline as *const () as u32);
        }
    });
}

/// The returned static slot is stable until this executor finishes. IRQs remain
/// masked while assembly reads it; nested executors use different slots.
#[unsafe(no_mangle)]
extern "C" fn platform_executor_context() -> *const Context {
    critical_section::with(|cs| {
        let state = STATE.borrow(cs).borrow();
        let index = state.dispatcher.current().expect("no active executor");
        &state.entries[index].context as *const Context
    })
}

#[unsafe(no_mangle)]
extern "C" fn platform_executor_poll() {
    let entry = critical_section::with(|cs| {
        let state = STATE.borrow(cs).borrow();
        state.entries[state.dispatcher.current().expect("no active executor")]
    });
    entry.check_guard();
    // Each executor has one poll site. Only a strictly higher priority may nest.
    unsafe { (&*(entry.executor as *const raw::Executor)).poll() };
    entry.check_guard();
}

/// Assembly masks IRQs before this call and restores SPSR/PC atomically after it.
#[unsafe(no_mangle)]
extern "C" fn platform_executor_finish() -> u32 {
    critical_section::with(|cs| {
        let mut state = STATE.borrow(cs).borrow_mut();
        let index = state.dispatcher.finish();
        state.entries[index].context.return_status
    })
}
