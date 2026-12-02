use super::*;

impl Application {
    pub(in crate::application) fn service_remote_timers(&mut self, now: u32) {
        if self
            .remote_reboot
            .is_some_and(|deadline| now.wrapping_sub(deadline) as i32 >= 0)
        {
            DebugUart::log("[OTA] REBOOT\n");
            crate::soc::Watchdog::reset();
        }
        if self.power.state == PowerState::Running {
            self.update.poll();
            if self.model.update.open && self.model.update.refresh(self.update.local_status()) {
                self.next_render = now;
            }
        }
        self.settings_revision
            .observe(self.model.preferences.settings);
        if self
            .remote_radio_off
            .is_some_and(|deadline| now.wrapping_sub(deadline) as i32 >= 0)
        {
            self.remote_radio_off = None;
            BluetoothControl::set_enabled(self.model.preferences.settings.bluetooth);
        }
        if self.remote_walk.is_some_and(|(session, deadline)| {
            !rpc::current(session) || now.wrapping_sub(deadline) as i32 >= 0
        }) {
            self.remote_walk = None;
            self.motor.walk(self.model.walk);
        }
        if self
            .remote_shutdown
            .is_some_and(|deadline| now.wrapping_sub(deadline) as i32 >= 0)
        {
            self.shutdown(now, false);
        }
    }
}
