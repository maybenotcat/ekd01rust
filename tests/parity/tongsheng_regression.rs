#[cfg(feature = "board-uart")]
use crate::motor::mode::MotorProtocol;
use crate::motor::tongsheng::codec::*;

#[test]
fn tse_command_matches_raw_original_strb_offsets_and_stock_receiver() {
    let mut command = Command {
        assist: 0,
        lights: false,
        walk: false,
        wheel_x10: 260,
        speed_limit: 25,
    };
    // Independent instruction evidence: 1016126C halfword 7160 is STRB #5,
    // 101612FC halfword 70C8 is STRB #3. Check every byte, not only checksum.
    assert_eq!((0x7160u16 >> 6) & 31, 5);
    assert_eq!(command.encode(), [0x59, 0x10, 0, 26, 0, 25, 0x9c]);
    for (level, mask) in ASSIST_MASKS.iter().enumerate() {
        command.assist = level as u8;
        assert_eq!(command.encode()[1], *mask);
    }
    command.walk = true;
    command.lights = true;
    let packet = command.encode();
    assert_eq!(packet[1], 0x21);
    assert_eq!(packet[4], 0);
    assert_eq!(packet[5], 25);
    assert_eq!(
        packet[..6].iter().copied().fold(0u8, u8::wrapping_add),
        packet[6]
    );
}

fn frame(period: u16, error: u8) -> [u8; 9] {
    let mut b = [
        0x43,
        12,
        0,
        0,
        21,
        error,
        period as u8,
        (period >> 8) as u8,
        0,
    ];
    b[8] = b[..8].iter().copied().fold(0u8, u8::wrapping_add);
    b
}

#[test]
fn tse_reply_resynchronizes_and_uses_original_error_translation() {
    let mut parser = ReplyParser::default();
    let mut bad = frame(500, 3);
    bad[8] ^= 1;
    for b in bad {
        assert!(parser.push(b).is_none());
    }
    assert_eq!(parser.malformed, 1);
    let mut replies = Vec::new();
    for b in [0x99, 0x43, 0xff]
        .into_iter()
        .chain(frame(500, 3))
        .chain(frame(0x707, 13))
    {
        if let Some(Packet::Basic(reply)) = parser.push(b) {
            replies.push(reply);
        }
    }
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0].error, Some(0x14));
    assert_eq!(replies[1].error, None);
    assert_eq!(replies[0].speed_x100(260), 746);
    assert_eq!(replies[1].speed_x100(260), 0);
}

#[test]
fn tse_distance_discards_gaps_and_handles_tick_wrap() {
    let mut travel = TravelIntegrator::default();
    assert_eq!(travel.observe(3600, u32::MAX - 63), 0);
    assert_eq!(travel.observe(3600, 64), 10);
    assert_eq!(travel.observe(3600, 1024), 0);
    assert_eq!(travel.observe(0, 1152), 10);
    assert_eq!(travel.observe(0, 1280), 0);
}

#[test]
#[cfg(feature = "board-uart")]
fn tse_settings_persist_and_menu_excludes_can_only_items() {
    use crate::{
        preferences::*,
        storage::SettingsStore,
        ui::{
            data::Item,
            model::{Page, UiModel},
        },
    };
    use std::{cell::RefCell, rc::Rc};
    let bus = Rc::new(RefCell::new(crate::soc::flash::Flash::default()));
    let mut prefs = Preferences::default();
    prefs.settings.motor_protocol = MotorProtocol::TongshengUart;
    prefs.settings.uart_wheel_x10 = 280;
    prefs.settings.uart_speed_limit = 40;
    SettingsManager::new(SettingsStore::new(bus.clone()))
        .save(&prefs)
        .unwrap();
    assert_eq!(SettingsManager::new(SettingsStore::new(bus)).load(), prefs);
    let mut model = UiModel::new(prefs);
    model.enter(Page::Motor);
    let items: Vec<_> = (0..model.count()).map(|row| model.item(row)).collect();
    assert_eq!(items, [Item::Limit, Item::Wheel, Item::Back]);
}

#[test]
fn tse_electrical_path_matches_original_adc_and_power_callbacks() {
    use ekd01_board::battery_voltage::{calibrated_microvolts, pack_decivolts};
    let uv = calibrated_microvolts(4700, 10);
    assert_eq!(uv, (470 * 5434 + 14466) / 2);
    let voltage = pack_decivolts(uv);
    assert_eq!(voltage, ((uv + 9250) / 2500) as u16);
    let mut filter = PowerFilter::default();
    assert_eq!(filter.update(10, 520), 104);
    assert_eq!(filter.update(20, 520), 156);
    for _ in 0..10 {
        filter.update(20, 520);
    }
    assert_eq!(filter.update(20, 520), 208);
    let mut telemetry = crate::telemetry::Telemetry::default();
    telemetry.valid = 2;
    telemetry.electric_tick = 10;
    telemetry.filtered_power = Some(156);
    assert_eq!(telemetry.power_watts(10), Some(156));
    assert_eq!(telemetry.power_watts(394), None);
}

