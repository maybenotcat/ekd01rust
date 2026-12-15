//! Stock motor protocol fixtures, not a CPU emulator.
use crate::motor::{
    bafang_can::transfer::RequestResult,
    bafang_uart::{settings::*, transaction::Session},
};

fn basic() -> Block {
    let mut bytes = [0; 24];
    bytes[0] = 41;
    bytes[1] = 30;
    bytes[22] = 52;
    bytes[23] = 1;
    Block::from_bytes(Group::Basic, &bytes).unwrap()
}
fn reply(block: Block) -> Vec<u8> {
    let mut frame = vec![block.group as u8, block.bytes().len() as u8];
    frame.extend_from_slice(block.bytes());
    frame.push(frame.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)));
    frame
}
fn send(session: &mut Session, now: u32) -> Vec<u8> {
    let mut frame = Vec::new();
    while !session.receiving() {
        assert!(session.transmit(now, |bytes| {
            assert!(bytes.len() <= 15);
            frame.extend_from_slice(bytes);
            true
        }));
    }
    frame
}
fn load(session: &mut Session, block: Block) {
    assert_eq!(
        session.request(Operation::Read(block.group)),
        RequestResult::Accepted
    );
    assert_eq!(send(session, 0), [0x11, block.group as u8]);
    for byte in reply(block) {
        session.push(byte);
    }
    assert_eq!(session.view.state, State::Ready);
}
#[test]
fn stock_reads_are_fragmented_counted_and_checksum_validated() {
    for group in [Group::Basic, Group::Pas, Group::Throttle, Group::Vendor] {
        let block = Block::from_bytes(group, &vec![0; group.length()]).unwrap();
        let mut session = Session::default();
        load(&mut session, block);
        assert_eq!(session.view.block, Some(block));
        assert!(!session.busy());
    }
    let mut session = Session::default();
    session.request(Operation::Read(Group::Basic));
    send(&mut session, 0);
    let mut bad = reply(basic());
    *bad.last_mut().unwrap() ^= 1;
    for byte in bad {
        session.push(byte);
    }
    assert_eq!(session.view.state, State::Invalid);
    assert!(session.view.block.is_none());
    session.request(Operation::Read(Group::Basic));
    send(&mut session, 1);
    for byte in [0x52, 23] {
        session.push(byte);
    }
    assert_eq!(session.view.state, State::Invalid);
}
#[test]
fn stock_reads_accept_both_checksum_variants() {
    // Read examples from https://github.com/philippsandhaus/bafang-python
    let packets: &[(Group, &[u8])] = &[
        (Group::General, &[
            0x51, 0x10, 0x48, 0x5a, 0x58, 0x54, 0x53, 0x5a, 0x5a, 0x36,
            0x32, 0x32, 0x32, 0x30, 0x31, 0x31, 0x01, 0x14, 0x1b,
        ]),
        (Group::Basic, &[
            0x52, 0x18, 0x1f, 0x0f, 0x00, 0x1c, 0x25, 0x2e, 0x37, 0x40,
            0x49, 0x52, 0x5b, 0x64, 0x64, 0x64, 0x64, 0x64, 0x64, 0x64,
            0x64, 0x64, 0x64, 0x64, 0x34, 0x01, 0xdf,
        ]),
        (Group::Pas, &[
            0x53, 0x0b, 0x03, 0xff, 0xff, 0x64, 0x06, 0x14, 0x0a, 0x19,
            0x08, 0x14, 0x14, 0x27,
        ]),
        (Group::Throttle, &[
            0x54, 0x06, 0x0b, 0x23, 0x00, 0x03, 0x11, 0x14, 0xac,
        ]),
    ];
    for &(group, packet) in packets {
        let block = Block::from_bytes(group, &packet[2..packet.len() - 1]).unwrap();
        let standard = reply(block);
        for bytes in [packet, standard.as_slice()] {
            let mut session = Session::default();
            session.request(Operation::Read(group));
            send(&mut session, 0);
            for &byte in bytes {
                session.push(byte);
            }
            assert_eq!(session.view.state, State::Ready);
            assert_eq!(session.view.block, Some(block));
        }
        let mut session = Session::default();
        session.request(Operation::Read(group));
        send(&mut session, 0);
        for &byte in &packet[..packet.len() - 1] {
            session.push(byte);
        }
        session.push(packet[packet.len() - 1] ^ 0x80);
        assert_eq!(session.view.state, State::Invalid);
        assert!(session.view.block.is_none());
    }
}
#[test]
fn extended_basic_reply_checks_the_whole_frame_and_disallows_writes() {
    let mut session = Session::default();
    let block = basic();
    let mut frame = vec![0x52, 25];
    frame.extend_from_slice(block.bytes());
    frame.push(0xa5);
    frame.push(frame.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)));

    session.request(Operation::Read(Group::Basic));
    send(&mut session, 0);
    for &byte in &frame[..frame.len() - 1] {
        session.push(byte);
    }
    assert!(session.receiving());
    session.push(*frame.last().unwrap());
    assert_eq!(session.view.state, State::Ready);
    assert_eq!(session.view.block, Some(block));
    assert!(session.view.extended_reply);
    assert_eq!(
        session.request(Operation::Write { block, revision: session.view.revision }),
        RequestResult::Invalid
    );

    session.request(Operation::Read(Group::Basic));
    send(&mut session, 1);
    frame[26] ^= 1;
    for byte in frame {
        session.push(byte);
    }
    assert_eq!(session.view.state, State::Invalid);
}
#[test]
fn general_request_matches_programming_tool_and_sets_motor_limits() {
    let mut session = Session::default();
    assert_eq!(session.request(Operation::Read(Group::General)), RequestResult::Accepted);
    assert_eq!(send(&mut session, 0), [0x11, 0x51, 0x04, 0xb0, 0x05]);
    let general = Block::from_bytes(Group::General, b"SZBFSW06225021\x01\x19").unwrap();
    for byte in reply(general) {
        session.push(byte);
    }
    assert_eq!(session.view.general, Some(general));
    assert_eq!(Field::MaximumCurrent.bounds(session.view.limits()), (0, 25));
    assert_eq!(Field::LowVoltage.bounds(session.view.limits()), (28, 32));
    load(&mut session, basic());
    assert_eq!(session.view.general, Some(general));
}

