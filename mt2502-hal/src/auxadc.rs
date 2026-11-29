//! MT2502 immediate ADC acquisition. Calibration and divider policy belong to the board.
use crate::{mmio::*, registers::*};

pub struct AuxAdc {
    channel: u8,
}
impl AuxAdc {
    /// Caller must be the sole AUXADC owner; no scheduler/charger ADC user may coexist.
    pub unsafe fn initialize(channel: u8) -> Self {
        assert!(channel < 16);
        // Original TSE N22 ADC init 10054CA0; normal acquisition 10225938.
        write16(AUXADC_SYNC, 0);
        write16(AUXADC_CON, AUXADC_CON_INITIAL);
        update16(
            ABBA_AUX_CON5,
            AUXADC_SAMPLE_COUNT_MASK,
            AUXADC_SAMPLE_COUNT_100,
        );
        // Same three internal measurement enables as adcsche_adc_measure_en(1).
        update16(CHR_CON10, ADC_EN_MASK, ADC_EN_MASK);
        write16(ADC_CLOCK_GATE_CLEAR, ADC_CLOCK_GATE);
        Self { channel }
    }
    pub fn request(&mut self) {
        write16(AUXADC_IMM, 0);
        // Original adc_dummy_read() drains channels 0..4 before a new trigger.
        for channel in 0..5 {
            let _ = read16(AUXADC_DAT(channel));
        }
        write16(AUXADC_IMM, 1 << self.channel);
    }
    /// Poll on a later scheduler tick; never spin with IRQs masked.
    pub fn poll(&mut self) -> Option<u16> {
        if read16(AUXADC_CON) & AUXADC_CON_RUN != 0 {
            return None;
        }
        Some(read16(AUXADC_DAT(self.channel)) & AUXADC_DATA_MASK)
    }
    pub fn stop(&mut self) {
        write16(AUXADC_IMM, 0);
        write16(ADC_CLOCK_GATE_SET, ADC_CLOCK_GATE);
        update16(CHR_CON10, ADC_EN_MASK, 0);
    }
}
