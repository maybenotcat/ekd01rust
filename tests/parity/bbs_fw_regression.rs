//! Native protocol/editor checks against the public bbs-fw wire layout.
use crate::{
    input::ButtonEvents,
    motor::{
        bafang_can::transfer::RequestResult,
        bbs_fw::{
            codec::{Command, Query, Received, Receiver, Reply, sum},
            settings::{Configuration, Field, Parameter},
            state::{Operation, State, View},
        },
    },
    ui::bbs_fw::{Editor, Group, Request, RowKind},
};

fn configuration(version: u8) -> Configuration {
    let size = Configuration::wire_size(version).unwrap();
    let mut c = Configuration::decode(version, &vec![0; size]).unwrap();
    for field in Field::GLOBAL {
        let p = Parameter::global(field);
        if c.get(p).is_some() {
            assert!(c.set(p, field.bounds(1).0, 1));
        }
    }
    c.set(Parameter::global(Field::MaxVoltage), 5460, 1);
    c.set(Parameter::global(Field::LowVoltage), 40, 1);
    c.set(Parameter::global(Field::Wheel), 260, 1);
    assert!(c.valid(1));
    c
}

#[test]
fn schemas_preserve_every_other_byte_and_all_twenty_levels() {
    for (version, base, stride) in [(1, 20, 5), (2, 24, 5), (3, 29, 6), (4, 32, 6), (5, 34, 6)] {
        let original = configuration(version);
        assert_eq!(original.bytes().len(), base + stride * 20);
        for bank in 0..2 {
            for level in 0..10 {
                let offset = base + (bank as usize * 10 + level as usize) * stride;
                let mut bytes = original.bytes().to_vec();
                bytes[offset] = 0x80;
                let mut c = Configuration::decode(version, &bytes).unwrap();
                assert!(c.set(Parameter::level(Field::Pas, bank, level), 1, 1));
                assert_eq!(c.bytes()[offset], 0x81, "Preserve unknown flag bits");
                assert!(c.set(Parameter::level(Field::LevelCurrent, bank, level), 77, 1));
                bytes[offset] = 0x81;
                bytes[offset + 1] = 77;
                assert_eq!(c.bytes(), bytes);
                assert_eq!(
                    c.get(Parameter::level(Field::TorqueAmplification, bank, level))
                        .is_some(),
                    version >= 3
                );
            }
        }
    }
    assert!(Configuration::decode(6, &[0; 154]).is_none());
    assert!(Configuration::decode(5, &[0; 153]).is_none());
}

#[test]
fn latest_schema_offsets_match_packed_cfgstore_fields() {
    let mut c = configuration(5);
    for (field, value, offset, width) in [
        (Field::MaxVoltage, 5460, 3, 2),
        (Field::MaxSpeed, 32, 6, 1),
        (Field::LightsMode, 3, 11, 1),
        (Field::Pretension, 1, 12, 1),
        (Field::Wheel, 275, 14, 2),
        (Field::PasStop, 55, 18, 1),
        (Field::ThrottleStart, 1234, 21, 2),
        (Field::ThrottleEnd, 4321, 23, 2),
        (Field::ShiftDuration, 650, 28, 2),
        (Field::ModeSelection, 13, 32, 1),
        (Field::StartupLevel, 9, 33, 1),
    ] {
        let before = c.bytes().to_vec();
        assert!(c.set(Parameter::global(field), value, 1));
        let mut expected = before;
        expected[offset..offset + width].copy_from_slice(&value.to_le_bytes()[..width]);
        assert_eq!(c.bytes(), expected);
    }
    assert!(!c.set(Parameter::global(Field::MaxCurrent), 39, 1));
    assert!(!c.set(Parameter::level(Field::LevelCurrent, 2, 0), 50, 1));
}

#[test]
fn current_limits_accept_the_configured_maximum_for_each_controller() {
    let current = Parameter::global(Field::MaxCurrent);
    for (controller, maximum) in [(1, 38), (2, 46), (3, 20)] {
        let mut c = configuration(5);
        assert_eq!(Field::MaxCurrent.bounds(controller), (5, maximum));
        assert!(c.set(current, maximum, controller));
        assert_eq!(c.get(current), Some(maximum));
        assert!(c.valid(controller));
        assert!(!c.set(current, maximum + 1, controller));
        assert!(!c.set(current, 4, controller));
        let decoded = Configuration::decode(c.version, c.bytes()).unwrap();
        assert_eq!(decoded.get(current), Some(maximum));
    }
}