#[test]
fn firmware_version_keeps_the_declared_payload_length() {
    let mut session = Session::default();
    for len in [0, 7, 19, 255] {
        let version = vec![b'X'; len];
        let block = Block::from_bytes(Group::Identification, &version).unwrap();
        load(&mut session, block);
        assert_eq!(session.view.block.unwrap().bytes(), version);
        assert!(!session.view.extended_reply);
    }
}

#[test]
fn stock_identity_selects_only_the_verified_compiled_current_cap() {
    for (name, cap) in [
        (b"CRR10E4830E105001.1" as &[u8], Some(30)),
        (b"CRR10E5228E105022.1", Some(28)),
        (b"???????????????????", None),
    ] {
        let mut session = Session::default();
        load(
            &mut session,
            Block::from_bytes(Group::Identification, name).unwrap(),
        );
        assert_eq!(session.view.current_cap, cap);
    }
}
#[test]
fn stock_write_requires_readback_and_revision_then_verifies_full_block() {
    let mut session = Session::default();
    let original = basic();
    let mut block = original;
    assert!(block.set(Field::LowVoltage, 42, 30));
    assert_eq!(
        session.request(Operation::Write { block, revision: 0 }),
        RequestResult::Invalid
    );
    load(&mut session, original);
    let revision = session.view.revision;
    assert_eq!(
        session.request(Operation::Write {
            block,
            revision: revision + 1
        }),
        RequestResult::Invalid
    );
    assert_eq!(
        session.request(Operation::Write { block, revision }),
        RequestResult::Accepted
    );
    let frame = send(&mut session, 10);
    assert_eq!(&frame[..3], &[0x16, 0x52, 24]);
    assert_eq!(&frame[3..27], block.bytes());
    assert_eq!(
        frame[27],
        frame[1..27].iter().fold(0u8, |s, b| s.wrapping_add(*b))
    );
    for byte in [0x52, 24, 0x6a] {
        session.push(byte);
    }
    assert_eq!(session.view.state, State::Verifying);
    assert_eq!(send(&mut session, 40), [0x11, 0x52]);
    for byte in reply(block) {
        session.push(byte);
    }
    assert_eq!(session.view.state, State::Verified);
    assert!(!session.busy());
}
#[test]
fn stock_rejected_write_and_mismatched_readback_are_not_reported_saved() {
    let mut session = Session::default();
    let original = basic();
    load(&mut session, original);
    let mut block = original;
    block.set(Field::SensorPulses, 2, 30);
    let operation = Operation::Write {
        block,
        revision: session.view.revision,
    };
    session.request(operation);
    send(&mut session, 1);
    for b in [0x52, 23, 0x69] {
        session.push(b);
    }
    assert_eq!(session.view.state, State::Invalid);
    assert_eq!(session.view.error_field, Some(23));
    session.request(operation);
    send(&mut session, 2);
    for b in [0x52, 24, 0x6a] {
        session.push(b);
    }
    send(&mut session, 3);
    for b in reply(original) {
        session.push(b);
    }
    assert_eq!(session.view.state, State::Mismatch);
    assert_eq!(session.view.block, Some(original));
}

