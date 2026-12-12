use reader_core::{Motion, ScrollController};

fn coast(frame_ms: u32) -> i32 {
    let mut physics = ScrollController::new(Motion::reading(42));
    physics.turn(1, 0);
    let mut offset = 0;
    for _ in 0..1000 {
        offset += physics.tick(frame_ms).0;
        if !physics.moving() {
            return offset;
        }
    }
    panic!("failed to settle")
}

#[test]
fn isolated_detent_and_time_partition() {
    for frame in [1, 8, 16, 33, 64] {
        assert!((coast(frame) - (42 << 16)).abs() < 1 << 16);
    }
}

#[test]
fn bounded_impulse_reversal_and_resume() {
    let mut physics = ScrollController::new(Motion::reading(42));
    physics.turn(1, u32::MAX - 1);
    let slow = physics.tick(16);
    for now in 0..10000 {
        physics.turn(1, now);
    }
    let fast = physics.tick(16);
    assert!(fast > slow);
    assert!(fast.round() <= 19);
    physics.turn(-1, 10001);
    assert!(physics.tick(16).0 < 0);
    physics.stop();
    assert_eq!(physics.tick(u32::MAX).0, 0);
}
