use super::{
    controller::BluetoothController,
    state::{BluetoothControl, BluetoothState},
    telemetry::TelemetryService,
};
use crate::{soc::DebugUart, storage::FlashBus};
use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use trouble_host::{
    att::{AttClient, AttCmd, AttReq},
    prelude::*,
};

// CCCDs use the global connection index, including the independent HID link.
#[gatt_server(connections_max=2,mutex_type=NoopRawMutex,attribute_table_size=32)]
struct Server {
    telemetry: BikeTelemetry,
    application: AppService,
}
#[gatt_service(uuid = "7b8d0010-6f53-4ea1-9b66-734b1dd1e001")]
struct AppService {
    #[characteristic(uuid="7b8d0011-6f53-4ea1-9b66-734b1dd1e001",write,write_without_response,permissions(authenticated),value=[0;244])]
    request: [u8; 244],
    #[characteristic(uuid="7b8d0012-6f53-4ea1-9b66-734b1dd1e001",notify,permissions(authenticated),value=[0;244])]
    response: [u8; 244],
    #[characteristic(uuid="7b8d0013-6f53-4ea1-9b66-734b1dd1e001",write_without_response,permissions(authenticated),value=[0;244])]
    stream: [u8; 244],
}
#[gatt_service(uuid = "7b8d0001-6f53-4ea1-9b66-734b1dd1e001")]
struct BikeTelemetry {
    #[characteristic(uuid="7b8d0002-6f53-4ea1-9b66-734b1dd1e001",read,notify,permissions(authenticated),value=[0;60])]
    value: [u8; 60],
}

async fn wait_disabled() {
    while BluetoothControl::enabled() {
        embassy_time::Timer::after_ticks(4).await;
    }
}

