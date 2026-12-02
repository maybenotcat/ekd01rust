//! Execute the production router and transactions with native persistent NOR
//! and observable activation ports. No CPU or peripheral is emulated.
use crate::{
    bluetooth::{rpc::Request, settings::Revision},
    preferences::{Preferences, SettingsManager},
    remote::{
        self, Endpoint, Group, Reply, State, activation,
        settings::{self as policy, ActionRequest, WriteRequest},
    },
    soc::flash::Flash,
    storage::SettingsStore,
    ui::model::{UiModel, View},
    update::engine::Peer,
};
use ekd01_app_protocol::{Frame, Kind, Status, action, opcode, setting};
use std::{cell::RefCell, rc::Rc};

const OWNER: Peer = Peer {
    kind: 0,
    address: [1, 2, 3, 4, 5, 6],
};

struct ActivationPort {
    events: Rc<RefCell<Vec<&'static str>>>,
    validation: Result<(), Status>,
    committed: bool,
}
impl activation::Target for ActivationPort {
    fn validate_activation(&mut self, peer: Peer, hash: &[u8; 32]) -> Result<(), Status> {
        self.events.borrow_mut().push("validate");
        if peer != OWNER {
            return Err(Status::Unauthorized);
        }
        if *hash != [7; 32] {
            return Err(Status::Conflict);
        }
        self.validation
    }
    fn commit_activation(&mut self, _: Peer, _: &[u8; 32]) -> Result<Vec<u8>, Status> {
        self.events.borrow_mut().push("activate");
        self.committed = true;
        Ok(Vec::new())
    }
}

struct Device {
    model: UiModel,
    revision: Revision,
    store: SettingsManager,
    filesystem: SettingsStore,
    flash: Rc<RefCell<Flash>>,
    running: bool,
    busy: bool,
    read_pending: bool,
    saves: usize,
    executed: usize,
    peer: Peer,
    activation: ActivationPort,
}
impl Device {
    fn new() -> Self {
        let flash = Rc::new(RefCell::new(Flash::default()));
        let filesystem = SettingsStore::new(flash.clone());
        let mut store = SettingsManager::new(filesystem.clone());
        let prefs = Preferences::default();
        store.save(&prefs).unwrap();
        Self {
            model: UiModel::new(prefs),
            revision: Revision::new(prefs.settings),
            store,
            filesystem,
            flash,
            running: true,
            busy: false,
            read_pending: false,
            saves: 0,
            executed: 0,
            peer: OWNER,
            activation: ActivationPort {
                events: Rc::new(RefCell::new(Vec::new())),
                validation: Ok(()),
                committed: false,
            },
        }
    }
    fn setting_payload(&mut self, field: u16, value: i32) -> Vec<u8> {
        let mut bytes = self
            .revision
            .observe(self.model.preferences.settings)
            .to_le_bytes()
            .to_vec();
        bytes.extend(field.to_le_bytes());
        bytes.extend(value.to_le_bytes());
        bytes
    }
    fn action_payload(&mut self, command: u8) -> Vec<u8> {
        let mut bytes = vec![command, 1];
        bytes.extend(
            self.revision
                .observe(self.model.preferences.settings)
                .to_le_bytes(),
        );
        bytes
    }
    fn send(&mut self, opcode: u16, payload: &[u8]) -> Reply {
        // Use the real frame decoder before entering the real application router.
        let mut wire = vec![0; ekd01_app_protocol::HEADER_BYTES + payload.len()];
        Frame {
            kind: Kind::Request,
            request: 1,
            opcode,
            payload,
        }
        .encode(&mut wire)
        .unwrap();
        let decoded = Frame::decode(&wire).unwrap();
        remote::dispatch(
            self,
            &Request {
                session: 1,
                id: decoded.request,
                opcode: decoded.opcode,
                payload: decoded.payload.to_vec(),
            },
            100,
        )
    }
}
impl Endpoint for Device {
    fn remote_state(&self) -> State {
        State {
            running: self.running,
            update_pending: self.activation.committed,
        }
    }
    fn may_edit(&self) -> bool {
        policy::writable(&self.model, self.busy, self.read_pending)
    }
    fn execute(&mut self, group: Group, request: &Request, _: u32) -> Reply {
        self.executed += 1;
        match group {
            Group::Settings if request.opcode == opcode::SETTINGS_WRITE => {
                let request = match WriteRequest::decode(&request.payload) {
                    Ok(request) => request,
                    Err(status) => return Reply::error(status),
                };
                let candidate = match policy::prepare_write(
                    &self.model,
                    &mut self.revision,
                    &request,
                    self.busy,
                    self.read_pending,
                ) {
                    Ok(candidate) => candidate,
                    Err(reply) => return reply,
                };
                let durable = self.store.persisted_settings_match(&candidate);
                let saves = &mut self.saves;
                let store = &mut self.store;
                match policy::commit_write(&mut self.model, candidate, durable, |model| {
                    *saves += 1;
                    model.save_error = store.save(&model.preferences).is_err();
                    !model.save_error
                }) {
                    Ok(()) => {
                        Reply::new(Status::Ok, &self.revision.observe(candidate).to_le_bytes())
                    }
                    Err(status) => Reply::error(status),
                }
            }
            Group::Settings if request.opcode == opcode::ACTION => {
                let request = match ActionRequest::decode(&request.payload) {
                    Ok(request) => request,
                    Err(status) => return Reply::error(status),
                };
                if let Err(reply) = policy::validate_edit(
                    &self.model,
                    &mut self.revision,
                    request.expected,
                    self.busy,
                    self.read_pending,
                ) {
                    return reply;
                }
                let saves = &mut self.saves;
                let store = &mut self.store;
                match policy::commit_action(&mut self.model, request.action, |model| {
                    *saves += 1;
                    model.save_error = store.save(&model.preferences).is_err();
                    !model.save_error
                }) {
                    Ok(()) => Reply::new(
                        Status::Ok,
                        &self
                            .revision
                            .observe(self.model.preferences.settings)
                            .to_le_bytes(),
                    ),
                    Err(status) => Reply::error(status),
                }
            }
            Group::Update if request.opcode == opcode::UPDATE_ACTIVATE => {
                let saves = &mut self.saves;
                let events = self.activation.events.clone();
                let store = &mut self.store;
                let model = &mut self.model;
                match activation::activate(
                    &mut self.activation,
                    &request.payload,
                    self.peer,
                    || {
                        events.borrow_mut().push("save");
                        *saves += 1;
                        store.save(&model.preferences).is_ok()
                    },
                ) {
                    Ok(bytes) => Reply::new(Status::Ok, &bytes),
                    Err(status) => Reply::error(status),
                }
            }
            _ => Reply::new(Status::Ok, &[]),
        }
    }
}

