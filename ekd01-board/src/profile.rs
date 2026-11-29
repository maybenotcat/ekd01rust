//! Physical display wiring, independent of the selected motor protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hardware {
    Can,
    Uart,
}
impl Hardware {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Can => "CAN",
            Self::Uart => "UART",
        }
    }
    pub const fn uses_mcu_keys(self) -> bool {
        matches!(self, Self::Can)
    }
    pub const fn key_columns(self) -> [u32; 2] {
        match self {
            Self::Can => [16, 14],
            // Logical +/- order on the UART display; UI rotation is applied later.
            Self::Uart => [15, 16],
        }
    }
    /// Asserted by the original shared GPIO-device handler, not PWM gates.
    pub const fn asserted_outputs(self) -> &'static [u32] {
        match self {
            Self::Can => &[3, 15],
            Self::Uart => &[3],
        }
    }
}
