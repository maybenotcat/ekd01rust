//! Native gettext/runtime checks, without CPU emulation or hardware drivers.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    rc::Rc,
};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn keys(file: &rspolib::POFile) -> BTreeMap<&str, &rspolib::POEntry> {
    let mut keys = BTreeMap::new();
    for entry in &file.entries {
        if entry.msgid.is_empty() {
            continue;
        }
        assert!(
            !entry.obsolete && entry.msgctxt.is_none(),
            "Unsupported context/obsolete entry"
        );
        assert!(
            keys.insert(entry.msgid.as_str(), entry).is_none(),
            "Duplicate message {}",
            entry.msgid
        );
    }
    keys
}

#[test]
fn catalogs_cover_every_source_message_and_about_label() {
    let root = root();
    let template = rspolib::pofile(root.join("translations/ekd01rust.pot").as_path()).unwrap();
    let expected = keys(&template);
    let mut literals = String::new();
    for entry in fs::read_dir(root.join("ui")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|p| p.to_str()) != Some("slint") {
            continue;
        }
        let text = fs::read_to_string(path).unwrap();
        assert!(
            !text.contains("russian"),
            "UI must use catalogs, not a language boolean"
        );
        let mut position = 0;
        while let Some(offset) = text[position..].find("@tr(\"") {
            let start = position + offset + 4;
            let mut escaped = false;
            let end = text[start + 1..]
                .char_indices()
                .find_map(|(i, c)| {
                    if escaped {
                        escaped = false;
                        return None;
                    }
                    if c == '\\' {
                        escaped = true;
                        None
                    } else {
                        (c == '"').then_some(start + 1 + i + 1)
                    }
                })
                .unwrap();
            let literal = &text[start..end];
            literals += &format!("msgid {literal}\nmsgstr \"\"\n\n");
            position = end;
        }
    }
    let extracted = rspolib::pofile(literals.as_str()).unwrap();
    let actual: BTreeSet<_> = extracted.entries.iter().map(|e| e.msgid.as_str()).collect();
    assert_eq!(
        actual,
        expected.keys().copied().collect(),
        "Refresh the POT after changing @tr strings"
    );
    for locale in crate::localization::LANGUAGES {
        if locale.code == "en" {
            continue;
        }
        let catalog = rspolib::pofile(
            root.join(format!(
                "translations/{}/LC_MESSAGES/ekd01rust.po",
                locale.code
            ))
            .as_path(),
        )
        .unwrap();
        assert_eq!(
            catalog.metadata.get("Language").map(String::as_str),
            Some(locale.code)
        );
        let translated = keys(&catalog);
        assert_eq!(
            translated["English"].msgstr.as_deref(),
            Some(locale.name),
            "The native language name must match the registry and enter the font atlas"
        );
        assert_eq!(
            translated.keys().collect::<Vec<_>>(),
            expected.keys().collect::<Vec<_>>()
        );
        for entry in translated.values() {
            assert!(!entry.flags.iter().any(|f| f == "fuzzy"));
            assert!(
                !entry.msgstr.as_deref().unwrap_or("").is_empty(),
                "Untranslated: {}",
                entry.msgid
            );
        }
        for id in ["About", "Build ID", "Commit", "Unknown", "+ modified"] {
            assert_ne!(
                translated[id].msgstr.as_deref(),
                Some(id),
                "About must be translated"
            );
        }
    }
}

slint::include_modules!();

#[path = "../../src/ui/dashboard.rs"]
mod dashboard;

fn dashboard_window() -> (
    Rc<slint::platform::software_renderer::MinimalSoftwareWindow>,
    Dashboard,
) {
    use slint::{
        ComponentHandle,
        platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    };
    struct RenderPlatform(Rc<MinimalSoftwareWindow>);
    impl slint::platform::Platform for RenderPlatform {
        fn create_window_adapter(
            &self,
        ) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
    }

    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    slint::platform::set_platform(Box::new(RenderPlatform(window.clone()))).unwrap();
    let dashboard = Dashboard::new().unwrap();
    dashboard.show().unwrap();
    window.set_size(slint::PhysicalSize::new(320, 240));
    (window, dashboard)
}

