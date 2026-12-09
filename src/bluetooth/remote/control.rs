//! A remote can only request assist steps. It never becomes a phone RPC client.
use super::hid::AssistStep;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};
use portable_atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum RemoteStatus {
    #[default]
    Idle = 0,
    Searching = 1,
    Connecting = 2,
    Ready = 3,
    Failed = 4,
}
static STATUS: AtomicU8 = AtomicU8::new(0);
static CONFIGURED: AtomicBool = AtomicBool::new(false);

static GENERATION: AtomicU32 = AtomicU32::new(0);
static WINDOW: AtomicU32 = AtomicU32::new(0);
static FORGET: AtomicU32 = AtomicU32::new(0);
static FORGET_SAVED: AtomicU32 = AtomicU32::new(0);
static EVENTS: Channel<CriticalSectionRawMutex, (u32, u32, AssistStep), 8> = Channel::new();

pub struct RemoteControl;
impl RemoteControl {
    pub fn pair(now: u32) -> bool {
        if Self::status() == RemoteStatus::Ready {
            return false;
        }
        Self::invalidate();
        Self::set_status(RemoteStatus::Searching);
        WINDOW.store(now.wrapping_add(60 * 128), Ordering::Release);
        true
    }
    pub fn cancel_pairing() {
        if WINDOW.swap(0, Ordering::AcqRel) != 0 && Self::status() != RemoteStatus::Ready {
            Self::invalidate();
            Self::set_status(RemoteStatus::Idle);
        }
    }
    pub fn configured() -> bool {
        CONFIGURED.load(Ordering::Acquire)
    }
    pub fn set_configured(configured: bool) {
        CONFIGURED.store(configured, Ordering::Release);
    }
    pub fn pairing(now: u32) -> bool {
        let deadline = WINDOW.load(Ordering::Acquire);
        deadline != 0 && (deadline.wrapping_sub(now) as i32) > 0
    }
    pub fn can_finish_discovery(generation: u32, learning: bool, now: u32) -> bool {
        generation == Self::generation() && (!learning || Self::pairing(now))
    }
    pub fn forget() {
        Self::set_status(RemoteStatus::Idle);
        WINDOW.store(0, Ordering::Release);
        Self::invalidate();
        FORGET.fetch_add(1, Ordering::AcqRel);
    }
    pub fn status() -> RemoteStatus {
        match STATUS.load(Ordering::Acquire) {
            1 => RemoteStatus::Searching,
            2 => RemoteStatus::Connecting,
            3 => RemoteStatus::Ready,
            4 => RemoteStatus::Failed,
            _ => RemoteStatus::Idle,
        }
    }
    pub fn set_status(status: RemoteStatus) {
        STATUS.store(status as u8, Ordering::Release);
    }
    pub fn forget_generation() -> u32 {
        FORGET.load(Ordering::Acquire)
    }
    pub fn saved_forget_generation() -> u32 {
        FORGET_SAVED.load(Ordering::Acquire)
    }
    pub fn forget_saved(generation: u32) {
        Self::set_configured(false);
        FORGET_SAVED.store(generation, Ordering::Release);
    }
    pub fn generation() -> u32 {
        GENERATION.load(Ordering::Acquire)
    }
    pub fn invalidate() {
        GENERATION.fetch_add(1, Ordering::AcqRel);
        while EVENTS.try_receive().is_ok() {}
    }
    pub fn paired() {
        Self::set_configured(true);
        WINDOW.store(0, Ordering::Release);
    }
    pub fn send(generation: u32, now: u32, step: AssistStep) {
        if Self::generation() == generation {
            let _ = EVENTS.try_send((generation, now, step));
        }
    }
    pub fn take(now: u32) -> Option<AssistStep> {
        while let Ok((generation, timestamp, step)) = EVENTS.try_receive() {
            if generation == Self::generation() && now.wrapping_sub(timestamp) <= 64 {
                return Some(step);
            }
        }
        None
    }
}
