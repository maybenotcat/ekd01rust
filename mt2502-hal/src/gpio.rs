use super::{mmio::*, registers::*};

/// An owned pad. Board construction is responsible for assigning each pin once.
pub struct Pin {
    number: u32,
}
impl Pin {
    /// # Safety
    /// The pin number must exist on this SoC and be assigned exclusively to
    /// this owner. The board must not create another owner of the same pad.
    pub const unsafe fn claim(number: u32) -> Self {
        Self { number }
    }
    pub fn mode(&mut self, mode: u32) {
        let shift = GPIO_MODE_SHIFT(self.number);
        update32(
            GPIO_MODE_REG(self.number),
            GPIO_MODE_FIELD_MASK << shift,
            mode << shift,
        );
    }
    pub fn set(&mut self, high: bool) {
        write32(
            GPIO_BANK(GPIO_OUTPUT_LEVEL0, self.number) + if high { 4 } else { 8 },
            GPIO_PIN_MASK(self.number),
        );
    }
    pub fn output(&mut self) {
        write32(
            GPIO_BANK(GPIO_DIR0_SET, self.number),
            GPIO_PIN_MASK(self.number),
        );
    }
    pub fn input(&mut self) {
        write32(
            GPIO_BANK(GPIO_DIR0_CLR, self.number),
            GPIO_PIN_MASK(self.number),
        );
    }
    pub fn disable_pull(&mut self) {
        write32(
            GPIO_BANK(GPIO_PULL0_CLR, self.number),
            GPIO_PIN_MASK(self.number),
        );
    }
    /// Configure the conventional pull gates and the PUPD direction separately.
    pub fn bias(&mut self, enabled: bool, pull_up: bool, pupd: bool) {
        let mask = GPIO_PIN_MASK(self.number);
        write32(
            GPIO_BANK(
                if enabled {
                    GPIO_PULL0_SET
                } else {
                    GPIO_PULL0_CLR
                },
                self.number,
            ),
            mask,
        );
        write32(
            GPIO_BANK(
                if pull_up {
                    GPIO_PULLSEL0_SET
                } else {
                    GPIO_PULLSEL0_CLR
                },
                self.number,
            ),
            mask,
        );
        write32(
            GPIO_BANK(
                if pupd { GPIO_PUPD0_SET } else { GPIO_PUPD0_CLR },
                self.number,
            ),
            mask,
        );
    }
    /// Set the MT6261/MT2502 PUPD/R0/R1 pull-up network on bank-zero pads.
    /// Matches the original software keypad GPIO_CMD_SET_PUPD_R0_R1(1, 0, 1).
    pub fn pull_up_resistor(&mut self) {
        assert!(
            self.number < 32,
            "pull-up configuration is implemented for bank zero"
        );
        write32(GPIO_R0_CLR_REG0, 1 << self.number);
        write32(GPIO_R1_SET_REG0, 1 << self.number);
        write32(GPIO_PUPD0_CLR, 1 << self.number);
    }
    /// Enable both the resistor network and the conventional GPIO pull gates.
    pub fn pull_up(&mut self) {
        self.pull_up_resistor();
        write32(GPIO_PULLSEL0_SET, 1 << self.number);
        write32(GPIO_PULL0_SET, 1 << self.number);
    }
    pub fn set_input_inverted(&mut self, inverted: bool) {
        assert!(
            self.number < 32,
            "input inversion is implemented for bank zero"
        );
        update32(
            GPIO_DINV0,
            1 << self.number,
            if inverted { 1 << self.number } else { 0 },
        );
    }
    pub fn high(&self) -> bool {
        read32(GPIO_BANK(GPIO_INPUT_LEVEL0, self.number)) & GPIO_PIN_MASK(self.number) != 0
    }
}

pub fn input_bank_zero() -> u32 {
    read32(GPIO_INPUT_LEVEL0)
}

/// Enable the 1.2 Mohm column bias when the hardware keypad is disabled.
/// Original CAN N22 sw_kbd_init and the MT6261 SDK write the same value.
pub fn configure_software_keypad_bias() {
    write32(KPAD_GPIO_PULL_CONFIG, KPAD_GPIO_PULL_CONFIG_SINGLE_KEY);
}
