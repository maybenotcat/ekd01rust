//! A single UART owner on the preempting executor. UI/BLE retain local snapshots.
//! Runtime requests use bounded mailboxes, never shared backend references.
use super::{
    bafang_can::{
        settings::{BlockId, ParameterBlock},
        transfer::RequestResult,
    },
    bbs_fw::state::{Operation, RangeMode, View},
    client::{BikeStatus, MotorOwner},
};
use crate::{
    preferences::Settings,
    soc::{DebugUart, time::Timer},
};
use core::cell::RefCell;
use critical_section::Mutex;

mod admission;
mod commands;
use admission::{Admission, Poll};
use commands::{Commands, Request, RidingControls, Snapshot};

const ADMISSION_DEADLINE_TICKS: u32 = 2;
const SERVICE_PERIOD_TICKS: u64 = 1;
const SERVICE_GAP_WARNING_TICKS: u32 = 4;
const KEY_EVENT_CAPACITY: usize = 64;

struct Mailbox {
    commands: Commands,
    snapshot: Snapshot,
    admission: Admission<Request, RequestResult>,
    startup_assist: Option<u8>,
    keys: heapless::Deque<u8, KEY_EVENT_CAPACITY>,
    lost_keys: u32,
    services: u32,
    max_gap: u32,
}
static SHARED: Mutex<RefCell<Option<Mailbox>>> = Mutex::new(RefCell::new(None));

fn shared<T>(action: impl FnOnce(&mut Mailbox) -> T) -> T {
    critical_section::with(|cs| {
        action(
            SHARED
                .borrow(cs)
                .borrow_mut()
                .as_mut()
                .expect("motor mailbox"),
        )
    })
}

pub struct MotorClient {
    snapshot: Snapshot,
}
impl MotorClient {
    pub fn configured(now: u32, settings: &Settings, trip_m: u32) -> Self {
        // Initialization/allocation happens before transfer; the worker never
        // allocates or reconstructs a UART backend while background code runs.
        let mut owner = MotorOwner::configured(now, settings);
        owner.restore_trip(trip_m);
        owner.controls(settings.levels, 0, false, settings.power_mode);
        let snapshot = Snapshot::read(&owner);
        critical_section::with(|cs| {
            let mut mailbox = SHARED.borrow(cs).borrow_mut();
            assert!(mailbox.is_none(), "UART owner already installed");
            *mailbox = Some(Mailbox {
                commands: Commands::default(),
                snapshot,
                admission: Admission::new(),
                startup_assist: None,
                keys: heapless::Deque::new(),
                lost_keys: 0,
                services: 0,
                max_gap: 0,
            });
        });
        crate::executors::motor_spawner().spawn(motor_task(owner).unwrap());
        Self { snapshot }
    }
    pub fn status(&self) -> &BikeStatus {
        &self.snapshot.status
    }
    pub fn stock_view(&self) -> Option<&crate::motor::bafang_uart::settings::View> {
        self.snapshot.stock.as_ref()
    }
    pub fn stock_request(
        &mut self,
        operation: crate::motor::bafang_uart::settings::Operation,
        _: u32,
    ) -> RequestResult {
        self.request(Request::Stock(operation))
    }
    pub fn bbs_view(&self) -> Option<&View> {
        self.snapshot.bbs.as_ref()
    }
    pub fn busy(&self) -> bool {
        shared(|mailbox| mailbox.snapshot.busy || mailbox.admission.pending())
    }
    pub fn controls(&mut self, levels: u8, assist: u8, lights: bool, mode: u8) {
        shared(|mailbox| {
            mailbox.commands.controls = Some(RidingControls {
                levels,
                assist,
                lights,
                power_mode: mode,
            })
        });
    }
    pub fn walk(&mut self, enabled: bool) {
        shared(|mailbox| mailbox.commands.walk = Some(enabled));
    }
    pub fn battery_monitor(&mut self, active: bool, _: u32) {
        shared(|mailbox| mailbox.commands.battery_monitor = Some(active));
    }
    pub fn bbs_range_mode(&mut self, mode: RangeMode) {
        shared(|mailbox| mailbox.commands.range = Some(mode));
    }
    pub fn select_assist(&mut self) {
        shared(|mailbox| {
            mailbox.startup_assist = None;
            mailbox.commands.select_assist = true;
        });
    }
    pub fn stop(&mut self) {
        shared(|mailbox| mailbox.commands.stop = true);
    }
    pub fn force_stop(&mut self) {
        let _ = self.request(Request::ForceStop);
    }
    pub fn clear_trip(&mut self) {
        shared(|mailbox| mailbox.commands.clear_trip = true);
    }
    pub fn restore_trip(&mut self, metres: u32) {
        shared(|mailbox| mailbox.commands.restore_trip = Some(metres));
    }
    pub fn take_startup_assist(&mut self) -> Option<u8> {
        shared(|mailbox| mailbox.startup_assist.take())
    }
    /// Preserve the existing synchronous admission API, not the wire transaction.
    /// Only the worker validates commands. GPT preempts this wait within one tick;
    /// no UART response, flash operation or cryptographic work is awaited here.
    fn request(&mut self, request: Request) -> RequestResult {
        if mt2502_hal::cpu::status() & 0x80 != 0 || crate::soc::executor::in_priority_context() {
            // This API is background-only. Waiting with IRQs masked cannot make
            // progress and would also freeze the GPT admission deadline.
            return RequestResult::Busy;
        }
        let now = Timer::now();
        let queued = shared(|mailbox| mailbox.admission.submit(request, now));
        if !queued {
            return RequestResult::Busy;
        }
        loop {
            let now = Timer::now();
            match shared(|mailbox| mailbox.admission.poll(now, ADMISSION_DEADLINE_TICKS)) {
                Poll::Ready(reply) => {
                    self.snapshot = shared(|mailbox| mailbox.snapshot);
                    return reply;
                }
                Poll::Expired => {
                    DebugUart::log("[MOTOR] ADMISSION_DEADLINE\n");
                    return RequestResult::Busy;
                }
                Poll::Waiting => {}
            }
            core::hint::spin_loop();
        }
    }
    pub fn read_basic(&mut self, _: u32) -> RequestResult {
        self.request(Request::ReadBasic)
    }
    pub fn apply_basic(&mut self, values: [u16; 3], _: u32) -> RequestResult {
        self.request(Request::ApplyBasic(values))
    }
    pub fn read_block(&mut self, id: BlockId, _: u32) -> RequestResult {
        self.request(Request::ReadBlock(id))
    }
    pub fn apply_block(
        &mut self,
        id: BlockId,
        block: ParameterBlock,
        revision: u32,
        _: u32,
    ) -> RequestResult {
        self.request(Request::ApplyBlock(id, block, revision))
    }
    pub fn bbs_request(&mut self, operation: Operation, _: u32) -> RequestResult {
        self.request(Request::Bbs(operation))
    }
    /// Refresh immutable UI/BLE data and deliver CAN MCU button events only.
    pub fn service(&mut self, _: u32, mut key: impl FnMut(u8)) {
        let (snapshot, keys, lost) = shared(|mailbox| {
            (
                mailbox.snapshot,
                core::mem::take(&mut mailbox.keys),
                core::mem::take(&mut mailbox.lost_keys),
            )
        });
        self.snapshot = snapshot;
        for code in keys {
            key(code);
        }
        if lost != 0 {
            DebugUart::hex("[MOTOR] KEY_QUEUE_OVERFLOW", lost);
        }
    }
}

