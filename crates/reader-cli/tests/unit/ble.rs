use super::*;
use btleplug::api::WriteType::{WithResponse, WithoutResponse};

#[test]
fn fast_writes_require_the_whole_encrypted_frame_to_fit() {
    let data = [0; document_sync::PACKET + 1]; // includes the SDK slot
    let frame = link::encode(&[0; 16], link::MESSAGE, &data);
    assert_eq!(frame.len(), MAX_FRAME);
    let supported = CharPropFlags::WRITE | CharPropFlags::WRITE_WITHOUT_RESPONSE;
    for mtu in [None, Some(0), Some(23), Some(157)] {
        assert_eq!(write_type(4, supported, mtu, frame.len()), WithResponse);
        assert_eq!(write_type(4, supported, mtu, 27), WithResponse);
    }
    assert_eq!(write_type(4, supported, Some(158), 155), WithoutResponse);
    assert_eq!(write_type(4, supported, Some(158), 156), WithResponse);
    assert_eq!(write_type(4, CharPropFlags::WRITE, Some(247), 155), WithResponse);
    assert_eq!(write_type(0, supported, Some(247), 155), WithResponse);
}

#[test]
fn override_has_a_safe_default_and_an_explicit_opt_out() {
    assert_eq!(requested_window(None).unwrap(), 4);
    for n in [0, 1, 2, 4] {
        assert_eq!(requested_window(Some(&n.to_string())).unwrap(), n);
    }
    for bad in ["", "-1", "3", "5"] {
        assert!(requested_window(Some(bad)).is_err());
    }
}

#[test]
fn each_ack_frees_one_slot_and_the_fifth_frame_waits() {
    let parts: Vec<_> = (0..18).map(|id| vec![id]).collect();
    for limit in [1, 2, 4, 5] {
        let mut queue = Outbox::new(&parts);
        let cap = limit.min(4);
        for expected in 0..parts.len() {
            let mut sent = 0;
            while let Some((msg, delay)) = queue.next(limit) {
                assert!(delay.is_zero());
                assert_eq!(msg, parts[expected + queue.flight.len() - 1]);
                sent += 1;
            }
            assert_eq!(queue.flight.len(), cap.min(parts.len() - expected));
            if expected > 0 && expected + cap <= parts.len() {
                assert_eq!(sent, 1);
            }
            assert!(queue.accept(&[0]).unwrap());
        }
        assert_eq!(queue.next(limit), None);
        assert!(queue.flight.is_empty());
    }
}

#[test]
fn full_and_paused_retry_refused_fragments_before_new_ones() {
    let parts: Vec<_> = (0..6).map(|id| vec![id]).collect();
    let mut queue = Outbox::new(&parts);
    for part in &parts[..4] {
        assert_eq!(queue.next(4).unwrap().0, part);
    }
    assert!(!queue.accept(&[8]).unwrap());
    assert!(queue.next(1).is_none());
    assert!(queue.accept(&[0]).unwrap());
    assert!(!queue.accept(&[9]).unwrap());
    assert!(queue.next(1).is_none());
    assert!(queue.accept(&[0]).unwrap());
    for id in [0, 2, 4, 5] {
        let (part, delay) = queue.next(1).unwrap();
        assert_eq!(part, parts[id]);
        assert_eq!(
            delay,
            if id < 4 {
                INITIAL_BACKOFF
            } else {
                Duration::ZERO
            }
        );
        assert!(queue.next(1).is_none());
        assert!(queue.accept(&[0]).unwrap());
    }
    assert_eq!(queue.next(4), None);
}

#[test]
fn repeated_backpressure_increases_delay_until_capped() {
    let parts = [vec![1]];
    let mut queue = Outbox::new(&parts);
    for expected in [0, 25, 50, 100, 200, 400, 500, 500] {
        let (part, delay) = queue.next(1).unwrap();
        assert_eq!(part, &[1]);
        assert_eq!(delay, Duration::from_millis(expected));
        assert!(!queue.accept(&[9]).unwrap());
    }
}

#[test]
fn empty_unexpected_and_fatal_replies_stop_the_transfer() {
    let parts = [vec![1]];
    let mut queue = Outbox::new(&parts);
    assert!(queue.accept(&[0]).is_err());
    for ack in [vec![], vec![7], vec![255]] {
        let mut queue = Outbox::new(&parts);
        queue.next(1).unwrap();
        assert!(queue.accept(&ack).is_err());
        assert_eq!(queue.next(1), None);
    }
}
