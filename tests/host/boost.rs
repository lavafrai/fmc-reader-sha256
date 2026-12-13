use super::ScrollBoost;

#[test]
fn continuous_motion_uses_one_request_through_the_last_frame() {
    let mut calls = Vec::new();
    {
        let mut boost = ScrollBoost::new(|enable| {
            calls.push(enable);
            true
        });
        boost.stop();
        for _ in 0..120 {
            boost.start();
        }
        boost.stop();
        boost.stop();
        boost.start();
        boost.stop();
        assert_eq!(boost.timeout(u32::MAX), u32::MAX);
    }
    assert_eq!(calls, [true, false, true, false]);
}

#[test]
fn early_return_during_motion_releases_the_request() {
    let mut calls = Vec::new();
    {
        let mut boost = ScrollBoost::new(|enable| {
            calls.push(enable);
            true
        });
        boost.start();
        boost.start();
    }
    assert_eq!(calls, [true, false]);
}

#[test]
fn rejected_request_skips_the_scroll_without_releasing_another_client() {
    let mut calls = Vec::new();
    {
        let mut boost = ScrollBoost::new(|enable| {
            calls.push(enable);
            calls.len() > 1
        });
        boost.start();
        boost.start();
        boost.stop();
        boost.start();
    }
    assert_eq!(calls, [true, true, false]);
}

#[test]
fn blocked_release_wakes_an_idle_loop_and_retries() {
    let mut calls = Vec::new();
    {
        let mut boost = ScrollBoost::new(|enable| {
            calls.push(enable);
            calls.len() != 2
        });
        boost.start();
        boost.stop();
        assert_eq!(boost.timeout(u32::MAX), 100);
        assert_eq!(boost.timeout(16), 16);
        boost.stop();
        assert_eq!(boost.timeout(u32::MAX), u32::MAX);
    }
    assert_eq!(calls, [true, false, false]);
}

#[test]
fn resumed_motion_reuses_a_request_waiting_for_release() {
    let mut calls = Vec::new();
    {
        let mut boost = ScrollBoost::new(|enable| {
            calls.push(enable);
            calls.len() != 2
        });
        boost.start();
        boost.stop();
        boost.start();
        assert_eq!(boost.timeout(u32::MAX), u32::MAX);
    }
    assert_eq!(calls, [true, false, false]);
}
