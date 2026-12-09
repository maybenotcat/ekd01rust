use super::data::Item;
use crate::{
    input::ButtonEvents,
    motor::{
        bafang_can::settings::{BlockId, Draft, Parameter},
        bafang_can::transfer::{AdvancedView, TransferStatus},
    },
    preferences::Preferences,
    protocol::wheel_circumference,
};

bitflags::bitflags! {
    #[derive(Clone,Copy,Default)]
    pub struct Actions:u32 {
        const REDRAW=1; const CONTROLS=2; const BRIGHTNESS=4; const RESET_TRIP=8;
        const SHUTDOWN=16; const MOTOR_APPLY=32; const CLOCK=64; const RESET_SETTINGS=128;
        const BLUETOOTH=256; const ADV_READ=512; const ADV_APPLY=1024;
        const START_READ=2048; const START_APPLY=4096; const SAVE=8192;
        const MOTOR_READ=16384; const ASSIST_INTENT=32768;
        const PAIR_DEVICE=65536;
        const CLIENTS_OPEN=131072; const CLIENT_REVOKE=262144;
        const UPDATE_OPEN=524288; const UPDATE_CANCEL=1048576;
        const PAIR_REMOTE=2097152; const FORGET_REMOTE=4194304;
        const CANCEL_REMOTE=8388608;
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Dashboard,
    Ride,
    Menu,
    Diagnostics,
    Information,
    BbsSettings,
    StockSettings,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Root,
    Display,
    Motor,
    Information,
    Advanced,
    Current,
    Speed,
    Start,
    Service,
    Bluetooth,
    Remote,
}
const LEVEL_ITEMS: [Item; 9] = [
    Item::Level1,
    Item::Level2,
    Item::Level3,
    Item::Level4,
    Item::Level5,
    Item::Level6,
    Item::Level7,
    Item::Level8,
    Item::Level9,
];
impl Page {
    pub fn parameter(self) -> Option<Parameter> {
        match self {
            Self::Current => Some(Parameter::Current),
            Self::Speed => Some(Parameter::Speed),
            Self::Start => Some(Parameter::Start),
            _ => None,
        }
    }
    fn items(self) -> &'static [Item] {
        use Item::*;
        match self {
            Self::Root => &[
                Display,
                Motor,
                Information,
                BluetoothSettings,
                FirmwareUpdate,
                FactoryReset,
                About,
                Exit,
            ],
            Self::Display => &[
                Units,
                Brightness,
                Theme,
                FlipScreen,
                BatterySource,
                AutoOff,
                Trip,
                Hour,
                Minute,
                Language,
                Service,
                Back,
            ],
            Self::Motor => &[Levels, Limit, Wheel, Circumference, Advanced, Back],
            Self::Information => &[BatteryInfo, Errors, ErrorClear, Diagnostics, Back],
            Self::Bluetooth => &[Bluetooth, PairDevice, PairedClients, RemoteSettings, Back],
            Self::Remote => &[PairRemote, Back],
            Self::Advanced => &[Current, Speed, Start, PowerMode, Back],
            Self::Service => &[
                ServiceInterval,
                ServiceDistance,
                Odometer,
                ServiceReset,
                Back,
            ],
            _ => &[],
        }
    }
    fn parent(self) -> (Self, Item) {
        match self {
            Self::Root => (Self::Root, Item::Exit),
            Self::Display => (Self::Root, Item::Display),
            Self::Motor => (Self::Root, Item::Motor),
            Self::Information => (Self::Root, Item::Information),
            Self::Advanced => (Self::Motor, Item::Advanced),
            Self::Current => (Self::Advanced, Item::Current),
            Self::Speed => (Self::Advanced, Item::Speed),
            Self::Start => (Self::Advanced, Item::Start),
            Self::Service => (Self::Display, Item::Service),
            Self::Bluetooth => (Self::Root, Item::BluetoothSettings),
            Self::Remote => (Self::Bluetooth, Item::RemoteSettings),
        }
    }
}
#[derive(Default)]
pub struct Navigation {
    pub view: View,
    pub page: Page,
    pub selected: usize,
    pub editing: bool,
    pub confirm_reset: bool,
    pub info_page: Option<Item>,
    pub error_page: usize,
    pub battery_page: usize,
    combo_started: Option<u32>,
    combo_fired: bool,
    repeated: u8,
}
#[derive(Default)]
pub struct BasicDraft {
    pub limit_x10: u16,
    pub wheel: u16,
    pub circumference: u16,
    pub valid: u8,
    pub dirty: bool,
}
pub struct UiModel {
    pub remote_status: crate::bluetooth::remote::control::RemoteStatus,
    pub remote_configured: bool,
    pub remote_searching: bool,
    pub update: super::update::UpdateMenu,
    pub clients: super::clients::ClientMenu,
    pub bbs: super::bbs_fw::Editor,
    pub stock: super::bafang_uart::Editor,
    pub battery_pages: usize,
    pub walk: bool,
    pub motor_protocol: crate::motor::mode::MotorProtocol,
    pub preferences: Preferences,
    pub navigation: Navigation,
    pub basic: BasicDraft,
    pub limits: Draft,
    pub start: Draft,
    pub assist: u8,
    pub lights: bool,
    pub hour: u8,
    pub minute: u8,
    pub clock_valid: bool,
    pub save_error: bool,
    pub motor_busy: bool,
    pub motor_online: bool,
    input_flipped: bool,
}
impl UiModel {
    pub fn new(mut preferences: Preferences) -> Self {
        preferences.settings.motor_protocol = preferences.settings.motor_protocol.for_hardware();
        if preferences.settings.motor_protocol == crate::motor::mode::MotorProtocol::TongshengUart {
            (
                preferences.settings.uart_speed_limit,
                preferences.settings.uart_wheel_x10,
            ) = crate::motor::tongsheng::codec::normalize_settings(
                preferences.settings.uart_speed_limit,
                preferences.settings.uart_wheel_x10,
            );
        }
        Self {
            remote_status: Default::default(),
            remote_configured: false,
            remote_searching: false,
            update: super::update::UpdateMenu::default(),
            clients: super::clients::ClientMenu::default(),
            bbs: super::bbs_fw::Editor::default(),
            stock: super::bafang_uart::Editor::default(),
            battery_pages: 1,
            motor_protocol: preferences.settings.motor_protocol,
            walk: false,
            input_flipped: preferences.settings.flip_screen,
            preferences,
            navigation: Navigation::default(),
            basic: BasicDraft::default(),
            limits: Draft::default(),
            start: Draft::default(),
            assist: 0,
            lights: false,
            hour: 0,
            minute: 0,
            clock_valid: false,
            save_error: false,
            motor_busy: false,
            motor_online: false,
        }
    }
    pub fn uart_mode(&self) -> bool {
        self.motor_protocol != crate::motor::mode::MotorProtocol::BafangCan
    }
    fn page_items(&self) -> &'static [Item] {
        if self.navigation.page == Page::Display
            && crate::hardware::HARDWARE == crate::hardware::Hardware::Uart
        {
            &[
                Item::Units,
                Item::Brightness,
                Item::Theme,
                Item::FlipScreen,
                Item::BatterySource,
                Item::MotorProtocol,
                Item::AutoOff,
                Item::Trip,
                Item::Hour,
                Item::Minute,
                Item::Language,
                Item::Service,
                Item::Back,
            ]
        } else if self.navigation.page == Page::Motor && self.uart_mode() {
            if self.motor_protocol == crate::motor::mode::MotorProtocol::BbsFw {
                return &[Item::Levels, Item::BbsSettings, Item::Back];
            }
            if self.motor_protocol == crate::motor::mode::MotorProtocol::BafangUart {
                &[
                    Item::Levels,
                    Item::Limit,
                    Item::Wheel,
                    Item::StockSettings,
                    Item::Back,
                ]
            } else {
                &[Item::Limit, Item::Wheel, Item::Back]
            }
        } else if self.navigation.page == Page::Remote && self.remote_configured {
            &[Item::PairRemote, Item::ForgetRemote, Item::Back]
        } else {
            self.navigation.page.items()
        }
    }
    pub fn count(&self) -> usize {
        if self.navigation.page.parameter().is_some() {
            self.preferences.settings.levels as usize + 1
        } else {
            self.page_items().len()
        }
    }
    pub fn update_remote(
        &mut self,
        status: crate::bluetooth::remote::control::RemoteStatus,
        configured: bool,
        searching: bool,
    ) -> Actions {
        if self.remote_status == status
            && self.remote_configured == configured
            && self.remote_searching == searching
        {
            return Actions::empty();
        }
        let selected = if status == crate::bluetooth::remote::control::RemoteStatus::Ready
            && self.navigation.page == Page::Remote
            && self.item(self.navigation.selected) == Item::PairRemote
        {
            Item::Back
        } else {
            self.item(self.navigation.selected)
        };
        self.remote_status = status;
        self.remote_configured = configured;
        self.remote_searching = searching;
        if self.navigation.page == Page::Remote {
            self.navigation.selected = (0..self.count())
                .find(|&index| self.item(index) == selected)
                .unwrap_or(self.count() - 1);
        }
        Actions::REDRAW
    }
    pub fn item(&self, row: usize) -> Item {
        if self.navigation.page.parameter().is_some() {
            if row < self.preferences.settings.levels as usize {
                LEVEL_ITEMS[row]
            } else {
                Item::Back
            }
        } else {
            self.page_items().get(row).copied().unwrap_or(Item::Back)
        }
    }
    pub fn enter(&mut self, page: Page) {
        self.navigation.page = page;
        self.navigation.selected = 0;
        self.navigation.editing = false;
        self.navigation.confirm_reset = false;
    }
    fn back(&mut self) {
        let (page, item) = self.navigation.page.parent();
        self.enter(page);
        self.navigation.selected = (0..self.count())
            .find(|row| self.item(*row) == item)
            .unwrap_or(0);
    }
    pub fn motor_readback(&mut self, limit: u16, wheel: u16, circumference: u16) {
        // A complete controller status must remain visible even when its values
        // lie outside our editor bounds. Validate writes at the protocol boundary.
        if self.navigation.editing || self.basic.dirty {
            return;
        }
        self.basic = BasicDraft {
            limit_x10: limit / 10,
            wheel,
            circumference,
            valid: 7,
            dirty: false,
        };
    }
    pub fn advanced_readback(&mut self, view: &AdvancedView) {
        self.start.synchronize(
            &view.start,
            BlockId::StartResponse,
            self.navigation.editing,
            view.state == TransferStatus::Verified && view.block_id == Some(BlockId::StartResponse),
        );
        self.limits.synchronize(
            &view.limits,
            BlockId::AssistLimits,
            self.navigation.editing,
            view.state == TransferStatus::Verified && view.block_id == Some(BlockId::AssistLimits),
        );
    }
    fn adjust(value: u32, direction: i32, min: u32, max: u32, step: u32) -> u32 {
        if value < min || value > max {
            return if direction > 0 { min } else { max };
        }
        if direction > 0 {
            value.saturating_add(step).min(max)
        } else {
            value.saturating_sub(step).max(min)
        }
    }
    /// Remote keys change assist even while a menu is visible; never navigate it.
    pub fn remote_assist(&mut self, up: bool) -> Actions {
        let maximum = if self.motor_protocol == crate::motor::mode::MotorProtocol::TongshengUart {
            5
        } else {
            self.preferences.settings.levels
        };
        let before = self.assist;
        self.assist = if up {
            self.assist.saturating_add(1).min(maximum)
        } else {
            self.assist.saturating_sub(1)
        };
        let mut actions = Actions::empty();
        if self.assist != before {
            actions |= Actions::CONTROLS | Actions::REDRAW;
        }
        if self.motor_protocol == crate::motor::mode::MotorProtocol::BbsFw {
            actions |= Actions::ASSIST_INTENT | Actions::CONTROLS;
        }
        actions
    }
    fn draft_mut(&mut self) -> &mut Draft {
        if self.navigation.page == Page::Start {
            &mut self.start
        } else {
            &mut self.limits
        }
    }
    fn edit(&mut self, item: Item, direction: i32) -> Actions {
        use Item::*;
        let uart = self.uart_mode();
        let tongsheng = self.motor_protocol == crate::motor::mode::MotorProtocol::TongshengUart;
        let settings = &mut self.preferences.settings;
        let mut actions = Actions::REDRAW;
        match item {
            Brightness => {
                settings.brightness =
                    Self::adjust(settings.brightness as u32, direction, 1, 5, 1) as u8;
                actions |= Actions::BRIGHTNESS;
            }
            Units => settings.imperial = !settings.imperial,
            Bluetooth => {
                settings.bluetooth = !settings.bluetooth;
                actions |= Actions::BLUETOOTH;
            }
            Language => {
                settings.language =
                    crate::localization::Language::next(settings.language, direction)
            }
            MotorProtocol => settings.motor_protocol = settings.motor_protocol.next(),
            Theme => settings.theme.step(direction),
            FlipScreen => settings.flip_screen = !settings.flip_screen,
            BatterySource => settings.battery_source = settings.battery_source.next(direction),
            PowerMode => {
                settings.power_mode =
                    (settings.power_mode as i32 + 4 + direction).rem_euclid(4) as u8;
                actions |= Actions::CONTROLS;
            }
            ServiceInterval => {
                settings.service_interval_km =
                    Self::adjust(settings.service_interval_km, direction, 0, 10000, 500)
            }
            AutoOff => {
                settings.auto_off_minutes =
                    Self::adjust(settings.auto_off_minutes as u32, direction, 0, 10, 1) as u8
            }
            Hour => {
                self.hour = (self.hour as i32 + 24 + direction).rem_euclid(24) as u8;
                self.clock_valid = true;
            }
            Minute => {
                self.minute = (self.minute as i32 + 60 + direction).rem_euclid(60) as u8;
                self.clock_valid = true;
            }
            Levels => {
                settings.levels = match (settings.levels, direction > 0) {
                    (3, true) | (9, false) => 5,
                    (5, true) | (3, false) => 9,
                    _ => 3,
                };
                self.assist = 0;
                actions |= Actions::CONTROLS;
            }
            Limit => {
                use crate::protocol::basic_bounds::*;
                self.basic.limit_x10 = Self::adjust(
                    self.basic.limit_x10 as u32,
                    direction,
                    if tongsheng {
                        crate::motor::tongsheng::codec::LIMIT_MIN_KMH as u32 * 10
                    } else if uart {
                        100
                    } else {
                        (LIMIT_MIN_X100 / 10) as u32
                    },
                    if tongsheng {
                        crate::motor::tongsheng::codec::LIMIT_MAX_KMH as u32 * 10
                    } else if uart {
                        600
                    } else {
                        (LIMIT_MAX_X100 / 10) as u32
                    },
                    10,
                ) as u16;
                self.basic.valid |= 1;
                self.basic.dirty = true;
            }
            Wheel => {
                use crate::protocol::basic_bounds::*;
                self.basic.wheel = Self::adjust(
                    self.basic.wheel as u32,
                    direction,
                    if tongsheng {
                        crate::motor::tongsheng::codec::WHEEL_MIN_X10 as u32
                    } else if uart {
                        50
                    } else {
                        WHEEL_MIN_X10 as u32
                    },
                    if tongsheng {
                        crate::motor::tongsheng::codec::WHEEL_MAX_X10 as u32
                    } else if uart {
                        350
                    } else {
                        WHEEL_MAX_X10 as u32
                    },
                    if uart { 10 } else { 5 },
                ) as u16;
                self.basic.circumference = wheel_circumference(self.basic.wheel).unwrap_or(0);
                self.basic.valid |= 6;
                self.basic.dirty = true;
            }
            Circumference => {
                use crate::protocol::basic_bounds::*;
                self.basic.circumference = Self::adjust(
                    self.basic.circumference as u32,
                    direction,
                    CIRCUMFERENCE_MIN_MM as u32,
                    CIRCUMFERENCE_MAX_MM as u32,
                    1,
                ) as u16;
                self.basic.valid |= 4;
                self.basic.dirty = true;
            }
            FactoryReset | Trip | ServiceReset | ErrorClear => {
                self.navigation.confirm_reset = !self.navigation.confirm_reset
            }
            _ => {
                if let Some(index) = LEVEL_ITEMS.iter().position(|candidate| *candidate == item) {
                    let parameter = self.navigation.page.parameter();
                    let levels = settings.levels;
                    if let Some(parameter) = parameter {
                        let draft = self.draft_mut();
                        if draft.valid {
                            let old = draft
                                .block
                                .get(parameter, levels, index as u8 + 1)
                                .unwrap_or(0);
                            let value = Self::adjust(
                                old as u32,
                                direction,
                                1,
                                parameter.maximum() as u32,
                                1,
                            ) as u8;
                            if draft.block.set(parameter, levels, index as u8 + 1, value) {
                                draft.dirty = true;
                            }
                        }
                    }
                }
            }
        }
        actions
    }
    fn finish_edit(&mut self, item: Item) -> Actions {
        use Item::*;
        self.navigation.editing = false;
        let mut actions = Actions::REDRAW;
        if matches!(item, Limit | Wheel | Circumference) && self.basic.dirty {
            actions |= Actions::MOTOR_APPLY;
            if self.uart_mode() {
                self.preferences.settings.uart_wheel_x10 = self.basic.wheel;
                self.preferences.settings.uart_speed_limit = (self.basic.limit_x10 / 10) as u8;
                actions |= Actions::SAVE;
            }
        }
        if LEVEL_ITEMS.contains(&item) && self.draft_mut().dirty {
            actions |= if self.navigation.page == Page::Start {
                Actions::START_APPLY
            } else {
                Actions::ADV_APPLY
            };
        }
        if matches!(
            item,
            MotorProtocol
                | Brightness
                | Units
                | Bluetooth
                | Language
                | Theme
                | FlipScreen
                | BatterySource
                | PowerMode
                | ServiceInterval
                | AutoOff
                | Levels
        ) {
            actions |= Actions::SAVE;
        }
        if matches!(item, Hour | Minute) {
            actions |= Actions::CLOCK;
        }
        if self.navigation.confirm_reset {
            match item {
                Trip => actions |= Actions::RESET_TRIP | Actions::SAVE,
                ServiceReset => {
                    self.preferences.since_service_m = 0;
                    actions |= Actions::SAVE;
                }
                ErrorClear => {
                    self.preferences.errors.fill(0);
                    actions |= Actions::SAVE;
                }
                FactoryReset => {
                    let mut preferences = self.preferences;
                    preferences.factory_reset();
                    let active_protocol = self.motor_protocol;
                    *self = Self::new(preferences);
                    self.motor_protocol = active_protocol;
                    self.navigation.view = View::Menu;
                    actions |= Actions::RESET_SETTINGS
                        | Actions::BRIGHTNESS
                        | Actions::CONTROLS
                        | Actions::BLUETOOTH
                        | Actions::SAVE;
                }
                _ => {}
            }
        }
        self.navigation.confirm_reset = false;
        actions
    }
    fn activate(&mut self, item: Item) -> Actions {
        if self.navigation.editing {
            return self.finish_edit(item);
        }
        use Item::*;
        let mut actions = Actions::REDRAW;
        match item {
            BluetoothSettings => self.enter(Page::Bluetooth),
            RemoteSettings => {
                self.enter(Page::Remote);
                if self.remote_status == crate::bluetooth::remote::control::RemoteStatus::Ready {
                    self.navigation.selected = self.count() - 1;
                }
            }
            PairDevice => actions |= Actions::PAIR_DEVICE,
            PairRemote if self.remote_searching => actions |= Actions::CANCEL_REMOTE,
            PairRemote
                if self.remote_status != crate::bluetooth::remote::control::RemoteStatus::Ready =>
            {
                actions |= Actions::PAIR_REMOTE
            }
            PairRemote => {}
            ForgetRemote => actions |= Actions::FORGET_REMOTE,
            PairedClients => actions |= Actions::CLIENTS_OPEN,
            FirmwareUpdate => actions |= Actions::UPDATE_OPEN,
            StockSettings => {
                self.stock.open();
                self.navigation.view = View::StockSettings;
            }
            BbsSettings => {
                self.bbs.open(
                    self.preferences.settings.bbs_range_mode,
                    self.preferences.settings.power_mode != 0,
                    5200,
                );
                self.navigation.view = View::BbsSettings;
            }
            Display => self.enter(Page::Display),
            Motor => {
                self.enter(Page::Motor);
                if !self.basic.dirty {
                    self.basic.valid = 0;
                    actions |= Actions::MOTOR_READ;
                }
            }
            Information => self.enter(Page::Information),
            Advanced => {
                self.enter(Page::Advanced);
                if !self.limits.dirty {
                    self.limits.valid = false;
                    actions |= Actions::ADV_READ;
                }
            }
            Current | Speed => {
                self.enter(if item == Current {
                    Page::Current
                } else {
                    Page::Speed
                });
                if !self.limits.valid && !self.motor_busy {
                    actions |= Actions::ADV_READ;
                }
            }
            Start => {
                self.enter(Page::Start);
                if !self.start.dirty {
                    self.start.valid = false;
                    actions |= Actions::START_READ;
                }
            }
            Service => self.enter(Page::Service),
            Back => self.back(),
            Exit => {
                self.navigation.view = View::Dashboard;
                actions |= Actions::SAVE;
            }
            ServiceDistance | Odometer => {}
            Diagnostics => self.navigation.view = View::Diagnostics,
            BatteryInfo | CtrlInfo | DisplayInfo | TorqueInfo | Errors | Sensitivity | About => {
                if item == BatteryInfo {
                    self.navigation.battery_page = 0;
                }
                self.navigation.info_page = Some(item);
                self.navigation.view = View::Information;
            }
            _ => {
                let motor_value =
                    matches!(item, Limit | Wheel | Circumference) || LEVEL_ITEMS.contains(&item);
                let loaded = if matches!(item, Limit | Wheel | Circumference) {
                    self.basic.valid == 7
                } else {
                    self.draft_mut().valid
                };
                if !motor_value
                    || loaded && !self.motor_busy && (self.motor_online || self.uart_mode())
                {
                    self.navigation.editing = true;
                }
            }
        }
        actions
    }
    /// Entry point for the physical button queue, after MCU/GPIO filtering.
    pub fn step_physical(&mut self, keys: ButtonEvents, now: u32) -> Actions {
        let flipped = self.preferences.settings.flip_screen;
        if self.input_flipped != flipped {
            // Rotation can change while the editing key is still held. Keep
            // release/short suppression attached to the same physical key.
            self.navigation.repeated = ButtonEvents::orient_mask(self.navigation.repeated, true);
            self.input_flipped = flipped;
        }
        self.step(keys.oriented(flipped), now)
    }
    /// Process logical buttons; physical input must enter through step_physical.
    pub fn step(&mut self, mut keys: ButtonEvents, now: u32) -> Actions {
        keys.short &= !self.navigation.repeated;
        self.navigation.repeated &= !keys.released;
        if keys.long & 4 != 0 {
            return Actions::SHUTDOWN | Actions::REDRAW;
        }
        if self.update.open {
            return match self.update.step(keys) {
                super::update::UpdateAction::None => Actions::empty(),
                super::update::UpdateAction::Redraw => Actions::REDRAW,
                super::update::UpdateAction::Cancel => Actions::UPDATE_CANCEL | Actions::REDRAW,
            };
        }
        if self.clients.open {
            return match self.clients.step(keys) {
                super::clients::ClientAction::None => Actions::empty(),
                super::clients::ClientAction::Redraw => Actions::REDRAW,
                super::clients::ClientAction::Revoke => Actions::CLIENT_REVOKE | Actions::REDRAW,
            };
        }
        if self.walk && (keys.held & 3 != 2 || self.navigation.view == View::Menu) {
            self.walk = false;
            return Actions::CONTROLS | Actions::REDRAW;
        }
        let pair = keys.held & 3;
        if pair == 3 {
            let started = *self.navigation.combo_started.get_or_insert(now);
            if !self.navigation.combo_fired && now.wrapping_sub(started) >= 256 {
                let edit_actions = if self.navigation.editing {
                    self.finish_edit(self.item(self.navigation.selected))
                } else {
                    Actions::empty()
                };
                self.navigation.combo_fired = true;
                if self.navigation.view == View::StockSettings {
                    self.stock.finish_edit();
                }
                if self.navigation.view == View::BbsSettings {
                    self.bbs.finish_edit();
                }
                self.navigation.view = if self.navigation.view == View::Menu {
                    View::Dashboard
                } else {
                    View::Menu
                };
                self.enter(Page::Root);
                return Actions::REDRAW
                    | edit_actions
                    | if self.navigation.view == View::Dashboard {
                        Actions::SAVE
                    } else {
                        Actions::empty()
                    };
            }
            return Actions::empty();
        }
        if self.navigation.combo_started.is_some() {
            if pair == 0 {
                self.navigation.combo_started = None;
                self.navigation.combo_fired = false;
            }
            return Actions::empty();
        }
        if self.navigation.view == View::StockSettings {
            self.navigation.repeated |= (keys.pressed | keys.repeat) & 3;
            if !self.stock.step(keys) {
                self.navigation.view = View::Menu;
            }
            return Actions::REDRAW;
        }
        if self.navigation.view == View::BbsSettings {
            self.navigation.repeated |= (keys.pressed | keys.repeat) & 3;
            if !self.bbs.step(keys) {
                self.navigation.view = View::Menu;
            }
            return Actions::REDRAW;
        }
        if matches!(self.navigation.view, View::Information | View::Diagnostics) {
            if self.navigation.info_page == Some(Item::BatteryInfo)
                && self.navigation.view == View::Information
            {
                self.navigation.repeated |= (keys.pressed | keys.repeat) & 3;
                let movement = (keys.pressed | keys.short | keys.repeat) & 3;
                if movement != 0 {
                    let pages = self.battery_pages.max(1);
                    self.navigation.battery_page = (self.navigation.battery_page
                        + if movement & 1 != 0 { pages - 1 } else { 1 })
                        % pages;
                    return Actions::REDRAW;
                }
            }
            if self.navigation.info_page == Some(Item::Errors)
                && self.navigation.view == View::Information
            {
                self.navigation.repeated |= (keys.pressed | keys.repeat) & 3;
                let count = self
                    .preferences
                    .errors
                    .iter()
                    .take_while(|value| **value != 0)
                    .count();
                let movement = (keys.pressed | keys.short | keys.repeat) & 3;
                if count != 0 && movement != 0 {
                    self.navigation.error_page = (self.navigation.error_page
                        + if movement & 1 != 0 { count - 1 } else { 1 })
                        % count;
                    return Actions::REDRAW;
                }
            }
            if keys.short & 4 != 0 {
                self.navigation.view = View::Menu;
                return Actions::REDRAW;
            }
            return Actions::empty();
        }
        if self.navigation.view == View::Menu {
            self.navigation.repeated |= (keys.pressed | keys.repeat) & 3;
            let movement = (keys.pressed | keys.short | keys.repeat) & 3;
            let direction = if movement & 1 != 0 {
                1
            } else if movement & 2 != 0 {
                -1
            } else {
                0
            };
            let item = self.item(self.navigation.selected);
            let mut actions = Actions::empty();
            if direction != 0 {
                if self.navigation.editing {
                    actions |= self.edit(item, direction);
                } else {
                    self.navigation.selected =
                        (self.navigation.selected as i32 + self.count() as i32 - direction)
                            .rem_euclid(self.count() as i32) as usize;
                    self.navigation.confirm_reset = false;
                    actions |= Actions::REDRAW;
                }
            }
            if keys.short & 4 != 0 {
                actions |= self.activate(item);
            }
            return actions;
        }
        let mut actions = Actions::empty();
        if self.uart_mode() && keys.long & 2 != 0 && keys.held & 3 == 2 {
            self.walk = true;
            actions |= Actions::CONTROLS;
        }
        if self.motor_protocol == crate::motor::mode::MotorProtocol::BbsFw && keys.short & 3 != 0 {
            actions |= Actions::ASSIST_INTENT | Actions::CONTROLS;
        }
        if keys.short & 1 != 0
            && self.assist
                < if self.motor_protocol == crate::motor::mode::MotorProtocol::TongshengUart {
                    5
                } else {
                    self.preferences.settings.levels
                }
        {
            self.assist += 1;
            actions |= Actions::CONTROLS | Actions::REDRAW;
        }
        if keys.short & 2 != 0 && self.assist != 0 {
            self.assist -= 1;
            actions |= Actions::CONTROLS | Actions::REDRAW;
        }
        if keys.long & 1 != 0 {
            self.lights = !self.lights;
            actions |= Actions::CONTROLS | Actions::REDRAW;
        }
        if keys.short & 4 != 0 {
            self.navigation.view = if self.navigation.view == View::Dashboard {
                View::Ride
            } else {
                View::Dashboard
            };
            actions |= Actions::REDRAW;
        }
        actions
    }
}
