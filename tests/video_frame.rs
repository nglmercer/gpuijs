use std::sync::Arc;

use gpui::VideoFrame;

#[test]
fn nv12_video_frame_accepts_tightly_packed_odd_sizes() {
    let frame = VideoFrame::from_nv12_planes(3, 3, vec![128; 9], vec![128; 8]);
    assert_eq!(frame.width(), 3);
    assert_eq!(frame.height(), 3);
}

#[test]
fn nv12_video_frame_accepts_strided_planes() {
    let frame = VideoFrame::new_nv12(
        4,
        3,
        Arc::from(vec![128; 18]),
        6,
        Arc::from(vec![128; 12]),
        6,
    );
    assert_eq!(frame.width(), 4);
    assert_eq!(frame.height(), 3);
}

#[test]
#[should_panic(expected = "UV plane is too short")]
fn nv12_video_frame_rejects_short_uv_plane() {
    VideoFrame::from_nv12_planes(4, 4, vec![128; 16], vec![128; 7]);
}

#[test]
#[should_panic(expected = "NV12 UV strides must be even")]
fn nv12_video_frame_rejects_odd_uv_stride() {
    VideoFrame::new_nv12(
        4,
        4,
        Arc::from(vec![128; 16]),
        4,
        Arc::from(vec![128; 15]),
        5,
    );
}
