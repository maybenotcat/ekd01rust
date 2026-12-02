//! Physical OTA recovery navigation; activation remains an explicit phone action.
use crate::input::ButtonEvents;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct UpdateStatus {
    pub identity: [u8; 32],
    pub phase: u8,
    pub received: u32,
    pub total: u32,
    pub can_cancel: bool,
    pub failed: bool,
}
#[derive(Default)]
pub struct UpdateMenu {
    pub open: bool,
    pub status: UpdateStatus,
    pub back: bool,
    pub confirm: bool,
}
#[derive(PartialEq, Eq)]
pub enum UpdateAction {
    None,
    Redraw,
    Cancel,
}
impl UpdateMenu {
    pub fn show(&mut self, status: UpdateStatus) {
        *self = Self {
            open: true,
            status,
            back: true,
            confirm: false,
        };
    }
    pub fn refresh(&mut self, status: UpdateStatus) -> bool {
        if self.status == status {
            return false;
        }
        if !status.can_cancel || self.status.identity != status.identity {
            self.back = true;
            self.confirm = false;
        }
        self.status = status;
        true
    }
    pub fn step(&mut self, keys: ButtonEvents) -> UpdateAction {
        if (keys.pressed | keys.repeat) & 3 != 0 {
            self.back = !self.status.can_cancel || !self.back;
            self.confirm = false;
            return UpdateAction::Redraw;
        }
        if keys.short & 4 != 0 {
            if self.back || !self.status.can_cancel {
                self.open = false;
            } else if self.confirm {
                self.confirm = false;
                return UpdateAction::Cancel;
            } else {
                self.confirm = true;
            }
            return UpdateAction::Redraw;
        }
        UpdateAction::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn physical_cancel_requires_selection_and_confirmation_and_back_always_works() {
        let mut menu = UpdateMenu::default();
        let status = UpdateStatus {
            phase: 1,
            total: 65536,
            can_cancel: true,
            ..Default::default()
        };
        menu.show(status);
        let power = ButtonEvents {
            short: 4,
            ..Default::default()
        };
        assert_eq!(menu.step(power) == UpdateAction::Redraw, true);
        assert!(!menu.open);
        menu.show(status);
        menu.step(ButtonEvents {
            pressed: 1,
            ..Default::default()
        });
        assert!(menu.step(power) == UpdateAction::Redraw);
        assert!(menu.confirm);
        menu.refresh(UpdateStatus {
            received: 1024,
            ..status
        });
        assert!(menu.confirm); // Progress alone does not move a deliberate selection.
        assert!(menu.step(power) == UpdateAction::Cancel);
        menu.confirm = true;
        menu.refresh(UpdateStatus {
            identity: [1; 32],
            ..status
        });
        assert!(menu.back && !menu.confirm);
        menu.refresh(UpdateStatus {
            can_cancel: false,
            failed: true,
            ..status
        });
        assert!(menu.back && !menu.confirm);
        menu.step(power);
        assert!(!menu.open);
    }
}
