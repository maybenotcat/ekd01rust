//! bbs-fw editor/navigation. Serial transactions remain in the motor backend.
use crate::{
    input::ButtonEvents,
    motor::{
        bafang_can::transfer::RequestResult,
        bbs_fw::{
            settings::{Configuration, Field, Parameter},
            state::{Operation, RangeMode, State, View},
        },
    },
};
use alloc::{collections::VecDeque, vec::Vec};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u16)]
pub enum Group {
    #[default]
    Root = 100,
    General,
    Sensors,
    Pas,
    Throttle,
    Shift,
    Other,
    Standard,
    Sport,
    Tools,
    Information,
    Level,
}
#[derive(Clone, Copy)]
pub enum RowKind {
    Group(Group),
    Level(u8, u8),
    Parameter(Parameter),
    Local(u8),
    Read,
    Reset,
    Back,
    Information(u8),
}
pub struct Row {
    pub label: u16,
    pub index: u8,
    pub value: Option<u16>,
    pub kind: RowKind,
}
#[derive(Clone, Copy)]
pub enum Request {
    Motor(Operation),
    Range(RangeMode),
    Mode(bool),
}
pub struct Editor {
    pub group: Group,
    pub selected: usize,
    pub editing: bool,
    pub bank: u8,
    pub level: u8,
    pub view: View,
    pub draft: Option<Configuration>,
    pub dirty: bool,
    pub revision: u32,
    pub range: RangeMode,
    pub sport: bool,
    pub calibration: u16,
    pub invalid: bool,
    pub confirm_reset: bool,
    pending: VecDeque<Request>,
    refreshing: bool,
    edit_changed: bool,
    log_value: bool,
}
impl Default for Editor {
    fn default() -> Self {
        Self {
            group: Group::Root,
            selected: 0,
            editing: false,
            bank: 0,
            level: 0,
            view: View::default(),
            draft: None,
            dirty: false,
            revision: 0,
            range: RangeMode::Unknown,
            sport: false,
            calibration: 5200,
            invalid: false,
            confirm_reset: false,
            pending: VecDeque::new(),
            refreshing: false,
            edit_changed: false,
            log_value: false,
        }
    }
}
impl Editor {
    pub fn open(&mut self, range: RangeMode, sport: bool, calibration: u16) {
        self.group = Group::Root;
        self.selected = 0;
        self.editing = false;
        self.confirm_reset = false;
        self.range = range;
        self.sport = sport;
        if (100..=10000).contains(&calibration) {
            self.calibration = calibration;
        }
        if !self.dirty && self.pending.is_empty() {
            self.pending.push_back(Request::Motor(Operation::Read));
            self.refreshing = true;
            self.draft = None;
        }
    }
    pub fn synchronize(&mut self, view: &View) {
        self.view = *view;
        if !self.editing {
            self.log_value = view.log_enabled.unwrap_or(false);
        }
        if view.state == State::Verified
            && view.verified_revision == self.revision
            && !self.edit_changed
            && !self.editing
        {
            self.dirty = false;
        }
        if matches!(view.state, State::Ready | State::Verified)
            && view.config.is_some()
            && !self.editing
            && (!self.dirty || self.refreshing)
        {
            self.draft = view.config;
            self.dirty = false;
            self.refreshing = false;
        }
        let count = self.rows().len();
        if self.selected >= count {
            self.selected = count.saturating_sub(1);
        }
    }
    pub fn pending(&self) -> Option<Request> {
        self.pending.front().copied()
    }
    pub fn delivered(&mut self, result: RequestResult) {
        if result == RequestResult::Busy {
            return;
        }
        self.invalid = result != RequestResult::Accepted;
        if result == RequestResult::Accepted {
            if matches!(self.pending(), Some(Request::Motor(Operation::Read))) {
                self.refreshing = true;
                self.draft = None;
                self.dirty = false;
            }
            if matches!(self.pending(), Some(Request::Motor(Operation::Reset))) {
                self.draft = None;
                self.dirty = false;
                self.refreshing = true;
            }
        }
        self.pending.pop_front();
    }
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        let nav = |group| Row {
            label: group as u16,
            index: 0,
            value: None,
            kind: RowKind::Group(group),
        };
        let field = |f| {
            let p = Parameter::global(f);
            Row {
                label: f as u16,
                index: 0,
                value: self.draft.and_then(|c| c.get(p)),
                kind: RowKind::Parameter(p),
            }
        };
        use Group::*;
        match self.group {
            Root => {
                for group in [
                    General,
                    Sensors,
                    Pas,
                    Throttle,
                    Shift,
                    Other,
                    Standard,
                    Sport,
                    Tools,
                    Information,
                ] {
                    rows.push(nav(group));
                }
            }
            Standard | Sport => {
                let bank = if self.group == Sport { 1 } else { 0 };
                for level in 0..10 {
                    rows.push(Row {
                        label: 111,
                        index: level,
                        value: self.draft.and_then(|c| {
                            c.get(Parameter::level(Field::LevelCurrent, bank, level))
                        }),
                        kind: RowKind::Level(bank, level),
                    });
                }
            }
            Level => {
                for f in Field::LEVEL {
                    let p = Parameter::level(f, self.bank, self.level);
                    if self.draft.is_none_or(|c| c.get(p).is_some()) {
                        rows.push(Row {
                            label: f as u16,
                            index: 0,
                            value: self.draft.and_then(|c| c.get(p)),
                            kind: RowKind::Parameter(p),
                        });
                    }
                }
            }
            Tools => {
                for (label, value) in [
                    (42, self.range as u16),
                    (43, self.sport as u16),
                    (44, self.log_value as u16),
                    (45, self.calibration),
                ] {
                    rows.push(Row {
                        label,
                        index: 0,
                        value: Some(value),
                        kind: RowKind::Local(label as u8),
                    });
                }
                rows.push(Row {
                    label: 150,
                    index: 0,
                    value: None,
                    kind: RowKind::Read,
                });
                rows.push(Row {
                    label: 151,
                    index: 0,
                    value: Some(self.confirm_reset as u16),
                    kind: RowKind::Reset,
                });
            }
            Information => {
                for id in 0..7 {
                    rows.push(Row {
                        label: 250 + id as u16,
                        index: 0,
                        value: None,
                        kind: RowKind::Information(id),
                    });
                }
            }
            _ => {
                let fields: &[Field] = match self.group {
                    General => &[
                        Field::MaxCurrent,
                        Field::CurrentRamp,
                        Field::MaxVoltage,
                        Field::LowVoltage,
                        Field::MaxSpeed,
                        Field::Wheel,
                        Field::WheelSignals,
                    ],
                    Sensors => &[
                        Field::SpeedSensor,
                        Field::ShiftSensor,
                        Field::WalkEnabled,
                        Field::TemperatureSensors,
                        Field::LightsMode,
                        Field::Pretension,
                        Field::PretensionCutoff,
                    ],
                    Pas => &[
                        Field::PasStart,
                        Field::PasStop,
                        Field::KeepCurrent,
                        Field::KeepCadence,
                    ],
                    Throttle => &[
                        Field::ThrottleStart,
                        Field::ThrottleEnd,
                        Field::ThrottleStartPercent,
                        Field::ThrottleSpeedMode,
                        Field::ThrottleSpeedPercent,
                    ],
                    Shift => &[Field::ShiftDuration, Field::ShiftThreshold],
                    Other => &[
                        Field::Units,
                        Field::WalkData,
                        Field::ModeSelection,
                        Field::StartupLevel,
                        Field::LegacyDisplay,
                    ],
                    _ => &[],
                };
                for f in fields {
                    if self
                        .draft
                        .is_none_or(|c| c.get(Parameter::global(*f)).is_some())
                    {
                        rows.push(field(*f));
                    }
                }
            }
        }
        rows.push(Row {
            label: 152,
            index: 0,
            value: None,
            kind: RowKind::Back,
        });
        rows
    }
    pub fn finish_edit(&mut self) {
        if !self.editing {
            return;
        }
        if let Some(row) = self.rows().get(self.selected) {
            match row.kind {
                RowKind::Parameter(_) if self.edit_changed => {
                    if let Some(config) = self.draft {
                        self.revision = self.revision.wrapping_add(1);
                        self.pending.push_back(Request::Motor(Operation::Write {
                            config,
                            revision: self.revision,
                        }));
                    }
                }
                RowKind::Local(42) if self.edit_changed => {
                    self.pending.push_back(Request::Range(self.range))
                }
                RowKind::Local(43) if self.edit_changed => {
                    self.pending.push_back(Request::Mode(self.sport))
                }
                RowKind::Local(44) if self.edit_changed => self
                    .pending
                    .push_back(Request::Motor(Operation::Log(self.log_value))),
                RowKind::Local(45) => self
                    .pending
                    .push_back(Request::Motor(Operation::Calibrate(self.calibration))),
                _ => {}
            }
        }
        self.editing = false;
        self.edit_changed = false;
    }
    fn change(&mut self, row: &Row, direction: i32) {
        match row.kind {
            RowKind::Parameter(p) => {
                let controller = self.view.firmware.map_or(0, |f| f.controller);
                let (min, max) = p.field.bounds(controller);
                let Some(old) = row.value else {
                    return;
                };
                let step = if matches!(
                    p.field,
                    Field::MaxVoltage
                        | Field::ThrottleStart
                        | Field::ThrottleEnd
                        | Field::ShiftDuration
                ) {
                    10
                } else {
                    1
                };
                let value = if min == 0 && max <= 13 {
                    (old as i32 + direction).rem_euclid(max as i32 + 1) as u16
                } else {
                    (old as i32 + direction * step).clamp(min as i32, max as i32) as u16
                };
                if let Some(config) = self.draft.as_mut() {
                    if value != old && config.set(p, value, controller) {
                        self.dirty = true;
                        self.edit_changed = true;
                    }
                }
            }
            RowKind::Local(id) => {
                match id {
                    42 => {
                        self.range =
                            RangeMode::from_id((self.range as i32 + direction).rem_euclid(4) as u8)
                    }
                    43 => self.sport = !self.sport,
                    44 => self.log_value = !self.log_value,
                    45 => {
                        self.calibration =
                            (self.calibration as i32 + direction * 10).clamp(100, 10000) as u16
                    }
                    _ => {}
                }
                self.edit_changed = true;
            }
            _ => {}
        }
    }
    /// Returns false on leaving the bbs-fw editor. No speed/assist gating.
    pub fn step(&mut self, keys: ButtonEvents) -> bool {
        let movement = (keys.pressed | keys.short | keys.repeat) & 3;
        if movement != 0 {
            if self.editing {
                if let Some(row) = self.rows().get(self.selected) {
                    self.change(row, if movement & 1 != 0 { 1 } else { -1 });
                }
            } else {
                let count = self.rows().len();
                self.selected =
                    (self.selected + if movement & 1 != 0 { count - 1 } else { 1 }) % count;
                self.confirm_reset = false;
            }
        }
        if keys.short & 4 == 0 {
            return true;
        }
        if self.editing {
            self.finish_edit();
            return true;
        }
        let rows = self.rows();
        let Some(row) = rows.get(self.selected) else {
            return true;
        };
        self.invalid = false;
        match row.kind {
            RowKind::Group(group) => {
                self.group = group;
                self.selected = 0;
            }
            RowKind::Level(bank, level) => {
                self.group = Group::Level;
                self.bank = bank;
                self.level = level;
                self.selected = 0;
            }
            RowKind::Parameter(_) if row.value.is_some() => {
                self.editing = true;
                self.edit_changed = false;
            }
            RowKind::Local(_) => {
                self.editing = true;
                self.edit_changed = false;
            }
            RowKind::Read => {
                // Explicit reload also lets the user discard a failed draft.
                self.pending.push_back(Request::Motor(Operation::Read));
            }
            RowKind::Reset => {
                if self.confirm_reset {
                    self.pending.push_back(Request::Motor(Operation::Reset));
                    self.confirm_reset = false;
                } else {
                    self.confirm_reset = true;
                }
            }
            RowKind::Back => {
                if self.group == Group::Root {
                    return false;
                }
                let old = self.group;
                self.group = if old == Group::Level {
                    if self.bank == 0 {
                        Group::Standard
                    } else {
                        Group::Sport
                    }
                } else {
                    Group::Root
                };
                self.selected = if old == Group::Level {
                    self.level as usize
                } else {
                    self.rows()
                        .iter()
                        .position(|row| matches!(row.kind,RowKind::Group(g) if g==old))
                        .unwrap_or(0)
                };
            }
            _ => {}
        }
        true
    }
}
