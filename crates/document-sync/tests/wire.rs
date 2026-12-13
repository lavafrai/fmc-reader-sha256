use document_sync::{Assembly, BATCH, BadFragment, Fragment, Header, PACKET, PAYLOAD, op, status};

fn hex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

#[test]
fn published_upload_transcript_runs_against_server() {
    use document_store::{Ram, STORE_BYTES, Store};
    use document_sync::{HISTORY, Server, WORK_BYTES};

    let mut arena = [0; STORE_BYTES];
    let mut work = [0; WORK_BYTES];
    let mut store = Store::open(Ram::default(), &mut arena).unwrap();
    let mut server = Server::new(&mut work).unwrap();
    let mut history = [0; HISTORY];
    let vectors = include_str!("fixtures/sync-vectors.txt");
    for line in vectors.lines() {
        let fields = line.split_ascii_whitespace().collect::<Vec<_>>();
        assert_eq!(fields.len(), 3);
        if fields[0] == "APPROVE" {
            server.approve(true);
        }
        server.receive_with_history(&mut store, &hex(fields[1]), 123, &mut history);
        if fields[2] == "-" {
            assert!(server.outgoing().is_none());
            continue;
        }
        assert_eq!(server.outgoing().unwrap(), hex(fields[2]), "{}", fields[0]);
        server.sent();
    }
    assert!(!server.active());
}

#[test]
fn vectors_for_other_clients() {
    let mut buffer = [0; PACKET];
    let hello = Header::request(op::HELLO, 0x0102_0304, 0);
    assert_eq!(
        hello.packet(&[], 0, &mut buffer).unwrap(),
        hex("5204010004030201000000000001")
    );
    assert_eq!(
        hello
            .reply(status::PENDING)
            .packet(&[], 0, &mut buffer)
            .unwrap(),
        hex("5204810104030201000000000001")
    );
    let rename = Header::request(op::RENAME, hello.session, 7);
    let mut title = 2u32.to_le_bytes().to_vec();
    title.extend(document_store::digest(b"Book"));
    title.extend_from_slice("Книга".as_bytes());
    assert_eq!(
        rename.packet(&title, 0, &mut buffer).unwrap(),
        hex(
            "52040c000403020107000000000102000000909cb81127c5e1944b16dc5944ade59facb822c7a3f250d1f0256293bfd3c055d09ad0bdd0b8d0b3d0b0"
        )
    );
    assert_eq!(
        rename
            .reply(status::CONFLICT)
            .packet(&[], 0, &mut buffer)
            .unwrap(),
        hex("52048c0a04030201070000000001")
    );
}

#[test]
fn all_lengths_reorder_and_repeat_without_overwriting_boundaries() {
    let header = Header::request(op::WRITE, 42, 314);
    let input: Vec<u8> = (0..BATCH).map(|i| (i * 43) as u8).collect();
    let mut packet = [0; PACKET];
    for len in 0..=BATCH {
        let n = len.div_ceil(PAYLOAD).max(1) as u8;
        let mut result = [0; BATCH];
        let mut parts = Assembly::default();
        for part in (0..n).rev() {
            let frame = header.packet(&input[..len], part, &mut packet).unwrap();
            let expected = (part == 0).then_some(len);
            for _ in 0..2 {
                let fragment = Fragment::parse(frame).unwrap();
                assert_eq!(parts.accept(fragment, &mut result), Ok(expected));
            }
        }
        assert_eq!(&result[..len], &input[..len]);
        assert!(result[len..].iter().all(|b| *b == 0));
        assert!(header.packet(&input[..len], n, &mut packet).is_none());
    }
}

#[test]
fn rejects_malformed_and_conflicting_fragments() {
    let header = Header::request(op::WRITE, 42, 12);
    let mut packet = [0; PACKET];
    let mut result = [0; BATCH];
    let mut assembly = Assembly::default();
    let first = header.packet(&[1; 512], 0, &mut packet).unwrap();
    assert!(Fragment::parse(&first[..127]).is_none());
    assert_eq!(assembly.accept(Fragment::parse(first).unwrap(), &mut result), Ok(None));
    let conflict = header.packet(&[2; 512], 0, &mut packet).unwrap();
    assert_eq!(
        assembly.accept(Fragment::parse(conflict).unwrap(), &mut result),
        Err(BadFragment)
    );
    let other = Header::request(op::WRITE, 42, 13)
        .packet(&[1; 512], 1, &mut packet)
        .unwrap();
    assert_eq!(
        assembly.accept(Fragment::parse(other).unwrap(), &mut result),
        Err(BadFragment)
    );
    packet[13] = 255;
    assert!(Fragment::parse(&packet).is_none());
    packet[12] = 17;
    packet[13] = 18;
    assert!(Fragment::parse(&packet).is_none());
    assert!(header.packet(&[1; BATCH + 1], 0, &mut packet).is_none());
}
