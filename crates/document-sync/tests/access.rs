use document_store::{Ram, STORE_BYTES, Store};
use document_sync::{Fragment, Header, PACKET, Server, WORK_BYTES, op, status};

fn request(server: &mut Server<'_>, store: &mut Store<'_, Ram>, header: Header, now: u32) -> u8 {
    let mut packet = [0; PACKET];
    let frame = header.packet(&[], 0, &mut packet).unwrap();
    server.receive(store, frame, now);
    let first = server.outgoing().unwrap().to_vec();
    // Simulate E_AGAIN. The next send must have identical bytes.
    assert_eq!(server.outgoing().unwrap(), first);
    let response = Fragment::parse(&first).unwrap().header;
    assert_eq!(response, header.reply(response.status));
    server.sent();
    assert!(server.outgoing().is_none());
    response.status
}

#[test]
fn access_control_version_replay_and_wraparound() {
    let mut arena = [0; STORE_BYTES];
    let mut work = [0; WORK_BYTES];
    let mut store = Store::open(Ram::default(), &mut arena).unwrap();
    let mut server = Server::new(&mut work).unwrap();
    let t = u32::MAX - 10;
    let hello = Header::request(op::HELLO, 7_000_123, 0);
    let competing = Header::request(op::HELLO, 11, 0);
    let info = Header::request(op::INFO, hello.session, 1);

    let mut packet = [0; PACKET];
    let n = hello.packet(&[], 0, &mut packet).unwrap().len();
    packet[1] = 99;
    server.receive(&mut store, &packet[..n], t);
    assert_eq!(server.outgoing().unwrap()[3], status::VERSION);
    server.sent();
    assert_eq!(server.pending(), None);
    assert_eq!(request(&mut server, &mut store, info, t), status::DENIED);
    assert_eq!(request(&mut server, &mut store, hello, t), status::PENDING);
    assert_eq!(server.pending(), Some(123));
    server.approve(false);
    assert_eq!(request(&mut server, &mut store, hello, 4000), status::DENIED);
    assert_eq!(request(&mut server, &mut store, hello, 4001), status::DENIED);
    assert_eq!(request(&mut server, &mut store, competing, 4002), status::PENDING);
    assert_eq!(request(&mut server, &mut store, hello, 4002), status::BUSY);
    server.approve(true);
    assert_eq!(request(&mut server, &mut store, competing, 4003), status::OK);
    let info = Header::request(op::INFO, competing.session, 1);
    let future = Header::request(op::INFO, competing.session, 2);
    assert_eq!(request(&mut server, &mut store, future, 4004), status::SEQUENCE);
    assert_eq!(request(&mut server, &mut store, info, 4005), status::OK);
    assert_eq!(request(&mut server, &mut store, info, 4006), status::OK);
    assert_eq!(request(&mut server, &mut store, future, 4007), status::OK);
    assert_eq!(request(&mut server, &mut store, info, 4008), status::SEQUENCE);
    server.tick(124008);
    assert!(!server.active());
    assert_eq!(request(&mut server, &mut store, future, 124009), status::DENIED);
}

#[test]
fn owner_can_cancel_a_prompt_and_close_an_abandoned_session() {
    let mut arena = [0; STORE_BYTES];
    let mut work = [0; WORK_BYTES];
    let mut store = Store::open(Ram::default(), &mut arena).unwrap();
    let mut server = Server::new(&mut work).unwrap();
    let hello = Header::request(op::HELLO, 123, 0);
    // Sharing the six digits visible on screen is not proof of ownership.
    let other = Header::request(op::HELLO, 1_000_123, 0);
    let cancel = Header::request(op::CLOSE, hello.session, 1);
    let stale = Header::request(op::CLOSE, other.session, i32::MAX as u32);
    assert_eq!(request(&mut server, &mut store, hello, 0), status::PENDING);
    assert_eq!(request(&mut server, &mut store, stale, 1), status::DENIED);
    assert_eq!(request(&mut server, &mut store, other, 2), status::BUSY);
    assert_eq!(request(&mut server, &mut store, cancel, 3), status::OK);
    assert_eq!(server.pending(), None);
    assert_eq!(request(&mut server, &mut store, hello, 4), status::DENIED);
    assert_eq!(request(&mut server, &mut store, other, 5), status::PENDING);
    server.approve(true);
    let info = Header::request(op::INFO, other.session, 1);
    assert_eq!(request(&mut server, &mut store, info, 6), status::OK);
    assert_eq!(request(&mut server, &mut store, cancel, 7), status::DENIED);
    assert_eq!(request(&mut server, &mut store, hello, 8), status::BUSY);
    assert_eq!(request(&mut server, &mut store, stale, 9), status::OK);
    assert!(!server.active());
    assert_eq!(request(&mut server, &mut store, hello, 10), status::PENDING);
}

#[test]
fn pending_approval_expires_even_if_the_client_keeps_polling() {
    let mut arena = [0; STORE_BYTES];
    let mut work = [0; WORK_BYTES];
    let mut store = Store::open(Ram::default(), &mut arena).unwrap();
    let mut server = Server::new(&mut work).unwrap();
    let hello = Header::request(op::HELLO, 42, 0);
    for now in [0, 1000, 50000, 59999] {
        assert_eq!(request(&mut server, &mut store, hello, now), status::PENDING);
    }
    server.tick(60_000);
    assert_eq!(request(&mut server, &mut store, hello, 60_100), status::DENIED);
    assert_eq!(server.pending(), None);
    server.approve(true);
    assert!(!server.active());
    assert!(Server::new(&mut [0; WORK_BYTES - 1]).is_none());
}