#[test]
fn stock_lost_write_ack_triggers_readback_without_repeating_eeprom_write() {
    let mut session = Session::default();
    load(&mut session, basic());
    let mut block = basic();
    block.set(Field::SensorPulses, 2, 30);
    session.request(Operation::Write {
        block,
        revision: session.view.revision,
    });
    send(&mut session, 10);
    assert!(session.timeout(394));
    assert_eq!(session.view.state, State::Verifying);
    assert_eq!(send(&mut session, 426), [0x11, 0x52]);
    for b in reply(block) {
        session.push(b);
    }
    assert_eq!(session.view.state, State::Verified);
}

#[test]
fn stock_transmit_backpressure_never_duplicates_a_partial_frame() {
    let mut session = Session::default();
    load(&mut session, basic());
    let mut block = basic();
    block.set(Field::SensorPulses, 2, 30);
    session.request(Operation::Write {
        block,
        revision: session.view.revision,
    });
    let mut bytes = Vec::new();
    assert!(session.transmit(10, |chunk| {
        assert_eq!(chunk.len(), 15);
        bytes.extend_from_slice(chunk);
        true
    }));
    assert!(session.transmitting());
    assert!(!session.receiving());
    assert!(!session.transmit(11, |chunk| {
        assert_eq!(chunk.len(), 13);
        false
    }));
    assert!(session.transmit(25, |chunk| {
        assert_eq!(chunk.len(), 13);
        bytes.extend_from_slice(chunk);
        true
    }));
    assert!(session.receiving());
    let mut expected = [0; MAX_DATA + 4];
    let length = block.write_frame(&mut expected).unwrap();
    assert_eq!(bytes, &expected[..length]);
}
#[test]
fn stock_fields_preserve_untouched_values_and_never_index_outside_a_block() {
    let original = basic();
    let mut edited = original;
    assert_eq!(edited.get(Field::LevelCurrent(255)), None);
    assert!(!edited.set(Field::LevelSpeed(255), 10, 30));
    assert!(!edited.set(Field::MaximumCurrent, 31, 30));
    // A 30A stored value is preserved when only another field changes, even
    // before identity has identified the firmware's cap.
    edited.set(Field::SensorPulses, 3, 28);
    assert!(edited.valid_patch(&original, 28));
    let vendor = Block::from_bytes(Group::Vendor, &[0; 71]).unwrap();
    assert!(vendor.write_frame(&mut [0; MAX_DATA + 4]).is_none());
    for group in [Group::Basic, Group::Pas, Group::Throttle] {
        for offset in 0..group.length() {
            let field = Field::at(group, offset).unwrap();
            assert_eq!(field.offset(), offset);
        }
    }
    assert_eq!(Field::PasLevel.adjusted(9, 1, 30), 255);
    assert_eq!(Field::PasSpeed.adjusted(255, -1, 30), 40);
}
#[test]
fn calibration_actions_have_stock_framing_and_are_not_retried_on_timeout() {
    let mut session = Session::default();
    assert_eq!(
        session.request(Operation::Calibrate(CalibrationAction::Increase)),
        RequestResult::Invalid
    );
    session.request(Operation::Calibrate(CalibrationAction::Read));
    assert_eq!(send(&mut session, 0), [0x12, 0xfe, 1, 0x11]);
    let mut response = vec![0x12, 0xfe, 1, 0xfe, 0xff, 0x14, 0x20, 80];
    response.push(response.iter().fold(0u8, |s, b| s.wrapping_add(*b)));
    for b in response {
        session.push(b);
    }
    assert_eq!(
        session.view.calibration,
        Some(Calibration {
            saved: -2,
            current: -1
        })
    );
    session.request(Operation::Calibrate(CalibrationAction::Increase));
    assert_eq!(send(&mut session, 1), [0x12, 0xfe, 2, 0x12]);
    session.timeout(385);
    assert_eq!(session.view.state, State::Timeout);
    assert!(!session.transmit(386, |_| panic!("Must not replay an increment")));
}
#[test]
fn settings_and_telemetry_use_one_uart_and_allow_nonzero_assist() {
    use crate::{
        motor::{bafang_uart::BafangUartClient, client::MotorBackend},
        preferences::Settings,
        soc::bridge_uart as wire,
    };
    wire::reset();
    let mut client = BafangUartClient::start(0, &Settings::default());
    client.controls(5, 3, false, 0);
    assert_eq!(
        client.stock_request(Operation::Read(Group::Basic), 0),
        RequestResult::Accepted
    );
    let mut consumed = 0;
    let mut request_seen = false;
    let mut done = false;
    for now in 0..300 {
        wire::advance();
        client.service(now, &mut |_| {});
        let output = wire::output();
        for packet in &output[consumed..] {
            if packet == &[0x11, 0x52] {
                request_seen = true;
            } else if request_seen && !done {
                panic!("Interleaved telemetry/control request: {packet:?}");
            }
        }
        consumed = output.len();
        if request_seen && !done {
            let bytes = reply(basic());
            // Deliberately leave a whole poll interval without a reply first.
            if now == 50 {
                wire::inject_bytes(&bytes);
                done = true;
            }
        }
        if client.stock_view().unwrap().state == State::Ready {
            break;
        }
    }
    assert!(request_seen && done);
    assert_eq!(client.stock_view().unwrap().state, State::Ready);
    assert_eq!(client.status().assist, 3);
    assert!(!client.busy());
    assert_eq!(
        crate::motor::bafang_uart::codec::assist(5, 0, true),
        [0x16, 0x0b, 6, 0x27]
    );
}

