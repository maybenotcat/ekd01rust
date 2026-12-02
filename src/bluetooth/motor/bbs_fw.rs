//! Typed BBS-FW remote edits; complete configuration blobs stay with the backend.
use crate::{
    motor::{
        bafang_can::transfer::RequestResult,
        bbs_fw::{
            settings::{Configuration, Field, Parameter},
            state::{Operation, State, View},
        },
        client::MotorClient,
    },
    preferences::Settings,
};
use alloc::vec::Vec;
use ekd01_app_protocol::Status;

#[derive(Default)]
pub struct BbsSettings {
    observed: Option<(Configuration, u32, u32, u32)>,
    revision: u32,
}
impl BbsSettings {
    fn observe(&mut self, view: &View) -> u32 {
        let current = view.config.map(|config| {
            (
                config,
                view.revision,
                view.verified_revision,
                view.reset_serial,
            )
        });
        if self.revision == 0 || current != self.observed {
            self.observed = current;
            self.revision = self.revision.wrapping_add(1).max(1);
        }
        self.revision
    }
    pub fn configuration_snapshot(
        &mut self,
        view: &View,
        bank: u8,
        level: u8,
    ) -> Result<Vec<u8>, Status> {
        if bank > 1 || level > 9 {
            return Err(Status::Invalid);
        }
        let revision = self.observe(view);
        let mut bytes = alloc::vec![0; 26];
        bytes[..4].copy_from_slice(&[1, 3, 3, state(view.state)]);
        bytes[4..8].copy_from_slice(&revision.to_le_bytes());
        bytes[8] = flags(view, 0) & 127;
        bytes[9] = bank;
        bytes[10] = level;
        if let Some(firmware) = view.firmware {
            bytes[11..16].copy_from_slice(&[
                firmware.config_version,
                firmware.controller,
                firmware.major,
                firmware.minor,
                firmware.patch,
            ]);
        }
        bytes[18..22].copy_from_slice(&view.revision.to_le_bytes());
        bytes[22..26].copy_from_slice(&view.verified_revision.to_le_bytes());
        let mut count = 0u16;
        if let (Some(config), Some(firmware)) = (view.config, view.firmware) {
            if config.version == firmware.config_version {
                for field in Field::GLOBAL.into_iter().chain(Field::LEVEL) {
                    let parameter = parameter(field, bank, level);
                    if let Some(value) = config.get(parameter) {
                        let (min, max) = field.bounds(firmware.controller);
                        bytes.push(field as u8);
                        bytes.push((field as u8 >= Field::Pas as u8) as u8);
                        for value in [value, min, max] {
                            bytes.extend_from_slice(&value.to_le_bytes());
                        }
                        count += 1;
                    }
                }
            }
        }
        bytes[16..18].copy_from_slice(&count.to_le_bytes());
        Ok(bytes)
    }
    pub fn tools_snapshot(&mut self, view: &View, settings: &Settings, now: u32) -> Vec<u8> {
        let revision = self.observe(view);
        let mut bytes = alloc::vec![0; 44];
        bytes[..4].copy_from_slice(&[1, 3, 4, state(view.state)]);
        bytes[4..8].copy_from_slice(&revision.to_le_bytes());
        bytes[8] = flags(view, now);
        if let Some(f) = view.firmware {
            bytes[9..14].copy_from_slice(&[
                f.major,
                f.minor,
                f.patch,
                f.config_version,
                f.controller,
            ]);
        }
        if let Some(event) = view.last_event {
            bytes[14] = event.code;
            bytes[15] = event.value.is_some() as u8;
            bytes[16..18].copy_from_slice(&event.value.unwrap_or(0).to_le_bytes());
        }
        bytes[18..20].copy_from_slice(&view.calibration.unwrap_or(0).to_le_bytes());
        bytes[20..24].copy_from_slice(&view.event_count.to_le_bytes());
        bytes[24..26].copy_from_slice(&view.range_value.unwrap_or(0).to_le_bytes());
        bytes[26..30].copy_from_slice(&now.wrapping_sub(view.range_received).to_le_bytes());
        bytes[30..34].copy_from_slice(&view.reset_serial.to_le_bytes());
        bytes[34..38].copy_from_slice(&view.revision.to_le_bytes());
        bytes[38..42].copy_from_slice(&view.verified_revision.to_le_bytes());
        bytes[42] = settings.bbs_range_mode as u8;
        bytes[43] = settings.power_mode;
        bytes
    }
    pub fn read(
        &mut self,
        motor: &mut MotorClient,
        settings: &Settings,
        request: &[u8],
        now: u32,
    ) -> Result<Vec<u8>, Status> {
        if request.len() < 3 || request[0] != 3 || request[2] > 1 {
            return Err(Status::Invalid);
        }
        match request[1] {
            3 if request.len() == 5 && request[3] <= 1 && request[4] <= 9 => {}
            4 if request.len() == 3 => {}
            _ => return Err(Status::Invalid),
        }
        if request[2] == 1 {
            accepted(motor.bbs_request(Operation::Read, now))?;
        }
        let view = motor.bbs_view().ok_or(Status::Unsupported)?;
        if request[1] == 3 {
            self.configuration_snapshot(view, request[3], request[4])
        } else {
            Ok(self.tools_snapshot(view, settings, now))
        }
    }
    pub fn write(
        &mut self,
        motor: &mut MotorClient,
        settings: &Settings,
        request: &[u8],
        now: u32,
    ) -> Result<Vec<u8>, Status> {
        if request.len() < 6 || request[0] != 3 {
            return Err(Status::Invalid);
        }
        if motor.busy() {
            return Err(Status::Busy);
        }
        let view = *motor.bbs_view().ok_or(Status::Unsupported)?;
        let expected = u32::from_le_bytes(request[2..6].try_into().unwrap());
        if self.observe(&view) != expected {
            return Err(Status::Conflict);
        }
        if request[1] == 3 {
            let config = prepare(&view, request)?;
            let native_revision = view.revision.wrapping_add(1).max(1);
            accepted(motor.bbs_request(
                Operation::Write {
                    config,
                    revision: native_revision,
                },
                now,
            ))?;
            let mut bytes =
                self.configuration_snapshot(motor.bbs_view().unwrap(), request[6], request[7])?;
            bytes[3] = 3;
            Ok(bytes)
        } else if request[1] == 4 && request.len() == 9 {
            let value = u16::from_le_bytes(request[7..9].try_into().unwrap());
            let operation = match (request[6], value) {
                (0, 1) => Operation::Reset,
                (1, 100..=10000) => Operation::Calibrate(value),
                (2, 0..=1) => Operation::Log(value != 0),
                _ => return Err(Status::Invalid),
            };
            accepted(motor.bbs_request(operation, now))?;
            let mut bytes = self.tools_snapshot(motor.bbs_view().unwrap(), settings, now);
            bytes[3] = 3;
            Ok(bytes)
        } else {
            Err(Status::Invalid)
        }
    }
}
fn parameter(field: Field, bank: u8, level: u8) -> Parameter {
    if (field as u8) < Field::Pas as u8 {
        Parameter::global(field)
    } else {
        Parameter::level(field, bank, level)
    }
}
fn prepare(view: &View, request: &[u8]) -> Result<Configuration, Status> {
    if request.len() < 9
        || request[6] > 1
        || request[7] > 9
        || request[8] == 0
        || request[8] > 42
        || request.len() != 9 + request[8] as usize * 3
    {
        return Err(Status::Invalid);
    }
    if !matches!(view.state, State::Ready | State::Verified) {
        return Err(Status::Busy);
    }
    let firmware = view.firmware.ok_or(Status::Busy)?;
    let mut config = view.config.ok_or(Status::Busy)?;
    if config.version != firmware.config_version {
        return Err(Status::Unsupported);
    }
    let mut seen = 0u64;
    for edit in request[9..].chunks_exact(3) {
        let field = Field::from_id(edit[0]).ok_or(Status::Invalid)?;
        let bit = 1u64 << edit[0];
        if seen & bit != 0 {
            return Err(Status::Invalid);
        }
        seen |= bit;
        let value = u16::from_le_bytes(edit[1..3].try_into().unwrap());
        if !config.set(
            parameter(field, request[6], request[7]),
            value,
            firmware.controller,
        ) {
            return Err(Status::Invalid);
        }
    }
    if !config.valid(firmware.controller) {
        return Err(Status::Invalid);
    }
    Ok(config)
}
fn flags(view: &View, now: u32) -> u8 {
    (view.config.is_some()
        && view
            .firmware
            .is_some_and(|f| view.config.is_some_and(|c| c.version == f.config_version))) as u8
        | ((view.restart_required as u8) << 1)
        | ((view.log_enabled.is_some() as u8) << 2)
        | ((view.log_enabled == Some(true)) as u8) << 3
        | ((view.firmware.is_some() as u8) << 4)
        | ((view.calibration.is_some() as u8) << 5)
        | ((view.last_event.is_some() as u8) << 6)
        | (((view.range_value.is_some() && now.wrapping_sub(view.range_received) < 384) as u8) << 7)
}
fn state(state: State) -> u8 {
    match state {
        State::Idle => 0,
        State::Reading => 1,
        State::Ready => 2,
        State::Queued | State::Writing => 3,
        State::Verifying => 4,
        State::Verified => 5,
        State::Timeout => 6,
        State::Rejected => 7,
        State::Mismatch => 8,
        State::Unsupported => 12,
        State::Unconfirmed => 11,
    }
}
fn accepted(result: RequestResult) -> Result<(), Status> {
    match result {
        RequestResult::Accepted => Ok(()),
        RequestResult::Busy => Err(Status::Busy),
        RequestResult::Offline => Err(Status::Offline),
        _ => Err(Status::Invalid),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motor::bbs_fw::codec::Firmware;
    fn view(version: u8) -> View {
        let mut config = Configuration::decode(
            version,
            &alloc::vec![0; Configuration::wire_size(version).unwrap()],
        )
        .unwrap();
        for field in Field::GLOBAL {
            if config.get(Parameter::global(field)).is_some() {
                config.set(Parameter::global(field), field.bounds(1).0, 1);
            }
        }
        config.set(Parameter::global(Field::MaxVoltage), 5460, 1);
        config.set(Parameter::global(Field::LowVoltage), 40, 1);
        config.set(Parameter::global(Field::Wheel), 260, 1);
        assert!(config.valid(1));
        View {
            config: Some(config),
            firmware: Some(Firmware {
                major: 1,
                minor: 5,
                patch: 0,
                config_version: version,
                controller: 1,
            }),
            state: State::Ready,
            ..Default::default()
        }
    }
    #[test]
    fn catalogs_follow_all_five_schemas_and_the_real_controller_current_bound() {
        // Throttle speed mode/percent appear in v4, not v3.
        for (version, count) in [(1, 25u16), (2, 28), (3, 36), (4, 39), (5, 41)] {
            let mut adapter = BbsSettings::default();
            let bytes = adapter
                .configuration_snapshot(&view(version), 1, 9)
                .unwrap();
            assert_eq!(u16::from_le_bytes(bytes[16..18].try_into().unwrap()), count);
            assert_eq!(bytes.len(), 26 + count as usize * 8);
            let current = bytes[26..]
                .chunks_exact(8)
                .find(|entry| entry[0] == Field::MaxCurrent as u8)
                .unwrap();
            assert_eq!(u16::from_le_bytes(current[6..8].try_into().unwrap()), 38);
            assert_eq!(bytes[11], version);
        }
    }
    #[test]
    fn batch_edits_preserve_unedited_bytes_and_reserved_bits_and_reject_duplicates() {
        let mut view = view(5);
        let mut original = view.config.unwrap().bytes().to_vec();
        original[148] = 0x80;
        view.config = Configuration::decode(5, &original);
        let request = [
            3,
            3,
            1,
            0,
            0,
            0,
            1,
            9,
            2,
            Field::MaxCurrent as u8,
            30,
            0,
            Field::LevelCurrent as u8,
            60,
            0,
        ];
        let edited = prepare(&view, &request).unwrap();
        let mut expected = original;
        expected[1] = 30;
        expected[149] = 60;
        assert_eq!(edited.bytes(), expected);
        let mut duplicate = request;
        duplicate[12] = Field::MaxCurrent as u8;
        assert_eq!(prepare(&view, &duplicate), Err(Status::Invalid));
        let mut over_current = request;
        over_current[10] = 39;
        assert_eq!(prepare(&view, &over_current), Err(Status::Invalid));
    }
    #[test]
    fn live_events_do_not_invalidate_configuration_but_controller_revisions_do() {
        let mut adapter = BbsSettings::default();
        let mut view = view(5);
        assert_eq!(adapter.observe(&view), 1);
        view.event_count = 100;
        view.log_enabled = Some(true);
        assert_eq!(adapter.observe(&view), 1);
        view.revision = 2;
        assert_eq!(adapter.observe(&view), 2);
        view.verified_revision = 2;
        assert_eq!(adapter.observe(&view), 3);
    }
}
