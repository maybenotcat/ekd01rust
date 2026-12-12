//! Independent, bounded central/HID session. Phone GATT authorization is untouched.
use super::{
    advertisement::shutter_name,
    control::{RemoteControl, RemoteStatus},
    descriptor::ReportPlan,
    peer::{Peer, PeerStore},
};
use crate::{
    soc::{DebugUart, time::Timer as Clock},
    storage::SettingsStore,
};
use core::{cell::Cell, fmt::Write};
use embassy_futures::select::{Either, select};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, signal::Signal};
use embassy_time::{Duration, Timer, with_timeout};
use portable_atomic::{AtomicU8, AtomicU16, Ordering};
use trouble_host::prelude::*;

type Radio<'a> = ExternalController<&'a crate::bluetooth::transport::HciTransport, 4>;
type HostError = trouble_host::BleHostError<crate::bluetooth::transport::TransportError>;
type Reports = heapless::Vec<(u16, u8, ReportPlan), 4>;

static REPORT_TRACE_HANDLE: AtomicU16 = AtomicU16::new(u16::MAX);
static REPORT_TRACE_BUDGET: AtomicU8 = AtomicU8::new(0);

struct ReportTrace;
impl ReportTrace {
    fn start(handle: u16) -> Self {
        REPORT_TRACE_BUDGET.store(16, Ordering::Relaxed);
        REPORT_TRACE_HANDLE.store(handle, Ordering::Release);
        Self
    }
}
impl Drop for ReportTrace {
    fn drop(&mut self) {
        REPORT_TRACE_HANDLE.store(u16::MAX, Ordering::Release);
    }
}

pub(in crate::bluetooth) fn trace_att_report(handle: u16, opcode: u8, bytes: u16) {
    if REPORT_TRACE_HANDLE.load(Ordering::Acquire) != handle {
        return;
    }
    let remaining = REPORT_TRACE_BUDGET.load(Ordering::Relaxed);
    if remaining != 0 {
        REPORT_TRACE_BUDGET.store(remaining - 1, Ordering::Relaxed);
        DebugUart::hex(
            "[REMOTE] ATT_REPORT_OPCODE_BYTES",
            (u32::from(opcode) << 16) | u32::from(bytes),
        );
    }
}

fn assigned_uuid(uuid: Uuid, assigned: u16) -> bool {
    uuid == Uuid::new_short(assigned)
        || uuid == Uuid::from(u32::from(assigned))
        || uuid
            == Uuid::from((u128::from(assigned) << 96) | 0x0000_0000_0000_1000_8000_0080_5f9b_34fb)
}

