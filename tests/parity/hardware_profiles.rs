use crate::{
    hardware::{HARDWARE, Hardware},
    motor::mode::MotorProtocol,
    preferences::Preferences,
    ui::{
        data::Item,
        model::{Page, UiModel},
    },
};

#[test]
fn hardware_profiles_route_only_the_matching_uart_owner() {
    use crate::{motor::client::MotorClient, preferences::Settings, soc::bridge_uart as wire};
    for protocol in [
        MotorProtocol::BafangCan,
        MotorProtocol::TongshengUart,
        MotorProtocol::BafangUart,
        MotorProtocol::BbsFw,
    ] {
        wire::reset();
        let mut client = MotorClient::configured(
            0,
            &Settings {
                motor_protocol: protocol,
                ..Settings::default()
            },
        );
        client.service(0, |_| {});
        wire::advance();
        client.service(1, |_| {});
        let packets = wire::output();
        let expected = match protocol.for_hardware() {
            MotorProtocol::BafangCan => 0xf5,
            MotorProtocol::TongshengUart => 0x59,
            MotorProtocol::BafangUart => 0x16,
            MotorProtocol::BbsFw => 0x16,
        };
        assert_eq!(packets[0][0], expected);
    }
}

#[test]
fn hardware_profiles_cannot_be_switched_by_persisted_motor_protocol() {
    for old in [
        MotorProtocol::BafangCan,
        MotorProtocol::TongshengUart,
        MotorProtocol::BafangUart,
        MotorProtocol::BbsFw,
    ] {
        let mut prefs = Preferences::default();
        prefs.settings.motor_protocol = old;
        let mut model = UiModel::new(prefs);
        assert_eq!(model.motor_protocol, old.for_hardware());
        model.enter(Page::Display);
        let selectable = (0..model.count()).any(|row| model.item(row) == Item::MotorProtocol);
        assert_eq!(selectable, HARDWARE == Hardware::Uart);
        model.enter(Page::Motor);
        let advanced = (0..model.count()).any(|row| model.item(row) == Item::Advanced);
        assert_eq!(advanced, HARDWARE == Hardware::Can);
    }
}

#[test]
fn hardware_profiles_uart_outputs_do_not_claim_keypad_pads() {
    use mt2502_hal::{registers::*, testing};
    testing::reset();
    let _outputs = ekd01_board::outputs::BoardOutputs::initialize(Hardware::Uart);
    assert_eq!(Hardware::Uart.key_columns(), [15, 16]);
    assert_eq!(Hardware::Can.key_columns(), [16, 14]);
    for run in testing::writes() {
        let a = run.access;
        if matches!(a.address, GPIO_DIR0_SET | GPIO_OUTPUT_LEVEL0)
            || a.address == GPIO_OUTPUT_LEVEL0 + 4
            || a.address == GPIO_OUTPUT_LEVEL0 + 8
        {
            assert_eq!(
                a.value & ((1 << 15) | (1 << 16)),
                0,
                "GPIO15/16 must belong to the UART keypad"
            );
        }
    }
}

#[test]
fn hardware_profiles_bafang_uart_preferences_round_trip() {
    use crate::{preferences::SettingsManager, storage::SettingsStore};
    use std::{cell::RefCell, rc::Rc};
    let bus = Rc::new(RefCell::new(crate::soc::flash::Flash::default()));
    let mut prefs = Preferences::default();
    prefs.settings.motor_protocol = MotorProtocol::BafangUart;
    SettingsManager::new(SettingsStore::new(bus.clone()))
        .save(&prefs)
        .unwrap();
    assert_eq!(SettingsManager::new(SettingsStore::new(bus)).load(), prefs);
}