#[test]
fn bluetooth_failure_is_visible_only_in_bluetooth_diagnostics() {
    let (window, dashboard) = dashboard_window();
    dashboard.set_view(Screen::Diagnostics);
    dashboard.set_menu_page(MenuPage::Bluetooth);
    dashboard.set_pairing_state(5);
    let mut pixels = vec![slint::platform::software_renderer::Rgb565Pixel::default(); 320 * 240];
    let mut draw = |error: &str, warning: bool| {
        let mut data = dashboard.get_bt_diagnostics();
        data.error = error.into();
        data.revision_warning = warning;
        dashboard.set_bt_diagnostics(data);
        window.request_redraw();
        assert!(window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, 320);
        }));
        (pixels[54 * 320..74 * 320].to_vec(), pixels[219 * 320..].to_vec())
    };
    let normal = draw("--", false);
    let warning = draw("--", true);
    let failed = draw("Version layout", true);
    assert_eq!(normal.0, warning.0);
    assert_ne!(normal.1, warning.1);
    assert_ne!(warning.0, failed.0);
    assert_eq!(warning.1, failed.1);
    dashboard.set_menu_page(MenuPage::Information);
    assert_eq!(draw("--", false), draw("Version layout", true));
}

#[test]
fn menu_dirty_regions_on_selection() {
    let (window, dashboard) = dashboard_window();
    dashboard.set_view(Screen::Menu);
    dashboard.set_status_code(StatusCode::PagePosition);
    dashboard.set_menu_items(Rc::new(slint::VecModel::from(vec![MenuEntry::default(); 8])).into());
    let mut pixels = vec![slint::platform::software_renderer::Rgb565Pixel::default(); 320 * 240];
    let mut previous = None;
    for selected in [0, 1, 2, 3, 4, 3, 2, 1, 0, 5] {
        let before = pixels.clone();
        dashboard.invoke_select_menu_item(selected);
        window.request_redraw();
        assert!(window.draw_if_needed(|renderer| {
            let region = renderer.render(&mut pixels, 320);
            let origin = region.bounding_box_origin();
            let size = region.bounding_box_size();
            let left = origin.x as usize;
            let top = origin.y as usize;
            let right = left + size.width as usize;
            let bottom = top + size.height as usize;
            if let Some(old) = previous.filter(|_| selected < 5) {
                assert_eq!(top, 36 + 36 * selected.min(old) as usize);
                assert_eq!((left, right, bottom), (8, 312, 237));
            }
            let mut sent = before;
            for line in top..bottom {
                let span = line * 320 + left..line * 320 + right;
                sent[span.clone()].copy_from_slice(&pixels[span]);
            }
            assert!(sent == pixels);
        }));
        previous = Some(selected);
    }
}

#[test]
fn dashboard_dirty_regions_on_assist_and_speed_updates() {
    use slint::platform::software_renderer::Rgb565Pixel;
    let (window, dashboard) = dashboard_window();
    let mut pixels = vec![Rgb565Pixel::default(); 320 * 240];
    for (theme, name) in [(0, "standard"), (1, "classic"), (2, "dz50")] {
        dashboard.set_theme(theme);
        let mut data = self::dashboard::DashboardData {
            assist: 3,
            speed_tenths: 253,
            speed_available: true,
            classic_speed_fill: 34,
            lights: true,
            bluetooth: 3,
            ..Default::default()
        };
        data.clone().apply(&dashboard);
        window.request_redraw();
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, 320);
        });
        for operation in ["assist", "speed", "identical"] {
            match operation {
                "assist" => data.assist = 4,
                "speed" => data.speed_tenths = 254,
                _ => {}
            }
            let before = pixels.clone();
            data.clone().apply(&dashboard);
            window.request_redraw();
            assert!(window.draw_if_needed(|renderer| {
                let region = renderer.render(&mut pixels, 320);
                let origin = region.bounding_box_origin();
                let size = region.bounding_box_size();
                let changed = before.iter().zip(&pixels).filter(|(a, b)| a != b).count();
                println!(
                    "{name} {operation}: dirty x={} y={} {}x{}, {changed} pixels changed",
                    origin.x, origin.y, size.width, size.height
                );
                assert_eq!(changed == 0, operation == "identical");
                match operation {
                    "assist" => assert!(size.width <= 80 && size.height <= 90),
                    "speed" => assert!(size.width <= 220 && size.height <= 140),
                    _ => assert_eq!((size.width, size.height), (0, 0)),
                }
            }));
        }
    }
}

