//! Original N22 single-key GPIO scan; independent of motor UART packets.
use mt2502_hal::{
    clocks::Clocks,
    gpio::{Pin, configure_software_keypad_bias},
    keypad,
};

// CAN N22 10151E1C / 1022179C, SDK SW_KBD_ROW_SCAN/INTERVAL_TIME.
const SETTLE_US: u32 = 160;
const GPIO_MODE: u32 = 0;
const KEYPAD_MODE: u32 = 1;
pub struct KeyMatrix {
    row: Pin,
    columns: [Pin; 2],
}
impl KeyMatrix {
    pub fn initialize(row_pin: u32, plus: u32, minus: u32) -> Self {
        let mut columns = unsafe { [Pin::claim(plus), Pin::claim(minus)] };
        for pin in &mut columns {
            pin.input();
            pin.set_input_inverted(false);
            // Both UART originals start KCOL0/KCOL1 with PULLEN/PULLSEL set.
            // The shared loader does not replay their generated GPIO table.
            // COL_PU below owns the separate R0/R1 resistor configuration.
            pin.bias(true, true, false);
        }
        let mut matrix = Self {
            row: unsafe { Pin::claim(row_pin) },
            columns,
        };
        // Original sw_kbd_init enters idle before writing CONFIG+0x240.
        matrix.enter_idle();
        configure_software_keypad_bias();
        matrix
    }
    fn drive_row(&mut self, high: bool) {
        self.row.mode(GPIO_MODE);
        self.row.output();
        self.row.set(high);
    }
    fn prepare_columns(&mut self) {
        for pin in &mut self.columns {
            pin.mode(GPIO_MODE);
            // Original COL_PU only sets PUPD/R0/R1, not PULLEN/PULLSEL.
            pin.pull_up_resistor();
        }
    }
    fn enter_idle(&mut self) {
        // CAN N22 101431D4 -> 10151E88: row low, COL_PU, KP_EN=0,
        // then each populated column switches to keypad mode 1.
        self.drive_row(false);
        self.prepare_columns();
        keypad::disable_scanner();
        for pin in &mut self.columns {
            pin.mode(KEYPAD_MODE);
        }
    }
    pub fn sample(&mut self, _now: u32) -> (u8, bool) {
        self.drive_row(false);
        self.prepare_columns();
        self.drive_row(false);
        if Clocks::delay_us(SETTLE_US).is_err() {
            self.enter_idle();
            return (0, false);
        }
        let mut state = 0;
        for (index, pin) in self.columns.iter_mut().enumerate() {
            pin.input();
            if !pin.high() {
                state |= 1 << index;
            }
        }
        self.drive_row(true);
        let settled = Clocks::delay_us(SETTLE_US).is_ok();
        // Also restore the original idle configuration after a timer failure.
        self.enter_idle();
        (state, settled)
    }
}
