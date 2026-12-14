//! `<video>` playback on non-macOS platforms through an FFmpeg executable.
//!
//! This is the first non-macOS decoding backend. FFmpeg does demuxing and video decoding;
//! gpuijs consumes tightly packed NV12 frames from its stdout and advances them on a playback
//! clock. Audio output is still a separate follow-up, so video sound and `<audio>` elements are
//! not audible yet.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use anyhow::{bail, Context as _, Result};
use gpui::VideoFrame;
use serde::Deserialize;
use serde_json::{json, Value};

/// How often a playing element's `timeupdate` goes to JS, as browsers fire it.
const TIME_UPDATES: f64 = 0.25;
/// Decode-ahead allowed by the bounded frame channel. At 1080p NV12 this is about 12 MiB.
const QUEUED_FRAMES: usize = 4;
const DEFAULT_FPS: f64 = 30.0;

pub struct Player {
    /// What it plays: a local file path or an http(s) URL understood by FFmpeg.
    pub src: String,
    /// The latest decoded frame.
    pub frame: Option<VideoFrame>,
    pub looping: bool,
    metadata: Option<Metadata>,
    probing: Option<Receiver<Result<Metadata>>>,
    pending_error: Option<String>,
    decoder: Option<Decoder>,
    /// Wall-clock playback start and the media position at that instant.
    started: Option<(Instant, f64)>,
    position: f64,
    playing: bool,
    /// A play request made while metadata is still loading.
    play_pending: bool,
    rate: f64,
    volume: f64,
    muted: bool,
    ready: bool,
    failed: bool,
    reported: f64,
    awaiting_frame: bool,
}

#[derive(Clone, Debug)]
struct Metadata {
    width: u32,
    height: u32,
    fps: f64,
    duration: f64,
}

struct Decoder {
    child: Child,
    rx: Receiver<Vec<u8>>,
    /// Media time represented by output frame index zero.
    start: f64,
    fps: f64,
    next_index: u64,
    eof: bool,
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Deserialize)]
struct ProbeOutput {
    streams: Vec<ProbeStream>,
    format: Option<ProbeFormat>,
}

#[derive(Deserialize)]
struct ProbeStream {
    codec_type: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    duration: Option<String>,
}

#[derive(Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
}

fn ffmpeg() -> String {
    std::env::var("GPUIJS_FFMPEG").unwrap_or_else(|_| "ffmpeg".to_owned())
}

fn ffprobe() -> String {
    std::env::var("GPUIJS_FFPROBE").unwrap_or_else(|_| {
        std::env::var("GPUIJS_FFMPEG")
            .ok()
            .and_then(|path| {
                let path = std::path::PathBuf::from(path);
                let file = path.file_name()?.to_str()?;
                Some(path.with_file_name(file.replace("ffmpeg", "ffprobe")))
            })
            .and_then(|path| path.to_str().map(str::to_owned))
            .unwrap_or_else(|| "ffprobe".to_owned())
    })
}

fn rational(value: &str) -> Option<f64> {
    let (numerator, denominator) = value.split_once('/')?;
    let numerator = numerator.parse::<f64>().ok()?;
    let denominator = denominator.parse::<f64>().ok()?;
    (denominator != 0.0 && numerator.is_finite()).then_some(numerator / denominator)
}

