//! Availability is attached to actual samples, not unrelated UART traffic.
use crate::{protocol::CanFrame, telemetry::Telemetry};

#[test]
fn uart_speed_and_electric_samples_do_not_invent_other_measurements() {
    let mut t = Telemetry::default();
    t.valid = 1 | 2 | 8;
    t.ride_tick = 10;
    t.electric_tick = 10;
    t.speed_tick = Some(10);
    assert!(t.speed_fresh(10));
    assert!(t.electric_fresh(10));
    assert!(!t.range_fresh(10));
    assert!(!t.cadence_fresh(10));
    assert!(!t.motor_temperature_fresh(10));
    assert!(!t.controller_temperature_fresh(10));
}

#[test]
fn received_zero_is_available_and_each_can_group_expires_independently() {
    let mut t = Telemetry::default();
    assert!(t.decode(&CanFrame::new(0x02f83200, &[0; 8]).unwrap(), 10));
    assert!(t.range_fresh(10));
    assert!(t.cadence_fresh(10));
    assert_eq!((t.range, t.cadence), (0, 0));
    assert!(!t.motor_temperature_fresh(10));
    assert!(t.decode(
        &CanFrame::new(0x02f83201, &[0, 0, 0, 0, 0, 0, 40, 40]).unwrap(),
        20
    ));
    assert!(t.motor_temperature_fresh(20));
    assert!(t.controller_temperature_fresh(20));
    assert_eq!((t.motor_c, t.controller_c), (0, 0));
    assert!(!t.motor_temperature_fresh(404));
    assert!(!t.controller_temperature_fresh(404));
    assert!(t.range_fresh(404));
    assert!(t.cadence_fresh(404));
    assert!(!t.range_fresh(650));
    assert!(!t.cadence_fresh(650));
}

#[test]
fn sample_freshness_handles_tick_wrap_and_independent_temperature_sources() {
    let mut t = Telemetry::default();
    assert!(t.decode(&CanFrame::new(0x02f83201, &[0; 8]).unwrap(), u32::MAX - 10));
    assert!(t.motor_temperature_fresh(0));
    assert!(!t.motor_temperature_fresh(374));
    t.motor_temperature_tick = Some(374);
    assert!(t.motor_temperature_fresh(374));
    assert!(!t.controller_temperature_fresh(374));
}