#[test]
fn frames_follow_native_bbs_requests_and_checksums() {
    assert_eq!(
        Command::Read(Query::Current).packet().bytes(),
        &[0x11, 0x0a]
    );
    assert_eq!(
        Command::Read(Query::Voltage).packet().bytes(),
        &[0x11, 0x24, 0x35]
    );
    assert_eq!(Command::Read(Query::Config).packet().bytes(), &[1, 3, 4]);
    let c = configuration(5);
    let packet = Command::WriteConfig(c).packet();
    assert_eq!(&packet.bytes()[..4], &[2, 0xf1, 5, 154]);
    assert_eq!(&packet.bytes()[4..158], c.bytes());
    assert_eq!(packet.bytes()[158], sum(&packet.bytes()[..158]));
    assert!(!Command::WriteConfig(c).retryable());
    assert_eq!(Command::WriteConfig(c).timeout(), 512);
    assert_eq!(
        Command::Calibrate(5200).decode(&[2, 0xf3, 0x14, 0x50, 0x59]),
        Some(Reply::Calibrated(5200))
    );
    assert_eq!(
        Command::ResetConfig.decode(&[2, 0xf2, 0, 0xf4]),
        Some(Reply::Reset(false))
    );
    assert_eq!(
        Command::Read(Query::Current).decode(&[20, 20]),
        Some(Reply::Current(1000))
    );
}

#[test]
fn event_stream_during_reply_guard_does_not_starve_requests() {
    use crate::{
        motor::bbs_fw::transport::{Outcome, Transport},
        soc::bridge_uart as wire,
    };
    wire::reset();
    let mut uart = wire::BridgeUart::initialize_bafang();
    let mut transport = Transport::default();
    assert!(transport.start(Command::Read(Query::LogEnabled), 100));
    transport.service(&mut uart, 100);
    for (i, byte) in [1, 2, 0, 3].into_iter().enumerate() {
        transport.receive(byte, 101 + i as u32);
    }
    assert!(!transport.busy());
    // A legitimate event starts inside the two-tick post-reply TX guard.
    let mut events = 0;
    for first in [105, 113, 121, 129] {
        for (i, byte) in [0xed, 7, 0xff, 0xfe, 0xf1].into_iter().enumerate() {
            if matches!(
                transport.receive(byte, first + i as u32),
                Some(Outcome::Received(Received::Event(_)))
            ) {
                events += 1;
            }
        }
    }
    assert_eq!(
        (events, transport.start(Command::Read(Query::Current), 134)),
        (4, true),
        "Events must be delivered without indefinitely extending the TX guard"
    );
}

#[test]
fn event_stream_during_cancel_guard_allows_recovery() {
    use crate::{
        motor::bbs_fw::transport::{Outcome, Transport},
        soc::bridge_uart as wire,
    };
    wire::reset();
    let mut uart = wire::BridgeUart::initialize_bafang();
    let mut transport = Transport::default();
    assert!(transport.start(Command::Read(Query::Version), 100));
    transport.service(&mut uart, 100);
    transport.cancel(101);
    let mut events = 0;
    for first in [102, 110, 118, 126, 134] {
        for (i, byte) in [0xed, 7, 0xff, 0xfe, 0xf1].into_iter().enumerate() {
            if matches!(
                transport.receive(byte, first + i as u32),
                Some(Outcome::Received(Received::Event(_)))
            ) {
                events += 1;
            }
        }
        if first == 102 {
            assert!(transport.receive(0x99, 108).is_none());
        }
    }
    assert_eq!(events, 5);
    assert!(
        !transport.start(Command::Read(Query::Current), 140),
        "Noise must not shorten the cancellation guard"
    );
    assert!(
        transport.start(Command::Read(Query::Current), 141),
        "Continuous events must not prevent recovery"
    );
}

#[test]
fn partial_event_survives_starting_the_next_request() {
    use crate::{
        motor::bbs_fw::transport::{Outcome, Transport},
        soc::bridge_uart as wire,
    };
    wire::reset();
    let mut uart = wire::BridgeUart::initialize_bafang();
    let mut transport = Transport::default();
    assert!(transport.start(Command::Read(Query::Current), 100));
    transport.service(&mut uart, 100);
    transport.receive(20, 101);
    assert!(matches!(
        transport.receive(20, 102),
        Some(Outcome::Received(Received::Reply(Reply::Current(1000))))
    ));
    assert!(transport.receive(0xed, 103).is_none());
    assert!(transport.receive(7, 104).is_none());
    assert!(transport.start(Command::Read(Query::Voltage), 104));
    wire::advance();
    transport.service(&mut uart, 104);
    transport.receive(0xff, 105);
    transport.receive(0xfe, 106);
    assert!(
        matches!(transport.receive(0xf1,107),Some(Outcome::Received(Received::Event(e))) if e.value==Some(-2))
    );
    assert!(
        transport.busy(),
        "An event must not complete the voltage request"
    );
    transport.receive(2, 108);
    transport.receive(8, 109);
    assert!(matches!(
        transport.receive(10, 110),
        Some(Outcome::Received(Received::Reply(Reply::Voltage(520))))
    ));
}

