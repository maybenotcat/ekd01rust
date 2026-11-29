//! N22 auxiliary MCU link configuration; MCU firmware/reset are not touched.
use core::marker::PhantomData;
use mt2502_hal::{
    environment::Trace,
    uart3::{RateConfiguration, Uart3},
};
pub struct BridgeUart<P: Trace> {
    uart: Uart3,
    _environment: PhantomData<P>,
}
impl<P: Trace> BridgeUart<P> {
    /// BF V32 opens UART3 at 1200 baud (101F0FB0); normal 13 MHz divisor.
    pub fn initialize_bafang() -> Self {
        let uart = Uart3::initialize(
            crate::pins::MCU_RX,
            crate::pins::MCU_TX,
            RateConfiguration {
                fix: 15,
                fraction_l: 0,
                fraction_m: 0,
                step: 0,
                divisor_l: 0xa5,
                divisor_h: 2,
                step_count: 0,
                sample_count: 0,
            },
        );
        P::log("[BF_UART] UART3 1200 8N1; IRQ29; no CAN bridge commands\n");
        Self {
            uart,
            _environment: PhantomData,
        }
    }
    /// Native Tongsheng motor link. SDK 13 MHz normal-mode divisor for 9600.
    /// This replaces the CAN bridge transport; both may never own UART3 together.
    pub fn initialize_tongsheng() -> Self {
        let uart = Uart3::initialize(
            crate::pins::MCU_RX,
            crate::pins::MCU_TX,
            RateConfiguration {
                fix: 15,
                fraction_l: 0,
                fraction_m: 0,
                step: 0,
                divisor_l: 85,
                divisor_h: 0,
                step_count: 0,
                sample_count: 0,
            },
        );
        P::log("[TSE] UART3 9600 8N1; IRQ29; no CAN bridge commands\n");
        Self {
            uart,
            _environment: PhantomData,
        }
    }
    pub fn initialize() -> Self {
        let uart = Uart3::initialize(
            crate::pins::MCU_RX,
            crate::pins::MCU_TX,
            RateConfiguration {
                fix: 15,
                fraction_l: 0x55,
                fraction_m: 0,
                step: 3,
                divisor_l: 1,
                divisor_h: 0,
                step_count: 55,
                sample_count: 27,
            },
        );
        P::log("[BRIDGE] UART3 230400; IRQ29; MCU retained\n");
        Self {
            uart,
            _environment: PhantomData,
        }
    }
    pub fn irq() {
        Uart3::irq();
    }
    pub fn receive(&mut self) -> Option<u8> {
        self.uart.receive()
    }
    pub fn send(&mut self, bytes: &[u8]) -> bool {
        self.uart.send(bytes)
    }
    pub fn errors(&self) -> u32 {
        self.uart.errors()
    }
    pub fn stop(&mut self) {
        self.uart.stop();
    }
}
