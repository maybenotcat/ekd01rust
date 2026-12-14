use super::{
    BatteryField, BatteryRow, BbsRow, ClientRow, CounterValue, DiagnosticsData, DisplayValue,
    InformationData, MenuEntry, Statistic, StatisticKind, StatusCode, StockRow, UserInterface,
    ValueKind,
    dashboard::DashboardData,
    data::Item,
    model::{Page, UiModel, View},
};
use crate::{
    bluetooth::state::BluetoothState,
    motor::{
        bafang_can::settings::{BlockId, Parameter},
        bafang_can::transfer::{RequestResult, TransferStatus},
        client::{BasicStatus, BikeStatus},
    },
};
use alloc::vec::Vec;
use slint::Model;

fn bluetooth_diagnostics() -> super::BtDiagnostics {
    use crate::bluetooth::diagnostics::{self, Patch};
    use alloc::{format, string::String};

    fn version(code: u8) -> String {
        match code {
            6..=8 => format!("4.{}", code - 6),
            9..=14 => format!("5.{}", code - 9),
            _ => format!("0x{code:02X}"),
        }
    }

    fn hex(value: Option<impl core::fmt::UpperHex>, width: usize) -> String {
        value.map_or_else(|| "--".into(), |v| format!("{v:0width$X}"))
    }

    fn words(pair: [Option<u32>; 2]) -> slint::SharedString {
        format!("{} / {}", hex(pair[0], 8), hex(pair[1], 8)).into()
    }

    let d = diagnostics::snapshot();
    let error = core::str::from_utf8(&d.error)
        .unwrap_or("")
        .trim_end_matches('\0');
    let (versions, revisions) = if let Some(v) = d.native {
        let word = |i: usize| u16::from_le_bytes([v[i], v[i + 1]]);
        (
            format!("{} / {}", version(v[0]), version(v[3])),
            format!("{:04X} / {:04X} / {:04X}", word(4), word(1), word(6)),
        )
    } else {
        ("-- / --".into(), "-- / -- / --".into())
    };
    super::BtDiagnostics {
        stage: if d.stage.is_empty() { "--" } else { d.stage }.into(),
        error: if error.is_empty() { "--" } else { error }.into(),
        hardware: format!("{} / {}", hex(d.hardware, 4), hex(d.rom, 2)).into(),
        patch: match d.patch {
            Patch::Transfer {
                acknowledged,
                total,
            } => format!("{acknowledged} / {total} B").into(),
            _ => "--".into(),
        },
        revision_warning: d.revision_warning,
        versions: versions.into(),
        revisions: revisions.into(),
        command: format!("{} / {}", hex(d.opcode, 4), hex(d.status, 2)).into(),
        registers: words(d.registers),
        block: words(d.block),
    }
}

