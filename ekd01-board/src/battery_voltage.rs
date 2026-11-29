//! Native UART EKD01 battery input, from original TSE N22 ADC and voltage callbacks.
use core::marker::PhantomData;
use mt2502_hal::{auxadc::AuxAdc, environment::Trace};

// 10139660: logical input 6 -> OEM ADC_ACCESSORYID at 103C08B0 -> physical 4.
const BATTERY_ADC_CHANNEL: u8 = 4;
const SAMPLE_COUNT: u32 = 10;
// Default calibration at F00D0C30: channel-4 slope, offset and factor 50/100.
const SLOPE_UV: u32 = 5434;
const OFFSET_UV: u32 = 14466;

pub fn calibrated_microvolts(sum: u32, count: u32) -> u32 {
    if count == 0 {
        return 0;
    }
    ((sum as u64 * SLOPE_UV as u64 + count as u64 * OFFSET_UV as u64) / (count as u64 * 2)) as u32
}
pub fn pack_decivolts(adc_uv: u32) -> u16 {
    // 1015DF54: (adc_uv / 25000 + 0.37) * 10, truncated.
    ((adc_uv as u64 + 9250) / 2500).min(u16::MAX as u64) as u16
}

pub struct BatteryVoltage<P: Trace> {
    adc: AuxAdc,
    started: u32,
    sum: u32,
    samples: u32,
    latest: Option<(u16, u32)>,
    reported: bool,
    failures: u32,
    _trace: PhantomData<P>,
}
impl<P: Trace> BatteryVoltage<P> {
    pub fn initialize(now: u32) -> Self {
        let mut adc = unsafe { AuxAdc::initialize(BATTERY_ADC_CHANNEL) };
        adc.request();
        P::log("[TSE ADC] INIT; logical6/physical4; original calibration and divider\n");
        Self {
            adc,
            started: now,
            sum: 0,
            samples: 0,
            latest: None,
            reported: false,
            failures: 0,
            _trace: PhantomData,
        }
    }
    pub fn service(&mut self, now: u32) {
        let elapsed = now.wrapping_sub(self.started);
        if elapsed == 0 {
            return;
        }
        if let Some(raw) = self.adc.poll() {
            self.sum += raw as u32;
            self.samples += 1;
            if self.samples == SAMPLE_COUNT {
                let uv = calibrated_microvolts(self.sum, self.samples);
                let decivolts = pack_decivolts(uv);
                self.latest = Some((decivolts, now));
                if !self.reported {
                    P::hex("[TSE ADC] RAW_AVERAGE", self.sum / self.samples);
                    P::hex("[TSE ADC] INPUT_UV", uv);
                    P::hex("[TSE ADC] PACK_X10", decivolts as u32);
                    self.reported = true;
                }
                self.sum = 0;
                self.samples = 0;
            }
        } else if elapsed < 13 {
            return;
        } else {
            self.failures += 1;
            if self.failures <= 3 {
                P::log("[TSE ADC] CONVERSION_TIMEOUT\n");
            }
            self.sum = 0;
            self.samples = 0;
        }
        self.started = now;
        self.adc.request();
    }
    pub fn voltage(&self, now: u32) -> Option<u16> {
        self.latest
            .filter(|(_, tick)| now.wrapping_sub(*tick) < 384)
            .map(|(value, _)| value)
    }
    pub fn stop(&mut self) {
        self.adc.stop();
    }
}