/// Bounded startup diagnostics: count service calls during background crypto.
pub fn progress() -> (u32, u32) {
    shared(|mailbox| (mailbox.services, mailbox.max_gap))
}

#[embassy_executor::task]
async fn motor_task(mut owner: MotorOwner) {
    DebugUart::log("[MOTOR] PRIORITY_EXECUTOR; UART owner; 128Hz; dedicated stack\n");
    let mut previous = Timer::now();
    let mut reported_gap = 0;
    loop {
        let now = Timer::now();
        let gap = now.wrapping_sub(previous);
        previous = now;
        // Report only a new excessive maximum, never a per-tick stream.
        if gap > SERVICE_GAP_WARNING_TICKS && gap > reported_gap {
            reported_gap = gap;
            DebugUart::hex("[MOTOR] MAX_SERVICE_GAP_TICKS", gap);
        }
        let commands = shared(|mailbox| {
            let mut commands = core::mem::take(&mut mailbox.commands);
            commands.request = mailbox.admission.take();
            commands
        });
        let reply = commands.apply(&mut owner, now);
        let mut keys = heapless::Deque::<u8, KEY_EVENT_CAPACITY>::new();
        let mut lost = 0;
        owner.service(now, |code| {
            if keys.push_back(code).is_err() {
                lost += 1;
            }
        });
        let snapshot = Snapshot::read(&owner);
        let startup_assist = owner.take_startup_assist();
        shared(|mailbox| {
            mailbox.snapshot = snapshot;
            mailbox.services = mailbox.services.wrapping_add(1);
            mailbox.max_gap = mailbox.max_gap.max(gap);
            if let Some(reply) = reply {
                mailbox.admission.complete(reply);
            }
            if startup_assist.is_some() {
                mailbox.startup_assist = startup_assist;
            }
            for key in keys {
                if mailbox.keys.push_back(key).is_err() {
                    lost += 1;
                }
            }
            mailbox.lost_keys = mailbox.lost_keys.saturating_add(lost);
        });
        embassy_time::Timer::after_ticks(SERVICE_PERIOD_TICKS).await;
    }
}
