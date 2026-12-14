mod remote;

use crate::{
    bluetooth::{
        state::{BluetoothControl, BluetoothState},
        telemetry::TelemetryService,
    },
    motor::{
        bafang_can::settings::BlockId,
        client::{BasicStatus, MotorClient},
    },
    odometer::DistanceCheckpoint,
    preferences::SettingsManager,
    soc::{
        DebugUart,
        backlight::Backlight,
        buttons::Buttons,
        display::Display,
        flash::Flash,
        pmu::Pmu,
        rtc::{ClockTime, Rtc},
        time::Timer,
    },
    storage::{FlashBus, SettingsStore},
    ui::{
        StatusCode, UserInterface,
        model::{Actions, UiModel},
        power_flow::{PowerFlow, PowerState},
        presentation::DeviceInfo,
    },
};
use alloc::rc::Rc;
use core::cell::RefCell;
use embassy_executor::Spawner;

#[derive(Clone, Copy)]
enum MotorRead {
    Basic,
    Block(BlockId),
}

pub struct Application {
    _outputs: ekd01_board::outputs::BoardOutputs,
    flash: FlashBus,
    store: SettingsStore,
    update: crate::update::DisplayUpdate,
    remote_reboot: Option<u32>,
    pmu: Pmu,
    rtc: Rtc,
    backlight: Backlight,
    buttons: Buttons,
    motor: MotorClient,
    settings: SettingsManager,
    distance_checkpoint: DistanceCheckpoint,
    model: UiModel,
    ui: UserInterface,
    power: PowerFlow,
    device: DeviceInfo,
    seen_travel: u32,
    seen_history: u32,
    next_render: u32,
    last_activity: u32,
    last_clock: u32,
    save_pending: bool,
    sequence: u16,
    pending_motor_read: Option<MotorRead>,
    remote_walk: Option<(u32, u32)>,
    remote_shutdown: Option<u32>,
    remote_radio_off: Option<u32>,
    remote_battery: Option<(u32, u32)>,
    settings_revision: crate::bluetooth::settings::Revision,
    bonds: crate::bluetooth::bonds::BondOwner,
    can_settings: crate::bluetooth::motor::bafang_can::CanSettings,
    bbs_settings: crate::bluetooth::motor::bbs_fw::BbsSettings,
}
impl Application {
    pub async fn initialize(spawner: Spawner) -> Self {
        // Single NOR owner after entry installed RAM routines; shared by all users.
        let flash = unsafe { Flash::initialize() };
        let jedec = flash.jedec;
        let available = flash.available();
        let bus: FlashBus = Rc::new(RefCell::new(flash));
        let store = SettingsStore::new(bus.clone());
        crate::bluetooth::remote::control::RemoteControl::set_configured(
            crate::bluetooth::remote::peer::PeerStore::load(store.clone())
                .selected()
                .is_some(),
        );
        let bonds = Rc::new(RefCell::new(crate::bluetooth::bonds::BondRepository::new(
            store.clone(),
        )));
        let mut settings = SettingsManager::new(store.clone());
        let mut preferences = settings.load();
        preferences.settings.motor_protocol = preferences.settings.motor_protocol.for_hardware();
        let model = UiModel::new(preferences);
        let mut pmu = Pmu::initialize();
        let display = Display::initialize(&mut pmu)
            .await
            .expect("LCD initialization");
        let ui = UserInterface::new(display).expect("Slint platform");
        let outputs = ekd01_board::outputs::BoardOutputs::initialize(crate::hardware::HARDWARE);
        let mut backlight = Backlight::initialize();
        backlight.set_level(model.preferences.settings.brightness);
        let now = Timer::now();
        let buttons = Buttons::initialize(now);
        let motor = MotorClient::configured(now, &preferences.settings, preferences.trip_m);
        BluetoothControl::set_enabled(model.preferences.settings.bluetooth);
        spawner.spawn(bluetooth_task(bus.clone(), bonds.clone()).unwrap());
        DebugUart::log("[UI] APPLICATION_READY\n");
        Self {
            update: crate::update::DisplayUpdate::new(bus.clone(), store.clone()),
            remote_reboot: None,
            _outputs: outputs,
            flash: bus,
            store,
            pmu,
            rtc: Rtc::new(),
            backlight,
            buttons,
            motor,
            settings,
            distance_checkpoint: DistanceCheckpoint::new(now, &preferences),
            model,
            ui,
            power: PowerFlow::default(),
            device: DeviceInfo {
                jedec,
                flash_writable: available,
                bluetooth: BluetoothState::Off,
            },
            seen_travel: 0,
            seen_history: 0,
            next_render: now,
            last_activity: now,
            last_clock: now.wrapping_sub(128),
            save_pending: false,
            sequence: 0,
            pending_motor_read: None,
            remote_walk: None,
            remote_shutdown: None,
            remote_radio_off: None,
            remote_battery: None,
            settings_revision: crate::bluetooth::settings::Revision::new(preferences.settings),
            bonds,
            can_settings: crate::bluetooth::motor::bafang_can::CanSettings::default(),
            bbs_settings: crate::bluetooth::motor::bbs_fw::BbsSettings::default(),
        }
    }
    fn shutdown(&mut self, now: u32, wait_release: bool) {
        self.remote_walk = None;
        self.remote_shutdown = None;
        BluetoothControl::set_enabled(false);
        self.power.request(now, wait_release);
        self.motor.stop();
        self.pending_motor_read = None;
        self.power_status(StatusCode::PoweringOff);
    }
    fn power_status(&self, code: StatusCode) {
        self.ui
            .set_language(self.model.preferences.settings.language);
        self.ui.component.set_status_code(code);
    }
    fn actions(&mut self, actions: Actions, now: u32) {
        if actions.contains(Actions::UPDATE_OPEN) {
            crate::bluetooth::pairing::PairingControl::close();
            self.model.clients.open = false;
            self.model.update.show(self.update.local_status());
        }
        if actions.contains(Actions::UPDATE_CANCEL) {
            let failed = self.update.cancel_local().is_err();
            let mut status = self.update.local_status();
            status.failed |= failed;
            self.model.update.refresh(status);
        }
        let remote_walk = self.remote_walk.is_some();
        if actions.contains(Actions::CLIENTS_OPEN) {
            crate::bluetooth::pairing::PairingControl::close();
            let list = self
                .bonds
                .borrow_mut()
                .public_snapshot()
                .ok()
                .and_then(|bytes| ekd01_app_protocol::bonds::ClientList::decode(&bytes));
            self.model.clients.show(list);
        }
        if actions.contains(Actions::CLIENT_REVOKE) {
            if let Some((generation, client)) = self.model.clients.target() {
                let result =
                    self.bonds
                        .borrow_mut()
                        .revoke(generation, client.kind, client.address);
                if let Err(status) = result {
                    crate::soc::DebugUart::hex("[BLE] CLIENT_REVOKE_STATUS", status as u32);
                }
                if result.is_ok()
                    && crate::bluetooth::rpc::peer() == Some((client.kind, client.address))
                {
                    crate::bluetooth::rpc::deny_requests();
                }
                let list = self
                    .bonds
                    .borrow_mut()
                    .public_snapshot()
                    .ok()
                    .and_then(|bytes| ekd01_app_protocol::bonds::ClientList::decode(&bytes));
                self.model.clients.refresh(list);
                self.model.clients.failed = result.is_err();
            }
        }
        if actions.contains(Actions::PAIR_DEVICE) {
            self.model.preferences.settings.bluetooth = true;
            self.save_pending = true;
            crate::bluetooth::pairing::PairingControl::open(now);
            BluetoothControl::set_enabled(true);
        }
        if actions.contains(Actions::PAIR_REMOTE)
            && crate::bluetooth::remote::control::RemoteControl::pair(now)
        {
            self.model.preferences.settings.bluetooth = true;
            self.save_pending = true;
            BluetoothControl::set_enabled(true);
            DebugUart::log("[REMOTE] SEARCH_WINDOW_OPEN; 60 seconds\n");
        }
        if actions.contains(Actions::CANCEL_REMOTE) {
            crate::bluetooth::remote::control::RemoteControl::cancel_pairing();
        }
        if actions.contains(Actions::FORGET_REMOTE) {
            crate::bluetooth::remote::control::RemoteControl::forget();
            let generation = crate::bluetooth::remote::control::RemoteControl::forget_generation();
            let result =
                crate::bluetooth::remote::peer::PeerStore::load(self.store.clone()).save(None);
            if result.is_ok() {
                crate::bluetooth::remote::control::RemoteControl::forget_saved(generation);
                DebugUart::log("[REMOTE] FORGOTTEN\n");
            } else {
                self.model.save_error = true;
                DebugUart::log("[REMOTE] FORGET_SAVE_FAILED\n");
            }
        }
        let model = &mut self.model;
        if actions.contains(Actions::CONTROLS) {
            self.motor.controls(
                model.preferences.settings.levels,
                model.assist,
                model.lights,
                model.preferences.settings.power_mode,
            );
            if actions.contains(Actions::ASSIST_INTENT) {
                self.motor.select_assist();
            }
            self.motor.walk(model.walk || remote_walk);
        }
        if actions.contains(Actions::BRIGHTNESS) {
            self.backlight
                .set_level(model.preferences.settings.brightness);
        }
        if actions.contains(Actions::BLUETOOTH) {
            BluetoothControl::set_enabled(model.preferences.settings.bluetooth);
        }
        if actions.contains(Actions::RESET_TRIP) {
            self.motor.clear_trip();
            model.preferences.trip_m = 0;
        }
        if actions.contains(Actions::CLOCK) {
            model.clock_valid = self.rtc.set(ClockTime {
                hour: model.hour,
                minute: model.minute,
            });
        }
        if actions.contains(Actions::ADV_READ) {
            self.pending_motor_read = Some(MotorRead::Block(BlockId::AssistLimits));
        }
        if actions.contains(Actions::START_READ) {
            self.pending_motor_read = Some(MotorRead::Block(BlockId::StartResponse));
        }
        if actions.contains(Actions::MOTOR_READ) {
            self.pending_motor_read = Some(MotorRead::Basic);
        }
        if actions.contains(Actions::ADV_APPLY) {
            self.motor.apply_block(
                BlockId::AssistLimits,
                model.limits.block,
                model.limits.revision,
                now,
            );
        }
        if actions.contains(Actions::START_APPLY) {
            self.motor.apply_block(
                BlockId::StartResponse,
                model.start.block,
                model.start.revision,
                now,
            );
        }
        if actions.contains(Actions::MOTOR_APPLY) {
            let result = self.motor.apply_basic(
                [
                    if model.basic.valid == 7 {
                        model.basic.limit_x10 * 10
                    } else {
                        0
                    },
                    model.basic.wheel,
                    model.basic.circumference,
                ],
                now,
            );
            if model.uart_mode()
                && result == crate::motor::bafang_can::transfer::RequestResult::Accepted
            {
                model.basic.dirty = false;
            }
        }
        if actions.contains(Actions::SAVE) {
            self.save_pending = true;
        }
        if actions.contains(Actions::SHUTDOWN) {
            self.shutdown(now, true);
        }
        self.model.motor_busy = self.pending_motor_read.is_some() || self.motor.busy();
    }
    fn service_remote(&mut self, now: u32) {
        // GATT writes and the following status request share one ordered ATT
        // channel. Drain their bounded data queue before acknowledging progress.
        for _ in 0..16 {
            let Some(packet) = crate::bluetooth::rpc::next_stream() else {
                break;
            };
            if crate::bluetooth::rpc::current(packet.session) {
                if let Some((kind, address)) = crate::bluetooth::rpc::peer() {
                    self.update.receive_stream(
                        crate::update::engine::Peer { kind, address },
                        packet.token,
                        packet.offset,
                        &packet.bytes[..packet.length],
                    );
                }
            }
        }
        self.service_remote_timers(now);
        for _ in 0..2 {
            let Some(request) = crate::bluetooth::rpc::next_request() else {
                break;
            };
            if !crate::bluetooth::rpc::current(request.session) {
                continue;
            }
            let reply = crate::remote::dispatch(self, &request, now);
            crate::bluetooth::rpc::reply(&request, reply.status, &reply.payload);
        }
    }
    fn service_motor_read(&mut self, now: u32) {
        // Page changes may happen during post-write verification. Defer reads
        // until that transaction finishes instead of replacing or interleaving it.
        if self.motor.busy() {
            return;
        }
        if let Some(request) = self.pending_motor_read.take() {
            match request {
                MotorRead::Basic => {
                    self.motor.read_basic(now);
                }
                MotorRead::Block(id) => {
                    self.motor.read_block(id, now);
                }
            }
        }
    }
    fn synchronize(&mut self, now: u32) {
        if self.model.clients.open && self.model.clients.list.is_some() {
            let current = self.bonds.borrow_mut().generation().ok();
            let shown = self.model.clients.list.as_ref().map(|list| list.generation);
            if current != shown {
                let list = self
                    .bonds
                    .borrow_mut()
                    .public_snapshot()
                    .ok()
                    .and_then(|bytes| ekd01_app_protocol::bonds::ClientList::decode(&bytes));
                self.model.clients.refresh(list);
                self.next_render = now;
            }
        }
        if let Some(assist) = self.motor.take_startup_assist() {
            self.model.assist = assist;
        }
        if let Some(view) = self.motor.stock_view() {
            self.model.stock.synchronize(view);
        }
        if let Some(view) = self.motor.bbs_view() {
            self.model.bbs.synchronize(view);
        }
        let bike = self.motor.status();
        self.model.battery_pages = bike.battery_info.page_count();
        self.model.navigation.battery_page %= self.model.battery_pages;
        self.model.motor_busy = self.pending_motor_read.is_some() || self.motor.busy();
        self.model.motor_online = bike.motor_online(now);
        let telemetry = &bike.telemetry;
        self.model
            .preferences
            .record_distance(telemetry.travel_m.wrapping_sub(self.seen_travel));
        self.model.preferences.trip_m = telemetry.trip_m;
        self.seen_travel = telemetry.travel_m;
        let count = telemetry
            .history_serial
            .wrapping_sub(self.seen_history)
            .min(10);
        self.seen_history = telemetry.history_serial;
        for index in (0..count as usize).rev() {
            self.model.preferences.record_error(telemetry.errors[index]);
        }
        self.model.advanced_readback(&bike.advanced);
        let basic = &mut self.model.basic;
        if bike.basic_state == BasicStatus::Verified
            && [basic.limit_x10 * 10, basic.wheel, basic.circumference] == bike.requested_basic
        {
            basic.dirty = false;
        }
        if telemetry.valid & 4 != 0 {
            self.model
                .motor_readback(telemetry.limit, telemetry.wheel, telemetry.circumference);
        }
        if now.wrapping_sub(self.last_clock) >= 128 && !self.model.navigation.editing {
            self.last_clock = now;
            if let Some(clock) = self.rtc.read() {
                self.model.hour = clock.hour;
                self.model.minute = clock.minute;
                self.model.clock_valid = true;
            } else {
                self.model.clock_valid = false;
            }
        }
        if telemetry.speed_fresh(now) && telemetry.speed != 0 {
            self.last_activity = now;
        }
        if crate::bluetooth::rom_dump::active() {
            self.last_activity = now;
        }
        if self.power.state == PowerState::Running
            && self.model.preferences.settings.auto_off_minutes != 0
            && now.wrapping_sub(self.last_activity)
                >= self.model.preferences.settings.auto_off_minutes as u32 * 60 * 128
        {
            self.shutdown(now, false);
        }
    }
    fn save(&mut self) -> bool {
        Self::persist_model(
            &mut self.settings,
            &mut self.distance_checkpoint,
            &mut self.model,
        )
    }
    fn persist_model(
        settings: &mut SettingsManager,
        checkpoint: &mut DistanceCheckpoint,
        model: &mut UiModel,
    ) -> bool {
        let result = settings.save(&model.preferences);
        model.save_error = result.is_err();
        checkpoint.finished(Timer::now(), &model.preferences, result.is_ok());
        if let Err(error) = result {
            use core::fmt::Write;
            let _ = writeln!(DebugUart, "[SETTINGS] SAVE_FAILED: {error:?}");
        }
        !model.save_error
    }
    fn complete_shutdown(&mut self, now: u32) {
        if !self.power.links_ready(
            now,
            self.motor.status().stopped,
            BluetoothControl::stopped(),
        ) {
            return;
        }
        if !self.motor.status().stopped {
            self.motor.force_stop();
            if !self.motor.status().stopped {
                return;
            }
        }
        let saved = self.save();
        self.power.save_finished(saved);
        if !saved {
            self.power_status(StatusCode::SettingsSaveFailed);
            return;
        }
        if !self.rtc.release_power() {
            self.power.state = PowerState::ReleaseFailed;
            self.power_status(StatusCode::PowerControlError);
            return;
        }
        self.backlight.off();
        self.power.state = PowerState::Off;
    }
    pub async fn run(mut self) -> ! {
        let mut first_update = true;
        DebugUart::log("[UI] RUN_ENTER\n");
        let mut first_service = true;
        loop {
            let now = Timer::now();
            if let Some(operation) = self.model.stock.pending() {
                let result = self.motor.stock_request(operation, now);
                self.model.stock.delivered(result);
            }
            if let Some(request) = self.model.bbs.pending() {
                use crate::ui::bbs_fw::Request;
                let result = match request {
                    Request::Motor(operation) => self.motor.bbs_request(operation, now),
                    Request::Range(mode) => {
                        self.model.preferences.settings.bbs_range_mode = mode;
                        self.motor.bbs_range_mode(mode);
                        self.save_pending = true;
                        crate::motor::bafang_can::transfer::RequestResult::Accepted
                    }
                    Request::Mode(sport) => {
                        self.model.preferences.settings.power_mode = sport as u8;
                        self.motor.controls(
                            self.model.preferences.settings.levels,
                            self.model.assist,
                            self.model.lights,
                            sport as u8,
                        );
                        self.save_pending = true;
                        crate::motor::bafang_can::transfer::RequestResult::Accepted
                    }
                };
                self.model.bbs.delivered(result);
            }
            self.motor.battery_monitor(
                (self.model.navigation.view == crate::ui::model::View::Information
                    && self.model.navigation.info_page == Some(crate::ui::data::Item::BatteryInfo))
                    || self.remote_battery.is_some_and(|(session, deadline)| {
                        crate::bluetooth::rpc::current(session)
                            && (now.wrapping_sub(deadline) as i32) < 0
                    }),
                now,
            );
            self.motor.service(now, |code| self.buttons.mcu(code, now));
            self.service_motor_read(now);
            self.synchronize(now);
            self.service_remote(now);
            if first_service {
                DebugUart::log("[BIKE] FIRST_SERVICE_EXIT\n");
                first_service = false;
            }
            self.buttons.service(&self.pmu, now);
            let mut actions = Actions::empty();
            actions |= self.model.update_remote(
                crate::bluetooth::remote::control::RemoteControl::status(),
                crate::bluetooth::remote::control::RemoteControl::configured(),
                crate::bluetooth::remote::control::RemoteControl::pairing(now),
            );
            while let Some(step) = crate::bluetooth::remote::control::RemoteControl::take(now) {
                if self.power.state == PowerState::Running
                    && BluetoothControl::enabled()
                    && !crate::bluetooth::rpc::bulk()
                    && !crate::bluetooth::pairing::PairingControl::enabled(now)
                {
                    self.last_activity = now;
                    let plus = matches!(step, crate::bluetooth::remote::hid::AssistStep::Up);
                    DebugUart::log(if plus {
                        "[REMOTE] KEY_PLUS\n"
                    } else {
                        "[REMOTE] KEY_MINUS\n"
                    });
                    let action = self.model.step_remote(plus, now);
                    actions |= action;
                    self.actions(action, now);
                }
            }
            for _ in 0..16 {
                let keys = self.buttons.take(now);
                let transitions =
                    keys.pressed | keys.released | keys.short | keys.long | keys.repeat;
                if transitions != 0 || keys.held != 0 {
                    self.last_activity = now;
                }
                if self.power.retry(now, keys.short & 4 != 0) {
                    self.power_status(StatusCode::PoweringOff);
                }
                let action = if self.power.state == PowerState::Running {
                    if crate::bluetooth::pairing::PairingControl::enabled(now) && keys.long & 4 == 0
                    {
                        if keys.short & 4 != 0 {
                            crate::bluetooth::pairing::PairingControl::close();
                        }
                        if transitions != 0 {
                            Actions::REDRAW
                        } else {
                            Actions::empty()
                        }
                    } else {
                        self.model.step_physical(keys, now)
                    }
                } else {
                    Actions::empty()
                };
                actions |= action;
                self.actions(action, now);
                if keys.released & 4 != 0 {
                    self.power.released(now);
                }
                if transitions == 0 {
                    break;
                }
            }
            self.complete_shutdown(now);
            if self.power.state == PowerState::Running
                && (actions.contains(Actions::REDRAW)
                    || now.wrapping_sub(self.next_render) as i32 >= 0)
            {
                self.device.bluetooth = BluetoothControl::state();
                if first_update {
                    DebugUart::log("[UI] FIRST_UPDATE_ENTER\n");
                }
                self.ui
                    .update(&self.model, self.motor.status(), &self.device, now);
                if first_update {
                    DebugUart::log("[UI] FIRST_UPDATE_EXIT\n");
                    first_update = false;
                }
                self.next_render = now.wrapping_add(32);
                self.sequence = self.sequence.wrapping_add(1);
                TelemetryService::publish(
                    self.motor.status(),
                    now,
                    self.sequence,
                    self.model.preferences.settings.battery_source,
                );
            }
            if self.power.state != PowerState::Off {
                if self.ui.render().await.expect("LCD DMA") {
                    crate::boot::confirm_first_frame(&self.flash);
                }
            }
            // Publish the requested screen before a synchronous settings operation.
            let checkpoint_due = self
                .distance_checkpoint
                .due(Timer::now(), &self.model.preferences)
                && !self.model.navigation.editing
                && !self.motor.busy();
            if (self.save_pending || checkpoint_due) && self.power.state == PowerState::Running {
                if checkpoint_due && !self.save_pending {
                    DebugUart::log("[ODO] CHECKPOINT_60S\n");
                }
                self.save_pending = false;
                self.save();
                self.next_render = Timer::now();
            }
            embassy_time::Timer::after_ticks(1).await;
        }
    }
}

#[embassy_executor::task]
async fn bluetooth_task(bus: FlashBus, bonds: crate::bluetooth::bonds::BondOwner) {
    crate::bluetooth::service::run(bus, bonds).await;
}
