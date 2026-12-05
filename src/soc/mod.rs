//! Binary integration and EKD01 policy; peripheral implementations live in the HAL.
pub mod buttons;
pub mod critical;
pub mod executor;
pub mod flash;
pub mod memory;
pub mod time;
pub use mt2502_hal::{mmio, registers, watchdog::Watchdog};

pub struct Environment;
impl mt2502_hal::environment::Trace for Environment {
    fn log(text: &str) {
        DebugUart::log(text);
    }
    fn hex(name: &str, value: u32) {
        DebugUart::hex(name, value);
    }
}
impl mt2502_hal::environment::Runtime for Environment {
    fn now() -> u32 {
        time::Timer::now()
    }
    async fn delay_ticks(ticks: u64) {
        embassy_time::Timer::after_ticks(ticks).await;
    }
}
pub mod backlight {
    pub type Backlight = ekd01_board::backlight::Backlight<super::Environment>;
}
pub mod bridge_uart {
    pub type BridgeUart = ekd01_board::bridge_uart::BridgeUart<super::Environment>;
}
pub mod battery_voltage {
    pub type BatteryVoltage = ekd01_board::battery_voltage::BatteryVoltage<super::Environment>;
}
pub mod btif {
    pub type Btif = mt2502_hal::btif::Btif<super::Environment>;
    pub use mt2502_hal::btif::BtifError;
}
pub mod pmu {
    pub type Pmu = ekd01_board::power::Power<super::Environment>;
}
pub mod rtc {
    pub type Rtc = ekd01_board::rtc::Rtc<super::Environment>;
    pub use mt2502_hal::rtc::ClockTime;
}
pub mod display {
    pub type Display = ekd01_board::display::Display<super::Environment>;
    pub use ekd01_board::display::{DisplayError, HEIGHT, WIDTH};
}

use core::fmt;

pub struct DebugUart;
static DEFERRED_LOG: critical_section::Mutex<core::cell::RefCell<heapless::Deque<u8, 4096>>> =
    critical_section::Mutex::new(core::cell::RefCell::new(heapless::Deque::new()));
static DROPPED_LOG_BYTES: critical_section::Mutex<core::cell::Cell<u32>> =
    critical_section::Mutex::new(core::cell::Cell::new(0));
impl DebugUart {
    fn put(byte: u8) -> bool {
        mt2502_hal::debug_uart::Uart1::put(byte)
    }
    pub fn log(text: &str) {
        if executor::in_priority_context() {
            // Priority tasks must not wait for UART1 while peripherals need IRQs.
            critical_section::with(|cs| {
                let mut queue = DEFERRED_LOG.borrow(cs).borrow_mut();
                for byte in text.bytes() {
                    if queue.push_back(byte).is_err() {
                        let dropped = DROPPED_LOG_BYTES.borrow(cs);
                        dropped.set(dropped.get().saturating_add(1));
                    }
                }
            });
            return;
        }
        Self::write_immediate(text);
    }
    fn write_immediate(text: &str) {
        // Only background code writes UART1 during normal operation. Priority
        // logs are queued, so IRQs need not be masked while bytes leave the FIFO.
        for byte in text.bytes() {
            if byte == b'\n' && !Self::put(b'\r') {
                break;
            }
            if !Self::put(byte) {
                break;
            }
        }
    }
    pub fn flush_deferred() {
        let dropped = critical_section::with(|cs| DROPPED_LOG_BYTES.borrow(cs).replace(0));
        if dropped != 0 {
            Self::hex("[LOG] DROPPED_BYTES", dropped);
        }
        let mut bytes = [0; 128];
        let count = critical_section::with(|cs| {
            let mut queue = DEFERRED_LOG.borrow(cs).borrow_mut();
            let mut count = 0;
            while count < bytes.len() {
                let Some(byte) = queue.pop_front() else {
                    break;
                };
                bytes[count] = byte;
                count += 1;
            }
            count
        });
        if let Ok(text) = core::str::from_utf8(&bytes[..count]) {
            Self::log(text);
        }
    }
    pub fn hex(name: &str, value: u32) {
        use fmt::Write;
        let _ = writeln!(Self, "{name}={value:08X}");
    }
}

/// Crash reports bypass the deferred queue even if the motor executor panics.
pub struct FaultUart;
impl fmt::Write for FaultUart {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        critical_section::with(|_| DebugUart::write_immediate(text));
        Ok(())
    }
}
impl fmt::Write for DebugUart {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        Self::log(text);
        Ok(())
    }
}
