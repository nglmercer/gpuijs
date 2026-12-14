use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    div, px, size, Application, Bounds, Context, ObjectFit, Render, VideoFrame, Window,
    WindowBounds, WindowOptions,
};

struct Probe {
    first_frame: VideoFrame,
    renders: usize,
}

impl Render for Probe {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        // The offscreen capture draws the scene again. Give redraws a freshly allocated,
        // mirrored frame so the probe exercises the texture-pool overwrite path too.
        let frame = if self.renders == 1 {
            self.first_frame.clone()
        } else {
            probe_frame(true)
        };
        div()
            .size_full()
            .child(gpui::surface(frame).object_fit(ObjectFit::None).size_full())
    }
}

fn probe_frame(mirrored: bool) -> VideoFrame {
    let width = 64usize;
    let height = 64usize;
    // Decoder output is commonly strided. Fill only the visible samples and leave
    // different padding bytes so copying padding as pixels would fail the probe.
    let y_stride = width + 8;
    let mut y = vec![31u8; y_stride * height];
    for row in 0..height {
        for col in 0..width {
            // Keep luma slightly different per quadrant so interpolation is visible if the
            // chroma planes are accidentally sampled at the wrong resolution.
            y[row * y_stride + col] = 116 + 8 * ((col >= 32) as u8) + 8 * ((row >= 32) as u8);
        }
    }

    let chroma_width = width.div_ceil(2);
    let chroma_height = height.div_ceil(2);
    let uv_stride = chroma_width * 2 + 6;
    let mut uv = vec![31u8; uv_stride * chroma_height];
    for row in 0..chroma_height {
        for col in 0..chroma_width {
            let left = col < chroma_width / 2;
            let left = if mirrored { !left } else { left };
            let (u, v) = match (row < chroma_height / 2, left) {
                (true, true) => (90, 240),    // red
                (true, false) => (54, 34),    // green
                (false, true) => (240, 110),  // blue
                (false, false) => (128, 128), // gray
            };
            uv[row * uv_stride + col * 2] = u;
            uv[row * uv_stride + col * 2 + 1] = v;
        }
    }
    VideoFrame::new_nv12(
        width as u32,
        height as u32,
        Arc::from(y),
        y_stride,
        Arc::from(uv),
        uv_stride,
    )
}

fn pixel(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let index = (y * width + x) as usize * 4;
    pixels[index..index + 4].try_into().unwrap()
}

fn assert_mirrored_capture(pixels: &[u8], width: u32, height: u32) {
    assert_eq!(width, height, "probe capture should be square");
    let at = |x, y| pixel(pixels, width, x * width / 128, y * height / 128);
    let green = at(16, 16);
    let red = at(48, 16);
    let gray = at(16, 48);
    let blue = at(48, 48);
    let outside = at(80, 80);
    println!(
        "video surface probe pixels: green={green:?} red={red:?} gray={gray:?} blue={blue:?} outside={outside:?}"
    );

    assert!(green[1] > 140 && green[0] < 80 && green[2] < 80 && green[3] == 255);
    assert!(red[0] > 180 && red[1] < 100 && red[2] < 100 && red[3] == 255);
    let gray_range = gray.iter().take(3).max().unwrap() - gray.iter().take(3).min().unwrap();
    assert!(gray_range < 50 && gray[0] > 70 && gray[0] < 190 && gray[3] == 255);
    assert!(blue[2] > 180 && blue[2] > blue[0] + 50 && blue[2] > blue[1] + 50 && blue[3] == 255);
    assert_eq!(
        outside,
        [0, 0, 0, 0],
        "surface should keep its intrinsic 64px size"
    );
}

fn main() {
    let output = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "/tmp/video-surface-probe.png".to_string());
    Application::new().run(move |cx| {
        let bounds = Bounds::centered(None, size(px(128.), px(128.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                is_resizable: false,
                ..Default::default()
            },
            |window, cx| {
                let output = output.clone();
                window.on_next_frame(move |window, cx| {
                    if let Some((width, height, pixels)) = window.capture_frame(cx) {
                        image::save_buffer(
                            &output,
                            &pixels,
                            width,
                            height,
                            image::ColorType::Rgba8,
                        )
                        .expect("write video surface probe capture");
                        assert_mirrored_capture(&pixels, width, height);
                    } else {
                        eprintln!("frame capture is unavailable on this platform");
                        std::process::exit(2);
                    }
                    cx.quit();
                });
                cx.new(|_| Probe {
                    first_frame: probe_frame(false),
                    renders: 0,
                })
            },
        )
        .expect("open video surface probe window");
    });
}