async fn discover(
    client: &GattClient<'_, Radio<'_>, DefaultPacketPool, 4>,
) -> Result<Reports, HostError> {
    let services = client.services().await.inspect_err(|error| {
        if needs_encryption(error) {
            DebugUart::log("[REMOTE] HID_SERVICE_NEEDS_ENCRYPTION\n");
        }
    })?;
    let Some(service) = services
        .iter()
        .find(|service| assigned_uuid(service.uuid(), 0x1812))
    else {
        DebugUart::hex(
            "[REMOTE] HID_SERVICE_MISSING; SERVICES",
            services.len() as u32,
        );
        return Err(trouble_host::Error::NotFound.into());
    };
    let chars = client
        .characteristics::<16>(service)
        .await
        .inspect_err(|error| {
            if needs_encryption(error) {
                DebugUart::log("[REMOTE] HID_CHARACTERISTICS_NEED_ENCRYPTION\n");
            }
        })?;
    let Some(map_char) = chars.iter().find(|c| assigned_uuid(c.uuid, 0x2a4b)) else {
        DebugUart::hex(
            "[REMOTE] REPORT_MAP_MISSING; CHARACTERISTICS",
            chars.len() as u32,
        );
        return Err(trouble_host::Error::NotFound.into());
    };
    let mut map = [0; 513];
    let len = client
        .read_characteristic(map_char, &mut map)
        .await
        .inspect_err(|error| {
            if needs_encryption(error) {
                DebugUart::log("[REMOTE] REPORT_MAP_NEEDS_ENCRYPTION\n");
            }
        })?;
    if len == map.len() {
        return Err(trouble_host::Error::InvalidValue.into());
    }
    for (index, chunk) in map[..len].chunks(16).enumerate() {
        let _ = write!(DebugUart, "[REMOTE] MAP offset={:03X} ", index * 16);
        for byte in chunk {
            let _ = write!(DebugUart, "{byte:02X}");
        }
        DebugUart::log("\n");
    }
    if let Some(mode) = chars.iter().find(|c| assigned_uuid(c.uuid, 0x2a4e)) {
        if mode.props.any(&[CharacteristicProp::Write]) {
            client.write_handle(mode.handle, &[1]).await?;
            DebugUart::log("[REMOTE] HID_REPORT_MODE_SELECTED\n");
        } else if mode.props.any(&[CharacteristicProp::WriteWithoutResponse]) {
            client
                .write_handle_without_response(mode.handle, &[1])
                .await?;
            DebugUart::log("[REMOTE] HID_REPORT_MODE_REQUESTED\n");
        }
    }
    let mut reports = Reports::new();
    for characteristic in chars.iter().filter(|c| {
        assigned_uuid(c.uuid, 0x2a4d)
            && c.props
                .any(&[CharacteristicProp::Notify, CharacteristicProp::Indicate])
    }) {
        let descriptors = client
            .descriptors::<_, 8>(characteristic)
            .await
            .inspect_err(|error| {
                if needs_encryption(error) {
                    DebugUart::log("[REMOTE] REPORT_DESCRIPTORS_NEED_ENCRYPTION\n");
                }
            })?;
        let Some(reference) = descriptors
            .iter()
            .find(|d| assigned_uuid(*d.uuid(), 0x2908))
        else {
            DebugUart::hex(
                "[REMOTE] REPORT_REFERENCE_MISSING; HANDLE",
                characteristic.handle as u32,
            );
            continue;
        };
        let mut info = [0; 3];
        if client
            .read_descriptor(reference, &mut info)
            .await
            .inspect_err(|error| {
                if needs_encryption(error) {
                    DebugUart::log("[REMOTE] REPORT_REFERENCE_NEEDS_ENCRYPTION\n");
                }
            })?
            != 2
            || info[1] != 1
        {
            continue;
        }
        if let Some(plan) = ReportPlan::from_map(&map[..len], info[0]) {
            let Some(cccd) = characteristic.cccd_handle.or_else(|| {
                descriptors
                    .iter()
                    .find(|d| assigned_uuid(*d.uuid(), 0x2902))
                    .map(|d| d.handle())
            }) else {
                DebugUart::hex(
                    "[REMOTE] CCCD_MISSING; HANDLE",
                    characteristic.handle as u32,
                );
                continue;
            };
            let subscription = if characteristic.props.any(&[CharacteristicProp::Notify]) {
                1
            } else {
                2
            };
            client
                .write_handle(cccd, &[subscription, 0])
                .await
                .inspect_err(|error| {
                    if needs_encryption(error) {
                        DebugUart::log("[REMOTE] REPORT_SUBSCRIPTION_NEEDS_ENCRYPTION\n");
                    }
                })?;
            DebugUart::hex(
                "[REMOTE] INPUT_REPORT_HANDLE_CCCD",
                (u32::from(characteristic.handle) << 16) | u32::from(cccd),
            );
            DebugUart::hex("[REMOTE] INPUT_REPORT_BYTES", plan.byte_len() as u32);
            DebugUart::hex("[REMOTE] INPUT_REPORT_ID", info[0] as u32);
            reports
                .push((characteristic.handle, info[0], plan))
                .map_err(|_| trouble_host::Error::OutOfMemory)?;
        }
    }
    if reports
        .iter()
        .fold(0, |mask, (_, _, plan)| mask | plan.controls())
        != 3
    {
        DebugUart::log("[REMOTE] BOTH_BUTTON_USAGES_REQUIRED\n");
        return Err(trouble_host::Error::NotFound.into());
    }
    Ok(reports)
}

fn needs_encryption(error: &HostError) -> bool {
    matches!(error, trouble_host::BleHostError::BleHost(trouble_host::Error::Att(code))
        if *code == AttErrorCode::INSUFFICIENT_AUTHENTICATION || *code == AttErrorCode::INSUFFICIENT_ENCRYPTION)
}

pub struct Discovery {
    enabled: Cell<bool>,
    selected: Cell<Option<Address>>,
    found: Signal<NoopRawMutex, Address>,
}
impl Discovery {
    pub const fn new() -> Self {
        Self {
            enabled: Cell::new(false),
            selected: Cell::new(None),
            found: Signal::new(),
        }
    }
}
impl EventHandler for Discovery {
    fn on_adv_reports(&self, reports: bt_hci::param::LeAdvReportsIter) {
        if !self.enabled.get() {
            return;
        }
        for report in reports.flatten() {
            let address = Address::new(report.addr_kind, report.addr);
            let matched = self
                .selected
                .get()
                .map_or_else(|| shutter_name(report.data), |peer| peer == address);
            if matched {
                self.found.signal(address);
            }
        }
    }
}
fn address(peer: Peer) -> Address {
    Address::new(
        if peer.kind == 0 {
            bt_hci::param::AddrKind::PUBLIC
        } else {
            bt_hci::param::AddrKind::RANDOM
        },
        bt_hci::param::BdAddr::new(peer.address),
    )
}