#[test]
fn cancelled_config_payload_is_drained_without_fake_log_events() {
    use crate::{
        motor::bbs_fw::transport::{Outcome, Transport},
        soc::bridge_uart as wire,
    };
    wire::reset();
    let mut uart = wire::BridgeUart::initialize_bafang();
    let mut transport = Transport::default();
    assert!(transport.start(Command::Read(Query::Config), 100));
    transport.service(&mut uart, 100);
    let mut payload = configuration(5).bytes().to_vec();
    // Complete event-shaped sequences are still configuration bytes here.
    payload[40..45].copy_from_slice(&[0xed, 7, 0xff, 0xfe, 0xf1]);
    payload[80..83].copy_from_slice(&[0xee, 1, 0xef]);
    let mut frame = vec![1, 3, 5, 154];
    frame.extend(payload);
    frame.push(sum(&frame));
    for (i, byte) in frame[..20].iter().enumerate() {
        assert!(transport.receive(*byte, 101 + i as u32).is_none());
    }
    transport.cancel(121);
    for (i, byte) in frame.iter().enumerate().skip(20) {
        assert!(
            transport.receive(*byte, 101 + i as u32).is_none(),
            "Late config bytes must not become replies/events"
        );
    }
    let mut events = 0;
    for (i, byte) in [0xee, 1, 0xef].into_iter().enumerate() {
        if matches!(
            transport.receive(byte, 260 + i as u32),
            Some(Outcome::Received(Received::Event(_)))
        ) {
            events += 1;
        }
    }
    assert_eq!(events, 1, "Events after the late reply must be accepted");
    assert!(!transport.start(Command::Read(Query::Current), 278));
    assert!(transport.start(Command::Read(Query::Current), 279));
}

#[test]
fn malformed_event_does_not_consume_a_pending_reply() {
    use crate::{
        motor::bbs_fw::transport::{Outcome, Transport},
        soc::bridge_uart as wire,
    };
    wire::reset();
    let mut uart = wire::BridgeUart::initialize_bafang();
    let mut transport = Transport::default();
    assert!(transport.start(Command::Read(Query::Current), 100));
    transport.service(&mut uart, 100);
    transport.receive(0xee, 101);
    transport.receive(1, 102);
    assert!(matches!(
        transport.receive(0, 103),
        Some(Outcome::Received(Received::Invalid))
    ));
    assert!(transport.busy());
    transport.receive(20, 104);
    assert!(matches!(
        transport.receive(20, 105),
        Some(Outcome::Received(Received::Reply(Reply::Current(1000))))
    ));
}

#[test]
fn event_stream_during_control_tx_guard_is_delivered() {
    use crate::{
        motor::bbs_fw::transport::{Outcome, Transport},
        soc::bridge_uart as wire,
    };
    wire::reset();
    let mut uart = wire::BridgeUart::initialize_bafang();
    let mut transport = Transport::default();
    assert!(transport.start(Command::Lights(true), 100));
    assert!(matches!(
        transport.service(&mut uart, 100),
        Some(Outcome::Sent(Command::Lights(true)))
    ));
    let mut events = 0;
    for first in [101, 109] {
        for (i, byte) in [0xee, 1, 0xef].into_iter().enumerate() {
            if matches!(
                transport.receive(byte, first + i as u32),
                Some(Outcome::Received(Received::Event(_)))
            ) {
                events += 1;
            }
        }
    }
    assert_eq!(events, 2);
    assert!(!transport.start(Command::Read(Query::Current), 112));
    assert!(transport.start(Command::Read(Query::Current), 113));
}

#[test]
fn read_retry_preserves_an_in_progress_log_event() {
    use crate::{
        motor::bbs_fw::transport::{Outcome, Transport},
        soc::bridge_uart as wire,
    };
    wire::reset();
    let mut uart = wire::BridgeUart::initialize_bafang();
    let mut transport = Transport::default();
    assert!(transport.start(Command::Read(Query::Current), 100));
    transport.service(&mut uart, 100);
    transport.receive(0xed, 162);
    transport.receive(7, 163);
    // The read retry becomes due while the unsolicited event is incomplete.
    assert!(transport.service(&mut uart, 164).is_none());
    wire::advance();
    transport.service(&mut uart, 165);
    transport.receive(0xff, 166);
    transport.receive(0xfe, 167);
    assert!(matches!(
        transport.receive(0xf1, 168),
        Some(Outcome::Received(Received::Event(_)))
    ));
    transport.receive(20, 169);
    assert!(matches!(
        transport.receive(20, 170),
        Some(Outcome::Received(Received::Reply(Reply::Current(1000))))
    ));
    assert_eq!(wire::output().len(), 2);
}

#[test]
fn config_payload_event_bytes_are_not_mistaken_for_log_frames() {
    let mut bytes = configuration(5).bytes().to_vec();
    bytes[20] = 0xee;
    bytes[39] = 0xed;
    let c = Configuration::decode(5, &bytes).unwrap();
    let mut frame = vec![1, 3, 5, 154];
    frame.extend(bytes);
    frame.push(sum(&frame));
    let command = Command::Read(Query::Config);
    let mut rx = Receiver::default();
    for b in &frame[..frame.len() - 1] {
        assert!(rx.push(*b, Some(command)).is_none());
    }
    assert!(
        matches!(rx.push(*frame.last().unwrap(),Some(command)),Some(Received::Reply(Reply::Configuration(actual))) if actual==c)
    );
    let event = [0xed, 7, 0xff, 0xfe, 0xf1];
    for b in &event[..4] {
        assert!(rx.push(*b, Some(command)).is_none());
    }
    assert!(
        matches!(rx.push(event[4],Some(command)),Some(Received::Event(e)) if e.code==7&&e.value==Some(-2))
    );
}

