//! Serialized native Bafang UART owner. No MCU update or raw service mode.
mod battery;
pub mod codec;
mod poll;
pub mod records;
pub mod settings;
pub mod transaction;
use super::tongsheng::codec::TravelIntegrator;
use super::uart_support::{LinkState, circumference};
use super::{
    bafang_can::{
        settings::{BlockId, ParameterBlock},
        transfer::RequestResult,
    },
    client::MotorBackend,
    status::{BasicStatus, BikeStatus},
};
use crate::{
    preferences::Settings,
    soc::{DebugUart, battery_voltage::BatteryVoltage, bridge_uart::BridgeUart},
};
use codec::{ByteSetting, Pending, Query, Reply, SpeedDecoder};
use poll::{PollCommand, Poller, RequestQueue};
use records::OriginalResponses;

pub struct BafangUartClient {
    configuration: transaction::Session,
    battery_monitor: battery::Monitor,
    uart: BridgeUart,
    voltage: BatteryVoltage,
    status: BikeStatus,
    wheel: u16,
    limit: u8,
    walk: bool,
    assist_dirty: bool,
    lights_dirty: bool,
    limit_dirty: bool,
    pending: Option<Pending>,
    poller: Poller,
    queued: RequestQueue,
    responses: OriginalResponses,
    speed: SpeedDecoder,
    link: LinkState,
    next_tx: u32,
    stop_sent: Option<u32>,
    reported: u8,
    travel: TravelIntegrator,
}
impl BafangUartClient {
    pub fn start(now: u32, settings: &Settings) -> Self {
        DebugUart::log("[BF_UART] START; original V32 UART3 1200; serialized replies\n");
        let mut status = BikeStatus {
            active: true,
            levels: settings.levels,
            basic_state: BasicStatus::Loaded,
            ..BikeStatus::default()
        };
        status.telemetry.wheel = settings.uart_wheel_x10;
        status.telemetry.limit = settings.uart_speed_limit as u16 * 100;
        status.telemetry.circumference = circumference(settings.uart_wheel_x10);
        status.telemetry.valid = 4;
        status.telemetry.battery = 255;
        status.battery_info.capabilities = super::battery_info::BatteryCapabilities {
            measurements: true,
            cells: true,
            versions: true,
        };
        Self {
            configuration: transaction::Session::default(),
            battery_monitor: battery::Monitor::default(),
            uart: BridgeUart::initialize_bafang(),
            voltage: BatteryVoltage::initialize(now),
            status,
            wheel: settings.uart_wheel_x10,
            limit: settings.uart_speed_limit,
            walk: false,
            assist_dirty: true,
            lights_dirty: true,
            limit_dirty: true,
            pending: None,
            poller: Poller::new(now),
            queued: RequestQueue::default(),
            responses: OriginalResponses::default(),
            speed: SpeedDecoder::default(),
            link: LinkState::new(now),
            next_tx: now,
            stop_sent: None,
            reported: 0,
            travel: TravelIntegrator::default(),
        }
    }
    /// Queue an original response descriptor; duplicate requests are coalesced.
    pub fn request(&mut self, query: Query) -> RequestResult {
        if self.status.stop_requested || !query.supported_by_stock() {
            return RequestResult::Invalid;
        }
        self.queued.push(query);
        RequestResult::Accepted
    }
    pub fn responses(&self) -> &OriginalResponses {
        &self.responses
    }
    /// Original byte setters retain their opaque names until field semantics are proven.
    pub fn write_byte(&mut self, setting: ByteSetting, value: u8, now: u32) -> RequestResult {
        if self.status.stop_requested || setting != ByteSetting::Value1c {
            return RequestResult::Invalid;
        }
        if self.configuration.busy()
            || self.pending.is_some()
            || (now.wrapping_sub(self.next_tx) as i32) < 0
        {
            return RequestResult::Busy;
        }
        let (packet, length) = setting.encode(value);
        if !self.uart.send(&packet[..length]) {
            return RequestResult::Busy;
        }
        self.status.tx = self.status.tx.wrapping_add(1);
        self.next_tx = now.wrapping_add(13);
        RequestResult::Accepted
    }
    fn receive(&mut self, reply: Reply, distance_speed: Option<u16>, now: u32) {
        if let Reply::Block(query, block) = reply {
            battery::accept(&mut self.status.battery_info, query, block, now);
        }
        let sample = match reply {
            Reply::Speed(value) => Some((1, "[BF_UART] FIRST_SPEED_X100", value as u32)),
            Reply::Current(value) => Some((2, "[BF_UART] FIRST_CURRENT_X100", value as u32)),
            Reply::Battery(value) => Some((4, "[BF_UART] FIRST_BATTERY_PERCENT", value as u32)),
            _ => None,
        };
        if let Some((flag, label, value)) = sample {
            if self.reported & flag == 0 {
                DebugUart::hex(label, value);
                self.reported |= flag;
            }
        }
        self.status.rx = self.status.rx.wrapping_add(1);
        self.status.motor_rx = self.status.motor_rx.wrapping_add(1);
        self.status.last_rx = now;
        self.status.last_motor_rx = now;
        let t = &mut self.status.telemetry;
        match reply {
            Reply::Speed(speed) => {
                t.speed = self.speed.update(speed);
                let metres = self.travel.observe(distance_speed.unwrap_or(speed), now);
                t.trip_m = t.trip_m.saturating_add(metres);
                t.travel_m = t.travel_m.saturating_add(metres);
                t.valid |= 1 | 8;
                t.ride_tick = now;
                t.speed_tick = Some(now);
            }
            Reply::Current(current) => {
                t.current = current;
                // V32 computes watts from motor current and board ADC voltage.
                // Only publish an electrical sample when both are available.
                if self.status.mcu_voltage_valid
                    && now.wrapping_sub(self.status.mcu_voltage_tick) < 384
                {
                    t.voltage = (self.status.mcu_voltage_mv / 10).min(u16::MAX as u32) as u16;
                    t.electric_tick = now;
                    t.valid |= 2;
                }
            }
            Reply::Battery(percent) => {
                t.battery = percent;
                t.battery_tick = Some(now);
            }
            Reply::Error(error) => self.link.motor_error(t, error),
            // Preserve complete validated original records without guessing units.
            Reply::Word(..)
            | Reply::State(..)
            | Reply::Assist { .. }
            | Reply::SettingsAck(_)
            | Reply::Block(..) => {}
        }
    }
}
impl MotorBackend for BafangUartClient {
    fn stock_view(&self) -> Option<&settings::View> {
        Some(&self.configuration.view)
    }
    fn stock_request(&mut self, operation: settings::Operation, _now: u32) -> RequestResult {
        if self.status.stop_requested {
            return RequestResult::Offline;
        }
        let result = self.configuration.request(operation);
        if result == RequestResult::Accepted {
            match operation {
                settings::Operation::Read(group) => {
                    DebugUart::hex("[BF_UART] CONFIG_READ", group as u32)
                }
                settings::Operation::Write { block, .. } => {
                    DebugUart::hex("[BF_UART] CONFIG_WRITE", block.group as u32)
                }
                settings::Operation::Calibrate(action) => {
                    DebugUart::hex("[BF_UART] CALIBRATION", action as u32)
                }
            }
        }
        result
    }
    fn battery_monitor(&mut self, active: bool, now: u32) {
        if self.status.stop_requested {
            return;
        }
        let queue = &mut self.queued;
        self.battery_monitor
            .service(active, now, |query| queue.push(query));
    }
    fn status(&self) -> &BikeStatus {
        &self.status
    }
    fn controls(&mut self, levels: u8, assist: u8, lights: bool, _power_mode: u8) {
        if self.status.stop_requested {
            return;
        }
        let levels = if matches!(levels, 3 | 5 | 9) {
            levels
        } else {
            5
        };
        let assist = assist.min(levels);
        self.assist_dirty |= self.status.levels != levels || self.status.assist != assist;
        self.lights_dirty |= self.status.lights != lights;
        self.status.levels = levels;
        self.status.assist = assist;
        self.status.lights = lights;
    }
    fn walk(&mut self, enabled: bool) {
        if !self.status.stop_requested && self.walk != enabled {
            self.walk = enabled;
            self.assist_dirty = true;
        }
    }
    fn stop(&mut self) {
        self.status.stop_requested = true;
        self.status.assist = 0;
        self.status.lights = false;
        self.walk = false;
        self.assist_dirty = true;
        self.lights_dirty = true;
        self.pending = None;
        // Finish a partially transmitted programming frame before sending stop;
        // otherwise the motor would consume stop bytes as configuration data.
        if !self.configuration.transmitting() {
            self.configuration.cancel();
        }
        self.next_tx = 0;
    }
    fn force_stop(&mut self) {
        self.uart.stop();
        self.voltage.stop();
        self.status.stopped = true;
        self.status.active = false;
    }
    fn clear_trip(&mut self) {
        self.status.telemetry.reset_trip();
    }
    fn restore_trip(&mut self, metres: u32) {
        self.status.telemetry.trip_m = metres;
    }
    fn busy(&self) -> bool {
        self.configuration.busy()
    }
    fn read_basic(&mut self, now: u32) -> RequestResult {
        self.poller = Poller::new(now);
        self.status.basic_state = BasicStatus::Loaded;
        RequestResult::Accepted
    }
    fn apply_basic(&mut self, values: [u16; 3], _now: u32) -> RequestResult {
        if !(1000..=9900).contains(&values[0]) || !(50..=350).contains(&values[1]) {
            return RequestResult::Invalid;
        }
        self.wheel = values[1];
        self.limit = (values[0] / 100) as u8;
        self.status.telemetry.wheel = self.wheel;
        self.status.telemetry.limit = values[0];
        self.status.telemetry.circumference = circumference(self.wheel);
        self.status.requested_basic = values;
        self.status.basic_state = BasicStatus::Queued;
        self.limit_dirty = true;
        RequestResult::Accepted
    }
    fn read_block(&mut self, _id: BlockId, _now: u32) -> RequestResult {
        RequestResult::Invalid
    }
    fn apply_block(
        &mut self,
        _id: BlockId,
        _block: ParameterBlock,
        _revision: u32,
        _now: u32,
    ) -> RequestResult {
        RequestResult::Invalid
    }
    fn service(&mut self, now: u32, _key: &mut dyn FnMut(u8)) {
        if self.status.stopped {
            return;
        }
        let previous_config_state = self.configuration.view.state;
        self.voltage.service(now);
        if let Some(volts) = self.voltage.voltage(now) {
            // Voltage is local ADC data, not a fabricated motor-current sample.
            self.status.mcu_voltage_mv = volts as u32 * 100;
            self.status.mcu_voltage_tick = now;
            self.status.mcu_voltage_valid = true;
        } else {
            self.status.mcu_voltage_valid = false;
        }
        for _ in 0..128 {
            let Some(byte) = self.uart.receive() else {
                break;
            };
            if self.configuration.receiving() {
                self.configuration.push(byte);
                self.link.activity(now, &mut self.status.telemetry);
                if !self.configuration.receiving() {
                    if self.configuration.view.state == settings::State::Invalid {
                        self.status.malformed = self.status.malformed.wrapping_add(1);
                    } else {
                        self.status.rx = self.status.rx.wrapping_add(1);
                        self.status.motor_rx = self.status.motor_rx.wrapping_add(1);
                        self.status.last_rx = now;
                        self.status.last_motor_rx = now;
                    }
                }
                let gap = if !self.configuration.receiving()
                    && self.configuration.view.state == settings::State::Ready
                    && self.configuration.view.group == Some(settings::Group::General)
                {
                    7 // At 128 Hz, leave at least 50 ms after the baud/identity exchange.
                } else {
                    2
                };
                self.next_tx = now.wrapping_add(gap);
            } else if let Some(pending) = self.pending.as_mut() {
                self.link.activity(now, &mut self.status.telemetry);
                if pending.push(byte) {
                    let query = pending.query;
                    let reply = pending.reply_with_levels(self.wheel, self.status.levels);
                    let distance_speed = pending.distance_speed(self.wheel);
                    if reply.is_some() {
                        self.responses.record(query, pending.bytes(), now);
                        self.poller.success(query);
                    } else {
                        self.poller.failed(query);
                    }
                    self.pending = None;
                    if let Some(reply) = reply {
                        self.receive(reply, distance_speed, now);
                    } else {
                        self.status.malformed = self.status.malformed.wrapping_add(1);
                    }
                    self.next_tx = now.wrapping_add(2);
                }
            }
        }
        if self.configuration.timeout(now) {
            self.next_tx = now.wrapping_add(32);
        }
        if previous_config_state != self.configuration.view.state {
            DebugUart::hex(
                "[BF_UART] CONFIG_STATE",
                self.configuration.view.state as u32,
            );
        }
        self.status.uart_errors = self.uart.errors();
        if !self.status.stop_requested {
            self.link.service(now, &mut self.status.telemetry);
            let queued = &mut self.queued;
            let assist = &mut self.assist_dirty;
            let limit = &mut self.limit_dirty;
            self.poller.service(now, |command| match command {
                PollCommand::Read(query) => queued.push(query),
                PollCommand::Assist => *assist = true,
                PollCommand::Limit => *limit = true,
            });
        }
        if self
            .stop_sent
            .is_some_and(|tick| now.wrapping_sub(tick) >= 16)
        {
            self.force_stop();
            return;
        }
        if self.status.stop_requested && self.configuration.transmitting() {
            if self
                .configuration
                .transmit(now, |packet| self.uart.send(packet))
            {
                self.status.tx = self.status.tx.wrapping_add(1);
                self.next_tx = now.wrapping_add(17);
                if self.configuration.receiving() {
                    self.configuration.cancel();
                }
            }
            return;
        }
        if let Some(pending) = self.pending.as_mut() {
            if now.wrapping_sub(pending.sent) >= pending.query.timeout_ticks() {
                if pending.attempts >= 2 {
                    self.poller.failed(pending.query);
                    self.pending = None;
                    self.next_tx = now.wrapping_add(2);
                } else if self.uart.send(pending.query.request()) {
                    self.poller.failed(pending.query);
                    pending.retry(now);
                    self.status.tx = self.status.tx.wrapping_add(1);
                }
            }
            return;
        }
        if (now.wrapping_sub(self.next_tx) as i32) < 0 || self.stop_sent.is_some() {
            return;
        }
        if self.configuration.receiving() {
            return;
        }
        if self.configuration.busy() && !self.status.stop_requested {
            if self
                .configuration
                .transmit(now, |packet| self.uart.send(packet))
            {
                self.status.tx = self.status.tx.wrapping_add(1);
            }
            return;
        }
        let sent = if self.assist_dirty {
            let ok = self.uart.send(&codec::assist(
                self.status.levels,
                self.status.assist,
                self.walk,
            ));
            if ok {
                self.assist_dirty = false;
            }
            ok
        } else if self.lights_dirty {
            let ok = self.uart.send(&codec::lights(self.status.lights));
            if ok {
                self.lights_dirty = false;
                if self.status.stop_requested {
                    self.stop_sent = Some(now);
                }
            }
            ok
        } else if self.limit_dirty && !self.status.stop_requested {
            let ok = self.uart.send(&codec::speed_limit(self.wheel, self.limit));
            if ok {
                self.limit_dirty = false;
                if self.status.basic_state == BasicStatus::Queued {
                    self.status.basic_state = BasicStatus::Sent;
                    DebugUart::log("[BF_UART] SETTINGS_SENT; no motor write ACK\n");
                }
            }
            ok
        } else if !self.status.stop_requested && self.queued.front().is_some() {
            let query = self.queued.front().unwrap();
            let ok = self.uart.send(query.request());
            if ok {
                self.pending = Some(Pending::new(query, now));
                self.queued.pop();
            }
            ok
        } else {
            false
        };
        if sent {
            self.status.tx = self.status.tx.wrapping_add(1);
            self.next_tx = now.wrapping_add(13);
        }
    }
}