#[test]
fn stock_editor_reads_before_editing_preserves_the_block_and_can_always_leave() {
    use crate::{
        input::ButtonEvents,
        ui::bafang_uart::{Editor, Kind, Page},
    };
    let power = ButtonEvents {
        short: 4,
        ..Default::default()
    };
    let plus = ButtonEvents {
        pressed: 1,
        ..Default::default()
    };
    let mut editor = Editor::default();
    editor.open();
    assert_eq!(
        editor.pending(),
        Some(Operation::Read(Group::General))
    );
    editor.delivered(RequestResult::Accepted);
    editor.synchronize(&View {
        state: State::Timeout,
        ..View::default()
    });
    // Enter Basic, but power on a field cannot edit an unread block.
    editor.step(power);
    assert!(editor.page == Page::Basic);
    assert_eq!(editor.pending(), Some(Operation::Read(Group::Basic)));
    editor.step(power);
    assert!(!editor.editing);
    editor.delivered(RequestResult::Accepted);
    editor.synchronize(&View {
        state: State::Ready,
        group: Some(Group::Basic),
        block: Some(basic()),
        revision: 7,
        current_cap: Some(30),
        ..View::default()
    });
    editor.step(power);
    assert!(editor.editing);
    editor.step(plus);
    editor.step(power);
    let Some(Operation::Write { block, revision }) = editor.pending() else {
        panic!("Missing automatic save")
    };
    assert_eq!(revision, 7);
    assert_eq!(block.get(Field::LowVoltage), Some(42));
    assert_eq!(&block.bytes()[1..], &basic().bytes()[1..]);
    editor.delivered(RequestResult::Accepted);
    editor.synchronize(&View {
        state: State::Timeout,
        group: Some(Group::Basic),
        block: Some(basic()),
        revision: 7,
        ..View::default()
    });
    editor.selected = editor
        .rows()
        .iter()
        .position(|row| matches!(row.kind, Kind::Back))
        .unwrap();
    assert!(editor.step(power));
    assert!(editor.page == Page::Root);
    editor.selected = editor
        .rows()
        .iter()
        .position(|row| matches!(row.kind, Kind::Back))
        .unwrap();
    assert!(!editor.step(power));
}

