//! Original board output assertions; electrical net names are not inferred.
use crate::profile::Hardware;
use mt2502_hal::gpio::Pin;

pub struct BoardOutputs {
    _pins: [Option<Pin>; 2],
    _uart_pads: [Option<Pin>; 4],
}
impl BoardOutputs {
    pub fn initialize(hardware: Hardware) -> Self {
        // Apply the verified UART-vs-CAN pad differences without replaying a
        // whole SDK table over active LCD, UART or flash peripherals.
        let mut uart_pads = [None, None, None, None];
        if hardware == Hardware::Uart {
            for (slot, (number, mode, enabled, up, pupd)) in uart_pads.iter_mut().zip([
                (2, 4, false, false, false),
                (33, 0, false, false, true),
                (34, 0, false, false, true),
                (36, 1, true, true, false),
            ]) {
                let mut pin = unsafe { Pin::claim(number) };
                pin.input();
                pin.bias(enabled, up, pupd);
                pin.mode(mode);
                *slot = Some(pin);
            }
        }
        let mut pins = [None, None];
        for (slot, &number) in pins.iter_mut().zip(hardware.asserted_outputs()) {
            let mut pin = unsafe { Pin::claim(number) };
            pin.set(true);
            pin.output();
            pin.mode(0);
            pin.disable_pull();
            *slot = Some(pin);
        }
        Self {
            _pins: pins,
            _uart_pads: uart_pads,
        }
    }
}
