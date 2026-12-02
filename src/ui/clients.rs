//! Physical remembered-client navigation. Keys and persistence are owned elsewhere.
use crate::input::ButtonEvents;
use ekd01_app_protocol::bonds::{ClientIdentity, ClientList};

#[derive(Default)]
pub struct ClientMenu {
    pub open: bool,
    pub list: Option<ClientList>,
    pub selected: usize,
    pub confirm: bool,
    pub failed: bool,
}
#[derive(PartialEq, Eq)]
pub enum ClientAction {
    None,
    Redraw,
    Revoke,
}
impl ClientMenu {
    pub fn show(&mut self, list: Option<ClientList>) {
        *self = Self {
            open: true,
            failed: list.is_none(),
            list,
            ..Self::default()
        };
    }
    pub fn refresh(&mut self, list: Option<ClientList>) {
        if self.list != list {
            self.list = list;
            self.confirm = false;
            self.selected = self.selected.min(self.count());
        }
    }
    pub fn count(&self) -> usize {
        self.list.as_ref().map_or(0, |list| list.entries.len())
    }
    pub fn target(&self) -> Option<(u32, ClientIdentity)> {
        let list = self.list.as_ref()?;
        Some((list.generation, *list.entries.get(self.selected)?))
    }
    pub fn step(&mut self, keys: ButtonEvents) -> ClientAction {
        let movement = (keys.pressed | keys.repeat) & 3;
        if movement != 0 {
            let count = self.count() + 1; // Final row is always Back, including an empty/error list.
            self.selected = if movement & 1 != 0 {
                (self.selected + count - 1) % count
            } else {
                (self.selected + 1) % count
            };
            self.confirm = false;
            return ClientAction::Redraw;
        }
        if keys.short & 4 != 0 {
            if self.target().is_none() {
                self.open = false;
            } else if self.confirm {
                self.confirm = false;
                return ClientAction::Revoke;
            } else {
                self.confirm = true;
            }
            return ClientAction::Redraw;
        }
        ClientAction::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn revocation_needs_confirmation_and_a_changed_list_cancels_it() {
        let power = ButtonEvents {
            short: 4,
            ..Default::default()
        };
        let entry = ClientIdentity {
            kind: 0,
            address: [1; 6],
        };
        let list = ClientList {
            generation: 1,
            entries: alloc::vec![entry],
        };
        let mut menu = ClientMenu::default();
        menu.show(Some(list.clone()));
        assert!(menu.step(power) == ClientAction::Redraw);
        assert!(menu.confirm);
        let mut changed = list;
        changed.generation += 1;
        menu.refresh(Some(changed));
        assert!(!menu.confirm);
        assert!(menu.step(power) == ClientAction::Redraw);
        assert!(menu.step(power) == ClientAction::Revoke);
        assert_eq!(menu.target(), Some((2, entry)));
        menu.show(None);
        menu.step(power);
        assert!(!menu.open);
    }
}