#[test]
fn legacy_versions_and_corrupt_packets_are_handled_without_schema_guessing() {
    for frame in [vec![1, 1, 1, 0, 5, 1, 9], vec![1, 1, 1, 5, 99, 5, 1, 113]] {
        assert!(matches!(
            Command::Read(Query::Version).decode(&frame),
            Some(Reply::Firmware(_))
        ));
    }
    assert!(
        Command::Read(Query::Config)
            .decode(&[1, 3, 6, 0, 10])
            .is_none()
    );
    assert!(Command::Read(Query::Charge).decode(&[101, 101]).is_none());
    assert!(Command::Read(Query::Speed).decode(&[0, 40, 40]).is_none());
}

fn loaded_editor() -> Editor {
    let mut editor = Editor::default();
    editor.synchronize(&View {
        config: Some(configuration(5)),
        state: State::Ready,
        ..View::default()
    });
    editor
}
fn power() -> ButtonEvents {
    ButtonEvents {
        short: 4,
        ..Default::default()
    }
}
fn plus() -> ButtonEvents {
    ButtonEvents {
        pressed: 1,
        ..Default::default()
    }
}

#[test]
fn all_global_and_level_fields_are_reachable_and_editable() {
    let mut editor = loaded_editor();
    let mut seen = Vec::new();
    for group in [
        Group::General,
        Group::Sensors,
        Group::Pas,
        Group::Throttle,
        Group::Shift,
        Group::Other,
    ] {
        editor.group = group;
        for row in editor.rows() {
            if let RowKind::Parameter(p) = row.kind {
                seen.push(p.field);
                assert!(row.value.is_some());
            }
        }
    }
    for field in Field::GLOBAL {
        assert_eq!(seen.contains(&field), field != Field::LegacyDisplay);
    }
    editor.group = Group::Level;
    for bank in 0..2 {
        for level in 0..10 {
            editor.bank = bank;
            editor.level = level;
            assert_eq!(
                editor
                    .rows()
                    .iter()
                    .filter(|r| matches!(r.kind, RowKind::Parameter(_)))
                    .count(),
                12
            );
        }
    }
}

#[test]
fn previous_write_confirmation_does_not_discard_new_edit() {
    let mut editor = loaded_editor();
    editor.group = Group::General;
    editor.step(power());
    editor.step(plus());
    editor.step(power());
    let Some(Request::Motor(Operation::Write { config, revision })) = editor.pending() else {
        panic!("write missing")
    };
    editor.delivered(RequestResult::Accepted);
    let confirmed = View {
        config: Some(config),
        state: State::Verified,
        verified_revision: revision,
        ..View::default()
    };
    editor.synchronize(&confirmed);
    editor.step(power());
    editor.step(plus());
    editor.synchronize(&confirmed);
    assert!(editor.dirty);
    assert_ne!(editor.draft, Some(config));
    editor.step(power());
    editor.synchronize(&confirmed);
    assert!(editor.dirty);
}

#[test]
fn slow_backend_preserves_distinct_pending_edits_and_local_requests() {
    let mut editor = loaded_editor();
    editor.group = Group::General;
    editor.step(power());
    editor.step(plus());
    editor.step(power());
    editor.delivered(RequestResult::Busy);
    editor.group = Group::Tools;
    editor.selected = 0;
    editor.step(power());
    editor.step(plus());
    editor.step(power());
    assert!(matches!(
        editor.pending(),
        Some(Request::Motor(Operation::Write { .. }))
    ));
    editor.delivered(RequestResult::Accepted);
    assert!(matches!(editor.pending(), Some(Request::Range(_))));
    editor.group = Group::Root;
    editor.selected = editor.rows().len() - 1;
    assert!(
        !editor.step(power()),
        "Saving never traps the user in settings"
    );
}

