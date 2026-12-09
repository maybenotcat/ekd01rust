#[path = "../../src/bluetooth/remote/control.rs"]
pub mod control;
#[path = "../../src/bluetooth/remote/descriptor.rs"]
pub mod descriptor;
#[path = "../../src/bluetooth/remote/hid.rs"]
pub mod hid;
#[path = "../../src/bluetooth/remote/peer.rs"]
pub mod peer;

#[test]
fn remote_assist_is_bounded_and_does_not_navigate() {
    use crate::motor::mode::MotorProtocol;
    use crate::ui::model::{Actions, Page, UiModel, View};
    let mut model = UiModel::new(Default::default());
    model.navigation.view = View::Menu;
    model.enter(Page::Bluetooth);
    model.navigation.selected = 2;
    model.motor_protocol = MotorProtocol::BafangUart;
    model.preferences.settings.levels = 3;
    for _ in 0..10 {
        model.remote_assist(true);
    }
    assert_eq!(model.assist, 3);
    assert_eq!(model.navigation.page, Page::Bluetooth);
    assert_eq!(model.navigation.selected, 2);
    for _ in 0..10 {
        model.remote_assist(false);
    }
    assert_eq!(model.assist, 0);
    model.motor_protocol = MotorProtocol::BbsFw;
    assert!(model.remote_assist(false).contains(Actions::ASSIST_INTENT));
    model.motor_protocol = MotorProtocol::TongshengUart;
    for _ in 0..10 {
        model.remote_assist(true);
    }
    assert_eq!(model.assist, 5);
}

#[path = "../../third_party/trouble-host/src/security_manager/link_policy.rs"]
mod link_policy;

#[test]
fn queued_remote_events_expire_and_cannot_survive_rebinding() {
    use control::RemoteControl as C;
    use control::RemoteStatus;
    use hid::AssistStep;
    C::set_status(RemoteStatus::Idle);
    C::invalidate();
    let generation = C::generation();
    C::send(generation, 10, AssistStep::Up);
    assert_eq!(C::take(11), Some(AssistStep::Up));
    C::send(generation, 10, AssistStep::Up);
    assert_eq!(C::take(100), None);
    C::set_configured(true);
    assert!(C::pair(100));
    C::send(generation, 100, AssistStep::Up);
    assert_eq!(C::take(101), None);
    assert!(C::pairing(101));
    let search_generation = C::generation();
    assert!(C::can_finish_discovery(search_generation, true, 101));
    C::cancel_pairing();
    assert!(!C::can_finish_discovery(search_generation, true, 101));
    assert!(!C::pairing(101));
    assert!(C::configured());
    assert_eq!(C::take(101), None);
    assert!(C::pair(102));
    C::paired();
    C::set_status(RemoteStatus::Ready);
    let connected_generation = C::generation();
    assert!(!C::pair(103));
    assert_eq!(C::generation(), connected_generation);
    C::cancel_pairing();
    assert_eq!(C::status(), RemoteStatus::Ready);
    C::forget();
    C::forget_saved(C::forget_generation());
    assert!(!C::configured());
    assert!(!C::pairing(101));
}

#[test]
fn remote_selection_survives_reload_without_touching_phone_bonds_or_preferences() {
    use crate::storage::SettingsStore;
    use std::{cell::RefCell, rc::Rc};
    let bus = Rc::new(RefCell::new(crate::soc::flash::Flash::default()));
    let mut store = SettingsStore::new(bus.clone());
    store
        .write_verified("/prefs/phone-sentinel", b"phone bonds unchanged")
        .unwrap();
    store
        .write_verified("/prefs/display-sentinel", b"settings unchanged")
        .unwrap();
    let selected = Some(peer::Peer {
        kind: 1,
        address: [1, 2, 3, 4, 5, 0xc0],
    });
    let mut journal = peer::PeerStore::load(store.clone());
    journal.save(selected).unwrap();
    let mut reloaded = peer::PeerStore::load(store.clone());
    assert_eq!(reloaded.selected(), selected);
    reloaded.save(None).unwrap();
    assert_eq!(journal.selected(), selected);
    journal.reload();
    assert_eq!(journal.selected(), None);
    assert_eq!(peer::PeerStore::load(store.clone()).selected(), None);
    assert_eq!(
        store.read("/prefs/phone-sentinel").unwrap(),
        b"phone bonds unchanged"
    );
    assert_eq!(
        store.read("/prefs/display-sentinel").unwrap(),
        b"settings unchanged"
    );
}
#[path = "../../src/bluetooth/remote/advertisement.rs"]
pub mod advertisement;
