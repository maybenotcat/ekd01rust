//! Bounded message handoff: BLE owns GATT, the application owns device operations.
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use critical_section::Mutex;
use ekd01_app_protocol::{Frame, Kind, Status};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel};

static EPOCH: Mutex<Cell<u32>> = Mutex::new(Cell::new(0));
static ADDRESS: Mutex<Cell<[u8; 6]>> = Mutex::new(Cell::new([0; 6]));
static PEER: Mutex<Cell<Option<(u8, [u8; 6])>>> = Mutex::new(Cell::new(None));
static ACCEPTING: Mutex<Cell<bool>> = Mutex::new(Cell::new(false));
static REPLAY: Mutex<RefCell<ekd01_app_protocol::replay::ReplayWindow>> =
    Mutex::new(RefCell::new(ekd01_app_protocol::replay::ReplayWindow::new()));
static REQUESTS: Channel<CriticalSectionRawMutex, Request, 4> = Channel::new();
static RESPONSES: Channel<CriticalSectionRawMutex, Response, 4> = Channel::new();
static STREAM: Channel<CriticalSectionRawMutex, StreamPacket, 16> = Channel::new();
static BULK: Mutex<Cell<bool>> = Mutex::new(Cell::new(false));

pub struct StreamPacket {
    pub session: u32,
    pub token: u32,
    pub offset: u32,
    pub length: usize,
    pub bytes: [u8; ekd01_app_protocol::update::STREAM_DATA_BYTES],
}
pub fn submit_stream(session: u32, bytes: &[u8]) -> Result<(), ()> {
    if !current(session) || !accepting() || !(9..=244).contains(&bytes.len()) {
        return Err(());
    }
    let mut packet = StreamPacket {
        session,
        token: u32::from_le_bytes(bytes[..4].try_into().unwrap()),
        offset: u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
        length: bytes.len() - 8,
        bytes: [0; 236],
    };
    packet.bytes[..packet.length].copy_from_slice(&bytes[8..]);
    STREAM.try_send(packet).map_err(|_| ())
}
pub fn next_stream() -> Option<StreamPacket> {
    STREAM.try_receive().ok()
}
pub fn set_bulk(active: bool) {
    critical_section::with(|cs| BULK.borrow(cs).set(active));
}
pub fn bulk() -> bool {
    critical_section::with(|cs| BULK.borrow(cs).get())
}

pub struct Request {
    pub session: u32,
    pub id: u32,
    pub opcode: u16,
    pub payload: Vec<u8>,
}
pub struct Response {
    pub session: u32,
    pub frame: Vec<u8>,
}
pub struct SessionGuard(u32);
impl SessionGuard {
    pub fn new() -> Self {
        Self(begin_session())
    }
    pub fn id(&self) -> u32 {
        self.0
    }
}
impl Drop for SessionGuard {
    fn drop(&mut self) {
        end_session(self.0);
    }
}
pub fn set_address(address: [u8; 6]) {
    critical_section::with(|cs| ADDRESS.borrow(cs).set(address));
}
pub fn address() -> [u8; 6] {
    critical_section::with(|cs| ADDRESS.borrow(cs).get())
}
pub fn set_peer(session: u32, kind: u8, address: [u8; 6]) {
    if current(session) {
        critical_section::with(|cs| PEER.borrow(cs).set(Some((kind, address))));
    }
}
pub fn peer() -> Option<(u8, [u8; 6])> {
    critical_section::with(|cs| PEER.borrow(cs).get())
}
pub fn deny_requests() {
    critical_section::with(|cs| ACCEPTING.borrow(cs).set(false));
}
fn accepting() -> bool {
    critical_section::with(|cs| ACCEPTING.borrow(cs).get())
}