#[test]
fn stock_editor_exposes_all_writable_fields_without_bbs_or_can_blocks() {
    use crate::{
        input::ButtonEvents,
        ui::bafang_uart::{Editor, Kind, Page},
    };
    let mut editor = Editor::default();
    let power = ButtonEvents {
        short: 4,
        ..Default::default()
    };
    for (page, group, fields) in [
        (Page::Basic, Group::Basic, 4),
        (Page::Current, Group::Basic, 10),
        (Page::Speed, Group::Basic, 10),
        (Page::Pas, Group::Pas, 11),
        (Page::Throttle, Group::Throttle, 6),
    ] {
        editor.page = Page::Root;
        editor.selected = editor
            .rows()
            .iter()
            .position(|row| matches!(row.kind,Kind::Page(p) if p==page))
            .unwrap();
        editor.step(power);
        assert_eq!(editor.pending(), Some(Operation::Read(group)));
        assert_eq!(
            editor
                .rows()
                .iter()
                .filter(|row| matches!(row.kind, Kind::Field(_)))
                .count(),
            fields
        );
        editor.delivered(RequestResult::Accepted);
        editor.synchronize(&View {
            state: State::Timeout,
            ..View::default()
        });
    }
}

#[test]
fn stock_editor_does_not_save_reverted_edits_or_unconfirmed_calibration() {
    use crate::{
        input::ButtonEvents,
        ui::bafang_uart::{Editor, Page},
    };
    let plus = ButtonEvents {
        pressed: 1,
        ..Default::default()
    };
    let minus = ButtonEvents {
        pressed: 2,
        ..Default::default()
    };
    let mut editor = Editor::default();
    editor.page = Page::Basic;
    editor.synchronize(&View {
        state: State::Ready,
        group: Some(Group::Basic),
        block: Some(basic()),
        revision: 1,
        ..View::default()
    });
    editor.editing = true;
    editor.step(plus);
    editor.step(minus);
    editor.finish_edit();
    assert!(editor.pending().is_none());

    editor.page = Page::Calibration;
    let status = View {
        state: State::Ready,
        calibration: Some(Calibration {
            saved: 0,
            current: 0,
        }),
        ..View::default()
    };
    editor.synchronize(&status);
    editor.editing = true;
    editor.step(plus);
    assert_eq!(
        editor.pending(),
        Some(Operation::Calibrate(CalibrationAction::Increase))
    );
    editor.delivered(RequestResult::Accepted);
    editor.finish_edit();
    assert!(
        editor.pending().is_none(),
        "Do not persist before the increment is confirmed"
    );
    editor.synchronize(&View {
        state: State::Timeout,
        ..status
    });
    editor.synchronize(&status);
    assert!(
        editor.pending().is_none(),
        "A failed increment must not schedule an automatic save later"
    );

    editor.editing = true;
    editor.step(plus);
    editor.delivered(RequestResult::Accepted);
    editor.finish_edit();
    editor.synchronize(&View {
        calibration: Some(Calibration {
            saved: 0,
            current: 1,
        }),
        ..status
    });
    assert_eq!(
        editor.pending(),
        Some(Operation::Calibrate(CalibrationAction::Save))
    );
}
