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
use core::cell::Cell;
use embassy_futures::select::{Either, select};
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, signal::Signal};
use embassy_time::{Duration, Timer, with_timeout};
use trouble_host::prelude::*;

type Radio<'a> = ExternalController<&'a crate::bluetooth::transport::HciTransport, 4>;
type HostError = trouble_host::BleHostError<crate::bluetooth::transport::TransportError>;
type Reports = heapless::Vec<(u16, ReportPlan), 4>;

async fn discover(
    client: &GattClient<'_, Radio<'_>, DefaultPacketPool, 4>,
) -> Result<Reports, HostError> {
    let services = client.services_by_uuid(&Uuid::new_short(0x1812)).await?;
    let service = services.first().ok_or(trouble_host::Error::NotFound)?;
    let chars = client.characteristics::<16>(service).await?;
    let map_char = chars
        .iter()
        .find(|c| c.uuid == Uuid::new_short(0x2a4b))
        .ok_or(trouble_host::Error::NotFound)?;
    let mut map = [0; 513];
    let len = client.read_characteristic(map_char, &mut map).await?;
    if len == map.len() {
        return Err(trouble_host::Error::InvalidValue.into());
    }
    DebugUart::hex("[REMOTE] REPORT_MAP_BYTES", len as u32);
    let mut reports = Reports::new();
    for characteristic in chars
        .iter()
        .filter(|c| c.uuid == Uuid::new_short(0x2a4d) && c.props.any(&[CharacteristicProp::Notify]))
    {
        let reference = client
            .descriptor_by_uuid::<[u8], [u8]>(characteristic, &Uuid::new_short(0x2908))
            .await?;
        let mut info = [0; 3];
        if client.read_descriptor(&reference, &mut info).await? != 2 || info[1] != 1 {
            continue;
        }
        if let Some(plan) = ReportPlan::from_map(&map[..len], info[0]) {
            let Some(cccd) = characteristic.cccd_handle else {
                continue;
            };
            reports
                .push((characteristic.handle, plan))
                .map_err(|_| trouble_host::Error::OutOfMemory)?;
            client.write_handle(cccd, &[1, 0]).await?;
            DebugUart::hex("[REMOTE] INPUT_REPORT_ID", info[0] as u32);
        }
    }
    if reports
        .iter()
        .fold(0, |mask, (_, plan)| mask | plan.controls())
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
        if (!learning && peers.selected().is_none())
            || super::super::rpc::bulk()
            || super::super::pairing::PairingControl::enabled(Clock::now())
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
                    loop {
                        let notification = listener.next().await;
                        if let Some((_, plan)) =
                            plans.iter_mut().find(|(h, _)| *h == notification.handle())
                        {
                            if let Some(step) = plan.update(notification.as_ref()) {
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
                        ConnectionEvent::Disconnected { .. } => return,
                        ConnectionEvent::RequestConnectionParams(request) => {
                            let _ = request.accept(None, stack).await;
                        }
                        ConnectionEvent::PairingFailed(_)
                        | ConnectionEvent::PassKeyInput
                        | ConnectionEvent::PassKeyDisplay(_)
                        | ConnectionEvent::PassKeyConfirm(_) => {
                            DebugUart::log(
                                "[REMOTE] HID_SECURITY_REQUIRED; phone policy unchanged\n",
                            );
                            return;
                        }
                        _ => {}
                    }
                }
            };
            let result = match select(session, events).await {
                Either::First(result) => result,
                Either::Second(()) => Ok(()),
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
            RemoteControl::set_status(RemoteStatus::Failed);
        }
        discovery.enabled.set(false);
        RemoteControl::invalidate();
        if RemoteControl::status() != RemoteStatus::Failed {
            RemoteControl::set_status(RemoteStatus::Idle);
        }
        Timer::after_secs(2).await;
    }
}