pub fn begin_session() -> u32 {
    while STREAM.try_receive().is_ok() {}
    while REQUESTS.try_receive().is_ok() {}
    while RESPONSES.try_receive().is_ok() {}
    critical_section::with(|cs| {
        REPLAY.borrow(cs).borrow_mut().clear();
        PEER.borrow(cs).set(None);
        ACCEPTING.borrow(cs).set(true);
        let epoch = EPOCH.borrow(cs);
        let next = epoch.get().wrapping_add(1).max(1);
        epoch.set(next);
        next
    })
}
pub fn current(session: u32) -> bool {
    critical_section::with(|cs| EPOCH.borrow(cs).get() == session)
}
pub fn end_session(session: u32) {
    if current(session) {
        begin_session();
    }
}
pub fn submit(session: u32, bytes: &[u8]) -> Result<(), ()> {
    let frame = Frame::decode(bytes).map_err(|_| ())?;
    if !current(session) || !accepting() || frame.kind != Kind::Request || frame.request == 0 {
        return Err(());
    }
    REQUESTS
        .try_send(Request {
            session,
            id: frame.request,
            opcode: frame.opcode,
            payload: frame.payload.into(),
        })
        .map_err(|_| ())
}
pub fn next_request() -> Option<Request> {
    // Reserve room for a reply before executing an application operation.
    if RESPONSES.is_full() || !accepting() {
        return None;
    }
    for _ in 0..4 {
        if RESPONSES.is_full() {
            break;
        }
        let request = REQUESTS.try_receive().ok()?;
        if !current(request.session) {
            continue;
        }
        let cached = critical_section::with(|cs| {
            let mut replay = REPLAY.borrow(cs).borrow_mut();
            match replay.inspect(request.id, request.opcode, &request.payload) {
                ekd01_app_protocol::replay::Decision::Execute => None,
                ekd01_app_protocol::replay::Decision::Replay(bytes) => Some(bytes.to_vec()),
                ekd01_app_protocol::replay::Decision::Conflict => {
                    Some(encode_reply(&request, Status::Conflict, &[]))
                }
            }
        });
        if let Some(frame) = cached {
            let _ = RESPONSES.try_send(Response {
                session: request.session,
                frame,
            });
        } else {
            return Some(request);
        }
    }
    None
}
pub fn reply(request: &Request, status: Status, payload: &[u8]) {
    if !current(request.session) || payload.len() + 2 > ekd01_app_protocol::MAX_PAYLOAD {
        return;
    }
    let bytes = encode_reply(request, status, payload);
    critical_section::with(|cs| {
        REPLAY.borrow(cs).borrow_mut().remember(
            request.id,
            request.opcode,
            &request.payload,
            &bytes,
        )
    });
    // The application is the sole response producer and next_request reserves capacity.
    let _ = RESPONSES.try_send(Response {
        session: request.session,
        frame: bytes,
    });
}
fn encode_reply(request: &Request, status: Status, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(payload.len() + 2);
    body.extend_from_slice(&(status as u16).to_le_bytes());
    body.extend_from_slice(payload);
    let frame = Frame {
        kind: Kind::Response,
        request: request.id,
        opcode: request.opcode,
        payload: &body,
    };
    let mut bytes = alloc::vec![0; ekd01_app_protocol::HEADER_BYTES + body.len()];
    frame.encode(&mut bytes).expect("bounded RPC response");
    bytes
}
pub async fn next_response() -> Response {
    RESPONSES.receive().await
}

#[cfg(test)]
mod tests {
    use super::*;
    fn send(session: u32, id: u32, value: u8) {
        let payload = [value];
        let frame = Frame {
            kind: Kind::Request,
            request: id,
            opcode: 10,
            payload: &payload,
        };
        let mut bytes = [0; ekd01_app_protocol::HEADER_BYTES + 1];
        frame.encode(&mut bytes).unwrap();
        submit(session, &bytes).unwrap();
    }
    #[test]
    fn mailbox_replays_without_execution_and_reserves_response_capacity() {
        let session = begin_session();
        send(session, 1, 3);
        let request = next_request().unwrap();
        reply(&request, Status::Ok, &[7]);
        let first = RESPONSES.try_receive().unwrap();
        send(session, 1, 3);
        assert!(next_request().is_none());
        assert_eq!(RESPONSES.try_receive().unwrap().frame, first.frame);
        send(session, 1, 4);
        assert!(next_request().is_none());
        let conflict = RESPONSES.try_receive().unwrap();
        assert_eq!(
            Frame::decode(&conflict.frame).unwrap().payload,
            &(Status::Conflict as u16).to_le_bytes()
        );
        for id in 2..6 {
            send(session, id, 1);
            let request = next_request().unwrap();
            reply(&request, Status::Ok, &[]);
        }
        send(session, 6, 1);
        assert!(next_request().is_none());
        RESPONSES.try_receive().unwrap();
        assert_eq!(next_request().unwrap().id, 6);
        end_session(session);
        assert!(!current(session));
        assert!(next_request().is_none());
        let next = begin_session();
        send(next, 1, 3);
        let last = next_request().unwrap();
        set_peer(next, 0, [7; 6]);
        assert_eq!(peer(), Some((0, [7; 6])));
        send(next, 2, 4);
        deny_requests();
        assert!(next_request().is_none());
        reply(&last, Status::Ok, &[]);
        assert!(RESPONSES.try_receive().is_ok());
        end_session(next);
        let session = begin_session();
        let packet = [1u8; 9];
        assert!(submit_stream(session, &[0; 8]).is_err());
        for _ in 0..16 {
            submit_stream(session, &packet).unwrap();
        }
        assert!(
            submit_stream(session, &packet).is_err(),
            "stream queue is bounded"
        );
        assert_eq!(next_stream().unwrap().session, session);
        let next = begin_session();
        assert!(
            next_stream().is_none(),
            "reconnect discards the old stream queue"
        );
        assert!(submit_stream(session, &packet).is_err());
        submit_stream(next, &packet).unwrap();
        end_session(next);
    }
}