pub async fn run(
    stack: &Stack<'_, Radio<'_>, DefaultPacketPool>,
    discovery: &Discovery,
    store: SettingsStore,
) {
    let mut peers = PeerStore::load(store);
    RemoteControl::set_configured(peers.selected().is_some());
    let mut forget = RemoteControl::saved_forget_generation();
    loop {
        RemoteControl::invalidate();
        if forget != RemoteControl::forget_generation() {
            // The UI can persist forgetting while Bluetooth is disabled.
            peers.reload();
            if peers.save(None).is_err() {
                DebugUart::log("[REMOTE] FORGET_SAVE_FAILED\n");
                Timer::after_secs(2).await;
                continue;
            }
            forget = RemoteControl::forget_generation();
            RemoteControl::forget_saved(forget);
        }
        let learning = RemoteControl::pairing(Clock::now());
        if !learning && peers.selected().is_none() {
            if RemoteControl::status() != RemoteStatus::Failed {
                RemoteControl::set_status(RemoteStatus::Idle);
            }
            Timer::after_millis(250).await;
            continue;
        }
        if super::super::rpc::bulk() || super::super::pairing::PairingControl::enabled(Clock::now())
        {
            RemoteControl::set_status(RemoteStatus::Idle);
            Timer::after_millis(250).await;
            continue;
        }
        let epoch = RemoteControl::generation();
        let ready = Cell::new(false);
        let setup_deadline = Cell::new(None);
        let attempt = async {
            RemoteControl::set_status(RemoteStatus::Searching);
            let mut central = stack.central();
            discovery.selected.set(if learning {
                None
            } else {
                peers.selected().map(address)
            });
            discovery.found.reset();
            discovery.enabled.set(true);
            let mut scanner = Scanner::new(&mut central);
            let scan = scanner
                .scan(&ScanConfig {
                    active: true,
                    interval: Duration::from_millis(200),
                    window: Duration::from_millis(20),
                    timeout: Duration::from_secs(3),
                    ..Default::default()
                })
                .await?;
            let peer = match with_timeout(Duration::from_secs(3), discovery.found.wait()).await {
                Ok(peer) => peer,
                Err(_) => {
                    scan.stop().await;
                    return Ok(());
                }
            };
            scan.stop().await;
            discovery.enabled.set(false);
            RemoteControl::set_status(RemoteStatus::Connecting);
            let targets = [peer];
            let config = ConnectConfig {
                scan_config: ScanConfig {
                    filter_accept_list: &targets,
                    interval: Duration::from_millis(200),
                    window: Duration::from_millis(20),
                    ..Default::default()
                },
                connect_params: RequestedConnParams::default(),
            };
            let connection =
                match with_timeout(Duration::from_secs(8), central.connect(&config)).await {
                    Ok(result) => result?,
                    Err(_) => return Ok(()),
                };
            DebugUart::log("[REMOTE] CONNECTED; HID discovery\n");
            let _trace = ReportTrace::start(connection.handle().raw());
            setup_deadline.set(Some(Clock::now().wrapping_add(15 * 128)));
            // Only this selected outgoing link may negotiate unbonded Just Works.
            connection.allow_legacy_just_works()?;
            let client = GattClient::<_, _, 4>::new(stack, &connection).await?;
            let session = async {
                let ready = async {
                    let mut listener = client.listen_all()?;
                    let mut plans = match discover(&client).await {
                        Ok(plans) => plans,
                        Err(error) if needs_encryption(&error) => {
                            DebugUart::log(
                                "[REMOTE] HID_ENCRYPTION_REQUESTED; isolated Just Works\n",
                            );
                            connection.try_enable_encryption().await?;
                            DebugUart::log("[REMOTE] HID_ENCRYPTED\n");
                            discover(&client).await?
                        }
                        Err(error) => return Err(error),
                    };
                    // A completed ATT response must not commit a cancelled search.
                    if !RemoteControl::can_finish_discovery(epoch, learning, Clock::now()) {
                        return Ok(());
                    }
                    if learning {
                        let selected = Peer {
                            kind: peer.kind.as_raw() & 1,
                            address: peer.addr.into_inner(),
                        };
                        if peers.save(Some(selected)).is_err() {
                            DebugUart::log("[REMOTE] PAIR_SAVE_FAILED\n");
                            return Err(trouble_host::Error::Other.into());
                        }
                        RemoteControl::paired();
                    }
                    DebugUart::log(
                        "[REMOTE] READY; volume-up=assist up; enter/volume-down=assist down\n",
                    );
                    RemoteControl::set_status(RemoteStatus::Ready);
                    ready.set(true);
                    let trace_start = Clock::now();
                    let mut trace_count = 0;
                    loop {
                        let notification = listener.next().await;
                        let data = notification.as_ref();
                        if trace_count < 96 {
                            trace_count += 1;
                            let ticks = Clock::now().wrapping_sub(trace_start);
                            let _ = write!(
                                DebugUart,
                                "[REMOTE] REPORT seq={trace_count} tick128={ticks} handle={:04X} len={} data=",
                                notification.handle(),
                                data.len(),
                            );
                            for byte in data {
                                let _ = write!(DebugUart, "{byte:02X}");
                            }
                            DebugUart::log("\n");
                        }
                        if let Some((_, id, plan)) = plans
                            .iter_mut()
                            .find(|(h, _, _)| *h == notification.handle())
                        {
                            // HOGP omits the ID. Accept a redundant matching
                            // ID only when the descriptor accounts for the exact remainder.
                            let data = if *id != 0
                                && data.len() == plan.byte_len() + 1
                                && data.first() == Some(id)
                            {
                                &data[1..]
                            } else {
                                data
                            };
                            if let Some(step) = plan.update_shutter(*id, data) {
                                RemoteControl::send(epoch, Clock::now(), step);
                            }
                        }
                    }
                    #[allow(unreachable_code)]
                    Ok::<(), HostError>(())
                };
                match select(client.task(), ready).await {
                    Either::First(result) | Either::Second(result) => result,
                }
            };
            let events = async {
                loop {
                    match connection.next().await {
                        ConnectionEvent::Disconnected { .. } => return Ok::<(), HostError>(()),
                        ConnectionEvent::RequestConnectionParams(request) => {
                            let _ = request.accept(None, stack).await;
                        }
                        ConnectionEvent::PairingFailed(error) => return Err(error.into()),
                        ConnectionEvent::PassKeyInput
                        | ConnectionEvent::PassKeyDisplay(_)
                        | ConnectionEvent::PassKeyConfirm(_) => {
                            DebugUart::log(
                                "[REMOTE] HID_SECURITY_REQUIRED; phone policy unchanged\n",
                            );
                            return Err(trouble_host::Error::Other.into());
                        }
                        _ => {}
                    }
                }
            };
            let result = match select(session, events).await {
                Either::First(result) | Either::Second(result) => result,
            };
            connection.disconnect();
            result
        };
        let cancelled = async {
            loop {
                Timer::after_millis(100).await;
                if RemoteControl::generation() != epoch
                    || super::super::rpc::bulk()
                    || (!ready.get()
                        && super::super::pairing::PairingControl::enabled(Clock::now()))
                    || (!ready.get() && learning && !RemoteControl::pairing(Clock::now()))
                {
                    return;
                }
                if !ready.get()
                    && setup_deadline
                        .get()
                        .is_some_and(|deadline| (Clock::now().wrapping_sub(deadline) as i32) >= 0)
                {
                    DebugUart::log("[REMOTE] DISCOVERY_TIMEOUT\n");
                    return;
                }
            }
        };
        if let Either::First(Err(error)) = select(attempt, cancelled).await {
            use core::fmt::Write;
            let _ = writeln!(DebugUart, "[REMOTE] SESSION_ERROR: {error:?}");
            if RemoteControl::generation() == epoch {
                if learning
                    && matches!(
                        error,
                        trouble_host::BleHostError::BleHost(
                            trouble_host::Error::NotFound
                                | trouble_host::Error::Security(_)
                                | trouble_host::Error::InvalidState
                        )
                    )
                {
                    RemoteControl::cancel_pairing();
                }
                RemoteControl::set_status(RemoteStatus::Failed);
            }
        }
        discovery.enabled.set(false);
        RemoteControl::invalidate();
        if RemoteControl::status() != RemoteStatus::Failed {
            RemoteControl::set_status(RemoteStatus::Idle);
        }
        Timer::after_secs(2).await;
    }
}
