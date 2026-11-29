use super::{
    codec::{Event, Firmware},
    settings::Configuration,
};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Idle,
    Reading,
    Ready,
    Queued,
    Writing,
    Verifying,
    Verified,
    Rejected,
    Timeout,
    Mismatch,
    Unsupported,
    Unconfirmed,
}
#[derive(Clone, Copy, Default)]
pub struct View {
    pub firmware: Option<Firmware>,
    pub config: Option<Configuration>,
    pub state: State,
    pub revision: u32,
    pub verified_revision: u32,
    pub restart_required: bool,
    pub log_enabled: Option<bool>,
    pub last_event: Option<Event>,
    pub event_count: u32,
    pub calibration: Option<u16>,
    pub range_received: u32,
    pub reset_serial: u32,
    pub range_value: Option<u16>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Read,
    Write {
        config: Configuration,
        revision: u32,
    },
    Reset,
    Calibrate(u16),
    Log(bool),
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum RangeMode {
    #[default]
    Unknown = 0,
    Temperature = 1,
    Current = 2,
    Disabled = 3,
}
impl RangeMode {
    pub fn from_id(value: u8) -> Self {
        match value {
            1 => Self::Temperature,
            2 => Self::Current,
            3 => Self::Disabled,
            _ => Self::Unknown,
        }
    }
    pub fn next(self) -> Self {
        Self::from_id((self as u8 + 1) % 4)
    }
}
