use crate::{
    input::ButtonEvents,
    motor::{battery_info::*, client::MotorBackend},
    preferences::Preferences,
    ui::{
        data::Item,
        model::{Page, UiModel, View},
    },
};

#[test]
fn common_battery_page_wraps_and_power_always_leaves() {
    let mut model = UiModel::new(Preferences::default());
    model.navigation.view = View::Menu;
    model.enter(Page::Information);
    model.navigation.selected = (0..model.count())
        .find(|r| model.item(*r) == Item::BatteryInfo)
        .unwrap();
    model.step(
        ButtonEvents {
            short: 4,
            ..ButtonEvents::default()
        },
        0,
    );
    assert_eq!(model.navigation.view, View::Information);
    assert_eq!(model.navigation.info_page, Some(Item::BatteryInfo));
    assert_eq!(model.navigation.battery_page, 0);
    model.battery_pages = 7;
    model.step(
        ButtonEvents {
            short: 2,
            ..ButtonEvents::default()
        },
        1,
    );
    assert_eq!(model.navigation.battery_page, 1);
    model.step(
        ButtonEvents {
            short: 1,
            ..ButtonEvents::default()
        },
        2,
    );
    assert_eq!(model.navigation.battery_page, 0);
    model.step(
        ButtonEvents {
            short: 1,
            ..ButtonEvents::default()
        },
        3,
    );
    assert_eq!(model.navigation.battery_page, 6);
    model.step(
        ButtonEvents {
            short: 4,
            ..ButtonEvents::default()
        },
        4,
    );
    assert_eq!(model.navigation.view, View::Menu);
}

#[test]
fn battery_capabilities_determine_rows_without_fake_values() {
    let mut info = BatteryInfo::default();
    assert_eq!(info.row_count(), 2);
    assert_eq!(info.page_count(), 1);
    assert!(info.measurements.is_none());
    assert!(info.cells.is_none());
    info.capabilities = BatteryCapabilities {
        measurements: true,
        cells: true,
        versions: true,
    };
    assert_eq!(info.row_count(), 11);
    info.cells = Some(Sample {
        received: 0,
        value: CellVoltages {
            count: 20,
            millivolts: [4200; 20],
        },
    });
    assert_eq!(info.row_count(), 31);
    assert_eq!(info.page_count(), 7);
    assert!(VersionText::from_wire(&[255]).is_none());
    assert!(VersionText::from_wire(b"bad\ntext").is_none());
    assert!(VersionText::from_wire(&[b'a'; 21]).is_none());
}

#[test]
fn bafang_battery_page_uses_the_existing_serialized_uart_owner() {
    use crate::{
        motor::bafang_uart::{BafangUartClient, codec::Query},
        preferences::Settings,
        soc::bridge_uart as wire,
    };
    wire::reset();
    let mut client = BafangUartClient::start(0, &Settings::default());
    client.battery_monitor(true, 0);
    let mut consumed = 0;
    for now in 0..600 {
        wire::advance();
        client.service(now, &mut |_| panic!("Battery replies are not keys"));
        let packets = wire::output();
        for packet in &packets[consumed..] {
            if let Some(query) = Query::ALL.into_iter().find(|q| q.request() == packet) {
                let response = match query {
                    Query::Block60 => {
                        let mut data = vec![0; 27];
                        data[6..8].copy_from_slice(&20800u16.to_le_bytes());
                        data[8..10].copy_from_slice(&(-1500i16).to_le_bytes());
                        data[16] = 70;
                        data[17] = 60;
                        data
                    }
                    Query::Block61 => vec![0, 0],
                    Query::Block63 => vec![3, b'1', b'.', b'2', 0],
                    Query::Block64 => vec![1, b'A', 0],
                    Query::Current => vec![10, 10],
                    Query::WheelRate => vec![0, 0, 0x20],
                    _ => vec![0; query.expected_length(1).unwrap()],
                };
                wire::inject_bytes(&response);
            }
        }
        consumed = packets.len();
    }
    let info = &client.status().battery_info;
    assert_eq!(info.measurements.unwrap().value.current_ma, Some(-3000));
    assert_eq!(
        info.measurements.unwrap().value.voltage_uv,
        Some(52_000_000)
    );
    assert_eq!(info.software.unwrap().text(), "1.2");
    assert_eq!(info.hardware.unwrap().text(), "A");
    assert_eq!(info.cells.unwrap().value.count, 0);
    assert_eq!(
        client.status().telemetry.current,
        500,
        "BMS current must not replace motor riding current"
    );
    for query in [
        Query::Block62,
        Query::Block65,
        Query::Block66,
        Query::Block67,
    ] {
        assert!(
            !wire::output()
                .iter()
                .any(|packet| packet == query.request())
        );
    }
}
