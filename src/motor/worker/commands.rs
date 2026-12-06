//! Commands and snapshots contain only owned, bounded values.
use crate::motor::{
    bafang_can::{
        settings::{BlockId, ParameterBlock},
        transfer::RequestResult,
    },
    bbs_fw::state::{Operation, RangeMode, View},
    client::{BikeStatus, MotorOwner},
};

#[derive(Clone, Copy)]
pub(super) enum Request {
    ForceStop,
    ReadBasic,
    ApplyBasic([u16; 3]),
    ReadBlock(BlockId),
    ApplyBlock(BlockId, ParameterBlock, u32),
    Bbs(Operation),
    Stock(crate::motor::bafang_uart::settings::Operation),
}
impl Request {
    fn admit(self, owner: &mut MotorOwner, now: u32) -> RequestResult {
        match self {
            Self::ForceStop => {
                owner.force_stop();
                RequestResult::Accepted
            }
            Self::ReadBasic => owner.read_basic(now),
            Self::ApplyBasic(values) => owner.apply_basic(values, now),
            Self::ReadBlock(id) => owner.read_block(id, now),
            Self::ApplyBlock(id, block, revision) => owner.apply_block(id, block, revision, now),
            Self::Stock(operation) => owner.stock_request(operation, now),
            Self::Bbs(operation) => owner.bbs_request(operation, now),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Snapshot {
    pub(super) status: BikeStatus,
    pub(super) bbs: Option<View>,
    pub(super) stock: Option<crate::motor::bafang_uart::settings::View>,
    pub(super) busy: bool,
}
impl Snapshot {
    pub(super) fn read(owner: &MotorOwner) -> Self {
        Self {
            status: *owner.status(),
            bbs: owner.bbs_view().copied(),
            stock: owner.stock_view().copied(),
            busy: owner.busy(),
        }
    }
}

#[derive(Default)]
pub(super) struct Commands {
    pub(super) controls: Option<RidingControls>,
    pub(super) walk: Option<bool>,
    pub(super) battery_monitor: Option<bool>,
    pub(super) range: Option<RangeMode>,
    pub(super) select_assist: bool,
    pub(super) clear_trip: bool,
    pub(super) restore_trip: Option<u32>,
    pub(super) stop: bool,
    pub(super) request: Option<Request>,
}

#[derive(Clone, Copy)]
pub(super) struct RidingControls {
    pub(super) levels: u8,
    pub(super) assist: u8,
    pub(super) lights: bool,
    pub(super) power_mode: u8,
}
impl Commands {
    pub(super) fn apply(self, owner: &mut MotorOwner, now: u32) -> Option<RequestResult> {
        if self.stop {
            owner.stop();
        } else {
            if let Some(controls) = self.controls {
                owner.controls(
                    controls.levels,
                    controls.assist,
                    controls.lights,
                    controls.power_mode,
                );
            }
            if self.select_assist {
                owner.select_assist();
            }
            if let Some(enabled) = self.walk {
                owner.walk(enabled);
            }
        }
        if let Some(enabled) = self.battery_monitor {
            owner.battery_monitor(enabled, now);
        }
        if let Some(mode) = self.range {
            owner.bbs_range_mode(mode);
        }
        if let Some(metres) = self.restore_trip {
            owner.restore_trip(metres);
        }
        if self.clear_trip {
            owner.clear_trip();
        }
        self.request.map(|request| {
            if self.stop && !matches!(request, Request::ForceStop) {
                RequestResult::Offline
            } else {
                request.admit(owner, now)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{motor::mode::MotorProtocol, preferences::Settings, soc::bridge_uart};

    fn owner(protocol: MotorProtocol) -> MotorOwner {
        bridge_uart::reset();
        let mut settings = Settings::default();
        settings.motor_protocol = protocol;
        MotorOwner::configured(0, &settings)
    }

    #[test]
    fn stop_dominates_coalesced_riding_commands_and_configuration() {
        let mut owner = owner(MotorProtocol::BafangCan.for_hardware());
        let commands = Commands {
            controls: Some(RidingControls {
                levels: 5,
                assist: 5,
                lights: true,
                power_mode: 1,
            }),
            walk: Some(true),
            stop: true,
            request: Some(Request::ReadBasic),
            ..Commands::default()
        };
        assert_eq!(commands.apply(&mut owner, 1), Some(RequestResult::Offline));
        assert!(owner.status().stop_requested);
        assert_eq!(owner.status().assist, 0);
    }

    #[test]
    fn forced_stop_is_acknowledged_even_with_graceful_stop_pending() {
        let mut owner = owner(MotorProtocol::BafangCan.for_hardware());
        assert_eq!(
            Commands {
                stop: true,
                request: Some(Request::ForceStop),
                ..Commands::default()
            }
            .apply(&mut owner, 1),
            Some(RequestResult::Accepted)
        );
        assert!(owner.status().stopped);
        assert!(!owner.status().active);
    }

    #[test]
    fn snapshots_are_owned_and_trip_reset_happens_in_the_owner() {
        let mut owner = owner(MotorProtocol::BafangCan.for_hardware());
        Commands {
            restore_trip: Some(12345),
            ..Commands::default()
        }
        .apply(&mut owner, 1);
        let old = Snapshot::read(&owner);
        Commands {
            clear_trip: true,
            ..Commands::default()
        }
        .apply(&mut owner, 2);
        assert_eq!(old.status.telemetry.trip_m, 12345);
        assert_eq!(Snapshot::read(&owner).status.telemetry.trip_m, 0);
    }

    #[test]
    fn riding_updates_coalesce_before_the_owner_is_serviced() {
        let mut owner = owner(MotorProtocol::BafangCan.for_hardware());
        let mut commands = Commands::default();
        commands.controls = Some(RidingControls {
            levels: 5,
            assist: 1,
            lights: false,
            power_mode: 0,
        });
        commands.controls = Some(RidingControls {
            levels: 5,
            assist: 3,
            lights: true,
            power_mode: 0,
        });
        commands.apply(&mut owner, 1);
        assert_eq!(owner.status().assist, 3);
        assert!(owner.status().lights);
    }
}