/// Byte-stream peer, not a CPU emulator. FIFO writes and replies are fragmented.
struct Peer {
    client: crate::motor::bbs_fw::BbsFwClient,
    config: Configuration,
    now: u32,
    consumed: usize,
    tx: Vec<u8>,
    rx: std::collections::VecDeque<u8>,
    writes: usize,
    drop_save_ack: bool,
    reject_save: bool,
    error: u8,
    assists: Vec<u8>,
    drop_config: bool,
    range: Option<u16>,
}
impl Peer {
    fn new() -> Self {
        crate::soc::bridge_uart::reset();
        Self {
            client: crate::motor::bbs_fw::BbsFwClient::start(
                0,
                &crate::preferences::Settings::default(),
            ),
            config: configuration(5),
            now: 0,
            consumed: 0,
            tx: Vec::new(),
            rx: Default::default(),
            writes: 0,
            drop_save_ack: false,
            reject_save: false,
            error: 1,
            assists: Vec::new(),
            drop_config: false,
            range: Some(30),
        }
    }
    fn checked(&mut self, mut data: Vec<u8>) {
        data.push(sum(&data));
        self.rx.extend(data);
    }
    fn tick(&mut self) {
        use crate::{motor::client::MotorBackend, soc::bridge_uart as wire};
        self.now += 1;
        if self.now % 16 == 0 {
            wire::advance();
        }
        if let Some(byte) = self.rx.pop_front() {
            wire::inject_bytes(&[byte]);
        }
        self.client.service(self.now, &mut |_| {
            panic!("Motor bytes must not become keys")
        });
        let output = wire::output();
        for chunk in &output[self.consumed..] {
            assert!(chunk.len() <= 15);
            self.tx.extend(chunk);
        }
        self.consumed = output.len();
        loop {
            if self.tx.len() < 2 {
                return;
            }
            let length = match (self.tx[0], self.tx[1]) {
                (1, _) => 3,
                (2, 0xf1) => {
                    if self.tx.len() < 4 {
                        return;
                    }
                    self.tx[3] as usize + 5
                }
                (2, 0xf2) => 3,
                (2, 0xf3) => 5,
                (2, 0xf0) => 4,
                (0x16, 0x1a) => 3,
                (0x16, _) => 4,
                (0x11, 0x24 | 0x22) => 3,
                (0x11, _) => 2,
                _ => panic!("Unexpected request {:?}", self.tx),
            };
            if self.tx.len() < length {
                return;
            }
            let packet: Vec<_> = self.tx.drain(..length).collect();
            match (packet[0], packet[1]) {
                (1, 1) => self.checked(vec![1, 1, 1, 5, 99, 5, 1]),
                (1, 3) => {
                    if self.drop_config {
                        continue;
                    }
                    let mut data = vec![1, 3, 5, 154];
                    data.extend(self.config.bytes());
                    self.checked(data);
                }
                (2, 0xf0) => self.checked(vec![2, 0xf0, packet[2]]),
                (2, 0xf1) => {
                    self.writes += 1;
                    assert_eq!(sum(&packet[..length - 1]), packet[length - 1]);
                    if !self.reject_save {
                        self.config =
                            Configuration::decode(packet[2], &packet[4..length - 1]).unwrap();
                    }
                    if !self.drop_save_ack {
                        self.checked(vec![2, 0xf1, (!self.reject_save) as u8]);
                    }
                }
                (2, 0xf2) => {
                    self.config = configuration(5);
                    self.checked(vec![2, 0xf2, 1]);
                }
                (2, 0xf3) => self.checked(packet[..4].to_vec()),
                (0x11, 0x08) => self.rx.push_back(self.error),
                (0x11, 0x0a) => self.rx.extend([20, 20]),
                (0x11, 0x11) => self.rx.extend([80, 80]),
                (0x11, 0x20) => self.rx.extend([0, 100, 132]),
                (0x11, 0x24) => self.checked(vec![2, 8]), // 52.0 V
                (0x11, 0x31) => self.rx.extend([0x31, 0x31]),
                (0x11, 0x22) => {
                    if let Some(raw) = self.range {
                        self.checked(raw.to_be_bytes().to_vec());
                    }
                }
                (0x16, 0x0b) => self.assists.push(packet[2]),
                (0x16, _) => {}
                _ => panic!("Unhandled request {:?}", packet),
            }
        }
    }
    fn until(&mut self, state: State) {
        for _ in 0..3000 {
            self.tick();
            if self.client.view().state == state {
                return;
            }
        }
        panic!("Expected {:?}, got {:?}", state, self.client.view().state);
    }
}

#[test]
fn startup_preserves_every_native_level_with_each_display_table() {
    use crate::motor::client::MotorBackend;
    let wire_levels = [0, 1, 11, 12, 13, 2, 21, 22, 23, 3];
    for levels in [3, 5, 9] {
        for native in 0..=9 {
            let mut p = Peer::new();
            p.client = crate::motor::bbs_fw::BbsFwClient::start(
                0,
                &crate::preferences::Settings {
                    levels,
                    ..Default::default()
                },
            );
            p.config
                .set(Parameter::global(Field::StartupLevel), native, 1);
            p.until(State::Ready);
            assert!(
                p.assists.is_empty(),
                "No assist command before configuration"
            );
            let display = p.client.take_startup_assist().unwrap();
            assert!(display <= levels);
            assert_eq!(display == 0, native == 0);
            assert_eq!(p.client.take_startup_assist(), None);
            // A lights-only update must retain the exact native startup level.
            p.client.controls(levels, display, true, 0);
            for _ in 0..400 {
                p.tick();
            }
            assert!(!p.assists.is_empty());
            assert!(
                p.assists
                    .iter()
                    .all(|&value| value == wire_levels[native as usize])
            );
            p.client.request(Operation::Read, p.now);
            p.until(State::Ready);
            assert_eq!(p.client.take_startup_assist(), None);
            p.assists.clear();
            p.client.select_assist();
            for _ in 0..300 {
                p.tick();
            }
            let table: &[usize] = match levels {
                3 => &[0, 3, 5, 9],
                5 => &[0, 2, 4, 6, 8, 9],
                _ => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
            };
            assert!(!p.assists.is_empty());
            assert!(
                p.assists
                    .iter()
                    .all(|&value| value == wire_levels[table[display as usize]])
            );
        }
    }
}