pub async fn run(bus: FlashBus, journal: super::bonds::BondOwner) -> ! {
    // Temporary, once per application boot, including when saved Bluetooth is off.
    // No GATT server or bond repository is involved in the capture.
    if super::rom_dump::ENABLED {
        BluetoothController::dump_boot_rom(bus.clone()).await;
    }
    // The generated characteristics allocate their backing buffers in one-shot
    // StaticCells. Keep the table for the lifetime of the Bluetooth task.
    let server = Server::new_with_config(GapConfig::Peripheral(PeripheralConfig {
        name: "EKD01Free",
        appearance: &appearance::power_device::GENERIC_POWER_DEVICE,
    }))
    .expect("GATT attribute table");
    loop {
        while !BluetoothControl::enabled() {
            BluetoothControl::set_state(BluetoothState::Off);
            embassy_time::Timer::after_ticks(4).await;
        }
        super::diagnostics::start();
        BluetoothControl::set_state(BluetoothState::Starting);
        let saved = journal.borrow_mut().bonds();
        let saved_bonds = match saved {
            Ok(bonds) => bonds,
            Err(_) => {
                super::diagnostics::fail("Bond storage");
                DebugUart::log("[BLE] BOND_STORAGE_FAILED; refusing insecure fallback\n");
                BluetoothControl::set_state(BluetoothState::Failed);
                wait_disabled().await;
                continue;
            }
        };
        let mut controller = match BluetoothController::start(bus.clone()).await {
            Ok(controller) => controller,
            Err(error) => {
                use core::fmt::Write;
                super::diagnostics::failure(&error);
                let _ = writeln!(DebugUart, "[BT] INIT_FAILED: {error:?}");
                BluetoothControl::set_state(BluetoothState::Failed);
                wait_disabled().await;
                continue;
            }
        };
        super::diagnostics::stage("Host");
        let failed = {
            super::rpc::set_address(controller.address);
            // Borrow the transport so dropping the stack returns power-management
            // control to the board driver without unsafe controller extraction.
            let external = ExternalController::<_, 4>::new(&controller.transport);
            // Ten phone bonds, one pending phone bond, one ephemeral HID key.
            let mut resources: HostResources<DefaultPacketPool, 2, 6, 1, 12> = HostResources::new();
            let stack_start = crate::soc::time::Timer::now();
            let motor_start = crate::motor::worker::progress().0;
            let stack = trouble_host::new(external, &mut resources)
                .set_controller_address_resolution(false)
                .set_io_capabilities(IoCapabilities::DisplayOnly)
                .set_secure_connections_only(true)
                .build();
            DebugUart::hex(
                "[BT] STACK_CREATE_TICKS",
                crate::soc::time::Timer::now().wrapping_sub(stack_start),
            );
            DebugUart::hex(
                "[BT] MOTOR_SERVICES_DURING_STACK_CREATE",
                crate::motor::worker::progress().0.wrapping_sub(motor_start),
            );
            for bond in saved_bonds {
                stack
                    .add_bond_information(bond)
                    .expect("bounded authenticated bond storage");
            }
            let mut runner = stack.runner();
            let mut peripheral = stack.peripheral();
            let _ = server.set(&server.telemetry.value, &TelemetryService::snapshot());
            let mut advert = [0; 31];
            let mut scan = [0; 31];
            let advert_len = AdStructure::encode_slice(
                &[
                    AdStructure::Flags(LE_GENERAL_DISCOVERABLE | BR_EDR_NOT_SUPPORTED),
                    AdStructure::CompleteServiceUuids128(&[[
                        0x01, 0xe0, 0xd1, 0x1d, 0x4b, 0x73, 0x66, 0x9b, 0xa1, 0x4e, 0x53, 0x6f,
                        0x10, 0x00, 0x8d, 0x7b,
                    ]]),
                    AdStructure::ShortenedLocalName(b"EKD01"),
                ],
                &mut advert,
            )
            .expect("advertising data");
            let scan_len = AdStructure::encode_slice(
                &[AdStructure::CompleteLocalName(b"EKD01Free")],
                &mut scan,
            )
            .expect("scan data");
            let application = async {
                let mut first_advert = true;
                loop {
                    let acceptor = peripheral
                        .advertise(
                            &Default::default(),
                            Advertisement::ConnectableScannableUndirected {
                                adv_data: &advert[..advert_len],
                                scan_data: &scan[..scan_len],
                            },
                        )
                        .await?;
                    if first_advert {
                        first_advert = false;
                        DebugUart::hex(
                            "[BT] HOST_READY_TICKS",
                            crate::soc::time::Timer::now().wrapping_sub(stack_start),
                        );
                        let (services, gap) = crate::motor::worker::progress();
                        DebugUart::hex(
                            "[BT] MOTOR_SERVICES_DURING_HOST_INIT",
                            services.wrapping_sub(motor_start),
                        );
                        DebugUart::hex("[BT] MOTOR_MAX_SERVICE_GAP_TICKS", gap);
                    }
                    super::diagnostics::stage("Advertising");
                    BluetoothControl::set_state(BluetoothState::Ready);
                    DebugUart::log("[BT] BLE_ADVERTISING\n");
                    let raw = acceptor.accept().await?;
                    let pairing_window =
                        super::pairing::PairingControl::window(crate::soc::time::Timer::now());
                    DebugUart::hex("[BLE] PAIRING_WINDOW_OPEN", pairing_window.is_some() as u32);
                    let pairing_session = super::pairing::PairingSession::new(pairing_window);
                    raw.set_bondable(pairing_window.is_some())?;
                    let connection = raw.with_attribute_server(&server)?;
                    let authorized = core::cell::Cell::new(false);
                    let pairing_started = core::cell::Cell::new(false);
                    let session_guard = super::rpc::SessionGuard::new();
                    let session = session_guard.id();
                    super::diagnostics::stage("GATT");
                    BluetoothControl::set_state(BluetoothState::Connected);
                    DebugUart::log("[BLE] CONNECTED\n");
                    let requests = async {
                        let mut fragments = ekd01_app_protocol::Reassembler::default();
                        loop {
                            match connection.next().await {
                                GattConnectionEvent::Disconnected { reason } => {
                                    use core::fmt::Write;
                                    let _ = writeln!(DebugUart, "[BLE] DISCONNECTED: {reason:?}");
                                    break;
                                }
                                GattConnectionEvent::PassKeyDisplay(passkey) => {
                                    if !pairing_session.accepts_passkey(
                                        super::pairing::PairingControl::window(
                                            crate::soc::time::Timer::now(),
                                        ),
                                    ) {
                                        let _ = connection.pass_key_cancel();
                                        DebugUart::log("[BLE] PASSKEY_WINDOW_REJECTED\n");
                                        break;
                                    }
                                    pairing_started.set(true);
                                    DebugUart::log("[BLE] PASSKEY_DISPLAY\n");
                                    super::pairing::PairingControl::display(passkey.value());
                                }
                                GattConnectionEvent::PairingComplete {
                                    security_level,
                                    bond,
                                } => {
                                    let Some(bond) = bond else {
                                        break;
                                    };
                                    if !pairing_session.accepts_passkey(
                                        super::pairing::PairingControl::window(
                                            crate::soc::time::Timer::now(),
                                        ),
                                    ) || !security_level.authenticated()
                                        || journal.borrow_mut().save(&bond).is_err()
                                    {
                                        let _ = stack.remove_bond_information(bond.identity);
                                        DebugUart::log("[BLE] BOND_NOT_COMMITTED\n");
                                        break;
                                    }
                                    let mut stale =
                                        heapless::Vec::<trouble_host::Identity, 11>::new();
                                    stack.with_bond_information(|bonds| {
                                        for existing in bonds {
                                            if !journal.borrow_mut().contains(&existing.identity) {
                                                let _ = stale.push(existing.identity);
                                            }
                                        }
                                    });
                                    for identity in stale {
                                        let _ = stack.remove_bond_information(identity);
                                    }
                                    authorized.set(true);
                                    super::rpc::set_peer(
                                        session,
                                        bond.identity.addr.kind.into_inner() & 1,
                                        bond.identity.addr.addr.into_inner(),
                                    );
                                    if let Some(window) = pairing_window {
                                        super::pairing::PairingControl::finish(window);
                                    }
                                    DebugUart::log("[BLE] AUTHENTICATED_BOND_COMMITTED\n");
                                }
                                GattConnectionEvent::Encrypted {
                                    security_level,
                                    bond,
                                } => {
                                    // An old auto-reconnecting phone must leave room for a new
                                    // pairing. Fresh SMP must commit before it gains RPC access.
                                    if !pairing_started.get()
                                        && super::pairing::PairingControl::enabled(
                                            crate::soc::time::Timer::now(),
                                        )
                                    {
                                        break;
                                    }
                                    if security_level.authenticated() && !pairing_started.get() {
                                        if let Some(bond) = &bond {
                                            if journal.borrow_mut().contains(&bond.identity) {
                                                super::rpc::set_peer(
                                                    session,
                                                    bond.identity.addr.kind.into_inner() & 1,
                                                    bond.identity.addr.addr.into_inner(),
                                                );
                                            }
                                        }
                                    }
                                    authorized.set(
                                        super::pairing::PairingSession::authorized_encryption(
                                            security_level.authenticated(),
                                            pairing_started.get(),
                                            bond.as_ref().is_some_and(|b| {
                                                journal.borrow_mut().contains(&b.identity)
                                            }),
                                            authorized.get(),
                                        ),
                                    );
                                }
                                GattConnectionEvent::PairingFailed(error) => {
                                    use core::fmt::Write;
                                    let _ = writeln!(DebugUart, "[BLE] PAIRING_FAILED: {error:?}");
                                    break;
                                }
                                GattConnectionEvent::BondLost => {
                                    if !pairing_session.accepts_passkey(
                                        super::pairing::PairingControl::window(
                                            crate::soc::time::Timer::now(),
                                        ),
                                    ) {
                                        DebugUart::log("[BLE] REPAIR_WINDOW_REJECTED\n");
                                        break;
                                    }
                                    // The user explicitly opened Pair. Let SMP replace the old
                                    // key only after a new authenticated bond is committed.
                                    authorized.set(false);
                                    pairing_started.set(true);
                                    DebugUart::log("[BLE] REPAIR_STARTED\n");
                                }
                                GattConnectionEvent::Gatt { event } => {
                                    // Service discovery and MTU negotiation must work before
                                    // pairing; characteristic values remain permission-checked.
                                    let committed = journal
                                        .borrow_mut()
                                        .contains(&connection.raw().peer_identity());
                                    if (!authorized.get() || !committed)
                                        && !matches!(&event, GattEvent::Other(_))
                                    {
                                        if let Ok(reply) = event.reject(trouble_host::att::AttErrorCode::INSUFFICIENT_AUTHENTICATION) {
                                            reply.send().await;
                                        }
                                        continue;
                                    }
                                    if let GattEvent::Write(write) = &event {
                                        // Bonded clients can retain the original GATT database.
                                        // Write Commands on the existing request handle carry the
                                        // same stream packets; RPC uses Write Requests exclusively.
                                        let stream_write = write.handle()
                                            == server.application.stream.handle
                                            || (write.handle()
                                                == server.application.request.handle
                                                && matches!(
                                                    event.payload().incoming(),
                                                    AttClient::Command(AttCmd::Write { .. })
                                                ));
                                        if stream_write {
                                            // The sender has at most eight packets in flight. A
                                            // status RPC acknowledges only the contiguous RAM prefix.
                                            let _ = write.with_data(|offset, data| {
                                                if offset == 0 {
                                                    super::rpc::submit_stream(session, data)
                                                } else {
                                                    Err(())
                                                }
                                            });
                                        }
                                        if !stream_write
                                            && write.handle() == server.application.request.handle
                                        {
                                            let accepted = write.with_data(|offset, data| {
                                                if offset != 0 || data.len() > 244 {
                                                    return false;
                                                }
                                                match fragments.push(data) {
                                                    Ok(Some(frame)) => {
                                                        super::rpc::submit(session, frame).is_ok()
                                                    }
                                                    Ok(None) => true,
                                                    Err(_) => false,
                                                }
                                            });
                                            if !accepted {
                                                fragments.reset();
                                                if let Ok(reply) = event.reject(trouble_host::att::AttErrorCode::INSUFFICIENT_RESOURCES) { reply.send().await; }
                                                continue;
                                            }
                                        }
                                    }
                                    if let GattEvent::Read(read) = &event {
                                        if read.handle() == server.telemetry.value.handle
                                            && matches!(
                                                event.payload().incoming(),
                                                AttClient::Request(
                                                    AttReq::Read { .. }
                                                        | AttReq::ReadBlob { offset: 0, .. }
                                                )
                                            )
                                        {
                                            let _ = server.set(
                                                &server.telemetry.value,
                                                &TelemetryService::snapshot(),
                                            );
                                        }
                                    }
                                    if let Ok(reply) = event.accept() {
                                        reply.send().await;
                                    }
                                }
                                _ => {}
                            }
                        }
                    };
                    let notifications = async {
                        loop {
                            let committed = journal
                                .borrow_mut()
                                .contains(&connection.raw().peer_identity());
                            if authorized.get()
                                && !super::rpc::bulk()
                                && committed
                                && server.telemetry.value.should_notify(&connection)
                            {
                                let frame = TelemetryService::snapshot();
                                for page in frame.chunks_exact(20) {
                                    if server
                                        .telemetry
                                        .value
                                        .notify_raw(&connection, page, false)
                                        .await
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                            }
                            embassy_time::Timer::after_millis(250).await;
                        }
                    };
                    let responses = async {
                        let mut stream = 0u16;
                        loop {
                            let response = super::rpc::next_response().await;
                            if response.session != session || !authorized.get() {
                                continue;
                            }
                            if !server.application.response.should_notify(&connection) {
                                break;
                            }
                            stream = stream.wrapping_add(1);
                            let mut offset = 0;
                            let mut packet = [0; 244];
                            let payload_limit = (connection.raw().att_mtu() as usize)
                                .saturating_sub(3)
                                .min(packet.len());
                            while offset < response.frame.len() {
                                let bytes = ekd01_app_protocol::fragment(
                                    &response.frame,
                                    stream,
                                    offset,
                                    &mut packet[..payload_limit],
                                )
                                .expect("bounded RPC response");
                                if server
                                    .application
                                    .response
                                    .notify_raw(&connection, bytes, false)
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                                offset += bytes.len() - ekd01_app_protocol::FRAGMENT_HEADER;
                            }
                        }
                    };
                    let revocation = async {
                        let started = crate::soc::time::Timer::now();
                        let mut revoked_at = None;
                        loop {
                            let now = crate::soc::time::Timer::now();
                            let current_window = super::pairing::PairingControl::window(now);
                            if pairing_session.releases_slot(current_window, authorized.get()) {
                                DebugUart::log("[BLE] PAIRING_WINDOW_CHANGED_OR_EXPIRED\n");
                                break;
                            }
                            let peer = connection.raw().peer_identity();
                            let committed = journal.borrow_mut().contains(&peer);
                            if authorized.get() && !committed {
                                let since = *revoked_at.get_or_insert(now);
                                // Allow the already committed revocation reply to leave.
                                if now.wrapping_sub(since) >= 128 {
                                    break;
                                }
                            }
                            if !authorized.get() && now.wrapping_sub(started) >= 120 * 128 {
                                break;
                            }
                            let mut stale = heapless::Vec::<trouble_host::Identity, 11>::new();
                            stack.with_bond_information(|bonds| {
                                for existing in bonds {
                                    if !existing.identity.match_identity(&peer)
                                        && !journal.borrow_mut().contains(&existing.identity)
                                    {
                                        let _ = stale.push(existing.identity);
                                    }
                                }
                            });
                            for identity in stale {
                                let _ = stack.remove_bond_information(identity);
                            }
                            embassy_time::Timer::after_ticks(8).await;
                        }
                        // Prune the current revoked bond before advertising again.
                        let peer = connection.raw().peer_identity();
                        if !journal.borrow_mut().contains(&peer) {
                            let _ = stack.remove_bond_information(peer);
                        }
                    };
                    select(
                        select(requests, select(notifications, responses)),
                        revocation,
                    )
                    .await;
                    super::rpc::end_session(session);
                    if let Some(window) = pairing_window {
                        super::pairing::PairingControl::clear_passkey(window);
                    }
                }
                #[allow(unreachable_code)]
                Ok::<(), trouble_host::BleHostError<super::transport::TransportError>>(())
            };
            let discovery = super::remote::Discovery::new();
            let store = journal.borrow().shared_store();
            let remote = super::remote::run(&stack, &discovery, store);
            let applications = async {
                match select(application, remote).await {
                    Either::First(result) => result,
                    Either::Second(()) => Err(trouble_host::Error::Other.into()),
                }
            };
            match select(
                wait_disabled(),
                select(runner.run_with_handler(&discovery), applications),
            )
            .await
            {
                Either::First(()) => {
                    DebugUart::log("[BT] DISABLE_REQUESTED\n");
                    false
                }
                Either::Second(stopped) => {
                    use core::fmt::Write;
                    let (label, result) = match &stopped {
                        Either::First(result) => ("Host", result),
                        Either::Second(result) => ("GATT", result),
                    };
                    if let Err(error) = result {
                        super::diagnostics::failure(error);
                    } else {
                        super::diagnostics::fail(label);
                    }
                    match stopped {
                        Either::First(result) => {
                            let _ = writeln!(DebugUart, "[BT] HOST_EXIT: {result:?}");
                        }
                        Either::Second(result) => {
                            let _ = writeln!(DebugUart, "[BT] GATT_EXIT: {result:?}");
                        }
                    }
                    BluetoothControl::set_state(BluetoothState::Failed);
                    true
                }
            }
        };
        super::remote::control::RemoteControl::invalidate();
        super::remote::control::RemoteControl::set_status(
            super::remote::control::RemoteStatus::Idle,
        );
        BluetoothControl::set_state(BluetoothState::Stopping);
        DebugUart::log("[BT] TRANSPORT_CLOSE_ENTER\n");
        controller.transport.close().await;
        DebugUart::log("[BT] TRANSPORT_CLOSE_EXIT\n");
        BluetoothControl::set_state(if failed {
            BluetoothState::Failed
        } else {
            BluetoothState::Off
        });
        // A new enable request during a normal shutdown starts a fresh session.
        // Only a failed host needs an explicit disable before a retry.
        if failed {
            wait_disabled().await;
        }
    }
}
