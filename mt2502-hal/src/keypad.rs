//! Hardware keypad scanner control for software GPIO scanning.
use crate::{mmio::write16, registers::KP_EN};

/// Original MT6261/MT2502 sw_kbd_idle_stage uses a halfword write.
pub fn disable_scanner() {
    write16(KP_EN, 0);
}
