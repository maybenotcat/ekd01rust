//! Preference transaction policy, shared by the device endpoint and native tests.
use super::Reply;
use crate::{bluetooth::settings::Revision, preferences::Settings, ui::model::UiModel};
use ekd01_app_protocol::{Status, action};

pub struct WriteRequest {
    pub expected: u32,
    pub field: u16,
    pub value: i32,
}
impl WriteRequest {
    pub fn decode(bytes: &[u8]) -> Result<Self, Status> {
        if bytes.len() != 10 {
            return Err(Status::Invalid);
        }
        Ok(Self {
            expected: u32::from_le_bytes(bytes[..4].try_into().unwrap()),
            field: u16::from_le_bytes(bytes[4..6].try_into().unwrap()),
            value: i32::from_le_bytes(bytes[6..10].try_into().unwrap()),
        })
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    ResetTrip,
    ResetService,
    ClearErrors,
    ResetSettings,
    Clock { hour: u8, minute: u8 },
}
pub struct ActionRequest {
    pub expected: u32,
    pub action: Action,
}
impl ActionRequest {
    pub fn decode(bytes: &[u8]) -> Result<Self, Status> {
        if !matches!(bytes.len(), 6 | 8) || bytes[1] != 1 {
            return Err(Status::Invalid);
        }
        let command = match bytes[0] {
            action::SET_CLOCK if bytes.len() == 8 && bytes[6] < 24 && bytes[7] < 60 => {
                Action::Clock {
                    hour: bytes[6],
                    minute: bytes[7],
                }
            }
            action::RESET_TRIP if bytes.len() == 6 => Action::ResetTrip,
            action::RESET_SERVICE if bytes.len() == 6 => Action::ResetService,
            action::CLEAR_ERROR_HISTORY if bytes.len() == 6 => Action::ClearErrors,
            action::RESET_DISPLAY_SETTINGS if bytes.len() == 6 => Action::ResetSettings,
            action::SET_CLOCK
            | action::RESET_TRIP
            | action::RESET_SERVICE
            | action::CLEAR_ERROR_HISTORY
            | action::RESET_DISPLAY_SETTINGS => return Err(Status::Invalid),
            _ => return Err(Status::Unsupported),
        };
        Ok(Self {
            expected: u32::from_le_bytes(bytes[2..6].try_into().unwrap()),
            action: command,
        })
    }
}

pub fn validate_edit(
    model: &UiModel,
    revision: &mut Revision,
    expected: u32,
    backend_busy: bool,
    pending_read: bool,
) -> Result<(), Reply> {
    let current = revision.observe(model.preferences.settings);
    if expected != current {
        return Err(Reply::new(Status::Conflict, &current.to_le_bytes()));
    }
    if !writable(model, backend_busy, pending_read) {
        return Err(Reply::error(Status::Busy));
    }
    Ok(())
}

pub fn prepare_write(
    model: &UiModel,
    revision: &mut Revision,
    request: &WriteRequest,
    backend_busy: bool,
    pending_read: bool,
) -> Result<Settings, Reply> {
    validate_edit(
        model,
        revision,
        request.expected,
        backend_busy,
        pending_read,
    )?;
    let mut candidate = model.preferences.settings;
    crate::bluetooth::settings::apply(&mut candidate, request.field, request.value)
        .map_err(Reply::error)?;
    Ok(candidate)
}

/// BBS-FW owns an editor separate from Navigation. Unsaved drafts and queued
/// local operations are protected even when the serial backend is currently idle.
pub fn local_edits(model: &UiModel) -> bool {
    model.navigation.editing
        || model.bbs.editing
        || model.bbs.dirty
        || model.bbs.pending().is_some()
        || model.basic.dirty
        || model.limits.dirty
        || model.start.dirty
}

pub fn writable(model: &UiModel, backend_busy: bool, pending_read: bool) -> bool {
    !local_edits(model) && !backend_busy && !pending_read
}

/// Equality in RAM is not proof of persistence: retry an unsaved equal value.
/// On failure retain the previous runtime setting and never acknowledge success.
pub fn commit_write(
    model: &mut UiModel,
    candidate: Settings,
    durable: bool,
    save: impl FnOnce(&mut UiModel) -> bool,
) -> Result<(), Status> {
    let previous = model.preferences.settings;
    model.preferences.settings = candidate;
    if (candidate != previous || !durable) && !save(model) {
        model.preferences.settings = previous;
        return Err(Status::Storage);
    }
    Ok(())
}

pub fn commit_action(
    model: &mut UiModel,
    action: Action,
    save: impl FnOnce(&mut UiModel) -> bool,
) -> Result<(), Status> {
    let previous = model.preferences;
    match action {
        Action::ResetTrip => model.preferences.trip_m = 0,
        Action::ResetService => model.preferences.since_service_m = 0,
        Action::ClearErrors => model.preferences.errors.fill(0),
        Action::ResetSettings => model.preferences.factory_reset(),
        Action::Clock { .. } => return Err(Status::Invalid),
    }
    if !save(model) {
        model.preferences = previous;
        return Err(Status::Storage);
    }
    if action == Action::ResetSettings {
        let active = model.motor_protocol;
        *model = UiModel::new(model.preferences);
        model.motor_protocol = active;
    }
    Ok(())
}
