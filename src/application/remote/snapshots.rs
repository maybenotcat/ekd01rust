use super::*;

impl Application {
    pub(super) fn remote_snapshots(&mut self, request: &Request, now: u32) -> Reply {
        let mut reply = Reply::error(Status::Invalid);
        match request.opcode {
            opcode::IDENTITY if request.payload.is_empty() => {
                let address = rpc::address();
                let hardware = match crate::hardware::HARDWARE {
                    crate::hardware::Hardware::Can => "CAN",
                    crate::hardware::Hardware::Uart => "UART",
                };
                let update_capability = if self.update.available() {
                    ",\"display-update\""
                } else {
                    ""
                };
                let identity = alloc::format!(
                    "{{\"protocol\":2,\"id\":\"{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}\",\"hardware\":\"{}\",\"motor\":{},\"build\":\"{}\",\"commit\":\"{}\",\"modified\":{},\"capabilities\":[\"telemetry\",\"controls\",\"display-settings\",\"motor-settings\",\"battery\",\"diagnostics\",\"bonds\"{}]}}",
                    address[5],
                    address[4],
                    address[3],
                    address[2],
                    address[1],
                    address[0],
                    hardware,
                    self.model.motor_protocol as u8,
                    crate::BUILD_ID,
                    env!("EKD01_GIT_COMMIT"),
                    env!("EKD01_GIT_MODIFIED"),
                    update_capability,
                );
                reply = Reply::new(Status::Ok, identity.as_bytes());
            }
            opcode::TELEMETRY if request.payload.is_empty() => {
                let bytes = crate::bluetooth::app_telemetry::encode(
                    self.motor.status(),
                    &self.model.preferences,
                    now,
                    self.model.assist,
                    self.model.lights,
                    self.model.motor_protocol,
                );
                reply = Reply::new(Status::Ok, &bytes);
            }
            opcode::BATTERY if request.payload.is_empty() => {
                self.remote_battery = Some((request.session, now.wrapping_add(3 * 128)));
                let bytes = crate::bluetooth::app_battery::encode(
                    self.motor.status(),
                    &self.model.preferences,
                    now,
                );
                reply = Reply::new(Status::Ok, &bytes);
            }
            opcode::DIAGNOSTICS if request.payload.is_empty() => {
                let bike = self.motor.status();
                let mut data = [0u8; 96];
                data[0] = 1;
                data[1] = self.model.hour;
                data[2] = self.model.minute;
                data[3] = self.device.flash_writable as u8
                    | ((bike.voltage_fresh(now) as u8) << 1)
                    | ((self.model.clock_valid as u8) << 2)
                    | ((bike.motor_online(now) as u8) << 3);
                let values = [
                    now,
                    self.device.jedec,
                    bike.rx as u32,
                    bike.tx as u32,
                    bike.mcu_rx as u32,
                    bike.mcu_voltage_mv as u32,
                    bike.uart_errors as u32,
                    bike.malformed as u32,
                    bike.last_id,
                ];
                for (index, value) in values.iter().enumerate() {
                    data[4 + index * 4..8 + index * 4].copy_from_slice(&value.to_le_bytes());
                }
                for (index, value) in self.model.preferences.errors.iter().enumerate() {
                    data[40 + index * 4..44 + index * 4].copy_from_slice(&value.to_le_bytes());
                }
                let preferences = self.model.preferences;
                for (index, value) in [
                    preferences.odometer_m,
                    preferences.trip_m,
                    preferences.since_service_m,
                    preferences.settings.service_interval_km,
                ]
                .iter()
                .enumerate()
                {
                    data[80 + index * 4..84 + index * 4].copy_from_slice(&value.to_le_bytes());
                }
                reply = Reply::new(Status::Ok, &data);
            }
            _ => {}
        }
        reply
    }
}
