use crate::motor::{bafang_uart::codec as bf, tongsheng::codec as tse, uart_support::*};

fn response(query: bf::Query) -> Vec<u8> {
    use bf::Query;
    let mut data = vec![0u8; query.expected_length(1).unwrap()];
    if query.response_length() == 0 {
        data[0] = 1;
    }
    match query {
        Query::WheelRate => data[2] = 0x20,
        Query::LightState => data[2] = 0x1b,
        Query::SettingsAck => data[0] = 0x23,
        Query::Block61 => *data.last_mut().unwrap() = 1,
        _ => {}
    }
    data
}

#[test]
fn every_original_bafang_response_passes_through_the_serialized_owner() {
    use crate::motor::bafang_can::transfer::RequestResult;
    use crate::{
        motor::{bafang_uart::BafangUartClient, client::MotorBackend},
        preferences::Settings,
        soc::bridge_uart as wire,
    };
    wire::reset();
    let mut client = BafangUartClient::start(0, &Settings::default());
    for q in bf::Query::ALL {
        assert_eq!(client.request(q), RequestResult::Accepted);
    }
    let mut consumed = 0;
    let mut completed = false;
    for now in 0..2000 {
        wire::advance();
        client.service(now, &mut |_| panic!("Motor responses are not keys"));
        let output = wire::output();
        for packet in &output[consumed..] {
            if let Some(query) = bf::Query::ALL.into_iter().find(|q| q.request() == packet) {
                wire::inject_bytes(&response(query));
            }
        }
        consumed = output.len();
        if bf::Query::ALL
            .into_iter()
            .all(|q| client.responses().get(q).is_some())
        {
            completed = true;
            break;
        }
    }
    assert!(
        completed,
        "A queued descriptor was starved or its response was lost"
    );
    assert_eq!(client.status().malformed, 0);
    client.controls(5, 1, false, 0);
    assert_eq!(
        client.request(bf::Query::SettingsAck),
        RequestResult::NeedsNeutral
    );
    assert_eq!(
        client.write_byte(bf::ByteSetting::Value0c, 1, 2000),
        RequestResult::NeedsNeutral
    );
    client.stop();
    assert_eq!(client.request(bf::Query::WheelRate), RequestResult::Invalid);
}

#[test]
fn speed_filters_follow_original_rounding_and_stop_rules() {
    let mut bf = bf::SpeedDecoder::default();
    assert_eq!(bf.update(1000), 1000);
    assert_eq!(bf.update(2000), 1500);
    assert_eq!(bf.update(0), 1000);
    assert_eq!(bf.update(0), 750);
    assert_eq!(bf.update(0), 500);
    assert_eq!(bf.update(0), 0);
    let mut tse = tse::SpeedDecoder::default();
    let mut reply = tse::Reply {
        battery_code: 12,
        power_raw: 0,
        error: Some(0),
        half_ms_period: 500,
    };
    assert_eq!(tse.update(&reply, 260), 740);
    reply.half_ms_period = 250;
    assert_eq!(tse.update(&reply, 260), 1110);
    reply.half_ms_period = 0;
    assert_eq!(tse.update(&reply, 260), 0);
    reply.half_ms_period = 0x700;
    assert_eq!(tse.update(&reply, 260), 0);
    reply.half_ms_period = 500;
    assert_eq!(tse.update(&reply, 260), 990);
}

#[test]
fn uart_link_timeout_preserves_motor_fault_and_wraps_safely() {
    let mut t = crate::telemetry::Telemetry::default();
    let mut link = LinkState::new(u32::MAX - 100);
    link.motor_error(&mut t, 0x21);
    link.service(282, &mut t);
    assert_eq!(t.error, 0x21);
    link.service(283, &mut t);
    assert_eq!(t.error, 0x30);
    let serial = t.error_serial;
    link.service(284, &mut t);
    assert_eq!(t.error_serial, serial);
    link.activity(285, &mut t);
    assert_eq!(t.error, 0x21);
    link.motor_error(&mut t, 0);
    assert_eq!(t.error, 0);
    assert_eq!(&t.errors[..3], &[0x21, 0x30, 0x21]);
}

#[test]
fn uart_cadence_does_not_accumulate_rounding_drift() {
    for ms in [100, 200] {
        let mut clock = Cadence::new(ms);
        let mut now = u32::MAX - 50;
        let start = now;
        for _ in 0..1000 {
            now = clock.after(now);
        }
        assert_eq!(now.wrapping_sub(start), ms * 128);
    }
    assert_eq!(circumference(50), 398);
    assert_eq!(circumference(350), 2792);
}

#[test]
fn all_original_bafang_descriptors_have_bounded_fragmented_responses() {
    use bf::{Pending, Query, Reply};
    for query in Query::ALL {
        let data = response(query);
        let mut pending = Pending::new(query, 0);
        for (index, byte) in data.iter().enumerate() {
            assert_eq!(pending.push(*byte), index + 1 == data.len(), "{query:?}");
        }
        assert!(pending.reply(260).is_some(), "{query:?}");
        assert_eq!(pending.bytes(), data);
        assert!(query.decode(&data[..data.len() - 1], 260).is_none());
        for size in 0..=bf::MAX_RESPONSE + 2 {
            // Exercise both impossible lengths and maximal counted headers.
            let junk = vec![40u8; size];
            let _ = query.decode(&junk, 260);
        }
        if query.response_length() == 0 {
            let maximum = if matches!(query, Query::Block62 | Query::Block65) {
                40
            } else {
                20
            };
            let size = query.expected_length(maximum).unwrap();
            assert!(size <= bf::MAX_RESPONSE);
            let mut bytes = vec![0; size];
            bytes[0] = maximum;
            if query == Query::Block61 {
                *bytes.last_mut().unwrap() = maximum;
            }
            let Some(Reply::Block(_, block)) = query.decode(&bytes, 260) else {
                panic!("{query:?}")
            };
            assert_eq!(block.bytes().len(), size - 2);
            assert!(query.expected_length(maximum + 1).is_none());
            if query == Query::Block61 {
                assert_eq!(query.expected_length(0), Some(2));
                assert!(query.decode(&[0, 0], 260).is_some());
            } else {
                assert!(query.expected_length(0).is_none());
            }
            let mut bad = Pending::new(query, 0);
            assert!(bad.push(maximum + 1));
            assert!(bad.reply(260).is_none());
        }
    }
}

#[test]
fn original_bafang_setters_and_nonstandard_checks_are_retained() {
    use bf::{ByteSetting, Query, Reply};
    assert_eq!(
        ByteSetting::Value0c.encode(255),
        ([0x16, 0x0c, 0xff, 0x21], 4)
    );
    assert_eq!(ByteSetting::Value0d.encode(1), ([0x16, 0x0d, 1, 0x24], 4));
    let (packet, len) = ByteSetting::Value1c.encode(7);
    assert_eq!(&packet[..len], &[0x16, 0x1c, 7]);
    assert_eq!(
        Query::State06.decode(&[7, 99], 260),
        Some(Reply::State(Query::State06, 7))
    );
    assert!(Query::State90.decode(&[255, 1, 0], 260).is_none());
    assert!(Query::LightState.decode(&[1, 2], 260).is_none());
    assert_eq!(
        Query::LightState.decode(&[1, 2, 0x1e], 260),
        Some(Reply::State(Query::LightState, 2))
    );
    for levels in [3, 5, 9] {
        for level in 0..=levels {
            let wire = bf::assist(levels, level, false)[2];
            assert_eq!(
                Query::Assist.decode_with_levels(&[wire], 260, levels),
                Some(Reply::Assist { level, wire })
            );
        }
    }
}
