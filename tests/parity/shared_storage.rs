use crate::{soc::flash::Flash, storage::SettingsStore};
use std::{cell::RefCell, rc::Rc};

#[test]
fn persistence_status_only_matches_successfully_saved_display_settings() {
    use crate::preferences::{Preferences, SettingsManager};
    let bus = Rc::new(RefCell::new(Flash::default()));
    let mut store = SettingsManager::new(SettingsStore::new(bus));
    let initial = Preferences::default();
    assert!(!store.persisted_settings_match(&initial.settings));
    store.save(&initial).unwrap();
    assert!(store.persisted_settings_match(&initial.settings));
    let mut invalid = initial;
    invalid.settings.brightness = 0;
    assert!(store.save(&invalid).is_err());
    assert!(!store.persisted_settings_match(&invalid.settings));
    assert!(store.persisted_settings_match(&initial.settings));
}

#[test]
fn settings_and_bond_clients_share_one_live_filesystem_mount() {
    let bus = Rc::new(RefCell::new(Flash::default()));
    let mut settings = SettingsStore::new(bus.clone());
    let mut bonds = settings.clone();
    settings
        .write_verified("/prefs/settings-a", &[1; 100])
        .unwrap();
    bonds.write_verified("/ble-bonds-a", &[2; 416]).unwrap();
    settings
        .write_verified("/prefs/settings-b", &[3; 100])
        .unwrap();
    assert_eq!(bonds.read("/prefs/settings-a").unwrap(), [1; 100]);
    assert_eq!(settings.read("/ble-bonds-a").unwrap(), [2; 416]);
    assert_eq!(bonds.read("/prefs/settings-b").unwrap(), [3; 100]);
    settings.detach();
    assert_eq!(bonds.read("/ble-bonds-a").unwrap(), [2; 416]);
    let mut reboot = SettingsStore::new(bus);
    assert_eq!(reboot.read("/ble-bonds-a").unwrap(), [2; 416]);
    assert_eq!(reboot.read("/prefs/settings-b").unwrap(), [3; 100]);
}