#[test]
fn range_temperature_updates_only_controller_telemetry_and_ble_validity() {
    use crate::motor::{bbs_fw::state::RangeMode, client::MotorBackend, mode::MotorProtocol};
    let mut p = Peer::new();
    p.config
        .set(Parameter::global(Field::TemperatureSensors), 1, 1);
    p.range = Some(47);
    p.until(State::Ready);
    p.client.set_range_mode(RangeMode::Temperature);
    for _ in 0..1000 {
        p.tick();
        if p.client
            .status()
            .telemetry
            .controller_temperature_fresh(p.now)
        {
            break;
        }
    }
    let t = &p.client.status().telemetry;
    assert!(t.controller_temperature_fresh(p.now));
    assert_eq!(t.controller_c, 47);
    assert!(!t.motor_temperature_fresh(p.now));
    assert!(!t.range_fresh(p.now));
    let packet = crate::bluetooth::app_telemetry::encode(
        p.client.status(),
        &Default::default(),
        p.now,
        0,
        false,
        MotorProtocol::BbsFw,
    );
    let flags = u32::from_le_bytes(packet[4..8].try_into().unwrap());
    assert_ne!(flags & (1 << 8), 0);
    assert_eq!(flags & ((1 << 7) | (1 << 5)), 0);
    assert_eq!(i16::from_le_bytes(packet[42..44].try_into().unwrap()), 47);

    p.range = None;
    for _ in 0..500 {
        p.tick();
    }
    assert!(
        !p.client
            .status()
            .telemetry
            .controller_temperature_fresh(p.now)
    );
    p.client.set_range_mode(RangeMode::Disabled);
    assert_eq!(
        p.client.status().telemetry.controller_temperature_tick,
        None
    );
    assert_eq!(p.client.view().range_value, None);
}

#[test]
fn range_temperature_respects_motor_units_and_does_not_accept_a_previous_mode_reply() {
    use crate::motor::{bbs_fw::state::RangeMode, client::MotorBackend};
    let mut p = Peer::new();
    p.config
        .set(Parameter::global(Field::TemperatureSensors), 1, 1);
    p.config.set(Parameter::global(Field::Units), 1, 1);
    p.range = Some(166); // The motor's imperial encoding of 40 C.
    p.until(State::Ready);
    p.client.set_range_mode(RangeMode::Temperature);
    for _ in 0..1000 {
        p.tick();
        if p.client
            .status()
            .telemetry
            .controller_temperature_fresh(p.now)
        {
            break;
        }
    }
    assert_eq!(p.client.status().telemetry.controller_c, 40);
    assert!(
        p.client
            .status()
            .telemetry
            .controller_temperature_fresh(p.now)
    );

    p.client.set_range_mode(RangeMode::Disabled);
    p.client.set_range_mode(RangeMode::Temperature);
    let old_count = crate::soc::bridge_uart::output().len();
    for _ in 0..1000 {
        p.tick();
        if crate::soc::bridge_uart::output()[old_count..]
            .iter()
            .any(|bytes| bytes == &[0x11, 0x22, 0x33])
        {
            break;
        }
    }
    assert!(
        !p.rx.is_empty(),
        "The old Range response must still be in flight"
    );
    p.client.set_range_mode(RangeMode::Current);
    for _ in 0..3 {
        p.tick();
    }
    assert_eq!(p.client.view().range_value, None);
    assert_eq!(
        p.client.status().telemetry.controller_temperature_tick,
        None
    );
}

#[test]
fn range_current_enriches_measured_telemetry_but_never_uses_requested_current() {
    use crate::motor::{bbs_fw::state::RangeMode, client::MotorBackend};
    let mut p = Peer::new();
    p.range = Some(123);
    p.until(State::Ready);
    p.client.set_range_mode(RangeMode::Current);
    p.client.controls(5, 0, true, 0);
    for _ in 0..1000 {
        p.tick();
        if p.client.status().telemetry.current == 1230 {
            break;
        }
    }
    let t = &p.client.status().telemetry;
    assert!(t.electric_fresh(p.now));
    assert_eq!(t.current, 1230);
    assert_eq!(t.controller_temperature_tick, None);
    assert_eq!(t.motor_temperature_tick, None);
    assert_eq!(
        p.client
            .status()
            .battery_info
            .measurements
            .unwrap()
            .value
            .current_ma,
        Some(12300)
    );

    p.client.controls(5, 0, false, 0);
    p.tick();
    assert_eq!(
        p.client.status().telemetry.current,
        1000,
        "Use the separate actual-current reply while Range reports the requested current"
    );
    p.client.set_range_mode(RangeMode::Disabled);
    assert_eq!(p.client.status().telemetry.current, 1000);
}

#[test]
fn lights_used_for_sport_selection_do_not_make_range_a_measured_current() {
    use crate::motor::{bbs_fw::state::RangeMode, client::MotorBackend};
    let mut p = Peer::new();
    p.config.set(Parameter::global(Field::ModeSelection), 2, 1);
    p.range = Some(380);
    p.until(State::Ready);
    p.client.set_range_mode(RangeMode::Current);
    p.client.controls(5, 0, true, 0);
    for _ in 0..1000 {
        p.tick();
    }
    assert_eq!(p.client.view().range_value, Some(380));
    assert_eq!(p.client.status().telemetry.current, 1000);
}