struct Platform;

#[test]
fn bluetooth_pages_render_in_all_languages_and_pairing_code_is_visible() {
    use slint::{
        ComponentHandle,
        platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    };
    struct RenderPlatform(Rc<MinimalSoftwareWindow>);
    impl slint::platform::Platform for RenderPlatform {
        fn create_window_adapter(
            &self,
        ) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
    }
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(RenderPlatform(window.clone()))).unwrap();
    window.set_size(slint::PhysicalSize::new(320, 240));
    let probe = BluetoothRenderProbe::new().unwrap();
    probe.show().unwrap();
    let export = std::env::var_os("EKD01_UI_PREVIEW_DIR").map(PathBuf::from);
    for language in ["en", "ru", "es"] {
        slint::select_bundled_translation(language).unwrap();
        for (page, name, code, state, confirm, failed, count, selected) in [
            (0, "menu", "123456", 3, false, false, 2, 0),
            (1, "clients", "123456", 3, false, false, 2, 0),
            (1, "clients-last-page", "123456", 3, false, false, 10, 10),
            (1, "clients-empty", "123456", 3, false, false, 0, 0),
            (1, "clients-confirm", "123456", 3, true, false, 2, 0),
            (1, "clients-failed", "123456", 3, false, true, 0, 0),
            (2, "pair-code", "123456", 3, false, false, 2, 0),
            (2, "pair-wait", "", 2, false, false, 2, 0),
            (2, "pair-failed", "", 5, false, false, 2, 0),
            (3, "remote-connected", "", 3, false, false, 0, 2),
            (4, "remote-disconnected", "", 0, false, false, 0, 0),
            (5, "remote-unconfigured", "", 0, false, false, 0, 0),
            (6, "remote-searching", "", 1, false, false, 0, 0),
        ] {
            probe.set_page(page);
            probe.set_code(code.into());
            probe.set_state(state);
            probe.set_confirm(confirm);
            probe.set_failed(failed);
            probe.set_selected(selected);
            probe.set_clients(
                Rc::new(slint::VecModel::from(
                    (0..count)
                        .map(|id| ClientRow {
                            address: format!("02:11:22:33:44:{id:02X}").into(),
                            connected: id == 0,
                        })
                        .collect::<Vec<_>>(),
                ))
                .into(),
            );
            let mut pixels = vec![slint::Rgb8Pixel::default(); 320 * 240];
            window.request_redraw();
            assert!(window.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, 320);
            }));
            let white = |top: usize, bottom: usize| {
                pixels[top * 320..bottom * 320]
                    .iter()
                    .filter(|p| p.r > 180 && p.g > 180 && p.b > 180)
                    .count()
            };
            assert!(white(7, 32) > 20, "Missing {name} title in {language}");
            assert!(white(36, 214) > 20, "Missing {name} content in {language}");
            if name == "pair-code" {
                assert!(
                    white(64, 128) > 300,
                    "Pairing digits are missing in {language}"
                );
            }
            if let Some(directory) = &export {
                fs::create_dir_all(directory).unwrap();
                // Uncompressed 24-bit BMP; each 320-pixel row is already aligned.
                let mut bmp = vec![0u8; 54];
                bmp[..2].copy_from_slice(b"BM");
                bmp[2..6].copy_from_slice(&(54u32 + 320 * 240 * 3).to_le_bytes());
                bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
                bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
                bmp[18..22].copy_from_slice(&320u32.to_le_bytes());
                bmp[22..26].copy_from_slice(&240u32.to_le_bytes());
                bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
                bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
                for row in pixels.chunks_exact(320).rev() {
                    for pixel in row {
                        bmp.extend_from_slice(&[pixel.b, pixel.g, pixel.r]);
                    }
                }
                fs::write(
                    directory.join(format!("bluetooth-{language}-{name}.bmp")),
                    bmp,
                )
                .unwrap();
            }
        }
    }
}
impl slint::platform::Platform for Platform {
    fn create_window_adapter(
        &self,
    ) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
        Ok(
            slint::platform::software_renderer::MinimalSoftwareWindow::new(
                slint::platform::software_renderer::RepaintBufferType::NewBuffer,
            ),
        )
    }
}

