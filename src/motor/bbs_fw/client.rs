//! One owner for bbs-fw riding commands, configuration transactions and events.
use super::{
    codec::{Command, Query, Received, Reply},
    range::{Context as RangeContext, RangeTelemetry, temperature_available},
    settings::{Configuration, Field, Parameter},
    state::{Operation, RangeMode, State, View},
    transport::{Outcome, Transport},
};
use crate::{
    motor::{
        bafang_can::{
            settings::{BlockId, ParameterBlock},
            transfer::RequestResult,
        },
        battery_info::{BatteryCapabilities, BatteryMeasurements, Sample},
        client::MotorBackend,
        status::{BasicStatus, BikeStatus},
        tongsheng::codec::TravelIntegrator,
        uart_support::{LinkState, circumference},
    },
    preferences::Settings,
    soc::{DebugUart, bridge_uart::BridgeUart},
};

const POLLS: [Query; 7] = [
    Query::Speed,
    Query::Error,
    Query::Current,
    Query::Voltage,
    Query::Charge,
    Query::Moving,
    Query::Range,
];
const PERIODS: [u32; 7] = [26, 64, 64, 128, 128, 128, 128];
pub struct BbsFwClient {
    uart: BridgeUart,
    transport: Transport,
    status: BikeStatus,
    view: View,
    link: LinkState,
    travel: TravelIntegrator,
    wheel: u16,
    walk: bool,
    range_mode: RangeMode,
    range_telemetry: RangeTelemetry,
    range_request: Option<RangeContext>,
    range_lights: bool,
    range_config_trusted: bool,
    assist_dirty: bool,
    startup_pending: bool,
    startup_assist: Option<u8>,
    native_assist: u8,
    lights_dirty: bool,
    mode_dirty: bool,
    sport: bool,
    controls_due: u32,
    need_version: bool,
    need_log_off: bool,
    need_config: bool,
    read_after: u32,
    operation: Option<Command>,
    expected: Option<Configuration>,
    save_ack: Option<bool>,
    refresh: [u32; 7],
    poll_cursor: usize,
    stop_sent: Option<u32>,
    now: u32,
    started: u32,
    current_tick: Option<u32>,
    voltage_tick: Option<u32>,
    last_range_tick: u32,
}
impl BbsFwClient {
    pub fn start(now: u32, settings: &Settings) -> Self {
        let mut status = BikeStatus {
            active: true,
            levels: settings.levels,
            basic_state: BasicStatus::Reading,
            ..BikeStatus::default()
        };
        status.telemetry.battery = 255;
        status.battery_info.capabilities = BatteryCapabilities {
            measurements: true,
            cells: false,
            versions: false,
        };
        status.battery_info.measurement_fields = Some(
            crate::motor::battery_info::MeasurementFields::VOLTAGE
                | crate::motor::battery_info::MeasurementFields::CHARGE
                | crate::motor::battery_info::MeasurementFields::CURRENT,
        );
        DebugUart::log("[BBS] START; native UART3 1200; dedicated backend\n");
        DebugUart::log("[BBS] STARTUP_SYNC; waiting for configured assist\n");
        Self {
            uart: BridgeUart::initialize_bafang(),
            transport: Transport::default(),
            status,
            view: View {
                state: State::Reading,
                ..View::default()
            },
            link: LinkState::new(now),
            travel: TravelIntegrator::default(),
            wheel: settings.uart_wheel_x10,
            walk: false,
            range_mode: settings.bbs_range_mode,
            range_telemetry: RangeTelemetry::new(settings.bbs_range_mode),
            range_request: None,
            range_lights: false,
            range_config_trusted: false,
            assist_dirty: true,
            startup_pending: true,
            startup_assist: None,
            native_assist: 0,
            lights_dirty: true,
            mode_dirty: true,
            sport: settings.power_mode != 0,
            controls_due: now.wrapping_add(128),
            need_version: true,
            need_log_off: true,
            need_config: true,
            read_after: now.wrapping_add(128),
            operation: None,
            expected: None,
            save_ack: None,
            refresh: [now; 7],
            poll_cursor: 0,
            stop_sent: None,
            now,
            started: now,
            current_tick: None,
            voltage_tick: None,
            last_range_tick: now,
        }
    }
    pub fn view(&self) -> &View {
        &self.view
    }
    fn invalidate_range_config(&mut self, now: u32) {
        self.range_config_trusted = false;
        self.range_telemetry.set_mode(self.range_mode);
        self.range_request = None;
        self.view.range_value = None;
        self.publish_range_telemetry(now);
        self.publish_electric(now);
        self.publish_battery(now);
    }
    pub fn set_range_mode(&mut self, mode: RangeMode) {
        if self.range_mode == mode {
            return;
        }
        self.range_mode = mode;
        self.range_telemetry.set_mode(mode);
        self.range_request = None;
        self.view.range_value = None;
        self.refresh[6] = self.now;
        self.publish_range_telemetry(self.now);
        self.publish_electric(self.now);
        self.publish_battery(self.now);
    }
    pub fn request(&mut self, operation: Operation, now: u32) -> RequestResult {
        if self.status.stop_requested {
            return RequestResult::Offline;
        }
        if self.operation.is_some()
            || matches!(
                self.view.state,
                State::Writing | State::Verifying | State::Queued
            )
        {
            return RequestResult::Busy;
        }
        let command = match operation {
            Operation::Read => {
                self.need_config = true;
                self.read_after = now;
                self.view.state = State::Reading;
                return RequestResult::Accepted;
            }
            Operation::Write { config, revision } => {
                let Some(firmware) = self.view.firmware else {
                    return RequestResult::Busy;
                };
                if self.view.config.is_none()
                    || config.version != firmware.config_version
                    || !config.valid(firmware.controller)
                {
                    return RequestResult::Invalid;
                }
                self.expected = Some(config);
                self.save_ack = None;
                self.view.revision = revision;
                Command::WriteConfig(config)
            }
            Operation::Reset => {
                self.expected = None;
                self.save_ack = None;
                Command::ResetConfig
            }
            Operation::Calibrate(value) if (100..=10000).contains(&value) => {
                Command::Calibrate(value)
            }
            Operation::Calibrate(_) => return RequestResult::Invalid,
            Operation::Log(enabled) => Command::Log(enabled),
        };
        if matches!(command, Command::WriteConfig(_) | Command::ResetConfig) {
            // The motor can apply changes before its ACK, even if readback fails.
            self.invalidate_range_config(now);
        }
        self.operation = Some(command);
        self.view.state = State::Queued;
        RequestResult::Accepted
    }
    fn begin(&mut self, command: Command, now: u32) -> bool {
        if !self.transport.start(command, now) {
            return false;
        }
        if matches!(command, Command::WriteConfig(_) | Command::ResetConfig) {
            // An earlier queued read may have completed since request admission.
            self.invalidate_range_config(now);
        }
        if command == Command::Read(Query::Range) {
            let temperature_available =
                self.view
                    .config
                    .zip(self.view.firmware)
                    .is_some_and(|(config, firmware)| {
                        temperature_available(config, firmware.controller)
                    });
            if !self.range_config_trusted
                || (self.range_mode == RangeMode::Temperature && !temperature_available)
            {
                self.range_request = None;
                self.status.tx = self.status.tx.wrapping_add(1);
                return true;
            }
            let imperial = match self
                .view
                .config
                .and_then(|c| c.get(Parameter::global(Field::Units)))
            {
                Some(0) => Some(false),
                Some(1) => Some(true),
                _ => None,
            };
            self.range_request = Some(RangeContext {
                mode: self.range_mode,
                imperial,
                // A lights command can select Sport instead of changing the
                // motor's lights_state. Only trust Range as actual current when
                // the loaded configuration makes that command unambiguous.
                lights: self.range_lights
                    && self.view.config.is_some_and(|c| {
                        c.get(Parameter::global(Field::LightsMode)) == Some(0)
                            && matches!(
                                c.get(Parameter::global(Field::ModeSelection)),
                                Some(0 | 1 | 13)
                            )
                    }),
            });
        }
        self.status.tx = self.status.tx.wrapping_add(1);
        true
    }
    fn on_reply(&mut self, reply: Reply, now: u32) {
        self.status.rx = self.status.rx.wrapping_add(1);
        self.status.motor_rx = self.status.motor_rx.wrapping_add(1);
        self.status.last_rx = now;
        self.status.last_motor_rx = now;
        self.link.activity(now, &mut self.status.telemetry);
        match reply {
            Reply::Firmware(firmware) => {
                self.need_version = false;
                self.view.firmware = Some(firmware);
                if Configuration::wire_size(firmware.config_version).is_none() {
                    self.need_config = false;
                    self.view.state = State::Unsupported;
                }
                DebugUart::hex("[BBS] CONFIG_VERSION", firmware.config_version as u32);
            }
            Reply::LogEnabled(enabled) => {
                self.need_log_off = false;
                self.view.log_enabled = Some(enabled);
                if !self.need_config && self.view.state == State::Writing {
                    self.view.state = State::Ready;
                }
            }
            Reply::Configuration(config) => {
                // The schema must agree with the controller's own version reply.
                if self
                    .view
                    .firmware
                    .is_some_and(|v| v.config_version != config.version)
                {
                    self.view.state = State::Unsupported;
                    self.need_config = false;
                    return;
                }
                if !self.range_config_trusted
                    || self.view.config.is_some_and(|old| {
                        [
                            Field::Units,
                            Field::LightsMode,
                            Field::ModeSelection,
                            Field::TemperatureSensors,
                        ]
                        .into_iter()
                        .any(|field| {
                            old.get(Parameter::global(field))
                                != config.get(Parameter::global(field))
                        })
                    })
                {
                    self.range_telemetry.set_mode(self.range_mode);
                    self.range_request = None;
                    self.view.range_value = None;
                    self.refresh[6] = now;
                }
                if self.startup_pending {
                    if let Some(level @ 0..=9) = config.get(Parameter::global(Field::StartupLevel))
                    {
                        self.native_assist = level as u8;
                        // Nonzero motor assist must never be presented as off.
                        // Keep the exact native level until a rider selects a step.
                        let display = (u8::from(level != 0)..=self.status.levels)
                            .min_by_key(|&step| {
                                native_level(self.status.levels, step).abs_diff(level as u8)
                            })
                            .unwrap_or(0);
                        self.status.assist = display;
                        self.startup_assist = Some(display);
                        self.startup_pending = false;
                        DebugUart::hex("[BBS] STARTUP_NATIVE_ASSIST", level as u32);
                    }
                }
                self.view.config = Some(config);
                self.range_config_trusted = true;
                self.need_config = false;
                if let Some(expected) = self.expected.take() {
                    self.view.state = if config != expected {
                        State::Mismatch
                    } else if self.save_ack == Some(true) {
                        self.view.verified_revision = self.view.revision;
                        State::Verified
                    } else if self.save_ack == Some(false) {
                        State::Rejected
                    } else {
                        State::Unconfirmed
                    };
                    DebugUart::log("[BBS] CONFIG_READBACK_COMPLETE\n");
                } else {
                    self.view.state = State::Ready;
                }
                let get = |field| config.get(Parameter::global(field));
                if let (Some(wheel), Some(limit)) = (get(Field::Wheel), get(Field::MaxSpeed)) {
                    if (100..=400).contains(&wheel) && limit <= 180 {
                        self.wheel = wheel;
                        let t = &mut self.status.telemetry;
                        t.wheel = wheel;
                        t.circumference = circumference(wheel);
                        t.limit = limit * 100;
                        t.valid |= 4;
                        t.limit_tick = now;
                        self.status.basic_state = BasicStatus::Loaded;
                    }
                }
            }
            Reply::Saved(success) => {
                self.save_ack = Some(success);
                self.need_config = true;
                self.read_after = now;
                self.view.state = State::Verifying;
                self.view.restart_required = true;
                DebugUart::hex("[BBS] CONFIG_SAVE_ACK", success as u32);
            }
            Reply::Reset(success) => {
                if success {
                    self.need_config = true;
                    self.read_after = now;
                    self.view.state = State::Reading;
                    self.view.restart_required = true;
                    self.view.reset_serial = self.view.reset_serial.wrapping_add(1);
                } else {
                    self.view.state = State::Rejected;
                }
            }
            Reply::Calibrated(value) => {
                self.view.calibration = Some(value);
                self.view.state = State::Verified;
                self.refresh[3] = now;
                DebugUart::hex("[BBS] VOLTAGE_CALIBRATED_X100", value as u32);
            }
            Reply::Error(raw) => {
                // This firmware emits its Bafang status codes directly; 1 and 3
                // mean normal/braking, not historical errors.
                self.link.motor_error(
                    &mut self.status.telemetry,
                    if matches!(raw, 1 | 3) { 0 } else { raw },
                );
            }
            Reply::Current(current) => {
                self.range_telemetry.record_current(current, now);
            }
            Reply::Voltage(decivolts) => {
                self.status.telemetry.voltage = decivolts.saturating_mul(10);
                self.voltage_tick = Some(now);
                self.status.mcu_voltage_mv = decivolts as u32 * 100;
                self.status.mcu_voltage_tick = now;
                self.status.mcu_voltage_valid = true;
            }
            Reply::Charge(percent) => {
                let t = &mut self.status.telemetry;
                t.battery = percent;
                t.battery_tick = Some(now);
            }
            Reply::Speed(rpm) => {
                let substituted = self.walk
                    && self
                        .view
                        .config
                        .and_then(|c| c.get(Parameter::global(Field::WalkData)))
                        .is_none_or(|mode| mode != 0);
                let t = &mut self.status.telemetry;
                if substituted {
                    t.speed_tick = Some(now.wrapping_sub(384));
                    self.travel = TravelIntegrator::default();
                } else {
                    let speed = (self.wheel as f32 * 7.979645 * rpm as f32 * 0.006) as u16;
                    t.speed = speed;
                    t.speed_tick = Some(now);
                    t.ride_tick = now;
                    t.valid |= 1 | 8;
                    let metres = self.travel.observe(speed, now);
                    t.trip_m = t.trip_m.saturating_add(metres);
                    t.travel_m = t.travel_m.saturating_add(metres);
                }
            }
            Reply::Range(value) => {
                if let Some(context) = self.range_request.take() {
                    self.range_telemetry.record_range(context, value, now);
                    self.view.range_value = Some(value);
                    self.view.range_received = now;
                    self.last_range_tick = now;
                }
            }
            Reply::Moving(_) => {}
        }
        self.publish_range_telemetry(now);
        self.publish_electric(now);
        self.publish_battery(now);
    }
    fn publish_range_telemetry(&mut self, now: u32) {
        let telemetry = &mut self.status.telemetry;
        telemetry.controller_temperature_tick = None;
        if let Some((celsius, received)) = self.range_telemetry.controller_temperature(now) {
            telemetry.controller_c = celsius;
            telemetry.controller_temperature_tick = Some(received);
        }
        self.current_tick =
            self.range_telemetry
                .current(now, self.status.lights)
                .map(|(current, received)| {
                    telemetry.current = current;
                    received
                });
    }
    fn publish_electric(&mut self, now: u32) {
        self.status.telemetry.valid &= !2;
        if let (Some(current), Some(voltage)) = (self.current_tick, self.voltage_tick) {
            if now.wrapping_sub(current) < 384 && now.wrapping_sub(voltage) < 384 {
                let t = &mut self.status.telemetry;
                t.valid |= 2;
                // A voltage-only reply must not keep an old current alive.
                t.electric_tick = if now.wrapping_sub(current) > now.wrapping_sub(voltage) {
                    current
                } else {
                    voltage
                };
            }
        }
    }
    fn publish_battery(&mut self, now: u32) {
        let t = &self.status.telemetry;
        self.status.battery_info.measurements = Some(Sample {
            received: now,
            value: BatteryMeasurements {
                voltage_uv: self
                    .voltage_tick
                    .filter(|tick| now.wrapping_sub(*tick) < 384)
                    .map(|_| t.voltage as u32 * 10000),
                current_ma: self
                    .current_tick
                    .filter(|tick| now.wrapping_sub(*tick) < 384)
                    .map(|_| t.current as i32 * 10),
                relative_percent: t
                    .battery_fresh(now)
                    .then_some(t.battery)
                    .filter(|v| *v <= 100),
                ..BatteryMeasurements::default()
            },
        });
    }
    fn outcome(&mut self, outcome: Outcome, now: u32) {
        match outcome {
            Outcome::Received(Received::Reply(reply)) => self.on_reply(reply, now),
            Outcome::Received(Received::Event(event)) => {
                self.view.last_event = Some(event);
                self.view.event_count = self.view.event_count.wrapping_add(1);
                // Event frames are not motor measurements or button packets.
                if self.view.event_count <= 8 {
                    DebugUart::hex("[BBS] EVENT", event.code as u32);
                }
            }
            Outcome::Received(Received::Invalid) => {
                self.status.malformed = self.status.malformed.wrapping_add(1)
            }
            Outcome::Sent(Command::Lights(enabled)) => {
                self.range_lights = enabled;
                if !enabled && self.status.stop_requested {
                    self.stop_sent = Some(now);
                }
            }
            Outcome::Sent(_) => {}
            Outcome::Timeout(command) => {
                DebugUart::log("[BBS] TRANSACTION_TIMEOUT\n");
                match command {
                    Command::Read(Query::Version) => {
                        self.need_version = true;
                        self.read_after = now.wrapping_add(5 * 128);
                        self.view.state = State::Timeout;
                    }
                    Command::Read(Query::Config) => {
                        self.need_config = false;
                        self.view.state = State::Timeout;
                        self.status.basic_state = BasicStatus::Timeout;
                    }
                    Command::WriteConfig(_) => {
                        self.need_config = true;
                        self.read_after = now;
                        self.view.state = State::Verifying;
                        self.view.restart_required = true;
                    }
                    Command::ResetConfig | Command::Calibrate(_) | Command::Log(_) => {
                        self.need_log_off = false;
                        self.view.state = State::Timeout;
                    }
                    _ => {}
                }
            }
        }
    }
}
impl MotorBackend for BbsFwClient {
    fn take_startup_assist(&mut self) -> Option<u8> {
        self.startup_assist.take()
    }
    fn select_assist(&mut self) {
        self.startup_pending = false;
        self.startup_assist = None;
        self.native_assist = native_level(self.status.levels, self.status.assist);
        self.assist_dirty = true;
    }
    fn bbs_view(&self) -> Option<&View> {
        Some(&self.view)
    }
    fn bbs_request(&mut self, operation: Operation, now: u32) -> RequestResult {
        self.request(operation, now)
    }
    fn bbs_range_mode(&mut self, mode: RangeMode) {
        self.set_range_mode(mode);
    }
    fn status(&self) -> &BikeStatus {
        &self.status
    }
    fn controls(&mut self, levels: u8, assist: u8, lights: bool, power_mode: u8) {
        if self.status.stop_requested {
            return;
        }
        let levels = if matches!(levels, 3 | 5 | 9) {
            levels
        } else {
            5
        };
        let changed = self.status.levels != levels || self.status.assist != assist.min(levels);
        if changed {
            self.startup_pending = false;
            self.startup_assist = None;
            self.native_assist = native_level(levels, assist.min(levels));
        }
        self.assist_dirty |= changed;
        self.lights_dirty |= self.status.lights != lights;
        self.mode_dirty |= self.sport != (power_mode != 0);
        self.status.levels = levels;
        self.status.assist = assist.min(levels);
        self.status.lights = lights;
        self.sport = power_mode != 0;
    }
    fn walk(&mut self, enabled: bool) {
        if !self.status.stop_requested && self.walk != enabled {
            self.walk = enabled;
            self.startup_pending = false;
            self.startup_assist = None;
            self.assist_dirty = true;
        }
    }
    fn stop(&mut self) {
        self.startup_pending = false;
        self.startup_assist = None;
        self.native_assist = 0;
        self.status.stop_requested = true;
        self.status.assist = 0;
        self.status.lights = false;
        self.walk = false;
        self.transport.cancel(self.now);
        self.operation = None;
        self.assist_dirty = true;
        self.lights_dirty = true;
    }
    fn force_stop(&mut self) {
        self.uart.stop();
        self.status.active = false;
        self.status.stopped = true;
    }
    fn clear_trip(&mut self) {
        self.status.telemetry.reset_trip();
    }
    fn restore_trip(&mut self, metres: u32) {
        self.status.telemetry.trip_m = metres;
    }
    fn busy(&self) -> bool {
        matches!(
            self.view.state,
            State::Queued | State::Writing | State::Verifying
        )
    }
    fn read_basic(&mut self, now: u32) -> RequestResult {
        self.request(Operation::Read, now)
    }
    fn apply_basic(&mut self, values: [u16; 3], now: u32) -> RequestResult {
        let Some(mut config) = self.view.config else {
            return RequestResult::Busy;
        };
        let controller = self.view.firmware.map_or(0, |f| f.controller);
        if !config.set(Parameter::global(Field::Wheel), values[1], controller)
            || !config.set(
                Parameter::global(Field::MaxSpeed),
                values[0] / 100,
                controller,
            )
        {
            return RequestResult::Invalid;
        }
        self.request(
            Operation::Write {
                config,
                revision: self.view.revision.wrapping_add(1),
            },
            now,
        )
    }
    fn read_block(&mut self, _: BlockId, _: u32) -> RequestResult {
        RequestResult::Invalid
    }
    fn apply_block(&mut self, _: BlockId, _: ParameterBlock, _: u32, _: u32) -> RequestResult {
        RequestResult::Invalid
    }
    fn service(&mut self, now: u32, _: &mut dyn FnMut(u8)) {
        if self.status.stopped {
            return;
        }
        self.now = now;
        for _ in 0..512 {
            let Some(byte) = self.uart.receive() else {
                break;
            };
            if let Some(outcome) = self.transport.receive(byte, now) {
                self.outcome(outcome, now);
            }
        }
        self.status.uart_errors = self.uart.errors();
        self.publish_range_telemetry(now);
        self.publish_electric(now);
        self.publish_battery(now);
        if let Some(outcome) = self.transport.service(&mut self.uart, now) {
            self.outcome(outcome, now);
        }
        if self.status.stop_requested {
            if self
                .stop_sent
                .is_some_and(|tick| now.wrapping_sub(tick) >= 16)
            {
                self.force_stop();
                return;
            }
        } else {
            self.link.service(now, &mut self.status.telemetry);
        }
        if self.transport.busy() || self.stop_sent.is_some() {
            return;
        }
        if !self.status.stop_requested && now.wrapping_sub(self.controls_due) as i32 >= 0 {
            self.assist_dirty = true;
            self.controls_due = now.wrapping_add(128);
        }
        if self.assist_dirty && !self.startup_pending {
            if self.begin(
                Command::Assist {
                    levels: 9,
                    level: self.native_assist,
                    walk: self.walk,
                },
                now,
            ) {
                self.assist_dirty = false;
            }
        } else if self.lights_dirty {
            if self.begin(Command::Lights(self.status.lights), now) {
                self.lights_dirty = false;
            }
        } else if !self.status.stop_requested {
            if self.mode_dirty {
                if self.begin(Command::Mode(self.sport), now) {
                    self.mode_dirty = false;
                }
                return;
            }
            if let Some(command) = self.operation {
                if self.begin(command, now) {
                    self.operation = None;
                    self.view.state = State::Writing;
                }
                return;
            }
            if self.need_version && now.wrapping_sub(self.read_after) as i32 >= 0 {
                self.begin(Command::Read(Query::Version), now);
                return;
            }
            if self.view.firmware.is_some() && self.need_log_off {
                self.begin(Command::Log(false), now);
                return;
            }
            if self.need_config
                && self.view.firmware.is_some()
                && now.wrapping_sub(self.read_after) as i32 >= 0
                && now.wrapping_sub(self.started) >= 128
            {
                self.begin(Command::Read(Query::Config), now);
                return;
            }
            for _ in 0..POLLS.len() {
                let index = self.poll_cursor;
                self.poll_cursor = (self.poll_cursor + 1) % POLLS.len();
                if index == 6 && matches!(self.range_mode, RangeMode::Unknown | RangeMode::Disabled)
                {
                    continue;
                }
                if now.wrapping_sub(self.refresh[index]) as i32 >= 0 {
                    if self.begin(Command::Read(POLLS[index]), now) {
                        self.refresh[index] = now.wrapping_add(PERIODS[index]);
                    }
                    break;
                }
            }
        }
    }
}

/// Display steps map to the controller's fixed native 0..9 levels.
fn native_level(levels: u8, step: u8) -> u8 {
    let table: &[u8] = match levels {
        3 => &[0, 3, 5, 9],
        9 => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
        _ => &[0, 2, 4, 6, 8, 9],
    };
    table[(step as usize).min(table.len() - 1)]
}
