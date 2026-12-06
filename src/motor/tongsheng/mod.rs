//! Owns the native 9600-baud motor link; never emits CAN bridge services.
mod battery;
pub mod codec;
use super::uart_support::{Cadence, LinkState, circumference};
use super::{
    bafang_can::settings::{BlockId, ParameterBlock},
    bafang_can::transfer::RequestResult,
    client::MotorBackend,
    status::{BasicStatus, BikeStatus},
};
use crate::{
    preferences::Settings,
    soc::{DebugUart, battery_voltage::BatteryVoltage, bridge_uart::BridgeUart},
};
use codec::{
    BatteryFilter, Command, Packet, PowerFilter, Reply, ReplyParser, SpeedDecoder, TravelIntegrator,
};

pub struct TongshengClient {
    uart: BridgeUart,
    status: BikeStatus,
    command: Command,
    parser: ReplyParser,
    battery: BatteryFilter,
    battery_state: battery::BatteryState,
    first_extension: bool,
    voltage: BatteryVoltage,
    power: PowerFilter,
    travel: TravelIntegrator,
    last_byte: u32,
    next_tx: u32,
    stop_sent: Option<u32>,
    first_reply: bool,
    speed: SpeedDecoder,
    link: LinkState,
    cadence: Cadence,
}
impl TongshengClient {
    pub fn start(now: u32, settings: &Settings) -> Self {
        DebugUart::log("[TSE] START; native UART 9600; original EKD01 N22 protocol\n");
        let mut status = BikeStatus {
            levels: 5,
            active: true,
            basic_state: BasicStatus::Loaded,
            ..BikeStatus::default()
        };
        let (limit, wheel) =
            codec::normalize_settings(settings.uart_speed_limit, settings.uart_wheel_x10);
        status.telemetry.limit = limit as u16 * 100;
        status.telemetry.wheel = wheel;
        status.telemetry.circumference = circumference(wheel);
        status.telemetry.valid = 4; // Local settings, never claimed as controller readback.
        Self {
            uart: BridgeUart::initialize_tongsheng(),
            status,
            command: Command {
                assist: 0,
                lights: false,
                walk: false,
                wheel_x10: wheel,
                speed_limit: limit,
            },
            parser: ReplyParser::default(),
            battery: BatteryFilter::default(),
            battery_state: battery::BatteryState::default(),
            first_extension: true,
            voltage: BatteryVoltage::initialize(now),
            power: PowerFilter::default(),
            travel: TravelIntegrator::default(),
            last_byte: now,
            next_tx: now,
            stop_sent: None,
            first_reply: false,
            speed: SpeedDecoder::default(),
            link: LinkState::new(now),
            cadence: Cadence::new(100),
        }
    }
    fn receive(&mut self, reply: Reply, now: u32) {
        if !self.first_reply {
            DebugUart::log("[TSE] FIRST_REPLY; no version query or MCU update\n");
            DebugUart::hex("[TSE] CURRENT_RAW", reply.current_raw as u32);
            DebugUart::hex("[TSE] STATUS_RAW", reply.status as u32);
            DebugUart::hex("[TSE] TORQUE_ADC_DIV8", reply.torque_adc_div8 as u32);
            self.first_reply = true;
        }
        self.status.rx = self.status.rx.wrapping_add(1);
        self.status.motor_rx = self.status.motor_rx.wrapping_add(1);
        self.status.last_rx = now;
        self.status.last_motor_rx = now;
        self.link.activity(now, &mut self.status.telemetry);
        let t = &mut self.status.telemetry;
        t.speed = self.speed.update(&reply, self.command.wheel_x10);
        // Original distance integration uses the physical period, not the
        // display's smoothed/deci-km/h sample.
        let metres = self
            .travel
            .observe(reply.speed_x100(self.command.wheel_x10), now);
        t.trip_m = t.trip_m.saturating_add(metres);
        t.travel_m = t.travel_m.saturating_add(metres);
        t.battery = self.battery.update(reply.battery_code);
        self.battery_state.basic(&reply, t.battery, now);
        t.ride_tick = now;
        t.electric_tick = now;
        t.valid |= 1 | 8;
        if let Some(decivolts) = self.voltage.voltage(now) {
            t.voltage = decivolts.saturating_mul(10);
            // Equivalent current implied by the original power formula: 0.2 A/unit.
            t.current = reply.current_raw as i16 * 20;
            t.filtered_power = Some(self.power.update(reply.current_raw, decivolts));
            t.valid |= 2;
        } else {
            t.valid &= !2;
            t.filtered_power = None;
            self.power = PowerFilter::default();
        }
        if let Some(error) = reply.error {
            self.link.motor_error(t, error);
        }
    }
}
impl MotorBackend for TongshengClient {
    fn walk(&mut self, enabled: bool) {
        if !self.status.stop_requested {
            self.command.walk = enabled;
        }
    }
    fn status(&self) -> &BikeStatus {
        &self.status
    }
    fn controls(&mut self, _levels: u8, assist: u8, lights: bool, _power_mode: u8) {
        if self.status.stop_requested {
            return;
        }
        self.command.assist = assist.min(5);
        self.command.lights = lights;
        self.status.assist = self.command.assist;
        self.status.lights = lights;
        DebugUart::hex("[TSE] ASSIST_REQUEST", self.command.assist as u32);
    }
    fn stop(&mut self) {
        self.command.assist = 0;
        self.command.walk = false;
        self.command.lights = false;
        self.status.assist = 0;
        self.status.lights = false;
        self.status.stop_requested = true;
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
        false
    }
    fn read_basic(&mut self, _now: u32) -> RequestResult {
        self.status.basic_state = BasicStatus::Loaded;
        DebugUart::log("[TSE] LOCAL_SETTINGS; protocol has no settings readback\n");
        RequestResult::Accepted
    }
    fn apply_basic(&mut self, values: [u16; 3], _now: u32) -> RequestResult {
        if !codec::valid_settings(values[0], values[1]) {
            return RequestResult::Invalid;
        }
        self.command.speed_limit = (values[0] / 100) as u8;
        self.command.wheel_x10 = values[1];
        self.status.telemetry.limit = values[0];
        self.status.telemetry.wheel = values[1];
        self.status.telemetry.circumference = circumference(values[1]);
        self.status.requested_basic = values;
        self.status.basic_state = BasicStatus::Sent;
        self.status.basic_result = RequestResult::Accepted;
        DebugUart::log("[TSE] SETTINGS_QUEUED; periodic TX; no motor ACK\n");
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
        self.voltage.service(now);
        if self
            .stop_sent
            .is_some_and(|tick| now.wrapping_sub(tick) >= 2)
        {
            self.force_stop();
            DebugUart::log("[TSE] STOPPED; neutral frame drained\n");
            return;
        }
        if now.wrapping_sub(self.last_byte) >= 13 {
            self.parser.reset();
        }
        for _ in 0..512 {
            let Some(byte) = self.uart.receive() else {
                break;
            };
            self.last_byte = now;
            if let Some(packet) = self.parser.push(byte) {
                match packet {
                    Packet::Basic(reply) => self.receive(reply, now),
                    Packet::Extension(extension) => {
                        if self.first_extension {
                            self.first_extension = false;
                            DebugUart::log("[TSE] STOCK_46_EXTENSION; raw units retained\n");
                            DebugUart::hex("[TSE] BMS_CHARGE_RAW", extension.charge_raw as u32);
                            DebugUart::hex("[TSE] BMS_CAPACITY_RAW", extension.capacity_raw as u32);
                            DebugUart::hex("[TSE] BMS_VOLTAGE_RAW", extension.voltage_raw as u32);
                            DebugUart::hex("[TSE] EXT_CURRENT_RAW", extension.current_raw as u32);
                            DebugUart::hex(
                                "[TSE] TORQUE_DIFFERENCE_DIV16",
                                extension.torque_difference_div16 as u32,
                            );
                        }
                        self.battery_state.extension(extension, now);
                    }
                }
            }
        }
        self.battery_state
            .publish(&mut self.status.battery_info, now);
        self.status.malformed = self.parser.malformed;
        self.status.uart_errors = self.uart.errors();
        if !self.status.stop_requested {
            self.link.service(now, &mut self.status.telemetry);
        }
        if self.stop_sent.is_none()
            && (self.status.stop_requested || now.wrapping_sub(self.next_tx) as i32 >= 0)
        {
            if self.uart.send(&self.command.encode()) {
                self.status.tx = self.status.tx.wrapping_add(1);
                self.next_tx = self.cadence.after(now);
                if self.status.stop_requested {
                    self.stop_sent = Some(now);
                }
            }
        }
    }
}
