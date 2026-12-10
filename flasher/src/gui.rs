use slint::{CloseRequestResponse, ComponentHandle, SharedString, Weak};
use std::{cell::RefCell, ffi::OsString, fmt, thread};
use std::sync::{Arc, atomic::{AtomicU8, Ordering}};
mod folders;

slint::include_modules!();

const WAITING: u8 = 0;
const CANCELLED: u8 = 1;
const DEVICE_IO: u8 = 2;

thread_local! {
    static WINDOW: RefCell<Option<Weak<FlasherWindow>>> = const { RefCell::new(None) };
}

pub fn output(message: fmt::Arguments<'_>) {
    WINDOW.with_borrow(|window| {
        if let Some(window) = window {
            let line = message.to_string();
            let _ = window.upgrade_in_event_loop(move |ui| {
                let mut log = ui.get_log().to_string();
                log.push_str(&line);
                log.push('\n');
                ui.set_log(log.into());
                ui.set_status(line.into());
            });
        } else {
            std::println!("{message}");
        }
    });
}

pub fn progress(verifying: bool, image: &str, percent: u32) {
    let action = if verifying { "VERIFY" } else { "DOWNLOAD" };
    output(format_args!("{action} {image}: {percent}%"));
    WINDOW.with_borrow(|window| {
        if let Some(window) = window {
            let image = image.to_owned();
            let _ = window.upgrade_in_event_loop(move |ui| {
                let action = match (ui.get_russian(), verifying) {
                    (true, true) => "Проверка",
                    (true, false) => "Запись",
                    (false, true) => "Verifying",
                    (false, false) => "Writing",
                };
                ui.set_progress_label(format!("{action} · {image} · {percent}%").into());
                ui.set_progress_value(percent as f32 / 100.0);
            });
        }
    });
}

pub fn run() -> crate::Result<()> {
    let ui = FlasherWindow::new().map_err(|error| error.to_string())?;
    let russian = russian_locale();
    ui.set_russian(russian);
    ui.set_status(if russian { "Готово" } else { "Ready" }.into());
    folders::connect(&ui);
    let phase = Arc::new(AtomicU8::new(DEVICE_IO));
    let cancel_phase = phase.clone();
    let weak = ui.as_weak();
    ui.on_cancel_wait(move || {
        if cancel_phase.compare_exchange(WAITING, CANCELLED, Ordering::AcqRel, Ordering::Acquire).is_ok()
            && let Some(ui) = weak.upgrade()
        {
            ui.set_waiting(false);
            ui.set_status(if russian { "Отмена ожидания…" } else { "Cancelling port wait…" }.into());
        }
    });
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        if weak.upgrade().is_some_and(|ui| ui.get_busy()) {
            CloseRequestResponse::KeepWindowShown
        } else {
            CloseRequestResponse::HideWindow
        }
    });
    let weak = ui.as_weak();
    ui.on_start(move |operation| {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_busy() {
            return;
        }
        let kit = ui.get_kit();
        let port = ui.get_port();
        let mut args = Vec::<OsString>::new();
        args.push(operation.as_str().into());
        if operation != "probe" {
            if kit.trim().is_empty() {
                ui.set_status(if russian { "Выберите папку с прошивкой или файл разметки." } else { "Enter a flash-kit folder or scatter file." }.into());
                return;
            }
            args.extend(["--kit".into(), kit.trim().into()]);
            if ui.get_bootloaders() {
                args.push("--bootloaders".into());
            }
        }
        if !port.trim().is_empty() {
            args.extend(["--port".into(), port.trim().into()]);
        }
        ui.set_log(SharedString::default());
        ui.set_progress_label(SharedString::default());
        ui.set_progress_value(0.0);
        ui.set_status(if russian { "Запуск…" } else { "Starting…" }.into());
        ui.set_busy(true);
        let waits_for_port = operation != "plan";
        phase.store(if waits_for_port { WAITING } else { DEVICE_IO }, Ordering::Release);
        ui.set_waiting(waits_for_port);
        let worker_window = ui.as_weak();
        let worker_phase = phase.clone();
        if let Err(error) = thread::Builder::new().name("flash-operation".into()).spawn(move || {
            WINDOW.with_borrow_mut(|window| *window = Some(worker_window.clone()));
            let result = crate::run(
                args.into_iter(),
                || worker_phase.load(Ordering::Acquire) == CANCELLED,
                || {
                    if worker_phase.compare_exchange(WAITING, DEVICE_IO, Ordering::AcqRel, Ordering::Acquire).is_err() {
                        return false;
                    }
                    let _ = worker_window.upgrade_in_event_loop(|ui| ui.set_waiting(false));
                    true
                },
            );
            let status = match result {
                Err(_) if worker_phase.load(Ordering::Acquire) == CANCELLED =>
                    if russian { "Ожидание отменено" } else { "Port wait cancelled" }.to_string(),
                Ok(()) => if russian { "Готово" } else { "Complete" }.to_string(),
                Err(error) => {
                    output(format_args!("ERROR: {error}"));
                    if russian { format!("Ошибка: {error}") } else { format!("Failed: {error}") }
                }
            };
            let _ = worker_window.upgrade_in_event_loop(move |ui| {
                ui.set_status(status.into());
                ui.set_waiting(false);
                ui.set_busy(false);
            });
        }) {
            ui.set_status(if russian { format!("Не удалось запустить операцию: {error}") } else { format!("Could not start operation: {error}") }.into());
            ui.set_busy(false);
            ui.set_waiting(false);
        }
    });
    ui.run().map_err(|error| error.to_string())
}

#[cfg(windows)]
fn russian_locale() -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // LANGID stores the primary language in its low ten bits.
    unsafe { GetUserDefaultUILanguage() & 0x03ff == 0x19 }
}

#[cfg(not(windows))]
fn russian_locale() -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.is_empty())
        .is_some_and(|locale| locale.split(['_', '-', '.', '@']).next() == Some("ru"))
}