#[test]
fn bbs_menu_captions_and_values_are_actually_rasterized() {
    use slint::{
        ComponentHandle,
        platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    };
    struct RenderPlatform(Rc<MinimalSoftwareWindow>);
    impl slint::platform::Platform for RenderPlatform {
        fn create_window_adapter(
            &self,
        ) -> Result<Rc<dyn slint::platform::WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
    }
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(RenderPlatform(window.clone()))).unwrap();
    let probe = BbsRenderProbe::new().unwrap();
    window.set_size(slint::PhysicalSize::new(320, 240));
    probe.set_rows(
        Rc::new(slint::VecModel::from(vec![BbsRow {
            label: 101,
            navigation: true,
            ..Default::default()
        }]))
        .into(),
    );
    probe.show().unwrap();
    for language in ["en", "ru", "es"] {
        slint::select_bundled_translation(language).unwrap();
        let mut pixels = vec![slint::Rgb8Pixel::default(); 320 * 240];
        window.request_redraw();
        assert!(window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, 320);
        }));
        let white = |top: usize, bottom: usize| {
            (top..bottom)
                .flat_map(|y| &pixels[y * 320 + 16..y * 320 + 304])
                .filter(|p| p.r > 180 && p.g > 180 && p.b > 180)
                .count()
        };
        assert!(white(38, 55) > 5, "BBS caption not drawn in {language}");
        assert!(
            white(55, 72) > 0,
            "BBS navigation value not drawn in {language}"
        );
    }
}