#[test]
#[cfg(feature = "board-uart")]
fn tse_backend_owns_uart_without_can_services_and_exposes_filtered_power() {
    use crate::{motor::client::MotorClient, preferences::Settings, soc::bridge_uart};
    bridge_uart::reset();
    let settings = Settings {
        motor_protocol: MotorProtocol::TongshengUart,
        ..Settings::default()
    };
    let mut client = MotorClient::configured(0, &settings);
    client.controls(9, 2, true, 3);
    client.service(0, |_| {
        panic!("Native motor replies must not become MCU key events")
    });
    let sent = bridge_uart::output();
    assert_eq!(sent.len(), 1);
    assert_eq!(&sent[0][..6], &[0x59, 0x41, 0, 26, 0, 25]);
    bridge_uart::inject_bytes(&frame(500, 3));
    client.service(1, |_| panic!("Unexpected key"));
    let status = client.status();
    assert!(status.motor_online(1));
    assert_eq!(status.telemetry.speed, 740);
    assert_eq!(status.telemetry.voltage, 5200);
    assert_eq!(status.telemetry.power_watts(1), Some(218));
    assert_eq!(status.telemetry.error, 0x14);
    assert!(!status.telemetry.speed_fresh(385));
}

fn extension() -> [u8; 15] {
    let mut b = [
        0x46, 80, 90, 0x34, 0x12, 0xa5, 0x0b, 7, 0, 0x43, 0x46, 0, 0, 3, 0,
    ];
    b[14] = b[..14].iter().copied().fold(0u8, u8::wrapping_add);
    b
}

#[test]
fn tse_stock_24_byte_burst_keeps_independent_frames_and_raw_units() {
    let mut parser = ReplyParser::default();
    let packets: Vec<_> = frame(150, 0)
        .into_iter()
        .chain(extension())
        .chain(frame(4100, 11))
        .filter_map(|b| parser.push(b))
        .collect();
    assert_eq!(packets.len(), 3);
    let Packet::Basic(first) = packets[0] else {
        panic!("basic first")
    };
    assert_eq!(first.period_ms(), 300);
    assert_eq!(first.speed_x100(260), 2489);
    let Packet::Extension(extra) = packets[1] else {
        panic!("extension second")
    };
    assert_eq!(extra.capacity_raw, 0x1234);
    assert_eq!(extra.current_raw, 0x4643);
    assert_eq!(extra.battery_temperature_tenths_c(), Some(250));
    let Packet::Basic(last) = packets[2] else {
        panic!("basic last")
    };
    assert_eq!(last.error, Some(0x30));
    assert_eq!(last.speed_x100(260), 0);
    assert_eq!(parser.malformed, 0);
}

#[test]
fn tse_valid_extension_cannot_emit_an_embedded_valid_basic_frame() {
    let mut ext = [0x46; 15];
    ext[1..10].copy_from_slice(&frame(150, 0));
    ext[14] = ext[..14].iter().copied().fold(0u8, u8::wrapping_add);
    let mut parser = ReplyParser::default();
    let packets: Vec<_> = ext.into_iter().filter_map(|b| parser.push(b)).collect();
    assert!(matches!(packets.as_slice(), [Packet::Extension(_)]));
    assert_eq!(parser.malformed, 0);
    let mut bad = [0; 15];
    bad[0] = 0x46;
    let packets: Vec<_> = bad
        .into_iter()
        .chain(frame(150, 0))
        .filter_map(|b| parser.push(b))
        .collect();
    assert!(matches!(packets.as_slice(), [Packet::Basic(_)]));
    assert_eq!(parser.malformed, 1);
    for b in [0x46, 0x43, 0] {
        assert!(parser.push(b).is_none());
    }
    parser.reset();
    let packets: Vec<_> = frame(150, 0)
        .into_iter()
        .filter_map(|b| parser.push(b))
        .collect();
    assert!(matches!(packets.as_slice(), [Packet::Basic(_)]));
}

#[test]
fn tse_extension_absence_and_arbitrary_bytes_do_not_create_temperature_readings() {
    let mut parser = ReplyParser::default();
    for raw in [0u16, 2730, 2731, 2981, 5281, 5282, u16::MAX] {
        let mut bytes = extension();
        bytes[5..7].copy_from_slice(&raw.to_le_bytes());
        bytes[14] = bytes[..14].iter().copied().fold(0u8, u8::wrapping_add);
        let extra = bytes
            .into_iter()
            .filter_map(|b| parser.push(b))
            .next()
            .unwrap();
        let Packet::Extension(extra) = extra else {
            panic!("extension expected")
        };
        let expected = match raw {
            2731 => Some(0),
            2981 => Some(250),
            5281 => Some(2550),
            _ => None,
        };
        assert_eq!(extra.battery_temperature_tenths_c(), expected);
    }
    // Exercise every possible input byte with bounded storage, including both
    // headers inside corrupt candidates. This is native parser code, no CPU emulation.
    for _ in 0..4 {
        for byte in 0..=255 {
            let _ = parser.push(byte);
        }
    }
    parser.reset();
    assert_eq!(
        frame(150, 0)
            .into_iter()
            .filter_map(|b| parser.push(b))
            .count(),
        1
    );
}

