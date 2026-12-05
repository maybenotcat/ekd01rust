//! Application execution policy; the ARMv5 port has no knowledge of the motor.
use crate::soc::executor::{Priority, PriorityExecutor};
use embassy_executor::SendSpawner;

static MOTOR_SPAWNER: critical_section::Mutex<core::cell::Cell<Option<SendSpawner>>> =
    critical_section::Mutex::new(core::cell::Cell::new(None));

pub fn initialize() {
    static MOTOR: static_cell::StaticCell<PriorityExecutor<32768>> = static_cell::StaticCell::new();
    let executor = MOTOR.init_with(PriorityExecutor::new);
    let spawner = executor.start(Priority::new(1));
    critical_section::with(|cs| {
        assert!(MOTOR_SPAWNER.borrow(cs).replace(Some(spawner)).is_none());
    });
}

pub fn motor_spawner() -> SendSpawner {
    // Initialization precedes IRQ enable and application task creation.
    critical_section::with(|cs| MOTOR_SPAWNER.borrow(cs).get())
        .expect("application executors not initialized")
}
