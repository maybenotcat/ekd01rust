//! Native register scripts and real button filtering; no CPU emulation.
use crate::soc::DebugUart;
use mt2502_hal::{mmio, registers, testing};
mod pmu {
    pub struct Pmu {
        pub pressed: bool,
    }
    impl Pmu {
        pub fn power_pressed(&self) -> bool {
            self.pressed
        }
    }
}
#[path = "../../src/soc/buttons.rs"]
mod buttons;

fn setup() {
    testing::reset();
    // GPT free-run increments beyond the original 160 us settling interval.
    testing::counter(32, 0xa00c002c, 0, 5000);
    testing::value(
        32,
        registers::GPIO_INPUT_LEVEL0,
        (1 << 16) | (1 << 15) | (1 << 14),
    );
}

#[test]
fn original_keypad_bias_and_both_columns_are_scanned() {
    setup();
    let mut matrix = ekd01_board::keys::KeyMatrix::initialize(21, 16, 14);
    assert_eq!(mmio::read32(registers::KPAD_GPIO_PULL_CONFIG), 0x1080);
    for (pads, expected) in [
        ((1 << 16) | (1 << 14), 0),
        (1 << 14, 1),
        (1 << 16, 2),
        (0, 3),
    ] {
        testing::value(32, registers::GPIO_INPUT_LEVEL0, pads);
        assert_eq!(matrix.sample(0), (expected, true));
    }
    assert_idle();
}

fn assert_idle() {
    assert_eq!(mmio::read32(registers::GPIO_MODE_REG(16)) & 0x0000000f, 1);
    assert_eq!(
        mmio::read32(registers::GPIO_MODE_REG(14)) & 0x0f000000,
        0x01000000
    );
    assert_eq!(mmio::read32(registers::GPIO_MODE_REG(21)) & 0x00f00000, 0);
    let writes = testing::writes();
    assert!(writes.iter().any(|run| {
        let a = run.access;
        a.address == 0xa00d0024 && a.width == 16 && a.value == 0
    }));
}

#[test]
fn stock_scan_restores_original_idle_order_and_column_modes() {
    setup();
    let mut matrix = ekd01_board::keys::KeyMatrix::initialize(21, 16, 14);
    assert_idle();
    let start = testing::trace().len();
    matrix.sample(0);
    let trace = testing::trace();
    let scan = &trace[start..];
    let mut plus_mode = 1;
    let mut minus_mode = 1;
    let mut input_reads = 0;
    for run in scan {
        let a = run.access;
        if a.write && a.address == 0xa0020c20 {
            plus_mode = a.value & 15;
        }
        if a.write && a.address == 0xa0020c10 {
            minus_mode = (a.value >> 24) & 15;
        }
        if !a.write && a.address == 0xa0020400 {
            assert_eq!((plus_mode, minus_mode), (0, 0));
            input_reads += run.count;
        }
    }
    assert_eq!(input_reads, 2);
    let last_read = scan
        .iter()
        .rposition(|r| !r.access.write && r.access.address == 0xa0020400)
        .unwrap();
    let high = scan
        .iter()
        .position(|r| r.access.write && r.access.address == 0xa0020304 && r.access.value == 1 << 21)
        .unwrap();
    let low = scan
        .iter()
        .rposition(|r| {
            r.access.write && r.access.address == 0xa0020308 && r.access.value == 1 << 21
        })
        .unwrap();
    let disabled = scan
        .iter()
        .rposition(|r| r.access.write && r.access.address == 0xa00d0024)
        .unwrap();
    assert!(last_read < high && high < low && low < disabled);
    let tail: Vec<_> = scan[disabled..]
        .iter()
        .filter(|r| r.access.write)
        .map(|r| r.access)
        .collect();
    assert_eq!(tail.len(), 3);
    assert_eq!((tail[0].width, tail[0].value), (16, 0));
    assert_eq!((tail[1].address, tail[1].value & 15), (0xa0020c20, 1));
    assert_eq!(
        (tail[2].address, (tail[2].value >> 24) & 15),
        (0xa0020c10, 1)
    );
    // Original COL_PU sets only these three resistor-network registers.
    for (address, bit) in [
        (0xa0020b08, 14),
        (0xa0020b24, 14),
        (0xa0020a08, 14),
        (0xa0020b08, 16),
        (0xa0020b24, 16),
        (0xa0020a08, 16),
    ] {
        assert!(
            scan[low..disabled].iter().any(|r| r.access.write
                && r.access.address == address
                && r.access.value == 1 << bit)
        );
    }
    assert!(
        !scan
            .iter()
            .any(|r| r.access.write && matches!(r.access.address, 0xa0020104 | 0xa0020504))
    );
    assert_idle();
}

#[test]
#[cfg(feature = "board-uart")]
fn uart_gpio_keys_ignore_mcu_and_keep_power() {
    setup();
    let mut buttons = buttons::Buttons::initialize(0);
    let mut power = pmu::Pmu { pressed: false };
    for mask in [1 << 15, 1 << 16] {
        for address in [registers::GPIO_PULL0_SET, registers::GPIO_PULLSEL0_SET] {
            assert!(
                testing::writes()
                    .iter()
                    .any(|r| r.access.address == address && r.access.value == mask)
            );
        }
    }
    for now in 0..=4 {
        buttons.service(&power, now);
    }
    buttons.mcu(0x21, 5);
    assert_eq!(buttons.take(5).pressed, 0);
    testing::value(32, registers::GPIO_INPUT_LEVEL0, 1 << 16);
    buttons.service(&power, 5);
    buttons.service(&power, 9);
    assert_eq!(buttons.take(9).pressed, 1);
    buttons.mcu(0x23, 10);
    buttons.service(&power, 10);
    assert_eq!(buttons.take(10).held, 1);
    testing::value(32, registers::GPIO_INPUT_LEVEL0, (1 << 16) | (1 << 15));
    buttons.service(&power, 11);
    buttons.service(&power, 15);
    assert_eq!(buttons.take(15).short, 1);
    testing::value(32, registers::GPIO_INPUT_LEVEL0, 1 << 15);
    buttons.service(&power, 16);
    buttons.service(&power, 20);
    assert_eq!(buttons.take(20).pressed, 2);
    testing::value(32, registers::GPIO_INPUT_LEVEL0, (1 << 16) | (1 << 15));
    buttons.service(&power, 21);
    buttons.service(&power, 25);
    assert_eq!(buttons.take(25).short, 2);
    power.pressed = true;
    buttons.service(&power, 26);
    buttons.service(&power, 30);
    assert_eq!(buttons.take(30).pressed, 4);
}

#[test]
#[cfg(feature = "board-can")]
fn can_uses_mcu_events_without_gpio_scans_and_keeps_power() {
    setup();
    let mut buttons = buttons::Buttons::initialize(0);
    let mut power = pmu::Pmu { pressed: false };
    for now in 0..=4 {
        buttons.service(&power, now);
    }
    assert!(testing::writes().is_empty());
    buttons.mcu(0x21, 5);
    assert_eq!(buttons.take(5).pressed, 1);
    buttons.service(&power, 6);
    assert_eq!(buttons.take(6).held, 1);
    buttons.mcu(0x23, 7);
    assert_eq!(buttons.take(7).short, 1);
    power.pressed = true;
    buttons.service(&power, 8);
    buttons.service(&power, 12);
    assert_eq!(buttons.take(12).pressed, 4);
    assert!(testing::writes().is_empty());
}