#[test]
fn tse_settings_match_motor_staging_bounds_without_changing_other_backends() {
    use crate::{
        motor::{
            bafang_can::transfer::RequestResult, bafang_uart::BafangUartClient,
            client::MotorBackend, tongsheng::TongshengClient,
        },
        preferences::Settings,
    };
    let mut tong = TongshengClient::start(0, &Settings::default());
    for values in [[1100, 60, 0], [9900, 340, 0]] {
        assert!(valid_settings(values[0], values[1]));
        assert_eq!(tong.apply_basic(values, 0), RequestResult::Accepted);
    }
    for values in [
        [1000, 260, 0],
        [10000, 260, 0],
        [2500, 50, 0],
        [2500, 350, 0],
        [2500, 265, 0],
        [2550, 260, 0],
    ] {
        assert_eq!(tong.apply_basic(values, 0), RequestResult::Invalid);
    }
    let mut bafang = BafangUartClient::start(0, &Settings::default());
    assert_eq!(
        bafang.apply_basic([1000, 50, 0], 0),
        RequestResult::Accepted
    );
    assert_eq!(
        bafang.apply_basic([6000, 350, 0], 0),
        RequestResult::Accepted
    );
    assert_eq!(
        bafang.apply_basic([9900, 340, 0], 0),
        RequestResult::Accepted
    );
    assert_eq!(
        bafang.apply_basic([10000, 340, 0], 0),
        RequestResult::Invalid
    );
}

#[test]
#[cfg(feature = "board-uart")]
fn uart_menu_uses_protocol_specific_bounds() {
    use crate::{
        input::ButtonEvents,
        preferences::Preferences,
        ui::{
            data::Item,
            model::{Page, UiModel, View},
        },
    };
    for (protocol, low, high, wheel_low, wheel_high) in [
        (MotorProtocol::TongshengUart, 110u16, 990u16, 60u16, 340u16),
        (MotorProtocol::BafangUart, 100, 990, 50, 350),
    ] {
        let mut prefs = Preferences::default();
        prefs.settings.motor_protocol = protocol;
        let mut ui = UiModel::new(prefs);
        ui.navigation.view = View::Menu;
        ui.enter(Page::Motor);
        for (item, initial, key, expected) in [
            (Item::Limit, low, 2, low),
            (Item::Limit, high, 1, high),
            (Item::Wheel, wheel_low, 2, wheel_low),
            (Item::Wheel, wheel_high, 1, wheel_high),
        ] {
            ui.navigation.selected = (0..ui.count()).find(|&r| ui.item(r) == item).unwrap();
            ui.navigation.editing = true;
            ui.basic.limit_x10 = initial;
            ui.basic.wheel = initial;
            ui.step(
                ButtonEvents {
                    pressed: key,
                    ..Default::default()
                },
                0,
            );
            assert_eq!(
                if item == Item::Limit {
                    ui.basic.limit_x10
                } else {
                    ui.basic.wheel
                },
                expected
            );
        }
    }
}

#[test]
#[cfg(feature = "board-uart")]
fn tse_battery_extension_requires_basic_status_and_never_becomes_motor_temperature() {
    use crate::{
        motor::{client::MotorBackend, tongsheng::TongshengClient},
        preferences::Settings,
        soc::bridge_uart as wire,
    };
    wire::reset();
    let mut client = TongshengClient::start(0, &Settings::default());
    wire::inject_bytes(&extension());
    client.service(1, &mut |_| {});
    assert!(!client.status().motor_online(1));
    assert!(client.status().battery_info.measurements.is_none());
    let mut basic = frame(150, 0);
    basic[2] = STATUS_BMS_FRESH;
    basic[8] = basic[..8].iter().copied().fold(0u8, u8::wrapping_add);
    wire::inject_bytes(&basic);
    client.service(2, &mut |_| {});
    let m = client.status().battery_info.measurements.unwrap().value;
    assert_eq!(m.relative_percent, Some(100));
    assert_eq!(m.temperature_tenths_c, Some(250));
    assert!(m.voltage_uv.is_none() && m.current_ma.is_none() && m.remaining_mah.is_none());
    wire::inject_bytes(&frame(150, 0)); // BMS no longer fresh; retained extension must not count.
    client.service(3, &mut |_| {});
    assert_eq!(
        client
            .status()
            .battery_info
            .measurements
            .unwrap()
            .value
            .temperature_tenths_c,
        None
    );
    client.service(387, &mut |_| {});
    assert!(client.status().battery_info.measurements.is_none());
}