#[test]
fn bafang_uart_original_packets_and_response_validation() {
    use crate::motor::bafang_uart::codec::*;
    assert_eq!(assist(5, 1, false), [0x16, 0x0b, 0x0b, 0x2c]);
    assert_eq!(assist(9, 3, false), [0x16, 0x0b, 0x0c, 0x2d]);
    assert_eq!(assist(3, 99, false), [0x16, 0x0b, 3, 0x24]);
    assert_eq!(assist(5, 2, true), [0x16, 0x0b, 6, 0x27]);
    assert_eq!(lights(true), [0x16, 0x1a, 0xf1]);
    assert_eq!(speed_limit(260, 25), [0x16, 0x1f, 0, 200, 0xfd]);
    assert_eq!(
        Query::WheelRate.decode(&[0, 120, 0x98], 260),
        Some(Reply::Speed(1490))
    );
    assert_eq!(Query::WheelRate.decode(&[0, 120, 0], 260), None);
    assert_eq!(Query::Error.decode(&[0x21], 260), Some(Reply::Error(0x21)));
    assert_eq!(Query::Error.decode(&[0xff], 260), None);
    assert_eq!(Query::Current.request(), &[0x11, 0x0a, 0x1b]);
    assert_eq!(
        Query::Current.decode(&[10, 10], 260),
        Some(Reply::Current(500))
    );
    assert_eq!(Query::Current.decode(&[10, 11], 260), None);
    assert_eq!(Query::Battery.request(), &[0x11, 0x11]);
    for percent in [0, 1, 50, 99, 100] {
        assert_eq!(
            Query::Battery.decode(&[percent, percent], 260),
            Some(Reply::Battery(percent))
        );
    }
    assert_eq!(Query::Battery.decode(&[101, 101], 260), None);
    assert_eq!(Query::Battery.decode(&[50, 51], 260), None);
    assert_eq!(Query::Current.decode(&[10], 260), None);
}

#[test]
fn bafang_uart_serializes_queries_retries_and_drains_neutral_stop() {
    use crate::{
        motor::{
            bafang_uart::{BafangUartClient, codec::Query},
            client::MotorBackend,
        },
        preferences::Settings,
        soc::bridge_uart as wire,
    };
    wire::reset();
    let mut client = BafangUartClient::start(0, &Settings::default());
    client.request(Query::WheelRate);
    let service = |c: &mut BafangUartClient, n| {
        wire::advance();
        c.service(n, &mut |_| panic!("Motor replies are not keys"));
    };
    for n in [0, 13, 26, 39] {
        service(&mut client, n);
    }
    assert_eq!(wire::output().last().unwrap(), &[0x11, 0x20]);
    let count = wire::output().len();
    client.controls(9, 3, true, 0);
    service(&mut client, 40);
    assert_eq!(wire::output().len(), count);
    service(&mut client, 65);
    assert_eq!(wire::output().len(), count + 1);
    wire::inject_bytes(&[0, 120, 0x98]);
    service(&mut client, 66);
    assert_eq!(client.status().telemetry.speed, 1490);
    service(&mut client, 68);
    assert_eq!(wire::output().last().unwrap(), &[0x16, 0x0b, 0x0c, 0x2d]);
    client.stop();
    service(&mut client, 69);
    assert_eq!(wire::output().last().unwrap(), &[0x16, 0x0b, 0, 0x21]);
    service(&mut client, 82);
    assert_eq!(wire::output().last().unwrap(), &[0x16, 0x1a, 0xf0]);
    service(&mut client, 97);
    assert!(!client.status().stopped);
    service(&mut client, 98);
    assert!(client.status().stopped);
}

