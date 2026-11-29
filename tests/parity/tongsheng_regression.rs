#[cfg(feature = "board-uart")]
use crate::motor::mode::MotorProtocol;
use crate::motor::tongsheng::codec::*;

#[test]
fn tse_original_assist_and_limit_layout_not_osf() {
    let mut command = Command {
        assist: 0,
        lights: false,
        walk: false,
        wheel_x10: 260,
        speed_limit: 25,
    };
    assert_eq!(command.encode(), [0x59, 0x10, 0, 26, 25, 0, 0x9c]);
    for (level, mask) in ASSIST_MASKS.iter().enumerate() {
        command.assist = level as u8;
        assert_eq!(command.encode()[1], *mask);
    }
    command.walk = true;
    command.lights = true;
    let packet = command.encode();
    assert_eq!(packet[1], 0x21);
    assert_eq!(packet[4], 25);
    assert_eq!(packet[5], 0);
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
        if let Some(reply) = parser.push(b) {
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
    assert_eq!(&sent[0][..6], &[0x59, 0x41, 0, 26, 25, 0]);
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
