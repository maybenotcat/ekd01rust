//! Protocol-independent ownership boundary. Only one backend owns UART3.
pub use super::status::{BasicStatus, BikeStatus};
use super::{
    bafang_can::CanMotorClient,
    bafang_can::settings::{BlockId, ParameterBlock},
    bafang_can::transfer::RequestResult,
    bafang_uart::BafangUartClient,
    bbs_fw::{
        BbsFwClient,
        state::{Operation as BbsOperation, RangeMode, View as BbsView},
    },
    mode::MotorProtocol,
    tongsheng::TongshengClient,
};
use crate::preferences::Settings;
use alloc::boxed::Box;

pub trait MotorBackend: Send {
    fn stock_view(&self) -> Option<&super::bafang_uart::settings::View> {
        None
    }
    fn stock_request(
        &mut self,
        _operation: super::bafang_uart::settings::Operation,
        _now: u32,
    ) -> RequestResult {
        RequestResult::Invalid
    }
    /// One-shot adoption of a backend's configured startup level by the UI.
    fn take_startup_assist(&mut self) -> Option<u8> {
        None
    }
    /// Explicit rider selection, including selecting the already displayed zero.
    fn select_assist(&mut self) {}
    fn bbs_view(&self) -> Option<&BbsView> {
        None
    }
    fn bbs_request(&mut self, _operation: BbsOperation, _now: u32) -> RequestResult {
        RequestResult::Invalid
    }
    fn bbs_range_mode(&mut self, _mode: RangeMode) {}
    fn battery_monitor(&mut self, _active: bool, _now: u32) {}
    fn walk(&mut self, _enabled: bool) {}
    fn status(&self) -> &BikeStatus;
    fn controls(&mut self, levels: u8, assist: u8, lights: bool, power_mode: u8);
    fn stop(&mut self);
    fn force_stop(&mut self);
    fn clear_trip(&mut self);
    fn restore_trip(&mut self, metres: u32);
    fn busy(&self) -> bool;
    fn read_basic(&mut self, now: u32) -> RequestResult;
    fn apply_basic(&mut self, values: [u16; 3], now: u32) -> RequestResult;
    fn read_block(&mut self, id: BlockId, now: u32) -> RequestResult;
    fn apply_block(
        &mut self,
        id: BlockId,
        block: ParameterBlock,
        revision: u32,
        now: u32,
    ) -> RequestResult;
    fn service(&mut self, now: u32, key: &mut dyn FnMut(u8));
}

pub struct MotorOwner {
    backend: Box<dyn MotorBackend>,
}
impl MotorOwner {
    pub fn stock_view(&self) -> Option<&super::bafang_uart::settings::View> {
        self.backend.stock_view()
    }
    pub fn stock_request(
        &mut self,
        operation: super::bafang_uart::settings::Operation,
        now: u32,
    ) -> RequestResult {
        self.backend.stock_request(operation, now)
    }
    pub fn take_startup_assist(&mut self) -> Option<u8> {
        self.backend.take_startup_assist()
    }
    pub fn select_assist(&mut self) {
        self.backend.select_assist();
    }
    pub fn bbs_view(&self) -> Option<&BbsView> {
        self.backend.bbs_view()
    }
    pub fn bbs_request(&mut self, operation: BbsOperation, now: u32) -> RequestResult {
        self.backend.bbs_request(operation, now)
    }
    pub fn bbs_range_mode(&mut self, mode: RangeMode) {
        self.backend.bbs_range_mode(mode);
    }
    pub fn battery_monitor(&mut self, active: bool, now: u32) {
        self.backend.battery_monitor(active, now);
    }
    pub fn walk(&mut self, enabled: bool) {
        self.backend.walk(enabled);
    }
    pub fn start(now: u32) -> Self {
        Self::configured(now, &Settings::default())
    }
    pub fn configured(now: u32, settings: &Settings) -> Self {
        let backend: Box<dyn MotorBackend> = match settings.motor_protocol.for_hardware() {
            MotorProtocol::BafangCan => Box::new(CanMotorClient::start(now)),
            MotorProtocol::TongshengUart => Box::new(TongshengClient::start(now, settings)),
            MotorProtocol::BafangUart => Box::new(BafangUartClient::start(now, settings)),
            MotorProtocol::BbsFw => Box::new(BbsFwClient::start(now, settings)),
        };
        Self { backend }
    }
    pub fn status(&self) -> &BikeStatus {
        self.backend.status()
    }
    pub fn controls(&mut self, levels: u8, assist: u8, lights: bool, power_mode: u8) {
        self.backend.controls(levels, assist, lights, power_mode)
    }
    pub fn stop(&mut self) {
        self.backend.stop()
    }
    pub fn force_stop(&mut self) {
        self.backend.force_stop()
    }
    pub fn clear_trip(&mut self) {
        self.backend.clear_trip()
    }
    pub fn restore_trip(&mut self, metres: u32) {
        self.backend.restore_trip(metres)
    }
    pub fn busy(&self) -> bool {
        self.backend.busy()
    }
    pub fn read_basic(&mut self, now: u32) -> RequestResult {
        self.backend.read_basic(now)
    }
    pub fn apply_basic(&mut self, values: [u16; 3], now: u32) -> RequestResult {
        self.backend.apply_basic(values, now)
    }
    pub fn read_block(&mut self, id: BlockId, now: u32) -> RequestResult {
        self.backend.read_block(id, now)
    }
    pub fn apply_block(
        &mut self,
        id: BlockId,
        block: ParameterBlock,
        revision: u32,
        now: u32,
    ) -> RequestResult {
        self.backend.apply_block(id, block, revision, now)
    }
    pub fn service(&mut self, now: u32, mut key: impl FnMut(u8)) {
        self.backend.service(now, &mut key);
    }
}

// Host protocol tests exercise the owner directly with a substituted UART.
#[cfg(not(target_arch = "arm"))]
pub type MotorClient = MotorOwner;
#[cfg(target_arch = "arm")]
pub use super::worker::MotorClient;

impl MotorBackend for CanMotorClient {
    fn status(&self) -> &BikeStatus {
        CanMotorClient::status(self)
    }
    fn controls(&mut self, levels: u8, assist: u8, lights: bool, power_mode: u8) {
        CanMotorClient::controls(self, levels, assist, lights, power_mode)
    }
    fn stop(&mut self) {
        CanMotorClient::stop(self)
    }
    fn force_stop(&mut self) {
        CanMotorClient::force_stop(self)
    }
    fn clear_trip(&mut self) {
        CanMotorClient::clear_trip(self)
    }
    fn restore_trip(&mut self, metres: u32) {
        CanMotorClient::restore_trip(self, metres)
    }
    fn busy(&self) -> bool {
        CanMotorClient::busy(self)
    }
    fn read_basic(&mut self, now: u32) -> RequestResult {
        CanMotorClient::read_basic(self, now)
    }
    fn apply_basic(&mut self, values: [u16; 3], now: u32) -> RequestResult {
        CanMotorClient::apply_basic(self, values, now)
    }
    fn read_block(&mut self, id: BlockId, now: u32) -> RequestResult {
        CanMotorClient::read_block(self, id, now)
    }
    fn apply_block(
        &mut self,
        id: BlockId,
        block: ParameterBlock,
        revision: u32,
        now: u32,
    ) -> RequestResult {
        CanMotorClient::apply_block(self, id, block, revision, now)
    }
    fn service(&mut self, now: u32, key: &mut dyn FnMut(u8)) {
        CanMotorClient::service(self, now, key)
    }
}