#[test]
fn bafang_uart_telemetry_reaches_ble_with_independent_sample_expiry() {
    use crate::{
        battery::BatterySource,
        bluetooth::telemetry::TelemetryService,
        motor::{
            bafang_uart::{BafangUartClient, codec::Query},
            client::MotorBackend,
        },
        preferences::Settings,
        soc::bridge_uart as wire,
    };
    wire::reset();
    let mut client = BafangUartClient::start(0, &Settings::default());
    for q in [Query::WheelRate, Query::Current, Query::Battery] {
        client.request(q);
    }
    let service = |c: &mut BafangUartClient, n| {
        wire::advance();
        c.service(n, &mut |_| panic!("Not a key"));
    };
    for n in [0, 13, 26, 39] {
        service(&mut client, n);
    }
    wire::inject_bytes(&[0, 120]);
    service(&mut client, 40);
    assert!(!client.status().telemetry.speed_fresh(40));
    wire::inject_bytes(&[0x98]);
    service(&mut client, 41);
    service(&mut client, 43);
    assert_eq!(wire::output().last().unwrap(), Query::Current.request());
    wire::inject_bytes(&[10, 10]);
    service(&mut client, 44);
    service(&mut client, 46);
    assert_eq!(wire::output().last().unwrap(), Query::Battery.request());
    wire::inject_bytes(&[76, 76]);
    service(&mut client, 47);
    let status = client.status();
    assert_eq!(status.telemetry.power_watts(50), Some(260));
    assert_eq!(BatterySource::Can.percentage(status, 50), Some(76));
    let bytes = TelemetryService::encode(status, 50, 1);
    assert_eq!(&bytes[8..18], &[0xd2, 5, 0x50, 0x14, 0xf4, 1, 4, 1, 0, 76]);
    assert_ne!(bytes[19] & 2, 0);
    assert!(status.telemetry.speed_fresh(424));
    assert!(!status.telemetry.speed_fresh(425));
    assert!(!status.telemetry.electric_fresh(428));
    assert_eq!(BatterySource::Can.percentage(status, 687), None);
    assert_eq!(
        client.responses().get(Query::Current).unwrap().bytes(),
        &[10, 10]
    );
}

#[test]
fn bafang_uart_missing_or_corrupt_replies_do_not_fabricate_measurements() {
    use crate::{
        motor::{
            bafang_uart::{BafangUartClient, codec::Query},
            client::MotorBackend,
        },
        preferences::Settings,
        soc::bridge_uart as wire,
    };
    wire::reset();
    let mut client = BafangUartClient::start(0, &Settings::default());
    for q in [
        Query::WheelRate,
        Query::Current,
        Query::Error,
        Query::Battery,
    ] {
        client.request(q);
    }
    let service = |c: &mut BafangUartClient, n| {
        wire::advance();
        c.service(n, &mut |_| {});
    };
    for n in [0, 13, 26, 39, 65, 91] {
        service(&mut client, n);
    }
    assert_eq!(
        wire::output()
            .iter()
            .filter(|p| p.as_slice() == Query::WheelRate.request())
            .count(),
        2
    );
    service(&mut client, 93); // Due periodic assist precedes the next read.
    assert_eq!(wire::output().last().unwrap(), &[0x16, 0x0b, 0, 0x21]);
    service(&mut client, 106); // Due periodic wheel/limit threshold.
    service(&mut client, 119);
    assert_eq!(wire::output().last().unwrap(), Query::Current.request());
    wire::inject_bytes(&[10, 11]);
    service(&mut client, 120);
    assert_eq!(client.status().malformed, 1);
    assert!(!client.status().telemetry.speed_fresh(120));
    assert_eq!(client.status().telemetry.power_watts(120), None);
    service(&mut client, 122);
    assert_eq!(wire::output().last().unwrap(), Query::Error.request());
    wire::inject_bytes(&[0x21]);
    service(&mut client, 123);
    assert_eq!(client.status().telemetry.error, 0x21);
    service(&mut client, 125);
    wire::inject_bytes(&[101, 101]);
    service(&mut client, 126);
    assert_eq!(client.status().malformed, 2);
    assert_eq!(client.status().telemetry.battery, 255);
    assert!(client.responses().get(Query::Current).is_none());
}

#[test]
fn bafang_uart_pending_timeout_and_sample_age_wrap_safely() {
    use crate::{
        motor::bafang_uart::codec::{Pending, Query, Reply},
        telemetry::Telemetry,
    };
    let mut pending = Pending::new(Query::Current, u32::MAX - 10);
    assert!(!pending.push(0xff));
    pending.retry(15);
    assert!(!pending.push(0xff)); // The pre-timeout fragment was discarded.
    assert!(pending.push(0xff));
    assert_eq!(pending.reply(260), Some(Reply::Current(12750)));
    let mut t = Telemetry::default();
    t.valid = 8;
    t.speed_tick = Some(u32::MAX - 10);
    t.battery_tick = Some(u32::MAX - 10);
    assert!(t.speed_fresh(15));
    assert!(t.battery_fresh(15));
    assert!(!t.speed_fresh(400));
    assert!(!t.battery_fresh(700));
}