#[test]
fn existing_component_updates_when_bundled_language_changes() {
    slint::platform::set_platform(Box::new(Platform)).unwrap();
    let probe = TranslationProbe::new().unwrap();
    slint::select_bundled_translation("en").unwrap();
    assert_eq!(probe.get_label(), "About");
    assert_eq!(probe.get_message(), "Settings save failed");
    assert_eq!(probe.get_formatted_value(), "742 W");
    assert_eq!(probe.get_metric_unit(), "km/h");
    assert_eq!(probe.get_build_label(), "Build ID");
    assert_eq!(probe.get_commit_label(), "Commit");
    assert_eq!(probe.get_unknown_label(), "Unknown");
    assert_eq!(probe.get_modified_label(), "+ modified");
    assert_eq!(probe.get_language_name(), "English");
    for id in (0..46).chain(100..112).chain(150..153).chain(250..257) {
        probe.set_bbs_row(BbsRow {
            label: id,
            index: 9,
            ..Default::default()
        });
        assert!(
            !probe.get_bbs_label().is_empty(),
            "Missing bbs-fw label {id}"
        );
    }
    for (id, value, expected) in [
        (3, 5460, "54.60 V"),
        (13, 275, "27.5 inch"),
        (16, 55, "550 ms"),
        (19, 1250, "1250 mV"),
        (41, 17, "1.7x"),
        (27, 12, "PAS9 + Lights"),
        (42, 0, "Unknown"),
        (43, 1, "Sport"),
        (151, 1, "Confirm reset"),
    ] {
        probe.set_bbs_row(BbsRow {
            label: id,
            value,
            available: true,
            ..Default::default()
        });
        assert_eq!(probe.get_bbs_value(), expected);
    }
    probe.set_battery_row(BatteryRow {
        field: BatteryField::Temperature,
        value: -123,
        available: true,
        ..Default::default()
    });
    assert_eq!(probe.get_battery_value(), "-12.3 C");
    assert_eq!(probe.get_battery_caption(), "Temperature");
    probe.set_battery_row(BatteryRow {
        field: BatteryField::Voltage,
        value: 52050,
        available: true,
        ..Default::default()
    });
    assert_eq!(probe.get_battery_value(), "52.05 V");
    probe.set_battery_row(BatteryRow {
        available: false,
        ..probe.get_battery_row()
    });
    assert_eq!(probe.get_battery_value(), "--");
    slint::select_bundled_translation("ru").unwrap();
    assert_eq!(probe.get_battery_caption(), "Напряжение");
    assert_eq!(probe.get_label(), "О программе");
    assert_eq!(probe.get_message(), "Ошибка сохранения");
    assert_eq!(probe.get_formatted_value(), "742 Вт");
    assert_eq!(probe.get_metric_unit(), "км/ч");
    assert_eq!(probe.get_build_label(), "ID сборки");
    assert_eq!(probe.get_commit_label(), "Коммит");
    assert_eq!(probe.get_unknown_label(), "Неизвестно");
    assert_eq!(probe.get_modified_label(), "+ изменения");
    assert_eq!(probe.get_language_name(), "Русский");
    probe.set_item(MenuItem::Language);
    assert_eq!(probe.get_label(), "Язык");
    probe.set_value(DisplayValue {
        kind: ValueKind::Millimetres,
        whole: 2074,
        available: true,
        ..Default::default()
    });
    assert_eq!(probe.get_formatted_value(), "2074 мм");
    probe.set_value(DisplayValue {
        available: false,
        ..probe.get_value()
    });
    assert_eq!(probe.get_formatted_value(), "-- мм");
    slint::select_bundled_translation("es").unwrap();
    probe.set_bbs_row(BbsRow {
        label: 1,
        ..Default::default()
    });
    assert_ne!(probe.get_bbs_label(), "Maximum current");
    assert_eq!(probe.get_battery_caption(), "Voltaje");
    assert_eq!(probe.get_label(), "Idioma");
    assert_eq!(probe.get_message(), "Fallo al guardar ajustes");
    assert_eq!(probe.get_build_label(), "ID de compilación");
    assert_eq!(probe.get_commit_label(), "Revisión");
    assert_eq!(probe.get_unknown_label(), "Desconocida");
    assert_eq!(probe.get_modified_label(), "+ modificada");
    assert_eq!(probe.get_language_name(), "Español");
    assert_eq!(probe.get_formatted_value(), "-- mm");
    probe.set_item(MenuItem::About);
    assert_eq!(probe.get_label(), "Acerca de");
    probe.set_item(MenuItem::FlipScreen);
    assert_eq!(probe.get_label(), "Rotación de pantalla");
    probe.set_value(DisplayValue {
        kind: ValueKind::Rotation,
        flag: true,
        ..Default::default()
    });
    assert_eq!(probe.get_formatted_value(), "180°");
    probe.set_value(DisplayValue {
        flag: false,
        ..probe.get_value()
    });
    assert_eq!(probe.get_formatted_value(), "0°");
    probe.set_item(MenuItem::About);
    probe.set_value(DisplayValue {
        kind: ValueKind::Millimetres,
        ..Default::default()
    });
    assert!(slint::select_bundled_translation("unavailable").is_err());
    slint::select_bundled_translation("en").unwrap();
    assert_eq!(probe.get_label(), "About");
    assert_eq!(probe.get_formatted_value(), "-- mm");
}

#[test]
fn language_selector_wraps_and_unknown_ids_fall_back_without_rewriting_storage() {
    use crate::localization::{LANGUAGES, Language};
    for (index, language) in LANGUAGES.iter().enumerate() {
        assert_eq!(Language::from_id(language.id), language);
        assert_eq!(
            Language::next(language.id, 1),
            LANGUAGES[(index + 1) % LANGUAGES.len()].id
        );
        assert_eq!(
            Language::next(language.id, -1),
            LANGUAGES[(index + LANGUAGES.len() - 1) % LANGUAGES.len()].id
        );
    }
    assert_eq!(Language::from_id(255).code, "en");
}

