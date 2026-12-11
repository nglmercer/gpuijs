//! Guards eager presentation when a synchronous layout read has already drawn the frame.

use std::time::{Duration, Instant};

use gpui::TestAppContext;

#[gpui::test]
fn presents_the_measured_scene_when_the_hold_ends(cx: &mut TestAppContext) {
    cx.add_empty_window().update(|window, cx| {
        let timings = window.track_presentations();
        let start = Instant::now();
        window.draw_settled(cx).clear();
        let measured = Instant::now();

        window.hold_present(Some(measured + Duration::from_secs(1)));
        window.draw_and_present_now(cx);
        assert!(timings.presented_since(start).is_none());

        window.hold_present(None);
        window.draw_and_present_now(cx);
        let frame = timings.presented_since(start).expect("the measured scene was presented");
        assert!(frame.draw_started <= measured);
        assert!(frame.present_started >= measured);
    });
}
