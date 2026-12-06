//! Render dashboard previews on the host without firmware or CPU emulation.
use slint::{ComponentHandle, PhysicalSize, platform::{Platform, PlatformError, WindowAdapter,
    software_renderer::{MinimalSoftwareWindow, RepaintBufferType, Rgb565Pixel}}};
use std::{rc::Rc, time::Duration};
slint::include_modules!();
struct Preview(Rc<MinimalSoftwareWindow>);
impl Platform for Preview {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> { Ok(self.0.clone()) }
    fn duration_since_start(&self) -> Duration { Duration::ZERO }
}
fn main() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    slint::platform::set_platform(Box::new(Preview(window.clone()))).unwrap();
    window.set_size(PhysicalSize::new(320, 240));
    let app = Dashboard::new().unwrap();
    app.show().unwrap();
    let mut pixels = vec![Rgb565Pixel::default(); 320 * 240];
    for theme in 0..=2 {
        app.set_theme(theme);
        for speed in [None, Some(0), Some(253), Some(1000)] {
            let mut data = app.get_dashboard_data();
            data.speed_available = speed.is_some();
            data.speed_tenths = speed.unwrap_or(0);
            app.set_dashboard_data(data);
            slint::platform::update_timers_and_animations();
            assert!(window.draw_if_needed(|r| { r.render(&mut pixels, 320); }));
            let bytes = unsafe { std::slice::from_raw_parts(pixels.as_ptr().cast::<u8>(), pixels.len()*2) };
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../build/dashboard-{theme}-{}.rgb565", speed.unwrap_or(-1)));
            std::fs::write(path, bytes).unwrap();
        }
    }
    app.set_theme(2);
    for fill in [0, 20, 37, 40, 60, 100] {
        let mut data = app.get_dashboard_data();
        data.speed_available = true;
        data.speed_tenths = 253;
        data.power.available = true;
        data.power.whole = fill * 20;
        app.set_dashboard_data(data);
        slint::platform::update_timers_and_animations();
        assert!(window.draw_if_needed(|r| { r.render(&mut pixels, 320); }));
        let bytes = unsafe { std::slice::from_raw_parts(pixels.as_ptr().cast::<u8>(), pixels.len()*2) };
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../build/dz50-power-{fill}.rgb565"));
        std::fs::write(path, bytes).unwrap();
    }
}