fn seconds(value: Option<&str>) -> Option<f64> {
    value?.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn probe(src: &str) -> Result<Metadata> {
    let output = Command::new(ffprobe())
        .arg("-v")
        .arg("error")
        .arg("-show_entries")
        .arg("stream=codec_type,width,height,avg_frame_rate,duration:format=duration")
        .arg("-of")
        .arg("json")
        .arg(src)
        .output()
        .context("start ffprobe")?;
    if !output.status.success() {
        bail!(
            "ffprobe failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let probe: ProbeOutput =
        serde_json::from_slice(&output.stdout).context("parse ffprobe output")?;
    let video = probe
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some("video"))
        .context("the source has no video stream")?;
    let (width, height) = match (video.width, video.height) {
        (Some(width), Some(height)) if width > 0 && height > 0 => (width, height),
        _ => bail!("the video stream has no dimensions"),
    };
    let fps = video
        .avg_frame_rate
        .as_deref()
        .and_then(rational)
        .filter(|fps| fps.is_finite() && *fps > 0.0)
        .unwrap_or(DEFAULT_FPS)
        .clamp(1.0, 120.0);
    let duration = seconds(
        probe
            .format
            .as_ref()
            .and_then(|format| format.duration.as_deref()),
    )
    .or_else(|| seconds(video.duration.as_deref()))
    .unwrap_or(f64::NAN);
    Ok(Metadata {
        width,
        height,
        fps,
        duration,
    })
}

impl Decoder {
    fn spawn(src: &str, start: f64, metadata: &Metadata) -> Result<Decoder> {
        let mut command = Command::new(ffmpeg());
        command.arg("-nostdin").arg("-v").arg("error");
        if start > 0.0 {
            command.arg("-ss").arg(format!("{start:.3}"));
        }
        command
            .arg("-i")
            .arg(src)
            .arg("-map")
            .arg("0:v:0")
            .arg("-an")
            .arg("-vf")
            // The renderer's NV12 contract is full-range BT.601. Convert here rather
            // than making every backend shader track stream color metadata.
            .arg(format!(
                "fps={:.9},scale=out_color_matrix=bt601:out_range=full",
                metadata.fps
            ))
            .arg("-f")
            .arg("rawvideo")
            .arg("-pix_fmt")
            .arg("nv12")
            .arg("pipe:1")
            .arg("-loglevel")
            .arg("error")
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn().context("start ffmpeg video decoder")?;
        let mut stdout = child
            .stdout
            .take()
            .context("ffmpeg video decoder has no stdout")?;

        let width = metadata.width as usize;
        let height = metadata.height as usize;
        let chroma_width = width.div_ceil(2);
        let chroma_height = height.div_ceil(2);
        let frame_size = width * height + chroma_width * chroma_height * 2;
        let (tx, rx) = mpsc::sync_channel(QUEUED_FRAMES);
        thread::spawn(move || loop {
            let mut data = vec![0; frame_size];
            if stdout.read_exact(&mut data).is_err() {
                break;
            }
            if tx.send(data).is_err() {
                break;
            }
        });
        Ok(Decoder {
            child,
            rx,
            start,
            fps: metadata.fps,
            next_index: 0,
            eof: false,
        })
    }
}

fn decode_frame(data: &[u8], width: u32, height: u32) -> Option<VideoFrame> {
    let width_usize = width as usize;
    let height_usize = height as usize;
    let chroma_width = width_usize.div_ceil(2);
    let chroma_height = height_usize.div_ceil(2);
    let y_len = width_usize * height_usize;
    let uv_stride = chroma_width * 2;
    let uv_len = uv_stride * chroma_height;
    if data.len() != y_len + uv_len {
        return None;
    }
    Some(VideoFrame::new_nv12(
        width,
        height,
        Arc::from(data[..y_len].to_vec()),
        width_usize,
        Arc::from(data[y_len..].to_vec()),
        uv_stride,
    ))
}

impl Player {
    pub fn open(src: &str, video: bool) -> Option<Player> {
        let mut player = Player {
            src: src.to_owned(),
            frame: None,
            looping: false,
            metadata: None,
            probing: None,
            pending_error: None,
            decoder: None,
            started: None,
            position: 0.0,
            playing: false,
            play_pending: false,
            rate: 1.0,
            volume: 1.0,
            muted: false,
            ready: false,
            failed: false,
            reported: 0.0,
            awaiting_frame: false,
        };
        if !video {
            player.pending_error = Some("audio output is not implemented yet".to_owned());
            return Some(player);
        }
        // Probing a network URL can take seconds, while `sync_media` runs during rendering.
        // Keep metadata loading asynchronous like the platform media backends.
        let (tx, rx) = mpsc::channel();
        let source = src.to_owned();
        thread::spawn(move || {
            let _ = tx.send(probe(&source));
        });
        player.probing = Some(rx);
        Some(player)
    }

    fn restart_decoder(&mut self, start: f64) {
        self.decoder = None;
        let Some(metadata) = self.metadata.clone() else {
            return;
        };
        match Decoder::spawn(&self.src, start, &metadata) {
            Ok(decoder) => {
                self.decoder = Some(decoder);
                self.awaiting_frame = true;
            }
            Err(error) => {
                self.pending_error = Some(format!("{error:#}"));
            }
        }
    }

    fn raw_time(&self) -> f64 {
        match self.started {
            Some((started, base)) => base + started.elapsed().as_secs_f64() * self.rate,
            None => self.position,
        }
    }

    fn reset_clock(&mut self) {
        if self.playing {
            self.position = self.raw_time();
            self.started = Some((Instant::now(), self.position));
        }
    }

    pub fn play(&mut self) {
        if self.failed || self.playing {
            return;
        }
        if self.metadata.is_none() {
            self.play_pending = true;
            return;
        }
        if self.ended() {
            self.position = 0.0;
            self.restart_decoder(0.0);
        }
        if self.decoder.is_none() {
            self.restart_decoder(self.position);
        }
        self.started = Some((Instant::now(), self.position));
        self.playing = true;
    }

    pub fn pause(&mut self) {
        self.play_pending = false;
        if !self.playing {
            return;
        }
        self.position = self.raw_time();
        self.started = None;
        self.playing = false;
    }

    pub fn seek(&mut self, seconds: f64) {
        if self.failed {
            return;
        }
        self.position = seconds.max(0.0);
        if self.playing {
            self.started = Some((Instant::now(), self.position));
        }
        self.reported = self.position;
        self.restart_decoder(self.position);
    }

    pub fn set_volume(&mut self, volume: f64) {
        // Kept for the media API contract; audio output is a follow-up backend piece.
        self.volume = volume.clamp(0.0, 1.0);
    }

    pub fn set_rate(&mut self, rate: f64) {
        if !rate.is_finite() || rate <= 0.0 {
            return;
        }
        self.reset_clock();
        self.rate = rate.clamp(0.1, 16.0);
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }

    pub fn playing(&self) -> bool {
        self.playing || self.play_pending
    }

    pub fn current_time(&self) -> f64 {
        let duration = self.duration();
        let now = self.raw_time();
        if duration.is_finite() {
            now.min(duration)
        } else {
            now.max(0.0)
        }
    }

    /// NaN until known, as `HTMLMediaElement.duration`; infinite for a live stream.
    pub fn duration(&self) -> f64 {
        if !self.ready {
            return f64::NAN;
        }
        self.metadata
            .as_ref()
            .map_or(f64::NAN, |metadata| metadata.duration)
    }

    /// The video's size in CSS px, once known.
    pub fn natural_size(&self) -> Option<(f32, f32)> {
        self.metadata
            .as_ref()
            .map(|metadata| (metadata.width as f32, metadata.height as f32))
    }

    fn ended(&self) -> bool {
        let duration = self.duration();
        duration.is_finite() && self.raw_time() >= duration - 0.05
    }

    fn copy_frames(&mut self) {
        let Some(metadata) = self.metadata.clone() else {
            return;
        };
        let now = self.raw_time();
        let Some(decoder) = &mut self.decoder else {
            return;
        };
        let target = ((now - decoder.start) * decoder.fps).floor().max(0.0) as u64;
        loop {
            if decoder.next_index > target {
                break;
            }
            match decoder.rx.try_recv() {
                Ok(data) => {
                    let index = decoder.next_index;
                    decoder.next_index += 1;
                    if let Some(frame) = decode_frame(&data, metadata.width, metadata.height) {
                        self.frame = Some(frame);
                        if index <= target {
                            self.awaiting_frame = false;
                        }
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    decoder.eof = true;
                    break;
                }
            }
        }
    }

    /// Takes in what changed since the last call: the media events JS should hear. Returns
    /// whether it needs another frame soon.
    pub fn poll(&mut self, events: &mut Vec<Value>) -> bool {
        if self.failed {
            return false;
        }
        if self.pending_error.take().is_some() {
            self.failed = true;
            events.push(json!({ "event": "error" }));
            return false;
        }
        if !self.ready {
            if self.metadata.is_none() {
                let result = match self.probing.as_ref() {
                    Some(probing) => probing.try_recv(),
                    None => {
                        self.failed = true;
                        events.push(json!({ "event": "error" }));
                        return false;
                    }
                };
                match result {
                    Ok(Ok(metadata)) => {
                        self.probing = None;
                        self.metadata = Some(metadata);
                        self.restart_decoder(self.position);
                        if self.play_pending {
                            self.play_pending = false;
                            self.playing = true;
                            self.started = Some((Instant::now(), self.position));
                        }
                    }
                    Ok(Err(error)) => {
                        self.probing = None;
                        self.failed = true;
                        eprintln!("[gpuijs] media probe failed for {}: {error:#}", self.src);
                        events.push(json!({ "event": "error" }));
                        return false;
                    }
                    Err(TryRecvError::Empty) => return true,
                    Err(TryRecvError::Disconnected) => {
                        self.probing = None;
                        self.failed = true;
                        events.push(json!({ "event": "error" }));
                        return false;
                    }
                }
            }
            let Some(metadata) = &self.metadata else {
                return true;
            };
            self.ready = true;
            events.push(json!({
                "event": "loadedmetadata",
                // JSON has no NaN or infinity: a live stream's is `null`.
                "duration": metadata.duration.is_finite().then_some(metadata.duration),
                "videoWidth": metadata.width,
                "videoHeight": metadata.height,
            }));
        }

        self.copy_frames();
        let now = self.current_time();
        let decoder_eof = self.decoder.as_ref().map_or(false, |decoder| decoder.eof);
        if decoder_eof && self.awaiting_frame {
            self.failed = true;
            events.push(json!({ "event": "error" }));
            return false;
        }
        if self.playing {
            let stream_ended = self.ended() || decoder_eof;
            if stream_ended {
                if self.looping {
                    self.position = 0.0;
                    self.restart_decoder(0.0);
                    self.started = Some((Instant::now(), 0.0));
                } else {
                    self.playing = false;
                    self.started = None;
                    self.position = now;
                    events.push(json!({ "event": "ended", "currentTime": now }));
                    return false;
                }
            } else if (now - self.reported).abs() >= TIME_UPDATES {
                self.reported = now;
                events.push(json!({ "event": "timeupdate", "currentTime": now }));
            }
            return true;
        }
        self.awaiting_frame
    }
}

/// `m:ss`, as a media control shows a time.
pub fn clock(seconds: f64) -> String {
    let s = if seconds.is_finite() {
        seconds.max(0.0) as u64
    } else {
        0
    };
    format!("{}:{:02}", s / 60, s % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn ffmpeg_available() -> bool {
        Command::new(ffmpeg()).arg("-version").output().is_ok()
            && Command::new(ffprobe()).arg("-version").output().is_ok()
    }

    fn test_video() -> Option<std::path::PathBuf> {
        if !ffmpeg_available() {
            eprintln!("skipping FFmpeg media test: ffmpeg/ffprobe are unavailable");
            return None;
        }
        let path = std::env::temp_dir().join(format!("gpuijs-media-{}.mp4", std::process::id()));
        let status = Command::new(ffmpeg())
            .arg("-nostdin")
            .arg("-v")
            .arg("error")
            .arg("-y")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("testsrc=size=64x48:rate=10:duration=1")
            .arg("-pix_fmt")
            .arg("yuv420p")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        Some(path)
    }

    #[test]
    fn ffmpeg_player_loads_metadata_and_a_frame() {
        let Some(path) = test_video() else { return };
        let mut player = Player::open(path.to_str().unwrap(), true).unwrap();
        let mut events = Vec::new();
        for _ in 0..100 {
            player.poll(&mut events);
            if player.frame.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            events
                .iter()
                .any(|event| event["event"] == "loadedmetadata"),
            "{events:?}"
        );
        assert_eq!(player.natural_size(), Some((64.0, 48.0)));
        assert!(player.duration() > 0.5, "duration {}", player.duration());
        let frame = player.frame.as_ref().expect("decoded first frame");
        assert_eq!((frame.width(), frame.height()), (64, 48));
        player.play();
        assert!(player.playing());
        player.pause();
        assert!(!player.playing());
        player.seek(0.2);
        assert!((player.current_time() - 0.2).abs() < 0.05);
        drop(player);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn clock_reads_minutes_and_seconds() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(75.9), "1:15");
        assert_eq!(clock(f64::NAN), "0:00");
    }
}