#[test]
fn explicit_zero_selection_wins_over_late_startup_configuration() {
    use crate::motor::client::MotorBackend;
    let mut p = Peer::new();
    p.config.set(Parameter::global(Field::StartupLevel), 7, 1);
    p.client.controls(5, 0, false, 0);
    p.client.select_assist();
    p.until(State::Ready);
    for _ in 0..300 {
        p.tick();
    }
    assert_eq!(p.client.take_startup_assist(), None);
    assert!(p.assists.iter().all(|&value| value == 0));
}

#[test]
fn missing_startup_configuration_does_not_send_zero_but_stop_does() {
    use crate::motor::client::MotorBackend;
    let mut p = Peer::new();
    p.drop_config = true;
    for _ in 0..2000 {
        p.tick();
    }
    assert!(p.assists.is_empty());
    p.client.stop();
    for _ in 0..200 {
        p.tick();
    }
    assert_eq!(p.assists, [0]);
    assert!(p.client.status().stopped);
}

#[test]
#[cfg(feature = "board-uart")]
fn dashboard_reports_explicit_assist_selection_even_at_zero() {
    use crate::ui::model::{Actions, UiModel};
    let mut prefs = crate::preferences::Preferences::default();
    prefs.settings.motor_protocol = crate::motor::mode::MotorProtocol::BbsFw;
    let mut model = UiModel::new(prefs);
    let action = model.step(
        ButtonEvents {
            short: 2,
            ..Default::default()
        },
        0,
    );
    assert_eq!(model.assist, 0);
    assert!(action.contains(Actions::ASSIST_INTENT | Actions::CONTROLS));
    let action = model.step(
        ButtonEvents {
            long: 1,
            ..Default::default()
        },
        1,
    );
    assert!(action.contains(Actions::CONTROLS));
    assert!(!action.contains(Actions::ASSIST_INTENT));
}

#[test]
fn full_config_write_at_nonzero_assist_is_serialized_and_verified() {
    use crate::motor::client::MotorBackend;
    let mut p = Peer::new();
    p.until(State::Ready);
    p.client.controls(9, 7, true, 1);
    for _ in 0..400 {
        p.tick();
    }
    assert!(p.client.status().telemetry.speed > 0);
    let mut c = p.config;
    c.set(Parameter::global(Field::MaxSpeed), 42, 1);
    assert_eq!(
        p.client.request(
            Operation::Write {
                config: c,
                revision: 9
            },
            p.now
        ),
        RequestResult::Accepted
    );
    p.until(State::Verified);
    assert_eq!(p.client.view().config, Some(c));
    assert_eq!(p.client.view().verified_revision, 9);
    assert_eq!(p.client.status().assist, 7);
    assert_eq!(p.writes, 1);
    assert_eq!(p.client.status().malformed, 0);
    p.client.stop();
    for _ in 0..150 {
        p.tick();
        if p.client.status().stopped {
            break;
        }
    }
    assert!(p.client.status().stopped);
}

#[test]
fn lost_write_ack_reads_back_without_repeating_flash_write() {
    let mut p = Peer::new();
    p.until(State::Ready);
    p.drop_save_ack = true;
    let mut c = p.config;
    c.set(Parameter::global(Field::MaxSpeed), 43, 1);
    assert_eq!(
        p.client.request(
            Operation::Write {
                config: c,
                revision: 1
            },
            p.now
        ),
        RequestResult::Accepted
    );
    p.until(State::Unconfirmed);
    assert_eq!(p.client.view().config, Some(c));
    assert_eq!(
        p.writes, 1,
        "A lost ACK must never cause an automatic EEPROM rewrite"
    );
}

#[test]
fn rejected_write_and_calibration_remain_distinct_from_success() {
    let mut p = Peer::new();
    p.until(State::Ready);
    p.reject_save = true;
    assert_eq!(
        p.client.request(
            Operation::Write {
                config: p.config,
                revision: 2
            },
            p.now
        ),
        RequestResult::Accepted
    );
    p.until(State::Rejected);
    assert_eq!(
        p.client.request(Operation::Calibrate(5200), p.now),
        RequestResult::Accepted
    );
    p.until(State::Verified);
    assert_eq!(p.client.view().calibration, Some(5200));
    assert_eq!(
        p.client.view().verified_revision,
        0,
        "Calibration is not a config write confirmation"
    );
}

#[test]
fn lvc_fault_is_not_hidden_and_battery_has_only_supported_fields() {
    use crate::motor::client::MotorBackend;
    let mut p = Peer::new();
    p.until(State::Ready);
    p.error = 6;
    for _ in 0..400 {
        p.tick();
    }
    assert_eq!(p.client.status().telemetry.error, 6);
    let battery = &p.client.status().battery_info;
    assert_eq!(battery.row_count(), 3);
    let data = battery.measurements.unwrap().value;
    assert_eq!(data.voltage_uv, Some(52_000_000));
    assert_eq!(data.current_ma, Some(10_000));
    assert_eq!(data.relative_percent, Some(80));
    assert_eq!(data.cycles, None);
    p.error = 3;
    for _ in 0..400 {
        p.tick();
    }
    assert_eq!(p.client.status().telemetry.error, 0);
}