#[test]
fn legacy_language_records_migrate_without_losing_other_preferences() {
    use crate::{
        crc::crc32,
        preferences::{DashboardTheme, SaveResult, SettingsManager},
        storage::SettingsStore,
    };
    use std::cell::RefCell;
    for version in 1u32..=7 {
        for language in [0u32, 1, 2] {
            if version < 6 && language == 2 {
                continue;
            }
            let bus = Rc::new(RefCell::new(crate::soc::flash::Flash::default()));
            let mut bytes = vec![0; if version >= 5 { 92 } else { 88 }];
            let flags = 7
                | if version >= 2 { 1 << 8 } else { 0 }
                | if version >= 3 {
                    (((language == 1) as u32) << 9) | (2 << 10)
                } else {
                    0
                }
                | if version >= 4 { 1 << 12 } else { 0 }
                | if version >= 6 { language << 16 } else { 0 }
                | if version >= 7 { 1 << 13 } else { 0 };
            for (offset, value) in [
                (0, 0x46504b45u32),
                (4, version),
                (8, 7),
                (12, 4),
                (16, 1),
                (20, 9),
                (24, flags),
                (32, 1500),
                (36, 765432),
                (40, 1234567),
                (44, 0x21),
            ] {
                bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            }
            if version >= 5 {
                bytes[84..88].copy_from_slice(&654321u32.to_le_bytes());
            }
            let header = crc32(&bytes[..28]);
            bytes[28..32].copy_from_slice(&header.to_le_bytes());
            if version >= 3 {
                let offset = if version >= 5 { 88 } else { 84 };
                let crc = crc32(&bytes[..offset]);
                bytes[offset..offset + 4].copy_from_slice(&crc.to_le_bytes());
            }
            SettingsStore::new(bus.clone())
                .write_verified("/prefs/a", &bytes)
                .unwrap();
            let mut manager = SettingsManager::new(SettingsStore::new(bus.clone()));
            let preferences = manager.load();
            assert_eq!(
                preferences.settings.language,
                if version >= 3 { language as u8 } else { 0 }
            );
            assert_eq!(preferences.settings.brightness, 4);
            assert_eq!(
                preferences.settings.battery_source,
                crate::battery::BatterySource::Can
            );
            assert!(
                preferences.settings.flip_screen,
                "Old records must use the new default rotation"
            );
            assert!(preferences.settings.imperial);
            assert_eq!(preferences.settings.levels, 9);
            assert_eq!(preferences.settings.auto_off_minutes, 7);
            assert!(preferences.settings.bluetooth);
            assert_eq!(
                preferences.settings.power_mode,
                if version >= 3 { 2 } else { 0 }
            );
            assert_eq!(
                preferences.settings.theme,
                if version >= 4 {
                    DashboardTheme::Classic
                } else {
                    DashboardTheme::Standard
                }
            );
            assert_eq!(
                preferences.odometer_m,
                if version >= 3 { 1234567 } else { 0 }
            );
            assert_eq!(preferences.trip_m, if version >= 5 { 654321 } else { 0 });
            assert_eq!(manager.save(&preferences).unwrap(), SaveResult::Saved);
            assert_eq!(manager.save(&preferences).unwrap(), SaveResult::Unchanged);
            assert_eq!(
                SettingsManager::new(SettingsStore::new(bus.clone())).load(),
                preferences
            );
            let migrated = SettingsStore::new(bus).read("/prefs/b").unwrap();
            assert_eq!(u32::from_le_bytes(migrated[4..8].try_into().unwrap()), 13);
        }
    }
}

#[test]
fn full_language_byte_round_trips_without_overlapping_motor_flags() {
    use crate::{
        preferences::{DashboardTheme, Preferences, SettingsManager},
        storage::SettingsStore,
    };
    use std::cell::RefCell;
    for id in [0, 1, 2, 42, 255] {
        let bus = Rc::new(RefCell::new(crate::soc::flash::Flash::default()));
        let mut preferences = Preferences::default();
        preferences.settings.language = id;
        preferences.settings.theme = DashboardTheme::Classic;
        preferences.settings.power_mode = 3;
        preferences.trip_m = 456789;
        preferences.odometer_m = 1234567;
        SettingsManager::new(SettingsStore::new(bus.clone()))
            .save(&preferences)
            .unwrap();
        assert_eq!(
            SettingsManager::new(SettingsStore::new(bus)).load(),
            preferences
        );
    }
}
