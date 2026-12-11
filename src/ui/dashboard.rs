use super::{Dashboard, DisplayValue};

#[derive(Clone, Default)]
pub(super) struct DashboardData {
    pub speed_tenths: i32,
    pub speed_available: bool,
    pub classic_speed_fill: i32,
    pub power: DisplayValue,
    pub voltage: DisplayValue,
    pub battery: DisplayValue,
    pub trip: DisplayValue,
    pub odometer: DisplayValue,
    pub assist: i32,
    pub lights: bool,
    pub bluetooth: i32,
    pub fault: bool,
    pub error_code: i32,
    pub service_due: bool,
}

impl DashboardData {
    pub fn apply(self, ui: &Dashboard) {
        // Slint setters suppress equal values. Separate properties prevent one
        // changed field from invalidating the rest of the dashboard.
        ui.set_dashboard_speed_tenths(self.speed_tenths);
        ui.set_dashboard_speed_available(self.speed_available);
        ui.set_dashboard_classic_speed_fill(self.classic_speed_fill);
        ui.set_dashboard_power(self.power);
        ui.set_dashboard_voltage(self.voltage);
        ui.set_dashboard_battery(self.battery);
        ui.set_dashboard_trip(self.trip);
        ui.set_dashboard_odometer(self.odometer);
        ui.set_dashboard_assist(self.assist);
        ui.set_dashboard_lights(self.lights);
        ui.set_dashboard_bluetooth(self.bluetooth);
        ui.set_dashboard_fault(self.fault);
        ui.set_dashboard_error_code(self.error_code);
        ui.set_dashboard_service_due(self.service_due);
    }
}
