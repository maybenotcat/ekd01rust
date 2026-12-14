//! Stock Bafang editor. No BBS-FW schema or transport is used here.
use crate::{
    input::ButtonEvents,
    motor::{bafang_can::transfer::RequestResult, bafang_uart::settings::*},
};
use alloc::{vec, vec::Vec};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[repr(u16)]
pub enum Page {
    #[default]
    Root = 300,
    Basic,
    Current,
    Speed,
    Pas,
    Throttle,
    Calibration,
    Information,
}
#[derive(Clone, Copy)]
pub enum Kind {
    Page(Page),
    Field(Field),
    Calibration,
    Reload,
    Back,
    Information,
}
pub struct Row {
    pub label: u16,
    pub index: u8,
    pub value: Option<i32>,
    pub kind: Kind,
}
#[derive(Default)]
pub struct Editor {
    pub page: Page,
    pub selected: usize,
    pub editing: bool,
    pub view: View,
    pub draft: Option<Block>,
    pending: Option<Operation>,
    dirty: bool,
    calibration_dirty: bool,
}
impl Editor {
    pub fn open(&mut self) {
        self.finish_edit();
        self.page = Page::Root;
        self.selected = 0;
        if self.pending.is_none() {
            self.pending = Some(Operation::Read(Group::General));
        }
    }
    fn group(&self) -> Option<Group> {
        match self.page {
            Page::Root => Some(Group::General),
            Page::Information => Some(Group::Identification),
            Page::Basic | Page::Current | Page::Speed => Some(Group::Basic),
            Page::Pas => Some(Group::Pas),
            Page::Throttle => Some(Group::Throttle),
            Page::Calibration => None,
        }
    }
    fn reload(&mut self) {
        self.draft = None;
        self.dirty = false;
        self.pending = Some(match self.group() {
            Some(group) => Operation::Read(group),
            None => Operation::Calibrate(CalibrationAction::Read),
        });
    }
    pub fn synchronize(&mut self, view: &View) {
        self.view = *view;
        if !self.editing
            && matches!(
                view.state,
                State::Timeout | State::Invalid | State::Mismatch
            )
        {
            // An unconfirmed adjustment must not be persisted automatically.
            self.calibration_dirty = false;
        }
        if !self.editing && self.calibration_dirty && !self.busy() && view.state == State::Ready {
            self.pending = Some(Operation::Calibrate(CalibrationAction::Save));
            self.calibration_dirty = false;
        }
        if !self.editing
            && self.pending.is_none()
            && view.group == self.group()
            && matches!(view.state, State::Ready | State::Verified | State::Mismatch)
            && (!self.dirty || matches!(view.state, State::Verified | State::Mismatch))
        {
            self.draft = view.block;
            self.dirty = false;
        }
    }
    pub fn pending(&self) -> Option<Operation> {
        self.pending
    }
    pub fn delivered(&mut self, result: RequestResult) {
        if result == RequestResult::Busy {
            return;
        }
        self.pending = None;
        if result != RequestResult::Accepted {
            self.view.state = State::Invalid;
        } else {
            self.view.state = State::Queued;
        }
    }
    fn busy(&self) -> bool {
        self.pending.is_some()
            || matches!(
                self.view.state,
                State::Queued | State::Reading | State::Writing | State::Verifying
            )
    }
    pub fn finish_edit(&mut self) {
        if !self.editing {
            return;
        }
        self.editing = false;
        if self.page == Page::Calibration {
            if self.calibration_dirty && !self.busy() && self.view.state == State::Ready {
                self.pending = Some(Operation::Calibrate(CalibrationAction::Save));
                self.calibration_dirty = false;
            }
        } else if self.dirty {
            if let Some(block) = self.draft {
                if self.view.block == Some(block) {
                    self.dirty = false;
                    return;
                }
                self.pending = Some(Operation::Write {
                    block,
                    revision: self.view.revision,
                });
            }
        }
    }
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        if self.page == Page::Root {
            for page in [
                Page::Basic,
                Page::Current,
                Page::Speed,
                Page::Pas,
                Page::Throttle,
                Page::Calibration,
                Page::Information,
            ] {
                rows.push(Row {
                    label: page as u16,
                    index: 0,
                    value: None,
                    kind: Kind::Page(page),
                });
            }
        } else if self.page == Page::Calibration {
            rows.push(Row {
                label: 400,
                index: 0,
                value: self.view.calibration.map(|c| c.current as i32),
                kind: Kind::Calibration,
            });
            rows.push(Row {
                label: 401,
                index: 0,
                value: self.view.calibration.map(|c| c.saved as i32),
                kind: Kind::Information,
            });
        } else if self.page == Page::Information {
            rows.push(Row {
                label: 404,
                index: 0,
                value: None,
                kind: Kind::Information,
            });
            rows.push(Row {
                label: 402,
                index: 0,
                value: None,
                kind: Kind::Information,
            });
            rows.push(Row {
                label: 403,
                index: 0,
                value: self.view.current_cap.map(|c| c as i32),
                kind: Kind::Information,
            });
        } else {
            let fields = match self.page {
                Page::Basic => vec![
                    Field::LowVoltage,
                    Field::MaximumCurrent,
                    Field::Wheel,
                    Field::SensorPulses,
                ],
                Page::Current => (0..10).map(Field::LevelCurrent).collect(),
                Page::Speed => (0..10).map(Field::LevelSpeed).collect(),
                Page::Pas => (0..11).filter_map(|i| Field::at(Group::Pas, i)).collect(),
                Page::Throttle => (0..6)
                    .filter_map(|i| Field::at(Group::Throttle, i))
                    .collect(),
                _ => Vec::new(),
            };
            for field in fields {
                let (label, index) = match field {
                    Field::LevelCurrent(level) => (2, level),
                    Field::LevelSpeed(level) => (12, level),
                    _ => (
                        field.offset() as u16
                            + match field.group() {
                                Group::Pas => 100,
                                Group::Throttle => 200,
                                _ => 0,
                            },
                        0,
                    ),
                };
                rows.push(Row {
                    label,
                    index,
                    value: self.draft.and_then(|block| block.get(field)).map(i32::from),
                    kind: Kind::Field(field),
                });
            }
        }
        if self.page != Page::Root {
            rows.push(Row {
                label: 398,
                index: 0,
                value: None,
                kind: Kind::Reload,
            });
        }
        rows.push(Row {
            label: 399,
            index: 0,
            value: None,
            kind: Kind::Back,
        });
        rows
    }
    /// False returns to the motor menu, regardless of controller errors.
    pub fn step(&mut self, keys: ButtonEvents) -> bool {
        let direction = if (keys.pressed | keys.short | keys.repeat) & 1 != 0 {
            1
        } else if (keys.pressed | keys.short | keys.repeat) & 2 != 0 {
            -1
        } else {
            0
        };
        if direction != 0 {
            if self.editing {
                if !self.busy() {
                    match self.rows()[self.selected].kind {
                        Kind::Field(field) => {
                            if let Some(block) = self.draft.as_mut() {
                                if let Some(value) = block.get(field) {
                                    let value = field.adjusted(
                                        value,
                                        direction,
                                        self.view.limits(),
                                    );
                                    let old = block.get(field);
                                    if old != Some(value)
                                        && block.set(
                                            field,
                                            value,
                                            self.view.limits(),
                                        )
                                    {
                                        self.dirty = true;
                                    }
                                }
                            }
                        }
                        Kind::Calibration => {
                            let value = self.view.calibration.map(|c| c.current).unwrap_or(0);
                            if (direction > 0 && value < 32) || (direction < 0 && value > -32) {
                                self.pending = Some(Operation::Calibrate(if direction > 0 {
                                    CalibrationAction::Increase
                                } else {
                                    CalibrationAction::Decrease
                                }));
                                self.calibration_dirty = true;
                            }
                        }
                        _ => {}
                    }
                }
            } else {
                self.selected = (self.selected as i32 - direction)
                    .rem_euclid(self.rows().len() as i32) as usize;
            }
        }
        if keys.short & 4 != 0 {
            if self.editing {
                self.finish_edit();
            } else {
                match self.rows()[self.selected].kind {
                    Kind::Back => {
                        if self.page == Page::Root {
                            return false;
                        }
                        self.page = Page::Root;
                        self.selected = 0;
                    }
                    Kind::Page(page) if !self.busy() => {
                        self.page = page;
                        self.selected = 0;
                        self.reload();
                    }
                    Kind::Reload if !self.busy() => self.reload(),
                    Kind::Field(_) if !self.busy() && self.draft.is_some() && !self.view.extended_reply => {
                        self.editing = true;
                    }
                    Kind::Calibration if !self.busy() && self.view.calibration.is_some() => {
                        self.editing = true
                    }
                    _ => {}
                }
            }
        }
        true
    }
}