#[test]
fn reset_and_event_log_commands_remain_available_with_assist_enabled() {
    use crate::motor::client::MotorBackend;
    let mut p = Peer::new();
    p.until(State::Ready);
    p.client.controls(5, 4, false, 0);
    assert_eq!(
        p.client.request(Operation::Log(true), p.now),
        RequestResult::Accepted
    );
    p.until(State::Ready);
    assert_eq!(p.client.view().log_enabled, Some(true));
    assert_eq!(
        p.client.request(Operation::Reset, p.now),
        RequestResult::Accepted
    );
    p.until(State::Ready);
    assert_eq!(p.client.view().reset_serial, 1);
    assert!(p.client.view().restart_required);
    assert_eq!(p.client.status().assist, 4);
}

#[cfg(feature = "board-uart")]
#[test]
fn protocol_specific_menu_opens_without_can_parameter_blocks_or_neutral_checks() {
    use crate::{
        motor::mode::MotorProtocol,
        preferences::Preferences,
        ui::{
            data::Item,
            model::{Page, UiModel, View as Screen},
        },
    };
    let mut prefs = Preferences::default();
    prefs.settings.motor_protocol = MotorProtocol::BbsFw;
    let mut model = UiModel::new(prefs);
    model.assist = 5;
    model.motor_busy = true;
    model.navigation.view = Screen::Menu;
    model.enter(Page::Motor);
    assert!(
        !(0..model.count())
            .any(|i| matches!(model.item(i), Item::Advanced | Item::Limit | Item::Wheel))
    );
    model.navigation.selected = (0..model.count())
        .find(|i| model.item(*i) == Item::BbsSettings)
        .unwrap();
    model.step(power(), 0);
    assert_eq!(model.navigation.view, Screen::BbsSettings);
    assert!(matches!(
        model.bbs.pending(),
        Some(Request::Motor(Operation::Read))
    ));
    model.bbs.group = Group::General;
    assert!(model.bbs.rows().iter().all(|r| r.value.is_none()));
    model.bbs.step(power());
    assert!(!model.bbs.editing);
}
#[test]
fn range_disabled_sensors_are_unavailable() {
    use crate::motor::{bbs_fw::state::RangeMode, client::MotorBackend};
    let mut p = Peer::new();
    assert_eq!(
        p.config.get(Parameter::global(Field::TemperatureSensors)),
        Some(0)
    );
    p.range = Some(0);
    p.until(State::Ready);
    p.client.set_range_mode(RangeMode::Temperature);
    for _ in 0..1000 {
        p.tick();
    }
    assert!(
        !p.client
            .status()
            .telemetry
            .controller_temperature_fresh(p.now),
        "No enabled sensor, but telemetry reports {:?} C",
        p.client.status().telemetry.controller_c
    );
    assert_eq!(p.client.view().range_value, None);

    // A real zero is available when a supported sensor is enabled.
    p.config
        .set(Parameter::global(Field::TemperatureSensors), 1, 1);
    assert_eq!(
        p.client.request(Operation::Read, p.now),
        RequestResult::Accepted
    );
    p.until(State::Ready);
    for _ in 0..600 {
        p.tick();
    }
    assert!(
        p.client
            .status()
            .telemetry
            .controller_temperature_fresh(p.now)
    );
    assert_eq!(p.client.status().telemetry.controller_c, 0);
}

#[test]
fn range_units_not_trusted_after_failed_readback() {
    use crate::motor::{bbs_fw::state::RangeMode, client::MotorBackend};
    let mut p = Peer::new();
    p.config
        .set(Parameter::global(Field::TemperatureSensors), 1, 1);
    p.range = Some(20);
    p.until(State::Ready);
    p.client.set_range_mode(RangeMode::Temperature);
    for _ in 0..400 {
        p.tick();
    }
    let mut config = p.config;
    config.set(Parameter::global(Field::Units), 1, 1);
    p.drop_config = true;
    p.range = Some(108); // Motor's imperial Range encoding for 20 C.
    assert_eq!(
        p.client.request(
            Operation::Write {
                config,
                revision: 1
            },
            p.now
        ),
        RequestResult::Accepted
    );
    p.until(State::Timeout);
    assert_eq!(p.config.get(Parameter::global(Field::Units)), Some(1));
    assert_eq!(
        p.client
            .view()
            .config
            .unwrap()
            .get(Parameter::global(Field::Units)),
        Some(0)
    );
    for _ in 0..600 {
        p.tick();
    }
    let t = &p.client.status().telemetry;
    assert!(!t.controller_temperature_fresh(p.now));
    assert_eq!(p.client.view().range_value, None);
    p.drop_config = false;
    assert_eq!(
        p.client.request(Operation::Read, p.now),
        RequestResult::Accepted
    );
    p.until(State::Verified);
    for _ in 0..600 {
        p.tick();
    }
    let t = &p.client.status().telemetry;
    assert!(t.controller_temperature_fresh(p.now));
    assert_eq!(t.controller_c, 20);
}
