use crate::{
    input::ButtonEvents,
    ui::{
        data::Item,
        model::{Actions, Page, UiModel, View},
    },
};
use ekd01_app_protocol::bonds::{ClientIdentity, ClientList};

fn power() -> ButtonEvents {
    ButtonEvents {
        short: 4,
        ..Default::default()
    }
}
fn select(model: &mut UiModel, item: Item) {
    model.navigation.selected = (0..model.count())
        .find(|&index| model.item(index) == item)
        .unwrap();
}

#[test]
fn bluetooth_submenu_groups_phone_and_remote_actions_and_returns_to_its_root_row() {
    let mut model = UiModel::new(Default::default());
    model.navigation.view = View::Menu;
    model.enter(Page::Root);
    for item in [Item::Bluetooth, Item::PairDevice, Item::PairedClients] {
        assert!(!(0..model.count()).any(|index| model.item(index) == item));
    }
    select(&mut model, Item::BluetoothSettings);
    assert!(!model.step(power(), 0).contains(Actions::BLUETOOTH));
    assert_eq!(model.navigation.page, Page::Bluetooth);
    assert!(!model.navigation.editing);
    assert_eq!(
        (0..model.count())
            .map(|i| model.item(i))
            .collect::<Vec<_>>(),
        vec![
            Item::Bluetooth,
            Item::PairDevice,
            Item::PairedClients,
            Item::RemoteSettings,
            Item::Diagnostics,
            Item::Back
        ]
    );

    select(&mut model, Item::Diagnostics);
    model.step(power(), 0);
    assert_eq!(model.navigation.view, View::Diagnostics);
    model.step(power(), 0);
    assert_eq!(model.navigation.view, View::Menu);
    assert_eq!(model.navigation.page, Page::Bluetooth);

    select(&mut model, Item::PairDevice);
    assert!(model.step(power(), 1).contains(Actions::PAIR_DEVICE));
    select(&mut model, Item::PairedClients);
    assert!(model.step(power(), 2).contains(Actions::CLIENTS_OPEN));
    select(&mut model, Item::RemoteSettings);
    model.step(power(), 2);
    assert_eq!(model.navigation.page, Page::Remote);
    assert!(!(0..model.count()).any(|i| model.item(i) == Item::ForgetRemote));
    select(&mut model, Item::PairRemote);
    let remote_pair = model.step(power(), 2);
    assert!(remote_pair.contains(Actions::PAIR_REMOTE));
    assert!(!remote_pair.intersects(Actions::PAIR_DEVICE | Actions::CLIENTS_OPEN));
    use crate::bluetooth::remote::control::RemoteStatus;
    model.update_remote(RemoteStatus::Searching, true, true);
    assert!(model.step(power(), 2).contains(Actions::CANCEL_REMOTE));
    model.update_remote(RemoteStatus::Ready, true, false);
    assert_eq!(model.item(model.navigation.selected), Item::Back);
    select(&mut model, Item::PairRemote);
    assert!(!model.step(power(), 2).contains(Actions::PAIR_REMOTE));
    select(&mut model, Item::ForgetRemote);
    let remote_forget = model.step(power(), 2);
    assert!(remote_forget.contains(Actions::FORGET_REMOTE));
    assert!(!remote_forget.intersects(Actions::PAIR_DEVICE | Actions::CLIENT_REVOKE));
    select(&mut model, Item::Back);
    model.step(power(), 3);
    assert_eq!(model.navigation.page, Page::Bluetooth);
    assert_eq!(model.item(model.navigation.selected), Item::RemoteSettings);
    select(&mut model, Item::Back);
    model.step(power(), 3);
    assert_eq!(model.navigation.page, Page::Root);
    assert_eq!(
        model.item(model.navigation.selected),
        Item::BluetoothSettings
    );
}

#[test]
fn remote_status_changes_preserve_back_selection_when_forget_appears_or_disappears() {
    use crate::bluetooth::remote::control::RemoteStatus;
    let mut model = UiModel::new(Default::default());
    model.navigation.view = View::Menu;
    model.enter(Page::Remote);
    select(&mut model, Item::Back);
    model.update_remote(RemoteStatus::Ready, true, false);
    assert_eq!(model.item(model.navigation.selected), Item::Back);
    select(&mut model, Item::ForgetRemote);
    model.update_remote(RemoteStatus::Idle, false, false);
    assert_eq!(model.item(model.navigation.selected), Item::Back);
    assert_eq!(model.count(), 2);
}

#[test]
fn bluetooth_toggle_still_applies_and_saves_from_the_submenu() {
    let mut model = UiModel::new(Default::default());
    model.navigation.view = View::Menu;
    model.enter(Page::Bluetooth);
    let before = model.preferences.settings.bluetooth;
    model.step(power(), 0);
    assert!(model.navigation.editing);
    let action = model.step(
        ButtonEvents {
            pressed: 1,
            ..Default::default()
        },
        1,
    );
    assert!(action.contains(Actions::BLUETOOTH));
    assert_ne!(model.preferences.settings.bluetooth, before);
    assert!(model.step(power(), 2).contains(Actions::SAVE));
}

#[test]
fn client_confirmation_defaults_to_cancel_and_list_always_has_an_exit() {
    use crate::ui::clients::{ClientAction, ClientMenu};
    let entries: Vec<_> = (0..10)
        .map(|id| ClientIdentity {
            kind: 0,
            address: [id; 6],
        })
        .collect();
    let mut menu = ClientMenu::default();
    menu.show(Some(ClientList {
        generation: 1,
        entries,
    }));
    menu.step(power());
    assert!(menu.confirm);
    assert_eq!(menu.confirm_selected, 1);
    assert!(menu.step(power()) == ClientAction::Redraw);
    assert!(!menu.confirm);
    assert_eq!(menu.count(), 10);
    menu.step(power());
    menu.step(ButtonEvents {
        pressed: 2,
        ..Default::default()
    });
    assert_eq!(menu.confirm_selected, 0);
    assert!(menu.step(power()) == ClientAction::Revoke);
    assert_eq!(menu.selected, 0);
    menu.step(ButtonEvents {
        pressed: 1,
        ..Default::default()
    });
    assert_eq!(menu.selected, 10);
    menu.step(power());
    assert!(!menu.open);
    for list in [None, Some(ClientList::default())] {
        menu.show(list);
        menu.step(power());
        assert!(!menu.open);
    }
}