#[test]
fn equal_unsaved_setting_retries_storage_and_only_acknowledges_after_persistence() {
    let mut device = Device::new();
    let old = device.model.preferences.settings.brightness;
    let value = if old == 5 { 4 } else { old + 1 };
    device.model.preferences.settings.brightness = value; // Local edit, followed by a failed local save.
    device.flash.borrow_mut().available = false;
    assert!(device.store.save(&device.model.preferences).is_err());
    device.model.save_error = true;
    let payload = device.setting_payload(setting::BRIGHTNESS, value as i32);
    assert_eq!(
        device.send(opcode::SETTINGS_WRITE, &payload).status,
        Status::Storage
    );
    assert_eq!(device.saves, 1);
    assert!(device.model.save_error);
    device.flash.borrow_mut().available = true;
    assert_eq!(
        device.send(opcode::SETTINGS_WRITE, &payload).status,
        Status::Ok
    );
    assert_eq!(device.saves, 2);
    assert!(!device.model.save_error);
    assert_eq!(
        SettingsManager::new(device.filesystem.clone())
            .load()
            .settings
            .brightness,
        value
    );
    let writes = device.flash.borrow().writes;
    assert_eq!(
        device.send(opcode::SETTINGS_WRITE, &payload).status,
        Status::Ok
    );
    assert_eq!(device.saves, 2); // Already durable: no wear from equal-value retries.
    assert_eq!(device.flash.borrow().writes, writes);
}

#[test]
fn changed_setting_rolls_back_on_storage_failure_and_stale_or_invalid_requests_do_not_save() {
    let mut device = Device::new();
    let old = device.model.preferences.settings;
    let payload =
        device.setting_payload(setting::BRIGHTNESS, if old.brightness == 5 { 4 } else { 5 });
    device.flash.borrow_mut().available = false;
    assert_eq!(
        device.send(opcode::SETTINGS_WRITE, &payload).status,
        Status::Storage
    );
    assert_eq!(device.model.preferences.settings, old);
    assert_eq!(device.saves, 1);
    let mut stale = payload.clone();
    stale[..4].copy_from_slice(&0u32.to_le_bytes());
    let reply = device.send(opcode::SETTINGS_WRITE, &stale);
    assert_eq!(reply.status, Status::Conflict);
    assert_eq!(reply.payload.len(), 4);
    assert_eq!(
        device.send(opcode::SETTINGS_WRITE, &payload[..9]).status,
        Status::Invalid
    );
    let invalid = device.setting_payload(setting::BRIGHTNESS, 0);
    assert_eq!(
        device.send(opcode::SETTINGS_WRITE, &invalid).status,
        Status::Invalid
    );
    assert_eq!(device.saves, 1);
}