pub struct DeviceInfo {
    pub jedec: u32,
    pub flash_writable: bool,
    pub bluetooth: BluetoothState,
}
struct Presenter<'a> {
    model: &'a UiModel,
    bike: &'a BikeStatus,
    device: &'a DeviceInfo,
    now: u32,
}
impl DisplayValue {
    fn number(kind: ValueKind, whole: i32) -> Self {
        Self {
            kind,
            whole,
            available: true,
            ..Self::default()
        }
    }
    fn decimal(kind: ValueKind, whole: i32, fraction: i32) -> Self {
        Self {
            fraction,
            ..Self::number(kind, whole)
        }
    }
    fn missing(kind: ValueKind) -> Self {
        Self {
            kind,
            ..Self::default()
        }
    }
    fn option(kind: ValueKind, flag: bool) -> Self {
        Self {
            kind,
            flag,
            ..Self::default()
        }
    }
}
impl From<u32> for CounterValue {
    fn from(value: u32) -> Self {
        Self {
            upper: (value / 10_000) as i32,
            lower: (value % 10_000) as i32,
        }
    }
}
impl Presenter<'_> {
    fn distance(&self, metric: u32) -> u32 {
        if self.model.preferences.settings.imperial {
            (metric as u64 * 621371 / 1000000) as u32
        } else {
            metric
        }
    }
    fn trip(&self) -> DisplayValue {
        let value = self.distance(self.bike.telemetry.trip_m);
        DisplayValue::decimal(
            ValueKind::DistanceHundredths,
            (value / 1000) as i32,
            (value % 1000 / 10) as i32,
        )
    }
    fn voltage(&self) -> DisplayValue {
        let value = if self.bike.telemetry.electric_fresh(self.now) {
            self.bike.telemetry.voltage as u32
        } else if self.bike.voltage_fresh(self.now) {
            self.bike.mcu_voltage_mv / 10
        } else {
            return DisplayValue::missing(ValueKind::Voltage);
        };
        DisplayValue::decimal(
            ValueKind::Voltage,
            (value / 100) as i32,
            (value / 10 % 10) as i32,
        )
    }
    fn battery(&self) -> DisplayValue {
        if let Some(percent) = self
            .model
            .preferences
            .settings
            .battery_source
            .percentage(self.bike, self.now)
        {
            DisplayValue::number(ValueKind::Percent, percent as i32)
        } else {
            DisplayValue::missing(ValueKind::Percent)
        }
    }
    fn result(result: RequestResult) -> StatusCode {
        match result {
            RequestResult::Accepted => StatusCode::Apply,
            RequestResult::Busy => StatusCode::Busy,
            RequestResult::Offline => StatusCode::Offline,
            RequestResult::NeedsNeutral => StatusCode::Neutral,
            RequestResult::Invalid => StatusCode::Invalid,
        }
    }
    fn basic_status(&self) -> StatusCode {
        if self.bike.basic_result != RequestResult::Accepted {
            return Self::result(self.bike.basic_result);
        }
        match self.bike.basic_state {
            BasicStatus::Idle => StatusCode::Apply,
            BasicStatus::Reading => StatusCode::Reading,
            BasicStatus::Loaded => StatusCode::Loaded,
            BasicStatus::Queued => StatusCode::Queued,
            BasicStatus::Sent => StatusCode::Sent,
            BasicStatus::Verified => StatusCode::ReadbackOk,
            BasicStatus::Timeout => StatusCode::Timeout,
            BasicStatus::BadValues => StatusCode::Invalid,
            BasicStatus::Offline => StatusCode::Offline,
            BasicStatus::Busy => StatusCode::Busy,
            BasicStatus::Neutral => StatusCode::Neutral,
        }
    }
    fn advanced_status(&self, id: BlockId) -> StatusCode {
        let draft = if id == BlockId::StartResponse {
            &self.model.start
        } else {
            &self.model.limits
        };
        let transfer = &self.bike.advanced;
        if transfer.requested_block == Some(id)
            && transfer.request_result != RequestResult::Accepted
        {
            return Self::result(transfer.request_result);
        }
        if draft.dirty && transfer.state == TransferStatus::Ready {
            return StatusCode::Modified;
        }
        if transfer.block_id != Some(id) {
            return if draft.valid {
                StatusCode::Loaded
            } else {
                StatusCode::ReadFirst
            };
        }
        match transfer.state {
            TransferStatus::Idle => StatusCode::ReadFirst,
            TransferStatus::Reading => StatusCode::Reading,
            TransferStatus::Ready => StatusCode::Loaded,
            TransferStatus::Writing => StatusCode::Writing,
            TransferStatus::Verifying => StatusCode::Verifying,
            TransferStatus::Verified => StatusCode::Verified,
            TransferStatus::Timeout => StatusCode::Timeout,
            TransferStatus::BadBlock => StatusCode::BadBlock,
            TransferStatus::Mismatch => StatusCode::Mismatch,
            TransferStatus::Offline => StatusCode::Offline,
            TransferStatus::Neutral => StatusCode::Neutral,
            TransferStatus::Busy => StatusCode::Busy,
        }
    }
    fn motor_page_status(&self) -> StatusCode {
        let status = match self.model.navigation.page {
            Page::Motor => self.basic_status(),
            Page::Advanced | Page::Current | Page::Speed => {
                self.advanced_status(BlockId::AssistLimits)
            }
            Page::Start => self.advanced_status(BlockId::StartResponse),
            _ => return StatusCode::None,
        };
        if self.model.motor_busy && !self.bike.active {
            StatusCode::Offline
        } else {
            status
        }
    }
    fn menu_value(&self, item: Item) -> DisplayValue {
        use Item::*;
        let s = &self.model.preferences.settings;
        let d = &self.model.basic;
        match item {
            Theme => DisplayValue::number(ValueKind::Theme, s.theme as i32),
            FlipScreen => DisplayValue::option(ValueKind::Rotation, s.flip_screen),
            MotorProtocol => {
                DisplayValue::number(ValueKind::MotorProtocol, s.motor_protocol as i32)
            }
            BatterySource => {
                DisplayValue::number(ValueKind::BatterySource, s.battery_source as i32)
            }
            Brightness => DisplayValue::number(
                ValueKind::Percent,
                [10, 30, 50, 75, 100][s.brightness.saturating_sub(1).min(4) as usize],
            ),
            Units => DisplayValue::missing(ValueKind::DistanceUnit),
            Bluetooth => DisplayValue::option(ValueKind::Toggle, s.bluetooth),
            RemoteSettings => DisplayValue {
                flag: self.model.remote_configured,
                fraction: self.model.remote_searching as i32,
                ..DisplayValue::number(ValueKind::RemoteState, self.model.remote_status as i32)
            },
            AutoOff => DisplayValue::number(ValueKind::Minutes, s.auto_off_minutes as i32),
            Hour | Minute => DisplayValue {
                available: self.model.clock_valid,
                ..DisplayValue::decimal(
                    ValueKind::Clock,
                    self.model.hour as i32,
                    self.model.minute as i32,
                )
            },
            Language => DisplayValue::missing(ValueKind::Language),
            Levels => DisplayValue::number(ValueKind::Number, s.levels as i32),
            Limit => DisplayValue {
                available: d.valid & 1 != 0,
                ..DisplayValue::decimal(
                    ValueKind::MetricSpeed,
                    (d.limit_x10 / 10) as i32,
                    (d.limit_x10 % 10) as i32,
                )
            },
            Wheel => DisplayValue {
                available: d.valid & 2 != 0,
                ..DisplayValue::decimal(
                    ValueKind::Wheel,
                    (d.wheel / 10) as i32,
                    (d.wheel % 10) as i32,
                )
            },
            Circumference => DisplayValue {
                available: d.valid & 4 != 0,
                ..DisplayValue::number(ValueKind::Millimetres, d.circumference as i32)
            },
            Start | Current | Speed => DisplayValue::number(ValueKind::Levels, s.levels as i32),
            PowerMode => DisplayValue::number(ValueKind::Mode, s.power_mode as i32 + 1),
            ServiceInterval => {
                if s.service_interval_km == 0 {
                    DisplayValue::option(ValueKind::Toggle, false)
                } else {
                    DisplayValue::number(ValueKind::Kilometres, s.service_interval_km as i32)
                }
            }
            ServiceDistance | Odometer => DisplayValue::number(
                ValueKind::Kilometres,
                (if item == Odometer {
                    self.model.preferences.odometer_m
                } else {
                    self.model.preferences.since_service_m
                } / 1000) as i32,
            ),
            Trip | FactoryReset | ServiceReset | ErrorClear => {
                if self.model.navigation.editing
                    && self.model.item(self.model.navigation.selected) == item
                {
                    DisplayValue::option(
                        ValueKind::Confirmation,
                        self.model.navigation.confirm_reset,
                    )
                } else if item == Trip {
                    self.trip()
                } else if item == ServiceReset {
                    DisplayValue::number(
                        ValueKind::Kilometres,
                        (self.model.preferences.since_service_m / 1000) as i32,
                    )
                } else {
                    DisplayValue::missing(ValueKind::Navigation)
                }
            }
            _ => {
                let levels = [
                    Level1, Level2, Level3, Level4, Level5, Level6, Level7, Level8, Level9,
                ];
                if let (Some(index), Some(parameter)) = (
                    levels.iter().position(|value| *value == item),
                    self.model.navigation.page.parameter(),
                ) {
                    let draft = if parameter == Parameter::Start {
                        &self.model.start
                    } else {
                        &self.model.limits
                    };
                    if !draft.valid {
                        return DisplayValue::missing(ValueKind::Unavailable);
                    }
                    let value = draft
                        .block
                        .get(parameter, s.levels, index as u8 + 1)
                        .unwrap_or(0);
                    DisplayValue::number(
                        if parameter == Parameter::Start {
                            ValueKind::StartResponse
                        } else {
                            ValueKind::Percent
                        },
                        value as i32,
                    )
                } else {
                    DisplayValue::missing(ValueKind::Navigation)
                }
            }
        }
    }
    fn menu_entries(&self) -> Vec<MenuEntry> {
        (0..self.model.count())
            .map(|index| {
                let item = self.model.item(index);
                MenuEntry {
                    kind: item.into(),
                    value: self.menu_value(item),
                }
            })
            .collect()
    }
    fn ride_rows(&self) -> Vec<Statistic> {
        let t = &self.bike.telemetry;
        let range = self.distance(t.range as u32);
        [
            (StatisticKind::Trip, self.trip()),
            (
                StatisticKind::Range,
                if t.range_fresh(self.now) {
                    DisplayValue::decimal(
                        ValueKind::DistanceTenths,
                        (range / 100) as i32,
                        (range / 10 % 10) as i32,
                    )
                } else {
                    DisplayValue::missing(ValueKind::Unavailable)
                },
            ),
            (
                StatisticKind::Cadence,
                DisplayValue {
                    available: t.cadence_fresh(self.now),
                    ..DisplayValue::number(ValueKind::Cadence, t.cadence as i32)
                },
            ),
            (StatisticKind::Battery, self.battery()),
            (
                StatisticKind::Motor,
                DisplayValue {
                    available: t.motor_temperature_fresh(self.now),
                    ..DisplayValue::number(ValueKind::Temperature, t.motor_c as i32)
                },
            ),
            (
                StatisticKind::Controller,
                DisplayValue {
                    available: t.controller_temperature_fresh(self.now),
                    ..DisplayValue::number(ValueKind::Temperature, t.controller_c as i32)
                },
            ),
        ]
        .into_iter()
        .map(|(kind, value)| Statistic { kind, value })
        .collect()
    }
    fn dashboard(&self) -> DashboardData {
        let t = &self.bike.telemetry;
        let odometer = self.distance(self.model.preferences.odometer_m);
        let s = &self.model.preferences.settings;
        DashboardData {
            speed_tenths: (self.distance(t.speed as u32) / 10) as i32,
            speed_available: t.speed_fresh(self.now),
            classic_speed_fill: if t.speed_fresh(self.now) {
                (t.speed as u32 / 75).min(100) as i32
            } else {
                0
            },
            power: DisplayValue {
                available: t.electric_fresh(self.now),
                ..DisplayValue::number(ValueKind::Power, t.power_watts(self.now).unwrap_or(0))
            },
            voltage: self.voltage(),
            battery: self.battery(),
            trip: self.trip(),
            odometer: DisplayValue::decimal(
                ValueKind::DistanceTenths,
                (odometer / 1000) as i32,
                (odometer % 1000 / 100) as i32,
            ),
            assist: self.model.assist as i32,
            lights: self.model.lights,
            bluetooth: self.device.bluetooth as i32,
            fault: t.error != 0,
            error_code: (t.error & 255) as i32,
            service_due: s.service_interval_km != 0
                && self.model.preferences.since_service_m / 1000 >= s.service_interval_km,
        }
    }
    fn information(&self) -> InformationData {
        let t = &self.bike.telemetry;
        let errors = &self.model.preferences.errors;
        let count = errors.iter().take_while(|value| **value != 0).count();
        let index = if count == 0 {
            0
        } else {
            self.model.navigation.error_page % count
        };
        let error = if count == 0 { 0 } else { errors[index] };
        let version = self.bike.mcu_version;
        InformationData {
            voltage: self.voltage(),
            battery: self.battery(),
            controller_available: t.valid & 4 != 0,
            limit: t.limit as i32,
            wheel: t.wheel as i32,
            circumference: t.circumference as i32,
            can_rx: self.bike.rx.into(),
            flash_jedec: self.device.jedec as i32,
            mcu0: version[0] as i32,
            mcu1: version[1] as i32,
            mcu2: version[2] as i32,
            mcu3: version[3] as i32,
            mcu4: version[4] as i32,
            hour: self.model.hour as i32,
            minute: self.model.minute as i32,
            error_count: count as i32,
            error_position: index as i32 + 1,
            error_code: (error & 255) as i32,
            error_source: (error >> 24) as i32,
            error_command: ((error >> 8) & 255) as i32,
            error_subcommand: ((error >> 16) & 255) as i32,
        }
    }
    fn battery_rows(&self) -> Vec<BatteryRow> {
        let info = &self.bike.battery_info;
        let measurements = info
            .measurements
            .as_ref()
            .filter(|sample| sample.fresh(self.now, 10 * 128))
            .map(|sample| &sample.value);
        let cells = info
            .cells
            .as_ref()
            .filter(|sample| sample.fresh(self.now, 15 * 128));
        let mut rows = Vec::with_capacity(info.row_count());
        let row = |field, value: Option<i32>| BatteryRow {
            field,
            value: value.unwrap_or(0),
            available: value.is_some(),
            ..BatteryRow::default()
        };
        if info.capabilities.measurements {
            rows.push(row(
                BatteryField::Voltage,
                measurements.and_then(|m| m.voltage_uv.map(|uv| (uv / 1000) as i32)),
            ));
            rows.push(row(
                BatteryField::Charge,
                measurements.and_then(|m| m.relative_percent.map(i32::from)),
            ));
            rows.push(row(
                BatteryField::Current,
                measurements.and_then(|m| m.current_ma),
            ));
            rows.push(row(
                BatteryField::Temperature,
                measurements.and_then(|m| m.temperature_tenths_c.map(i32::from)),
            ));
            rows.push(row(
                BatteryField::RemainingCapacity,
                measurements.and_then(|m| m.remaining_mah.map(|value| value as i32)),
            ));
            rows.push(row(
                BatteryField::FullCapacity,
                measurements.and_then(|m| m.full_mah.map(|value| value as i32)),
            ));
            rows.push(row(
                BatteryField::AbsoluteCharge,
                measurements.and_then(|m| m.absolute_percent.map(i32::from)),
            ));
            rows.push(row(
                BatteryField::Cycles,
                measurements.and_then(|m| m.cycles.map(i32::from)),
            ));
        } else {
            let voltage = self.voltage();
            let battery = self.battery();
            rows.push(row(
                BatteryField::Voltage,
                voltage
                    .available
                    .then_some(voltage.whole * 1000 + voltage.fraction * 100),
            ));
            rows.push(row(
                BatteryField::Charge,
                battery.available.then_some(battery.whole),
            ));
        }
        if let Some(fields) = info.measurement_fields {
            use crate::motor::battery_info::MeasurementFields as F;
            rows.retain(|row| {
                fields.contains(match row.field {
                    BatteryField::Voltage => F::VOLTAGE,
                    BatteryField::Charge => F::CHARGE,
                    BatteryField::Current => F::CURRENT,
                    BatteryField::Temperature => F::TEMPERATURE,
                    BatteryField::RemainingCapacity => F::REMAINING,
                    BatteryField::FullCapacity => F::FULL,
                    BatteryField::AbsoluteCharge => F::ABSOLUTE,
                    BatteryField::Cycles => F::CYCLES,
                    _ => F::empty(),
                })
            });
        }
        if info.capabilities.cells {
            rows.push(row(
                BatteryField::CellCount,
                cells.map(|s| s.value.count as i32),
            ));
            // Keep stale rows in place, but blank their values until refreshed.
            for index in 0..info.cells.map_or(0, |s| s.value.count as usize) {
                rows.push(BatteryRow {
                    index: index as i32 + 1,
                    ..row(
                        BatteryField::Cell,
                        cells.map(|s| s.value.millivolts[index] as i32),
                    )
                });
            }
        }
        if info.capabilities.versions {
            for (field, text) in [
                (BatteryField::Software, info.software.as_ref()),
                (BatteryField::Hardware, info.hardware.as_ref()),
            ] {
                rows.push(BatteryRow {
                    field,
                    available: text.is_some(),
                    text: text.map_or("", |v| v.text()).into(),
                    ..BatteryRow::default()
                });
            }
        }
        rows
    }
    fn diagnostics(&self) -> DiagnosticsData {
        DiagnosticsData {
            flash_writable: self.device.flash_writable,
            flash_jedec: self.device.jedec as i32,
            can_rx: self.bike.rx.into(),
            can_tx: self.bike.tx.into(),
            mcu_rx: self.bike.mcu_rx.into(),
            adc_mv: self.bike.mcu_voltage_mv.into(),
            adc_fresh: self.bike.voltage_fresh(self.now),
            uart_errors: self.bike.uart_errors.into(),
            bad_frames: self.bike.malformed.into(),
            last_can_high: (self.bike.last_id >> 16) as i32,
            last_can_low: (self.bike.last_id & 0xffff) as i32,
        }
    }
    fn bbs_status(&self) -> StatusCode {
        use crate::motor::bbs_fw::state::State;
        if self.model.bbs.invalid {
            return StatusCode::Invalid;
        }
        match self.model.bbs.view.state {
            State::Idle | State::Reading => StatusCode::Reading,
            State::Ready => StatusCode::Loaded,
            State::Queued => StatusCode::Queued,
            State::Writing => StatusCode::Writing,
            State::Verifying => StatusCode::Verifying,
            State::Verified => StatusCode::Verified,
            State::Rejected | State::Unconfirmed => StatusCode::SaveError,
            State::Timeout => StatusCode::Timeout,
            State::Mismatch => StatusCode::Mismatch,
            State::Unsupported => StatusCode::Invalid,
        }
    }
    fn bbs_rows(&self) -> Vec<BbsRow> {
        use super::bbs_fw::RowKind;
        let editor = &self.model.bbs;
        editor
            .rows()
            .into_iter()
            .map(|row| {
                let mut value = BbsRow {
                    label: row.label as i32,
                    index: row.index as i32,
                    value: row.value.unwrap_or(0) as i32,
                    available: row.value.is_some(),
                    navigation: matches!(
                        row.kind,
                        RowKind::Group(_) | RowKind::Back | RowKind::Read
                    ),
                    ..BbsRow::default()
                };
                if let RowKind::Information(id) = row.kind {
                    use alloc::format;
                    value.text = match id {
                        0 => editor
                            .view
                            .firmware
                            .map(|v| format!("{}.{}.{}", v.major, v.minor, v.patch)),
                        1 => editor
                            .view
                            .firmware
                            .map(|v| format!("{}", v.config_version)),
                        2 => editor.view.firmware.map(|v| {
                            match v.controller {
                                1 => "BBSHD",
                                2 => "BBS02",
                                3 => "TSDZ2",
                                _ => "?",
                            }
                            .into()
                        }),
                        3 => editor.view.last_event.map(|e| format!("0x{:02X}", e.code)),
                        4 => editor
                            .view
                            .last_event
                            .and_then(|e| e.value.map(|v| format!("{v}"))),
                        5 => Some(format!("{}", editor.view.event_count)),
                        _ => editor
                            .view
                            .range_value
                            .filter(|_| self.now.wrapping_sub(editor.view.range_received) < 384)
                            .and_then(|raw| {
                                use crate::motor::bbs_fw::{
                                    range::{current_hundredths, temperature_celsius},
                                    settings::{Field, Parameter},
                                    state::RangeMode,
                                };
                                let imperial = match editor
                                    .view
                                    .config
                                    .and_then(|c| c.get(Parameter::global(Field::Units)))
                                {
                                    Some(0) => Some(false),
                                    Some(1) => Some(true),
                                    _ => None,
                                };
                                match editor.range {
                                    RangeMode::Temperature => temperature_celsius(raw, imperial?)
                                        .map(|c| format!("{c} C")),
                                    RangeMode::Current => current_hundredths(raw, imperial?)
                                        .map(|n| format!("{}.{} A", n / 100, n % 100 / 10)),
                                    _ => Some(format!("{raw}")),
                                }
                            }),
                    }
                    .map_or_else(|| "".into(), Into::into);
                    value.available = !value.text.is_empty();
                }
                value
            })
            .collect()
    }
}

