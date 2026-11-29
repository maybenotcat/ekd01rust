use crate::{battery::BatterySource, motor::client::BikeStatus};
fn adc(mv: u32) -> BikeStatus {
    let mut s = BikeStatus::default();
    s.mcu_voltage_valid = true;
    s.mcu_voltage_mv = mv;
    s.mcu_voltage_tick = 10;
    s
}
#[test]
fn version_eight_sources_migrate_without_losing_other_settings() {
    use crate::{
        crc::crc32,
        preferences::{Preferences, SettingsManager},
        storage::SettingsStore,
    };
    use std::{cell::RefCell, rc::Rc};
    for source in [
        BatterySource::Can,
        BatterySource::Nmc48,
        BatterySource::Nmc52,
    ] {
        let bus = Rc::new(RefCell::new(crate::soc::flash::Flash::default()));
        let mut preferences = Preferences::default();
        preferences.settings.battery_source = source;
        preferences.settings.language = 2;
        preferences.settings.power_mode = 3;
        preferences.trip_m = 456;
        preferences.odometer_m = 123456;
        let store = SettingsStore::new(bus.clone());
        SettingsManager::new(store).save(&preferences).unwrap();
        let mut store = SettingsStore::new(bus.clone());
        let mut bytes = store.read("/prefs/b").unwrap();
        bytes.truncate(92);
        bytes[4..8].copy_from_slice(&8u32.to_le_bytes());
        let flags = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
        // Version 8 predates the motor-protocol field, even in a UART test build.
        let flags = (flags & !((7 << 24) | (3 << 27))) | ((source as u32) << 14);
        bytes[24..28].copy_from_slice(&flags.to_le_bytes());
        let header = crc32(&bytes[..28]);
        bytes[28..32].copy_from_slice(&header.to_le_bytes());
        let crc = crc32(&bytes[..88]);
        bytes[88..92].copy_from_slice(&crc.to_le_bytes());
        store.write_verified("/prefs/b", &bytes).unwrap();
        let mut manager = SettingsManager::new(SettingsStore::new(bus.clone()));
        assert_eq!(manager.load(), preferences);
        manager.save(&preferences).unwrap();
        assert_eq!(
            SettingsManager::new(SettingsStore::new(bus)).load(),
            preferences
        );
    }
}
#[test]
fn voltage_profiles_are_bounded_monotonic_and_scaled() {
    for (source, cells) in [
        (BatterySource::Nmc48, 13),
        (BatterySource::Nmc52, 14),
        (BatterySource::Nmc15S, 15),
        (BatterySource::Nmc16S, 16),
    ] {
        let mut previous = 0;
        for mv in 2500..=4350 {
            let value = source.percentage(&adc(mv * cells), 10).unwrap();
            assert!(value >= previous && value <= 100);
            previous = value;
        }
        assert_eq!(source.percentage(&adc(3200 * cells), 10), Some(0));
        assert_eq!(source.percentage(&adc(4200 * cells), 10), Some(100));
        assert_eq!(source.percentage(&adc(0), 10), None);
        assert_eq!(source.percentage(&adc(4400 * cells), 10), None);
    }
    for mv in 3200..=4200 {
        assert_eq!(
            BatterySource::Nmc48.percentage(&adc(mv * 13), 10),
            BatterySource::Nmc52.percentage(&adc(mv * 14), 10)
        );
    }
}
#[test]
fn source_selection_freshness_and_ble_agree() {
    use crate::bluetooth::telemetry::TelemetryService;
    let mut s = adc(54600);
    assert_eq!(BatterySource::Can.percentage(&s, 10), None);
    assert_eq!(BatterySource::Nmc48.percentage(&s, 10), Some(100));
    assert_eq!(BatterySource::Nmc48.percentage(&s, 394), None);
    s.telemetry.valid = 3;
    s.telemetry.ride_tick = 10;
    s.telemetry.electric_tick = 10;
    s.telemetry.battery = 23;
    s.telemetry.voltage = 4160;
    assert_eq!(BatterySource::Can.percentage(&s, 10), Some(23));
    assert_eq!(BatterySource::Nmc48.percentage(&s, 10), Some(0));
    for source in [
        BatterySource::Can,
        BatterySource::Nmc48,
        BatterySource::Nmc52,
        BatterySource::Nmc15S,
        BatterySource::Nmc16S,
    ] {
        let frame = TelemetryService::encode_with_source(&s, 10, 7, source);
        assert_eq!(frame[17], source.percentage(&s, 10).unwrap_or(255));
    }
    s.telemetry.battery = 255;
    assert_eq!(BatterySource::Can.percentage(&s, 10), None);
    s.telemetry.valid = 0;
    s.mcu_voltage_tick = u32::MAX - 5;
    assert_eq!(BatterySource::Nmc48.percentage(&s, 4), Some(100));
}
#[test]
fn menu_source_saves_without_sending_motor_controls() {
    use crate::{
        input::ButtonEvents,
        preferences::{Preferences, SettingsManager},
        storage::SettingsStore,
        ui::{
            data::Item,
            model::{Actions, Page, UiModel, View},
        },
    };
    use std::{cell::RefCell, rc::Rc};
    let bus = Rc::new(RefCell::new(crate::soc::flash::Flash::default()));
    let mut model = UiModel::new(Preferences::default());
    assert_eq!(
        model.preferences.settings.battery_source,
        BatterySource::Can
    );
    model.navigation.view = View::Menu;
    model.enter(Page::Display);
    model.navigation.selected = (0..model.count())
        .find(|i| model.item(*i) == Item::BatterySource)
        .unwrap();
    let power = ButtonEvents {
        short: 4,
        released: 4,
        ..Default::default()
    };
    for expected in [
        BatterySource::Nmc48,
        BatterySource::Nmc52,
        BatterySource::Nmc15S,
        BatterySource::Nmc16S,
        BatterySource::Can,
    ] {
        model.step(power, 1);
        let action = model.step(
            ButtonEvents {
                pressed: 1,
                ..Default::default()
            },
            2,
        );
        assert!(!action.contains(Actions::CONTROLS));
        assert_eq!(model.preferences.settings.battery_source, expected);
        assert!(model.step(power, 3).contains(Actions::SAVE));
        SettingsManager::new(SettingsStore::new(bus.clone()))
            .save(&model.preferences)
            .unwrap();
        assert_eq!(
            SettingsManager::new(SettingsStore::new(bus.clone())).load(),
            model.preferences
        );
    }
    assert_eq!(BatterySource::Can.next(-1), BatterySource::Nmc16S);
    assert!(BatterySource::from_id(5).is_none());
}