#[test]
fn independent_bbs_edit_or_dirty_draft_blocks_reset_and_write_but_not_reads() {
    for dirty in [false, true] {
        let mut device = Device::new();
        let config = crate::motor::bbs_fw::settings::Configuration::decode(
            5,
            &vec![0; crate::motor::bbs_fw::settings::Configuration::wire_size(5).unwrap()],
        )
        .unwrap();
        device.model.navigation.view = View::BbsSettings;
        device.model.bbs.draft = Some(config);
        device.model.bbs.editing = !dirty;
        device.model.bbs.dirty = dirty;
        assert!(!device.model.navigation.editing);
        let before = device.model.preferences;
        let reset = device.action_payload(action::RESET_DISPLAY_SETTINGS);
        let write = device.setting_payload(setting::BRIGHTNESS, 5);
        assert_eq!(device.send(opcode::ACTION, &reset).status, Status::Busy);
        assert_eq!(
            device.send(opcode::SETTINGS_WRITE, &write).status,
            Status::Busy
        );
        assert_eq!(device.executed, 0);
        assert_eq!(device.saves, 0);
        assert!(device.model.preferences == before);
        assert_eq!(device.model.bbs.draft, Some(config));
        assert_eq!(device.send(opcode::TELEMETRY, &[]).status, Status::Ok);
    }
}

fn activation_payload() -> Vec<u8> {
    let mut bytes = vec![0];
    bytes.extend([7; 32]);
    bytes
}

#[test]
fn invalid_foreign_and_unready_activation_requests_never_persist_preferences() {
    let mut device = Device::new();
    assert_eq!(
        device.send(opcode::UPDATE_ACTIVATE, &[]).status,
        Status::Invalid
    );
    assert_eq!(device.saves, 0);
    assert!(device.activation.events.borrow().is_empty());
    let mut bad = activation_payload();
    bad[0] = 1;
    assert_eq!(
        device.send(opcode::UPDATE_ACTIVATE, &bad).status,
        Status::Invalid
    );
    let mut wrong_hash = activation_payload();
    wrong_hash[1] = 8;
    assert_eq!(
        device.send(opcode::UPDATE_ACTIVATE, &wrong_hash).status,
        Status::Conflict
    );
    device.peer.address = [9; 6];
    assert_eq!(
        device
            .send(opcode::UPDATE_ACTIVATE, &activation_payload())
            .status,
        Status::Unauthorized
    );
    device.peer = OWNER;
    for error in [Status::Conflict, Status::Busy, Status::Storage] {
        device.activation.validation = Err(error);
        assert_eq!(
            device
                .send(opcode::UPDATE_ACTIVATE, &activation_payload())
                .status,
            error
        );
    }
    assert_eq!(device.saves, 0);
    assert!(!device.activation.committed);
    assert!(
        device
            .activation
            .events
            .borrow()
            .iter()
            .all(|event| *event == "validate")
    );
}

#[test]
fn activation_validates_then_saves_then_commits_and_save_failure_never_commits() {
    let mut device = Device::new();
    device.model.preferences.trip_m = 123; // Ensure save cannot be skipped as unchanged.
    device.flash.borrow_mut().available = false;
    assert_eq!(
        device
            .send(opcode::UPDATE_ACTIVATE, &activation_payload())
            .status,
        Status::Storage
    );
    assert_eq!(&*device.activation.events.borrow(), &["validate", "save"]);
    assert!(!device.activation.committed);
    device.flash.borrow_mut().available = true;
    device.activation.events.borrow_mut().clear();
    assert_eq!(
        device
            .send(opcode::UPDATE_ACTIVATE, &activation_payload())
            .status,
        Status::Ok
    );
    assert_eq!(
        &*device.activation.events.borrow(),
        &["validate", "save", "activate"]
    );
    assert_eq!(device.saves, 2);
    assert_eq!(
        device
            .send(opcode::UPDATE_ACTIVATE, &activation_payload())
            .status,
        Status::Busy
    );
    assert_eq!(device.send(opcode::CONTROLS, &[0, 1]).status, Status::Busy);
    assert_eq!(device.send(opcode::IDENTITY, &[]).status, Status::Ok);
    assert_eq!(device.send(opcode::UPDATE_STATUS, &[0]).status, Status::Ok);
    assert_eq!(device.saves, 2);
}

#[test]
fn stopped_application_rejects_commands_before_entering_any_domain() {
    let mut device = Device::new();
    device.running = false;
    assert_eq!(device.send(opcode::IDENTITY, &[]).status, Status::Busy);
    assert_eq!(
        device
            .send(opcode::UPDATE_ACTIVATE, &activation_payload())
            .status,
        Status::Busy
    );
    assert_eq!(device.executed, 0);
    assert_eq!(device.saves, 0);
    device.running = true;
    assert_eq!(device.send(u16::MAX, &[]).status, Status::Unsupported);
    assert_eq!(device.executed, 0);
}