impl UserInterface {
    fn update_model<T: Clone + PartialEq + 'static>(model: &slint::VecModel<T>, values: Vec<T>) {
        if model.row_count() != values.len() {
            model.set_vec(values);
            return;
        }
        for (index, value) in values.into_iter().enumerate() {
            if model.row_data(index).as_ref() != Some(&value) {
                model.set_row_data(index, value);
            }
        }
    }
    pub fn update(&self, model: &UiModel, bike: &BikeStatus, device: &DeviceInfo, now: u32) {
        let p = Presenter {
            model,
            bike,
            device,
            now,
        };
        let c = &self.component;
        c.set_remote_state(model.remote_status as i32);
        c.set_remote_configured(model.remote_configured);
        c.set_remote_searching(model.remote_searching);
        c.set_pairing_active(crate::bluetooth::pairing::PairingControl::enabled(now));
        c.set_pairing_state(crate::bluetooth::state::BluetoothControl::state() as i32);
        c.set_clients_active(model.clients.open);
        c.set_update_active(model.update.open);
        c.set_update_phase(model.update.status.phase as i32);
        c.set_update_progress(
            alloc::format!(
                "{} / {} B",
                model.update.status.received,
                model.update.status.total
            )
            .into(),
        );
        c.set_update_back(model.update.back);
        c.set_update_confirm(model.update.confirm);
        c.set_update_failed(model.update.status.failed);
        c.set_clients_confirm(model.clients.confirm);
        c.set_clients_confirm_selected(model.clients.confirm_selected as i32);
        c.set_clients_failed(model.clients.failed);
        c.set_clients_selected(model.clients.selected as i32);
        if model.clients.open {
            let peer = crate::bluetooth::rpc::peer();
            let rows = model
                .clients
                .list
                .iter()
                .flat_map(|list| list.entries.iter())
                .map(|client| {
                    let a = client.address;
                    ClientRow {
                        address: alloc::format!(
                            "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                            a[5],
                            a[4],
                            a[3],
                            a[2],
                            a[1],
                            a[0]
                        )
                        .into(),
                        connected: peer == Some((client.kind, client.address)),
                    }
                })
                .collect();
            Self::update_model(&self.clients_rows, rows);
        }
        c.set_pairing_code(
            crate::bluetooth::pairing::PairingControl::passkey(now)
                .map(|code| alloc::format!("{code:06}").into())
                .unwrap_or_default(),
        );
        c.set_view(model.navigation.view.into());
        self.set_language(model.preferences.settings.language);
        self.flip_screen.set(model.preferences.settings.flip_screen);
        c.set_imperial(model.preferences.settings.imperial);
        c.set_theme(model.preferences.settings.theme as i32);
        c.set_status_error(model.save_error);
        c.set_status_code(if model.navigation.view == View::Dashboard {
            StatusCode::None
        } else if model.save_error {
            StatusCode::SaveError
        } else if model.navigation.editing {
            StatusCode::Edit
        } else if model.navigation.view == View::Menu {
            match p.motor_page_status() {
                StatusCode::None => StatusCode::PagePosition,
                code => code,
            }
        } else {
            StatusCode::None
        });
        match model.navigation.view {
            View::StockSettings => {
                use super::bafang_uart::Kind;
                use crate::motor::bafang_uart::settings::State;
                let editor = &model.stock;
                let rows = editor.rows().into_iter().map(|row| StockRow {
                    label: row.label as i32, index: row.index as i32,
                    value: row.value.unwrap_or(0), available: row.value.is_some(),
                    navigation: matches!(row.kind, Kind::Page(_) | Kind::Back | Kind::Reload),
                    text: if row.label == 402 {
                        editor.draft.filter(|b| b.group == crate::motor::bafang_uart::settings::Group::Identification)
                            .and_then(|b| core::str::from_utf8(b.bytes()).ok().map(slint::SharedString::from)).unwrap_or_default()
                    } else if row.label == 404 {
                        editor.view.general.and_then(|block| {
                            let manufacturer = core::str::from_utf8(&block.bytes()[..4]).ok()?;
                            let model = core::str::from_utf8(&block.bytes()[4..8]).ok()?;
                            Some(slint::SharedString::from(alloc::format!("{manufacturer} {model}")))
                        }).unwrap_or_default()
                    } else { slint::SharedString::default() },
                }).collect();
                Self::update_model(&self.stock_rows, rows);
                c.set_stock_selected(editor.selected as i32);
                c.set_stock_page(editor.page as i32);
                c.set_stock_editing(editor.editing);
                c.set_stock_result(match editor.view.state {
                    State::Idle => StatusCode::ReadFirst,
                    State::Queued => StatusCode::Queued,
                    State::Reading => StatusCode::Reading,
                    State::Writing => StatusCode::Writing,
                    State::Verifying => StatusCode::Verifying,
                    State::Ready => StatusCode::Loaded,
                    State::Verified => StatusCode::Verified,
                    State::Timeout => StatusCode::Timeout,
                    State::Invalid => StatusCode::Invalid,
                    State::Mismatch => StatusCode::Mismatch,
                });
            }
            View::BbsSettings => {
                Self::update_model(&self.bbs_rows, p.bbs_rows());
                c.set_bbs_selected(model.bbs.selected as i32);
                c.set_bbs_group(model.bbs.group as i32);
                c.set_bbs_level(model.bbs.level as i32);
                c.set_bbs_bank(model.bbs.bank as i32);
                c.set_bbs_editing(model.bbs.editing);
                c.set_bbs_restart(model.bbs.view.restart_required);
                c.set_bbs_unsupported(
                    model.bbs.view.state == crate::motor::bbs_fw::state::State::Unsupported,
                );
                c.set_bbs_result(p.bbs_status());
            }
            View::Dashboard => p.dashboard().apply(c),
            View::Ride => Self::update_model(&self.statistics, p.ride_rows()),
            View::Menu => {
                c.set_menu_page(model.navigation.page.into());
                c.invoke_select_menu_item(model.navigation.selected as i32);
                Self::update_model(&self.menu_items, p.menu_entries());
            }
            View::Information => {
                if model.navigation.info_page == Some(Item::BatteryInfo) {
                    Self::update_model(&self.battery_rows, p.battery_rows());
                    c.set_battery_pages(bike.battery_info.page_count() as i32);
                    c.set_battery_page(model.navigation.battery_page as i32);
                }
                c.set_information_item(
                    model
                        .navigation
                        .info_page
                        .unwrap_or(Item::BatteryInfo)
                        .into(),
                );
                c.set_information_data(p.information());
            }
            View::Diagnostics => {
                c.set_menu_page(model.navigation.page.into());
                if model.navigation.page == Page::Bluetooth {
                    c.set_bt_diagnostics(bluetooth_diagnostics());
                } else {
                    c.set_diagnostics_data(p.diagnostics());
                }
            }
        }
    }
}
