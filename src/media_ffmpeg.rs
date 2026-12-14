//! `<video>` and `<audio>` playback on non-macOS platforms through FFmpeg executables.
//!
//! FFmpeg does demuxing and decoding. gpuijs consumes tightly packed NV12 video frames from one
//! decoder process and interleaved floating-point PCM from another. Video advances on the media
//! playback clock while cpal writes the matching PCM stream to the platform's default output.

use std::collections::VecDeque;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, OutputCallbackInfo, SampleFormat, SizedSample};
use gpui::VideoFrame;
use serde::Deserialize;
use serde_json::{Value, json};

/// How often a playing element's `timeupdate` goes to JS, as browsers fire it.
const TIME_UPDATES: f64 = 0.25;
/// Decode-ahead allowed by the bounded frame channel. At 1080p NV12 this is about 12 MiB.
const QUEUED_FRAMES: usize = 4;
const DEFAULT_FPS: f64 = 30.0;
/// PCM queued ahead of the output device. Larger values improve underrun
/// resistance; smaller values reduce how much stale audio a seek must discard.
const AUDIO_BUFFER_SECONDS: usize = 1;
/// Device callback granularity requested where the backend exposes a range.
/// About 46 ms at 44.1 kHz, small enough that pause and seek remain responsive.
const AUDIO_OUTPUT_FRAMES: u32 = 2048;

pub struct Player {
    /// What it plays: a local file path or an http(s) URL understood by FFmpeg.
    pub src: String,
    /// The latest decoded frame.
    pub frame: Option<VideoFrame>,
    pub looping: bool,
    metadata: Option<Metadata>,
    probing: Option<Receiver<Result<Metadata>>>,
    probe_started_at: Option<Instant>,
    pending_error: Option<String>,
    decoder: Option<Decoder>,
    audio: Option<AudioSink>,
    audio_pending: Option<Receiver<Result<AudioSink>>>,
    /// Set after output-device or audio-decoder startup fails, so seeks do not
    /// keep spawning failing decoder processes.
    audio_unavailable: bool,
    /// Whether this player backs a `<video>` element rather than `<audio>`.
    video: bool,
    /// Wall-clock playback start and the media position at that instant.
    started: Option<(Instant, f64)>,
    position: f64,
    playing: bool,
    /// A play request made while metadata is still loading.
    play_pending: bool,
    /// Set when the element left the document mid-playback: decoder restart paths
    /// (probe completion, seek, rate change) must not spawn workers for a detached
    /// element. Cleared by `play`, which restarts decoding where playback paused.
    decoders_released: bool,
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
    has_video: bool,
    has_audio: bool,
    /// Media time at which the first video stream starts. Raw video carries no
    /// timestamps, so the playback path has to honor this lead-in itself.
    video_start: f64,
    /// Media time at which the first audio stream starts. Raw PCM carries no
    /// timestamps, so the decoder path has to restore this lead-in itself.
    audio_start: f64,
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

struct AudioSink {
    stream: Option<Arc<Mutex<cpal::Stream>>>,
    stream_started: bool,
    state: Arc<Mutex<AudioState>>,
    decoder: Option<AudioDecoder>,
    sample_rate: u32,
    channels: usize,
}

struct AudioState {
    samples: VecDeque<f32>,
    volume: f32,
    muted: bool,
    playing: bool,
    eof: bool,
    /// Silent lead-in restored from the stream timestamp, in output frames.
    silence_frames: usize,
    /// Media time represented by output sample zero.
    media_start: f64,
    /// Playback rate used to convert consumed output time back to media time.
    rate: f64,
    /// Device samples actually consumed by the output callback. This is the
    /// playback position of drained audio, including silence and underruns.
    consumed_samples: u64,
    /// Decoded PCM samples consumed by the output callback. This is test evidence
    /// that real media data reaches the platform output rather than mere silence.
    decoded_samples: u64,
    shutdown: bool,
    /// Set when starting the platform stream reports an error.
    output_failed: bool,
    /// When logical playback first asked the platform stream to start.
    play_requested_at: Option<Instant>,
    /// Last time the platform output callback advanced the playback clock.
    last_output_at: Option<Instant>,
    /// Incremented for every seek/restart so a dying decoder cannot write stale PCM.
    epoch: u64,
}

struct AudioDecoder {
    child: Child,
}

impl Drop for AudioDecoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for AudioSink {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.lock() {
            state.shutdown = true;
            state.playing = false;
        }
        self.decoder = None;
        // cpal teardown joins the backend worker and can block indefinitely
        // when the platform audio server stops responding (WSLg's RDP sink is
        // one example). Move final stream ownership to a detached thread so a
        // stalled audio server cannot freeze the UI during element cleanup.
        if let Some(stream) = self.stream.take() {
            thread::spawn(move || drop(stream));
        }
    }
}

#[cfg(target_os = "linux")]
fn ensure_pulse_cookie() {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    if std::env::var_os("PULSE_COOKIE").is_some() {
        return;
    }
    let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else {
        return;
    };
    let cookie = home.join(".config/pulse/cookie");
    if cookie.exists() || home.join(".pulse-cookie").exists() {
        return;
    }
    let Some(parent) = cookie.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let mut bytes = [0; 256];
    let Ok(mut random) = std::fs::File::open("/dev/urandom") else {
        return;
    };
    if random.read_exact(&mut bytes).is_err() {
        return;
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(cookie)
    {
        let _ = file.write_all(&bytes);
    }
}

impl AudioSink {
    fn new(volume: f64, muted: bool) -> Result<AudioSink> {
        // WSLg's Pulse server rejects an empty authentication cookie. libpulse
        // clients create a user cookie on first use; do the same so the pure-Rust
        // cpal client can connect there as well.
        #[cfg(target_os = "linux")]
        ensure_pulse_cookie();
        let device = cpal::default_host()
            .default_output_device()
            .context("no default audio output device")?;
        let supported = device
            .default_output_config()
            .context("default audio output device has no output configuration")?;
        let mut config = supported.config();
        if let cpal::SupportedBufferSize::Range { min, max } = supported.buffer_size() {
            config.buffer_size = cpal::BufferSize::Fixed(AUDIO_OUTPUT_FRAMES.clamp(*min, *max));
        }
        let state = Arc::new(Mutex::new(AudioState {
            samples: VecDeque::new(),
            volume: volume as f32,
            muted,
            playing: false,
            eof: false,
            silence_frames: 0,
            media_start: 0.0,
            rate: 1.0,
            consumed_samples: 0,
            decoded_samples: 0,
            shutdown: false,
            output_failed: false,
            play_requested_at: None,
            last_output_at: None,
            epoch: 0,
        }));
        let stream = match supported.sample_format() {
            SampleFormat::I8 => build_audio_stream::<i8>(&device, config, state.clone()),
            SampleFormat::I16 => build_audio_stream::<i16>(&device, config, state.clone()),
            SampleFormat::I24 => build_audio_stream::<cpal::I24>(&device, config, state.clone()),
            SampleFormat::I32 => build_audio_stream::<i32>(&device, config, state.clone()),
            SampleFormat::I64 => build_audio_stream::<i64>(&device, config, state.clone()),
            SampleFormat::U8 => build_audio_stream::<u8>(&device, config, state.clone()),
            SampleFormat::U16 => build_audio_stream::<u16>(&device, config, state.clone()),
            SampleFormat::U24 => build_audio_stream::<cpal::U24>(&device, config, state.clone()),
            SampleFormat::U32 => build_audio_stream::<u32>(&device, config, state.clone()),
            SampleFormat::U64 => build_audio_stream::<u64>(&device, config, state.clone()),
            SampleFormat::F32 => build_audio_stream::<f32>(&device, config, state.clone()),
            SampleFormat::F64 => build_audio_stream::<f64>(&device, config, state.clone()),
            format => bail!("unsupported audio output sample format {format}"),
        }?;
        Ok(AudioSink {
            stream: Some(Arc::new(Mutex::new(stream))),
            stream_started: false,
            state,
            decoder: None,
            sample_rate: config.sample_rate,
            channels: config.channels as usize,
        })
    }

    fn restart(&mut self, src: &str, start: f64, rate: f64, audio_start: f64) -> Result<()> {
        self.decoder = None;
        let epoch = if let Ok(mut state) = self.state.lock() {
            state.samples.clear();
            state.eof = false;
            state.consumed_samples = 0;
            state.decoded_samples = 0;
            state.media_start = start;
            state.rate = rate;
            state.silence_frames = audio_silence_frames(start, rate, audio_start, self.sample_rate);
            state.epoch += 1;
            state.epoch
        } else {
            0
        };
        self.decoder = Some(AudioDecoder::spawn(
            src,
            start,
            rate,
            self.sample_rate,
            self.channels,
            self.state.clone(),
            epoch,
        )?);
        Ok(())
    }

    fn play(&mut self) {
        if let Ok(mut state) = self.state.lock() {
            state.playing = true;
            if state.play_requested_at.is_none() {
                state.play_requested_at = Some(Instant::now());
            }
        }
        // Backend cork/uncork operations wait for the audio server. Start the
        // stream once on a detached thread; afterwards the callback itself
        // gates playback, so pause/seek remain responsive even if the server
        // stalls. This intentionally keeps the device stream open while
        // logically paused, at the cost of a silent callback.
        if !self.stream_started {
            self.stream_started = true;
            if let Some(stream) = self.stream.as_ref().map(Arc::clone) {
                let stream_state = self.state.clone();
                thread::spawn(move || {
                    let result = stream
                        .lock()
                        .map_err(|_| anyhow::anyhow!("audio stream state is poisoned"))
                        .and_then(|stream| stream.play().map_err(anyhow::Error::from));
                    if let Err(error) = result {
                        if let Ok(mut state) = stream_state.lock() {
                            state.output_failed = true;
                            state.playing = false;
                        }
                        eprintln!("[gpuijs] failed to start audio output: {error:#}");
                    }
                });
            }
        }
    }

    fn pause(&mut self) {
        if let Ok(mut state) = self.state.lock() {
            state.playing = false;
        }
    }

    fn set_volume(&mut self, volume: f64) {
        if let Ok(mut state) = self.state.lock() {
            state.volume = volume as f32;
        }
    }

    fn set_muted(&mut self, muted: bool) {
        if let Ok(mut state) = self.state.lock() {
            state.muted = muted;
        }
    }

    fn eof(&self) -> bool {
        self.state
            .lock()
            .map(|state| state.eof && state.samples.is_empty() && state.silence_frames == 0)
            .unwrap_or(false)
    }

    fn media_time(&self) -> Option<f64> {
        self.state.lock().ok().map(|state| {
            let output_seconds =
                state.consumed_samples as f64 / (self.channels as f64 * self.sample_rate as f64);
            state.media_start + output_seconds * state.rate
        })
    }

    fn output_unresponsive(&self) -> bool {
        self.state
            .lock()
            .map(|state| audio_output_unresponsive(&state, Instant::now()))
            .unwrap_or(true)
    }

    fn decoder_eof(&self) -> bool {
        self.state.lock().map(|state| state.eof).unwrap_or(false)
    }

    fn has_decoder(&self) -> bool {
        self.decoder.is_some()
    }
}

fn build_audio_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    state: Arc<Mutex<AudioState>>,
) -> Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &OutputCallbackInfo| {
                let Ok(mut state) = state.lock() else {
                    for sample in data.iter_mut() {
                        *sample = T::from_sample(0.0);
                    }
                    return;
                };
                let consumed_before = state.consumed_samples;
                for frame in data.chunks_mut(channels) {
                    let silent_frame = state.playing && state.silence_frames > 0;
                    if silent_frame {
                        state.silence_frames -= 1;
                    }
                    for output in frame.iter_mut() {
                        let sample = if state.playing {
                            // Output time advances even through an underrun; counting every
                            // consumed device sample keeps end-of-media behind drained audio
                            // instead of behind merely queued audio.
                            state.consumed_samples += 1;
                            let decoded = if silent_frame {
                                0.0
                            } else if let Some(decoded) = state.samples.pop_front() {
                                state.decoded_samples += 1;
                                decoded
                            } else {
                                0.0
                            };
                            if state.muted {
                                0.0
                            } else {
                                decoded * state.volume
                            }
                        } else {
                            0.0
                        };
                        *output = T::from_sample(sample);
                    }
                }
                // Empty or corked callbacks do not advance the output clock. Only real
                // consumption proves that queued PCM can drain; otherwise the player would
                // wait forever behind a suspended device (WSLg's RDP sink can do this).
                if state.consumed_samples != consumed_before {
                    state.last_output_at = Some(Instant::now());
                }
            },
            |error| eprintln!("[gpuijs] audio output stream error: {error}"),
            Some(Duration::from_secs(1)),
        )
        .context("build audio output stream")?;
    Ok(stream)
}

fn unknown_duration_audio_done(
    drained_audio_eof: bool,
    decoder_eof: bool,
    output_unresponsive: bool,
) -> bool {
    drained_audio_eof || (decoder_eof && output_unresponsive)
}

fn audio_output_unresponsive(state: &AudioState, now: Instant) -> bool {
    const OUTPUT_STALL: Duration = Duration::from_secs(2);
    if state.output_failed {
        return true;
    }
    if let Some(last_output) = state.last_output_at {
        return now.saturating_duration_since(last_output) > OUTPUT_STALL;
    }
    state
        .play_requested_at
        .is_some_and(|requested| now.saturating_duration_since(requested) > OUTPUT_STALL)
}

fn audio_silence_frames(start: f64, rate: f64, audio_start: f64, sample_rate: u32) -> usize {
    let lead = (audio_start - start).max(0.0);
    (lead / rate * sample_rate as f64).round() as usize
}

fn atempo_filter(rate: f64) -> String {
    // FFmpeg's atempo accepts 0.5..=100. Chain factors for slower rates; the
    // media API currently clamps rates to 16x, so faster rates need no chain.
    let mut remaining = rate.clamp(0.1, 16.0);
    let mut filters = Vec::new();
    while remaining < 0.5 {
        filters.push("atempo=0.5".to_owned());
        remaining /= 0.5;
    }
    filters.push(format!("atempo={remaining:.9}"));
    filters.join(",")
}

impl AudioDecoder {
    fn spawn(
        src: &str,
        start: f64,
        rate: f64,
        sample_rate: u32,
        channels: usize,
        state: Arc<Mutex<AudioState>>,
        epoch: u64,
    ) -> Result<AudioDecoder> {
        let mut command = media_command(&ffmpeg());
        command.arg("-nostdin").arg("-v").arg("error");
        if start > 0.0 {
            command.arg("-ss").arg(format!("{start:.3}"));
        }
        command
            .arg("-i")
            .arg(src)
            .arg("-map")
            .arg("0:a:0")
            .arg("-vn")
            .arg("-af")
            .arg(atempo_filter(rate))
            .arg("-f")
            .arg("f32le")
            .arg("-acodec")
            .arg("pcm_f32le")
            .arg("-ar")
            .arg(sample_rate.to_string())
            .arg("-ac")
            .arg(channels.to_string())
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
        let mut child = command.spawn().context("start ffmpeg audio decoder")?;
        let mut stdout = child
            .stdout
            .take()
            .context("ffmpeg audio decoder has no stdout")?;
        let frame_bytes = channels * std::mem::size_of::<f32>();
        let chunk_bytes = frame_bytes * 1024;
        let capacity = sample_rate as usize * channels * AUDIO_BUFFER_SECONDS;
        thread::spawn(move || {
            let mut pending = Vec::with_capacity(chunk_bytes + 3);
            'decode: loop {
                let mut data = vec![0; chunk_bytes];
                let read = match stdout.read(&mut data) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => read,
                };
                pending.extend_from_slice(&data[..read]);
                while pending.len() >= 4 {
                    let mut wait = false;
                    if let Ok(mut state) = state.lock() {
                        if state.shutdown || state.epoch != epoch {
                            break 'decode;
                        }
                        let available = capacity.saturating_sub(state.samples.len());
                        if available == 0 {
                            wait = true;
                        } else {
                            let complete = pending.len() - pending.len() % 4;
                            let bytes = complete.min(available * 4);
                            let drained: Vec<u8> = pending.drain(..bytes).collect();
                            state.samples.extend(drained.chunks_exact(4).map(|bytes| {
                                f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
                            }));
                        }
                    } else {
                        break 'decode;
                    }
                    if wait {
                        thread::sleep(Duration::from_millis(2));
                    }
                }
            }
            if let Ok(mut state) = state.lock() {
                if !state.shutdown && state.epoch == epoch {
                    state.eof = true;
                }
            }
        });
        Ok(AudioDecoder { child })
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
    start_time: Option<String>,
    disposition: Option<ProbeDisposition>,
}

#[derive(Deserialize)]
struct ProbeDisposition {
    attached_pic: Option<i32>,
}

#[derive(Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
    start_time: Option<String>,
    format_name: Option<String>,
}

/// Creates a Command for ffmpeg/ffprobe with a sanitized environment.
///
/// Under WSL, inheriting the full host environment in a multi-threaded process can cause
/// child processes to hang during startup (likely due to WSL interop variables or the very
/// long PATH inherited through Windows interop). Clearing the environment and passing only
/// what ffmpeg needs avoids the hang.
fn media_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    // Only pass through what ffmpeg/ffprobe actually needs: PATH for finding the binary
    // itself (when not absolute), HOME for config, and LANG/LC_* for locale. Skip WSL
    // interop and host-specific variables that can cause startup hangs.
    for key in ["PATH", "HOME", "USERPROFILE", "LANG", "LC_ALL", "LC_CTYPE", "TMPDIR", "TEMP", "TMP", "SYSTEMROOT"] {
        if let Ok(value) = std::env::var(key) {
            cmd.env(key, value);
        }
    }
    cmd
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
    // Not Command::output(): that blocks on a wedged ffprobe (observed under WSL when
    // spawned from a busy multi-threaded host) and the process outlives the player's
    // own probe deadline. Poll the child and kill it once the deadline passes; the
    // JSON output is a few kilobytes, well inside the pipe buffer while waiting.
    const PROBE_PROCESS_TIMEOUT: Duration = Duration::from_secs(8);
    let mut child = media_command(&ffprobe())
        .arg("-v")
        .arg("error")
        .arg("-show_entries")
        .arg("stream=codec_type,width,height,avg_frame_rate,duration,start_time:stream_disposition=attached_pic:format=duration,start_time,format_name")
        .arg("-of")
        .arg("json")
        .arg(src)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("start ffprobe")?;
    // Drain both pipes on threads while polling: a file with many streams can fill
    // the pipe buffer, and ffprobe would block on write and never exit to be reaped.
    let mut child_stdout = child.stdout.take().expect("piped ffprobe stdout");
    let mut child_stderr = child.stderr.take().expect("piped ffprobe stderr");
    let stdout_thread = thread::spawn(move || {
        let mut data = Vec::new();
        let _ = std::io::Read::read_to_end(&mut child_stdout, &mut data);
        data
    });
    let stderr_thread = thread::spawn(move || {
        let mut data = Vec::new();
        let _ = std::io::Read::read_to_end(&mut child_stderr, &mut data);
        data
    });
    let deadline = Instant::now() + PROBE_PROCESS_TIMEOUT;
    let status = loop {
        match child.try_wait().context("wait for ffprobe")? {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("ffprobe timed out");
            }
            None => thread::sleep(Duration::from_millis(20)),
        }
    };
    let stdout = stdout_thread.join().unwrap_or_default();
    let stderr = stderr_thread.join().unwrap_or_default();
    if !status.success() {
        bail!("ffprobe failed: {}", String::from_utf8_lossy(&stderr).trim());
    }
    let probe: ProbeOutput =
        serde_json::from_slice(&stdout).context("parse ffprobe output")?;
    let video = probe.streams.iter().find(|stream| {
        stream.codec_type.as_deref() == Some("video")
            && stream
                .disposition
                .as_ref()
                .and_then(|disposition| disposition.attached_pic)
                .unwrap_or(0)
                == 0
    });
    let audio = probe
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some("audio"));
    if video.is_none() && audio.is_none() {
        bail!("the source has no audio or video stream");
    }
    let (width, height) = match video {
        Some(video) => match (video.width, video.height) {
            (Some(width), Some(height)) if width > 0 && height > 0 => (width, height),
            _ => bail!("the video stream has no dimensions"),
        },
        None => (0, 0),
    };
    let fps = video
        .and_then(|video| video.avg_frame_rate.as_deref())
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
    .or_else(|| video.and_then(|video| seconds(video.duration.as_deref())))
    .or_else(|| audio.and_then(|audio| seconds(audio.duration.as_deref())))
    .unwrap_or(f64::NAN);
    let stream_start = video
        .into_iter()
        .chain(audio)
        .filter_map(|stream| seconds(stream.start_time.as_deref()))
        .reduce(f64::min);
    let format_name = probe
        .format
        .as_ref()
        .and_then(|format| format.format_name.as_deref())
        .unwrap_or("");
    // MPEG transport/program stream and HLS timestamps are clock offsets
    // rather than authored presentation lead-in, so normalize them to the earliest
    // stream timestamp. Do not apply that normalization to MP4/Mov: there a
    // positive start can come from an empty edit, which is authored lead-in even
    // when the container start time is the same as the first media timestamp.
    let mpeg_system_stream = format_name
        .split(',')
        .any(|name| matches!(name, "hls" | "mpeg" | "mpegts"));
    let container_start = if mpeg_system_stream {
        seconds(
            probe
                .format
                .as_ref()
                .and_then(|format| format.start_time.as_deref()),
        )
        .or(stream_start)
        .unwrap_or(0.0)
        .max(0.0)
    } else {
        0.0
    };
    let media_start = |stream: Option<&ProbeStream>| {
        stream
            .and_then(|stream| seconds(stream.start_time.as_deref()))
            .map(|start| (start - container_start).max(0.0))
            .unwrap_or(0.0)
    };
    let video_start = media_start(video);
    let audio_start = media_start(audio);
    Ok(Metadata {
        width,
        height,
        fps,
        duration,
        has_video: video.is_some(),
        has_audio: audio.is_some(),
        video_start,
        audio_start,
    })
}

impl Decoder {
    fn spawn(src: &str, start: f64, metadata: &Metadata) -> Result<Decoder> {
        let mut command = media_command(&ffmpeg());
        command.arg("-nostdin").arg("-v").arg("error");
        // Start decoding at the later of the playback position and the video stream's
        // authored start. Input seeking is what keeps the fps filter honest: decoding
        // from the container start makes it backward-fill the lead-in with duplicates
        // of the first frame, and the index-based timing below would then show every
        // frame one video_start late.
        let seek = start.max(metadata.video_start);
        if seek > 0.0 {
            command.arg("-ss").arg(format!("{seek:.3}"));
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
        thread::spawn(move || {
            loop {
                let mut data = vec![0; frame_size];
                if stdout.read_exact(&mut data).is_err() {
                    break;
                }
                if tx.send(data).is_err() {
                    break;
                }
            }
        });
        Ok(Decoder {
            child,
            rx,
            // FFmpeg can only emit the first frame once the stream reaches its
            // authored start, even when playback begins earlier in the media
            // timeline.
            start: start.max(metadata.video_start),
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
            probe_started_at: None,
            pending_error: None,
            decoder: None,
            audio: None,
            audio_pending: None,
            audio_unavailable: false,
            video,
            started: None,
            position: 0.0,
            playing: false,
            play_pending: false,
            decoders_released: false,
            rate: 1.0,
            volume: 1.0,
            muted: false,
            ready: false,
            failed: false,
            reported: 0.0,
            awaiting_frame: false,
        };
        // Probing a network URL can take seconds, while `sync_media` runs during rendering.
        // Keep metadata loading asynchronous like the platform media backends.
        let (tx, rx) = mpsc::channel();
        let source = src.to_owned();
        thread::spawn(move || {
            let _ = tx.send(probe(&source));
        });
        player.probing = Some(rx);
        player.probe_started_at = Some(Instant::now());
        Some(player)
    }

    fn restart_decoder(&mut self, start: f64) {
        self.decoder = None;
        if self.decoders_released {
            return;
        }
        let Some(metadata) = self.metadata.clone() else {
            return;
        };
        if self.video && metadata.has_video {
            if start < metadata.video_start {
                self.frame = None;
            }
            match Decoder::spawn(&self.src, start, &metadata) {
                Ok(decoder) => {
                    self.decoder = Some(decoder);
                    self.awaiting_frame = true;
                }
                Err(error) => {
                    self.pending_error = Some(format!("{error:#}"));
                }
            }
        } else {
            self.awaiting_frame = false;
        }
        if metadata.has_audio && !self.audio_unavailable {
            if self.audio.is_none() && self.audio_pending.is_none() {
                // Opening the platform default device can wait on an unresponsive audio
                // server. Do that off the UI thread; playback continues silently until the
                // device either becomes available or is ruled out.
                let (tx, rx) = mpsc::channel();
                let volume = self.volume;
                let muted = self.muted;
                thread::spawn(move || {
                    let _ = tx.send(AudioSink::new(volume, muted));
                });
                self.audio_pending = Some(rx);
            }
            if let Some(audio) = &mut self.audio {
                match audio.restart(&self.src, start, self.rate, metadata.audio_start) {
                    Ok(()) if self.playing => audio.play(),
                    Ok(()) => {}
                    Err(error) => {
                        eprintln!(
                            "[gpuijs] audio decoding unavailable for {}: {error:#}",
                            self.src
                        );
                        self.audio = None;
                        self.audio_unavailable = true;
                    }
                }
            }
        }
    }

    fn poll_audio_pending(&mut self) {
        let Some(pending) = self.audio_pending.as_ref() else {
            return;
        };
        let result = pending.try_recv();
        if matches!(result, Err(TryRecvError::Empty)) {
            return;
        }
        self.audio_pending = None;
        match result {
            Ok(Ok(mut audio)) => {
                // Device construction captured the initial volume and mute state in the
                // worker. Apply the player's current state before attaching the sink so
                // changes made while construction was pending are not lost.
                audio.set_volume(self.volume);
                audio.set_muted(self.muted);
                let start = self.raw_time().max(0.0);
                let audio_start = self
                    .metadata
                    .as_ref()
                    .map_or(0.0, |metadata| metadata.audio_start);
                match audio.restart(&self.src, start, self.rate, audio_start) {
                    Ok(()) => {
                        if self.playing {
                            audio.play();
                        }
                        self.audio = Some(audio);
                    }
                    Err(error) => {
                        eprintln!(
                            "[gpuijs] audio decoding unavailable for {}: {error:#}",
                            self.src
                        );
                        self.audio_unavailable = true;
                    }
                }
            }
            Ok(Err(error)) => {
                // A machine with no sound device can still use the visual media API.
                // Keep playback alive but do not repeatedly retry the device.
                eprintln!(
                    "[gpuijs] audio output unavailable for {}: {error:#}",
                    self.src
                );
                self.audio_unavailable = true;
            }
            Err(TryRecvError::Disconnected) => {
                self.audio_unavailable = true;
            }
            Err(TryRecvError::Empty) => {}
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
        self.decoders_released = false;
        if self.metadata.is_none() {
            self.play_pending = true;
            return;
        }
        if self.ended() {
            self.position = 0.0;
            self.restart_decoder(0.0);
        }
        let needs_restart = self.metadata.as_ref().is_some_and(|metadata| {
            (metadata.has_video && self.decoder.is_none())
                || (metadata.has_audio
                    && !self.audio_unavailable
                    && self
                        .audio
                        .as_ref()
                        .map_or(true, |audio| !audio.has_decoder()))
        });
        if needs_restart {
            self.restart_decoder(self.position);
        }
        self.started = Some((Instant::now(), self.position));
        self.playing = true;
        if let Some(audio) = &mut self.audio {
            audio.play();
        }
    }

    pub fn pause(&mut self) {
        self.play_pending = false;
        if !self.playing {
            return;
        }
        self.position = self.raw_time();
        self.started = None;
        self.playing = false;
        if let Some(audio) = &mut self.audio {
            audio.pause();
        }
    }

    /// Pauses and releases the decoder processes and output stream, for an element removed
    /// from the document: playback position survives re-insertion, but a detached element
    /// must not keep FFmpeg workers or even a silent audio callback running. Playing it
    /// again restarts decoding where it paused through the usual lazy construction path.
    pub fn pause_and_release(&mut self) {
        self.pause();
        self.decoder = None;
        // A sink still being constructed would attach afterwards and spawn a decoder for a
        // paused element. Dropping the receiver discards it when construction finishes.
        self.audio_pending = None;
        // Dropping the sink tears the stream down on a detached thread (see its Drop), so a
        // stalled audio server cannot block here either.
        self.audio = None;
        self.decoders_released = true;
    }

    /// The element is back in the document: decoders may run again, so a paused seek decodes
    /// its frame and play() restarts playback. A frame still pending from before the removal
    /// is decoded now; otherwise a paused element keeps its frame and position until then.
    pub fn reattach(&mut self) {
        self.decoders_released = false;
        if self.awaiting_frame && self.decoder.is_none() {
            self.restart_decoder(self.position);
        }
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
        self.volume = volume.clamp(0.0, 1.0);
        if let Some(audio) = &mut self.audio {
            audio.set_volume(self.volume);
        }
    }

    pub fn set_rate(&mut self, rate: f64) {
        if !rate.is_finite() || rate <= 0.0 {
            return;
        }
        self.reset_clock();
        self.rate = rate.clamp(0.1, 16.0);
        // FFmpeg performs tempo conversion when decoding audio. Restart at the
        // current position so the audio rate matches the media clock exactly.
        if self.audio.as_ref().is_some_and(|audio| audio.has_decoder()) {
            self.restart_decoder(self.position);
        }
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        if let Some(audio) = &mut self.audio {
            audio.set_muted(muted);
        }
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
        self.metadata.as_ref().and_then(|metadata| {
            metadata
                .has_video
                .then_some((metadata.width as f32, metadata.height as f32))
        })
    }

    fn ended(&self) -> bool {
        let duration = self.duration();
        duration.is_finite() && self.raw_time() >= duration - 0.05
    }

    fn playback_finished(&self, decoder_eof: bool, audio_eof: bool) -> bool {
        let Some(metadata) = &self.metadata else {
            return self.ended();
        };
        let duration = self.duration();
        if duration.is_finite() {
            if !self.ended() {
                return false;
            }
            if metadata.has_audio && !self.audio_unavailable {
                if let Some(audio) = &self.audio {
                    // PCM is decoded ahead of the output device. Do not end while the part
                    // already inside the duration is still waiting in that queue.
                    return audio_eof
                        || audio.output_unresponsive()
                        || audio
                            .media_time()
                            .is_some_and(|time| time >= duration - 0.05);
                }
            }
            return true;
        }
        let video_done = !(self.video && metadata.has_video) || decoder_eof;
        let audio_done = !(metadata.has_audio && !self.audio_unavailable)
            || self.audio.as_ref().is_some_and(|audio| {
                unknown_duration_audio_done(
                    audio_eof,
                    audio.decoder_eof(),
                    audio.output_unresponsive(),
                )
            });
        video_done && audio_done
    }

    fn copy_frames(&mut self) {
        let Some(metadata) = self.metadata.clone() else {
            return;
        };
        let now = self.raw_time();
        let Some(decoder) = &mut self.decoder else {
            return;
        };
        if now < decoder.start {
            // A positive MP4/Mov start is authored lead-in. Leave the first
            // frame queued until the media clock reaches it so video does not
            // run ahead of a soundtrack sharing the same delay.
            self.awaiting_frame = false;
            return;
        }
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
        self.poll_audio_pending();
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
                        self.probe_started_at = None;
                        let supported = if self.video {
                            metadata.has_video
                        } else {
                            metadata.has_audio
                        };
                        if !supported {
                            self.failed = true;
                            events.push(json!({ "event": "error" }));
                            return false;
                        }
                        self.metadata = Some(metadata);
                        self.restart_decoder(self.position);
                        if self.play_pending {
                            self.play_pending = false;
                            self.playing = true;
                            self.started = Some((Instant::now(), self.position));
                            if let Some(audio) = &mut self.audio {
                                audio.play();
                            }
                        }
                    }
                    Ok(Err(error)) => {
                        self.probing = None;
                        self.probe_started_at = None;
                        self.failed = true;
                        eprintln!("[gpuijs] media probe failed for {}: {error:#}", self.src);
                        events.push(json!({ "event": "error" }));
                        return false;
                    }
                    Err(TryRecvError::Empty) => {
                        // A wedged ffprobe (observed under WSL when spawned from a busy
                        // multi-threaded host) must not hang the player forever. Only apply
                        // the deadline when no result is waiting; a probe that completed
                        // past the deadline still has a valid result to use.
                        const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
                        if self.probe_started_at.is_some_and(|start| start.elapsed() > PROBE_TIMEOUT) {
                            self.probing = None;
                            self.probe_started_at = None;
                            self.failed = true;
                            eprintln!("[gpuijs] media probe timed out for {}", self.src);
                            events.push(json!({ "event": "error" }));
                            return false;
                        }
                        return true;
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.probing = None;
                        self.probe_started_at = None;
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
        let audio_eof = self.audio.as_ref().map_or(false, AudioSink::eof);
        if decoder_eof && self.awaiting_frame {
            self.failed = true;
            events.push(json!({ "event": "error" }));
            return false;
        }
        if self.playing {
            let stream_ended = self.playback_finished(decoder_eof, audio_eof);
            if stream_ended {
                if self.looping {
                    self.position = 0.0;
                    self.restart_decoder(0.0);
                    self.started = Some((Instant::now(), 0.0));
                } else {
                    self.playing = false;
                    self.started = None;
                    self.position = now;
                    if let Some(audio) = &mut self.audio {
                        audio.pause();
                    }
                    events.push(json!({ "event": "ended", "currentTime": now }));
                    return false;
                }
            } else if (now - self.reported).abs() >= TIME_UPDATES {
                self.reported = now;
                events.push(json!({ "event": "timeupdate", "currentTime": now }));
            }
            return true;
        }
        // A detached element whose decoders were released has no frame coming; reporting
        // busy would redraw the window forever for a removal that can no longer deliver one.
        self.awaiting_frame && !self.decoders_released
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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    static TEST_FILE: AtomicUsize = AtomicUsize::new(0);
    static AUDIO_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn audio_test_guard() -> std::sync::MutexGuard<'static, ()> {
        AUDIO_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn test_path(extension: &str) -> std::path::PathBuf {
        let index = TEST_FILE.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!(
            "gpuijs-media-{}-{index}.{extension}",
            std::process::id()
        ))
    }

    fn ffmpeg_available() -> bool {
        Command::new(ffmpeg()).arg("-version").output().is_ok()
            && Command::new(ffprobe()).arg("-version").output().is_ok()
    }

    fn remove_test_file(path: &std::path::Path) {
        // Decoder processes are killed synchronously, but Windows can release a
        // media file handle slightly after the child process reports exit.
        for attempt in 0..50 {
            match std::fs::remove_file(path) {
                Ok(()) => return,
                Err(error) if attempt == 49 => panic!("remove {}: {error}", path.display()),
                Err(_) => thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    fn test_video() -> Option<std::path::PathBuf> {
        if !ffmpeg_available() {
            eprintln!("skipping FFmpeg media test: ffmpeg/ffprobe are unavailable");
            return None;
        }
        let path = test_path("mp4");
        let status = Command::new(ffmpeg())
            .arg("-nostdin")
            .arg("-v")
            .arg("error")
            .arg("-y")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("testsrc=size=64x48:rate=10:duration=1")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("sine=frequency=440:sample_rate=8000:duration=1")
            .arg("-shortest")
            .arg("-pix_fmt")
            .arg("yuv420p")
            .arg("-c:a")
            .arg("aac")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        Some(path)
    }

    fn test_audio_duration(duration: f64) -> Option<std::path::PathBuf> {
        if !ffmpeg_available() {
            eprintln!("skipping FFmpeg audio test: ffmpeg/ffprobe are unavailable");
            return None;
        }
        let path = test_path("wav");
        let status = Command::new(ffmpeg())
            .arg("-nostdin")
            .arg("-v")
            .arg("error")
            .arg("-y")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg(format!("sine=frequency=440:sample_rate=8000:duration={duration}"))
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        Some(path)
    }

    fn test_audio() -> Option<std::path::PathBuf> {
        test_audio_duration(1.0)
    }

    fn test_shorter_video_longer_audio() -> Option<std::path::PathBuf> {
        if !ffmpeg_available() {
            eprintln!("skipping FFmpeg stream-end test: ffmpeg/ffprobe are unavailable");
            return None;
        }
        let path = test_path("mp4");
        let status = Command::new(ffmpeg())
            .arg("-nostdin")
            .arg("-v")
            .arg("error")
            .arg("-y")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("testsrc=size=64x48:rate=10:duration=0.4")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("sine=frequency=440:sample_rate=8000:duration=1.2")
            .arg("-pix_fmt")
            .arg("yuv420p")
            .arg("-c:a")
            .arg("aac")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        Some(path)
    }

    fn test_cover_audio() -> Option<(std::path::PathBuf, std::path::PathBuf)> {
        if !ffmpeg_available() {
            eprintln!("skipping FFmpeg cover-art test: ffmpeg/ffprobe are unavailable");
            return None;
        }
        let image = test_path("jpg");
        let image_status = Command::new(ffmpeg())
            .arg("-nostdin")
            .arg("-v")
            .arg("error")
            .arg("-y")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("color=red:size=16x16")
            .arg("-frames:v")
            .arg("1")
            .arg(&image)
            .status()
            .unwrap();
        assert!(image_status.success());
        let path = test_path("mp3");
        let status = Command::new(ffmpeg())
            .arg("-nostdin")
            .arg("-v")
            .arg("error")
            .arg("-y")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("sine=frequency=440:sample_rate=8000:duration=1")
            .arg("-i")
            .arg(&image)
            .arg("-map")
            .arg("0:a")
            .arg("-map")
            .arg("1:v")
            .arg("-c:a")
            .arg("libmp3lame")
            .arg("-c:v")
            .arg("copy")
            .arg("-disposition:v:0")
            .arg("attached_pic")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        Some((path, image))
    }

    fn test_delayed_video_mp4() -> Option<std::path::PathBuf> {
        if !ffmpeg_available() {
            eprintln!("skipping FFmpeg delayed-video test: ffmpeg/ffprobe are unavailable");
            return None;
        }
        let path = test_path("mp4");
        // The issue #100 fixture shape: audio from zero, video track starting at 1.5 s.
        let status = Command::new(ffmpeg())
            .arg("-nostdin")
            .arg("-v")
            .arg("error")
            .arg("-y")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("sine=frequency=720:sample_rate=48000:duration=2.6")
            .arg("-itsoffset")
            .arg("1.5")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("testsrc=size=64x48:rate=24:duration=1.1")
            .arg("-pix_fmt")
            .arg("yuv420p")
            .arg("-c:a")
            .arg("aac")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        Some(path)
    }

    #[test]
    fn delayed_video_decoding_skips_the_lead_in() {
        let Some(path) = test_delayed_video_mp4() else {
            return;
        };
        let metadata = probe(path.to_str().unwrap()).expect("probe delayed video");
        assert!(
            (metadata.video_start - 1.5).abs() < 0.2,
            "video start should be near 1.5 s, got {}",
            metadata.video_start
        );
        // Decoding from zero must yield exactly the stream's frames. The fps filter
        // backward-fills the lead-in when decoding from the container start, which
        // used to double the offset in the index-based timing.
        let decoder = Decoder::spawn(path.to_str().unwrap(), 0.0, &metadata).expect("spawn decoder");
        let mut frames = 0_u32;
        while frames < 200 {
            match decoder.rx.recv_timeout(Duration::from_secs(5)) {
                Ok(_) => frames += 1,
                Err(_) => break,
            }
        }
        // 1.1 s at 24 fps is 26 frames (26 or 27 with rounding); the backward-filled
        // version would be around 62 (1.5 s of duplicates plus the stream).
        assert!(
            (24..=30).contains(&frames),
            "expected only the stream's frames, got {frames}"
        );
        remove_test_file(&path);
    }

    fn test_delayed_audio_video() -> Option<std::path::PathBuf> {
        if !ffmpeg_available() {
            eprintln!("skipping FFmpeg delayed-audio test: ffmpeg/ffprobe are unavailable");
            return None;
        }
        let path = test_path("mp4");
        let status = Command::new(ffmpeg())
            .arg("-nostdin")
            .arg("-v")
            .arg("error")
            .arg("-y")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("testsrc=size=64x48:rate=10:duration=2")
            .arg("-itsoffset")
            .arg("0.7")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("sine=frequency=440:sample_rate=8000:duration=1.2")
            .arg("-pix_fmt")
            .arg("yuv420p")
            .arg("-c:a")
            .arg("aac")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        Some(path)
    }

    fn test_positive_timestamp_transport_stream() -> Option<std::path::PathBuf> {
        if !ffmpeg_available() {
            eprintln!("skipping FFmpeg MPEG-TS timestamp test: ffmpeg/ffprobe are unavailable");
            return None;
        }
        let path = test_path("ts");
        let status = Command::new(ffmpeg())
            .arg("-nostdin")
            .arg("-v")
            .arg("error")
            .arg("-y")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("testsrc=size=64x48:rate=10:duration=1")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("sine=frequency=440:sample_rate=8000:duration=1")
            .arg("-pix_fmt")
            .arg("yuv420p")
            .arg("-c:a")
            .arg("aac")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        Some(path)
    }

    fn test_positive_timestamp_program_stream() -> Option<std::path::PathBuf> {
        if !ffmpeg_available() {
            eprintln!("skipping FFmpeg MPEG program-stream test: ffmpeg/ffprobe are unavailable");
            return None;
        }
        let path = test_path("mpg");
        let status = Command::new(ffmpeg())
            .arg("-nostdin")
            .arg("-v")
            .arg("error")
            .arg("-y")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("testsrc=size=64x48:rate=25:duration=1")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("sine=frequency=440:sample_rate=8000:duration=1")
            .arg("-pix_fmt")
            .arg("yuv420p")
            .arg("-c:a")
            .arg("mp2")
            .arg("-f")
            .arg("mpeg")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        Some(path)
    }

    fn test_shared_delay_mp4() -> Option<std::path::PathBuf> {
        if !ffmpeg_available() {
            eprintln!("skipping FFmpeg shared-delay test: ffmpeg/ffprobe are unavailable");
            return None;
        }
        let path = test_path("mp4");
        let status = Command::new(ffmpeg())
            .arg("-nostdin")
            .arg("-v")
            .arg("error")
            .arg("-y")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("testsrc=size=64x48:rate=10:duration=2")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("sine=frequency=440:sample_rate=8000:duration=1.2")
            .arg("-pix_fmt")
            .arg("yuv420p")
            .arg("-c:a")
            .arg("aac")
            .arg("-output_ts_offset")
            .arg("0.7")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        Some(path)
    }

    fn test_delayed_video_only_mp4() -> Option<std::path::PathBuf> {
        if !ffmpeg_available() {
            eprintln!("skipping FFmpeg delayed-video test: ffmpeg/ffprobe are unavailable");
            return None;
        }
        let path = test_path("mp4");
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
            .arg("-output_ts_offset")
            .arg("0.7")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        Some(path)
    }

    fn test_hls_stream() -> Option<std::path::PathBuf> {
        if !ffmpeg_available() {
            eprintln!("skipping FFmpeg HLS timestamp test: ffmpeg/ffprobe are unavailable");
            return None;
        }
        let index = TEST_FILE.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("gpuijs-media-hls-{}-{index}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let segment = dir.join("seg0.ts");
        let status = Command::new(ffmpeg())
            .arg("-nostdin")
            .arg("-v")
            .arg("error")
            .arg("-y")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("testsrc=size=64x48:rate=25:duration=1")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("sine=frequency=440:sample_rate=8000:duration=1")
            .arg("-pix_fmt")
            .arg("yuv420p")
            .arg("-c:a")
            .arg("aac")
            .arg("-f")
            .arg("mpegts")
            .arg(&segment)
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::write(
            dir.join("index.m3u8"),
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:1\n#EXTINF:1.0,\nseg0.ts\n#EXT-X-ENDLIST\n",
        )
        .unwrap();
        Some(dir)
    }

    fn test_delayed_audio_only_mp4() -> Option<std::path::PathBuf> {
        if !ffmpeg_available() {
            eprintln!("skipping FFmpeg MP4 empty-edit test: ffmpeg/ffprobe are unavailable");
            return None;
        }
        let path = test_path("mp4");
        let status = Command::new(ffmpeg())
            .arg("-nostdin")
            .arg("-v")
            .arg("error")
            .arg("-y")
            .arg("-itsoffset")
            .arg("0.7")
            .arg("-f")
            .arg("lavfi")
            .arg("-i")
            .arg("sine=frequency=440:sample_rate=8000:duration=1.2")
            .arg("-c:a")
            .arg("aac")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        Some(path)
    }

    #[test]
    fn ffmpeg_player_loads_metadata_and_a_frame() {
        let _audio_guard = audio_test_guard();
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
        assert!(player.metadata.as_ref().is_some_and(|m| m.has_audio));
        let frame = player.frame.as_ref().expect("decoded first frame");
        assert_eq!((frame.width(), frame.height()), (64, 48));
        player.play();
        assert!(player.playing());
        player.pause();
        assert!(!player.playing());
        player.seek(0.2);
        assert!((player.current_time() - 0.2).abs() < 0.05);
        drop(player);
        remove_test_file(&path);
    }

    #[test]
    fn ffmpeg_audio_player_loads_metadata_without_video() {
        let _audio_guard = audio_test_guard();
        let Some(path) = test_audio() else { return };
        let mut player = Player::open(path.to_str().unwrap(), false).unwrap();
        let mut events = Vec::new();
        for _ in 0..100 {
            player.poll(&mut events);
            if player.ready || player.failed {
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
        assert!(!player.failed);
        assert_eq!(player.natural_size(), None);
        assert!(player.duration() > 0.5, "duration {}", player.duration());
        player.play();
        assert!(player.playing());
        player.pause();
        assert!(!player.playing());
        player.seek(0.2);
        assert!((player.current_time() - 0.2).abs() < 0.05);
        drop(player);
        remove_test_file(&path);
    }

    #[test]
    fn ffmpeg_audio_player_reports_end() {
        let _audio_guard = audio_test_guard();
        let Some(path) = test_audio_duration(0.15) else { return };
        let mut player = Player::open(path.to_str().unwrap(), false).unwrap();
        let mut events = Vec::new();
        for _ in 0..100 {
            player.poll(&mut events);
            if player.ready || player.failed {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(player.ready, "{events:?}");
        // Detached media is committed before `play()`, so the host may already have an
        // output sink by then. Wait for that state: ending must follow real output progress,
        // not only the wall-clock fallback used while construction is still pending.
        for _ in 0..200 {
            player.poll(&mut events);
            if player.audio.is_some() || player.audio_unavailable {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(player.audio.is_some() || player.audio_unavailable);
        player.play();
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(3200)
            && !events.iter().any(|event| event["event"] == "ended")
        {
            player.poll(&mut events);
            thread::sleep(Duration::from_millis(15));
        }
        assert!(
            events.iter().any(|event| event["event"] == "ended"),
            "audio-only playback never ended: {events:?}"
        );
        drop(player);
        remove_test_file(&path);
    }

    #[test]
    #[test]
    fn detached_paused_video_does_not_stay_busy() {
        let _audio_guard = audio_test_guard();
        let Some(path) = test_video() else { return };
        let mut player = Player::open(path.to_str().unwrap(), true).unwrap();
        let mut events = Vec::new();
        for _ in 0..100 {
            player.poll(&mut events);
            if player.ready || player.failed {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(player.ready, "{events:?}");
        // A paused video before its first frame is busy: that frame is still coming.
        assert!(player.awaiting_frame);
        assert!(player.poll(&mut events), "attached player waits for its frame");
        // Removal releases the decoder, so the frame can never arrive: reporting busy
        // would redraw the window forever.
        player.pause_and_release();
        assert!(player.awaiting_frame, "the pending frame is still owed");
        assert!(!player.poll(&mut events), "detached player must not stay busy");
        // Re-insertion decodes the owed frame again.
        player.reattach();
        assert!(player.decoder.is_some(), "reattach restarts the pending frame's decoder");
        assert!(player.poll(&mut events), "reattached player is busy until the frame");
        remove_test_file(&path);
    }

    fn pause_and_release_drops_decoders_and_keeps_position() {
        let _audio_guard = audio_test_guard();
        let Some(path) = test_audio_duration(2.0) else { return };
        let mut player = Player::open(path.to_str().unwrap(), false).unwrap();
        let mut events = Vec::new();
        for _ in 0..100 {
            player.poll(&mut events);
            if player.ready || player.failed {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(player.ready, "{events:?}");
        for _ in 0..200 {
            player.poll(&mut events);
            if player.audio.is_some() || player.audio_unavailable {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        player.play();
        assert!(player.playing());
        // Let playback advance and decoding spin up.
        for _ in 0..40 {
            player.poll(&mut events);
            thread::sleep(Duration::from_millis(10));
        }
        player.pause_and_release();
        assert!(!player.playing(), "detach-paused player must not be playing");
        assert!(player.decoder.is_none(), "video decoder released");
        assert!(player.audio_pending.is_none(), "pending sink construction discarded");
        assert!(player.audio.is_none(), "audio output stream released");
        // Metadata-triggered or seek-triggered restarts must not spawn decoders either.
        player.seek(0.5);
        for _ in 0..20 {
            player.poll(&mut events);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(player.decoder.is_none(), "a seek while detached spawns no decoder");
        assert!(player.audio.is_none(), "a seek while detached spawns no audio sink");
        // Re-attachment allows decoders again: a paused seek then decodes its frame.
        player.reattach();
        player.seek(0.5);
        // Replaying restarts decoding at the paused position rather than from zero.
        let position = player.position;
        player.play();
        assert!(player.playing());
        for _ in 0..300 {
            player.poll(&mut events);
            if player.audio.as_ref().is_some_and(|audio| audio.has_decoder()) || player.audio_unavailable {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        if !player.audio_unavailable {
            assert!(
                player.audio.as_ref().is_some_and(|audio| audio.has_decoder()),
                "replaying restarts the audio decoder"
            );
        }
        assert!(player.position >= position, "position is not rewinded by re-play");
        drop(player);
        remove_test_file(&path);
    }

    #[test]
    fn ffmpeg_audio_ignores_embedded_cover_art() {
        let _audio_guard = audio_test_guard();
        let Some((path, image)) = test_cover_audio() else {
            return;
        };
        let mut player = Player::open(path.to_str().unwrap(), false).unwrap();
        let mut events = Vec::new();
        for _ in 0..100 {
            player.poll(&mut events);
            if player.ready || player.failed {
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
        assert!(!player.failed, "{events:?}");
        let metadata = player.metadata.as_ref().expect("cover-audio metadata");
        assert!(metadata.has_audio);
        assert!(
            !metadata.has_video,
            "embedded cover art is not a video track"
        );
        assert!(
            player.decoder.is_none(),
            "an audio element must not decode cover art"
        );
        drop(player);
        remove_test_file(&path);
        remove_test_file(&image);
    }

    #[test]
    fn ffmpeg_video_picture_eof_does_not_end_longer_audio() {
        let _audio_guard = audio_test_guard();
        let Some(path) = test_shorter_video_longer_audio() else {
            return;
        };
        let mut player = Player::open(path.to_str().unwrap(), true).unwrap();
        let mut events = Vec::new();
        for _ in 0..100 {
            player.poll(&mut events);
            if player.ready || player.failed {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(player.ready, "{events:?}");
        player.play();
        let started = Instant::now();
        let mut ended = None;
        while started.elapsed() < Duration::from_millis(2200) {
            player.poll(&mut events);
            if events.iter().any(|event| event["event"] == "ended") {
                ended = Some(started.elapsed());
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        let ended = ended.unwrap_or_else(|| panic!("playback never ended: {events:?}"));
        assert!(ended >= Duration::from_millis(700), "ended after {ended:?}");
        drop(player);
        remove_test_file(&path);
    }

    #[test]
    fn ffmpeg_probe_preserves_delayed_audio_start() {
        let Some(path) = test_delayed_audio_video() else {
            return;
        };
        let metadata = probe(path.to_str().unwrap()).unwrap();
        assert!(metadata.has_audio);
        assert!(
            metadata.audio_start > 0.45 && metadata.audio_start < 0.9,
            "audio_start {}",
            metadata.audio_start
        );
        remove_test_file(&path);
    }

    #[test]
    fn ffmpeg_probe_preserves_mp4_empty_edit_audio_lead_in() {
        let Some(path) = test_delayed_audio_only_mp4() else {
            return;
        };
        let metadata = probe(path.to_str().unwrap()).unwrap();
        assert!(metadata.has_audio);
        assert!(
            metadata.audio_start > 0.45 && metadata.audio_start < 0.9,
            "MP4 empty-edit lead-in was erased: {}",
            metadata.audio_start
        );
        remove_test_file(&path);
    }

    #[test]
    fn ffmpeg_probe_does_not_treat_container_offset_as_audio_lead_in() {
        let Some(path) = test_positive_timestamp_transport_stream() else {
            return;
        };
        let metadata = probe(path.to_str().unwrap()).unwrap();
        assert!(metadata.has_audio);
        assert!(
            metadata.audio_start < 0.1,
            "container offset became audio lead-in: {}",
            metadata.audio_start
        );
        assert!(
            metadata.video_start < 0.25,
            "container offset became video lead-in: {}",
            metadata.video_start
        );
        remove_test_file(&path);
    }

    #[test]
    fn ffmpeg_probe_does_not_treat_program_stream_clock_as_lead_in() {
        let Some(path) = test_positive_timestamp_program_stream() else {
            return;
        };
        let metadata = probe(path.to_str().unwrap()).unwrap();
        assert!(metadata.has_audio);
        assert!(
            metadata.audio_start < 0.1,
            "program-stream clock became audio lead-in: {}",
            metadata.audio_start
        );
        assert!(
            metadata.video_start < 0.1,
            "program-stream clock became video lead-in: {}",
            metadata.video_start
        );
        remove_test_file(&path);
    }

    #[test]
    fn ffmpeg_probe_does_not_treat_hls_clock_as_lead_in() {
        let Some(dir) = test_hls_stream() else {
            return;
        };
        let playlist = dir.join("index.m3u8");
        let metadata = probe(playlist.to_str().unwrap()).unwrap();
        assert!(metadata.has_audio && metadata.has_video);
        assert!(
            metadata.audio_start < 0.1,
            "HLS clock became audio lead-in: {}",
            metadata.audio_start
        );
        assert!(
            metadata.video_start < 0.25,
            "HLS clock became video lead-in: {}",
            metadata.video_start
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ffmpeg_probe_preserves_shared_mp4_video_lead_in() {
        let Some(path) = test_shared_delay_mp4() else {
            return;
        };
        let metadata = probe(path.to_str().unwrap()).unwrap();
        assert!(metadata.has_audio && metadata.has_video);
        assert!(
            metadata.audio_start > 0.4,
            "shared MP4 delay was erased from audio: {}",
            metadata.audio_start
        );
        assert!(
            metadata.video_start > 0.55,
            "shared MP4 delay was erased from video: {}",
            metadata.video_start
        );
        remove_test_file(&path);
    }

    #[test]
    fn delayed_mp4_video_waits_for_its_authored_start() {
        let _audio_guard = audio_test_guard();
        let Some(path) = test_delayed_video_only_mp4() else {
            return;
        };
        let mut player = Player::open(path.to_str().unwrap(), true).unwrap();
        let mut events = Vec::new();
        for _ in 0..100 {
            player.poll(&mut events);
            if player.ready || player.failed {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(player.ready, "{events:?}");
        assert!(
            player
                .metadata
                .as_ref()
                .is_some_and(|metadata| metadata.video_start > 0.5),
            "missing delayed-video metadata"
        );
        for _ in 0..5 {
            player.poll(&mut events);
        }
        assert!(
            player.frame.is_none(),
            "video appeared before its authored start"
        );
        player.position = 0.75;
        for _ in 0..100 {
            player.poll(&mut events);
            if player.frame.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            player.frame.is_some(),
            "video did not appear after its authored start"
        );
        player.seek(0.0);
        assert!(
            player.frame.is_none(),
            "seeking back into the authored lead-in kept a stale frame"
        );
        drop(player);
        remove_test_file(&path);
    }

    fn audio_state_for_test() -> AudioState {
        AudioState {
            samples: VecDeque::new(),
            volume: 1.0,
            muted: false,
            playing: false,
            eof: false,
            silence_frames: 0,
            media_start: 0.0,
            rate: 1.0,
            consumed_samples: 0,
            decoded_samples: 0,
            shutdown: false,
            output_failed: false,
            play_requested_at: None,
            last_output_at: None,
            epoch: 0,
        }
    }

    #[test]
    fn unknown_duration_audio_waits_for_source_eof_before_output_timeout() {
        assert!(!unknown_duration_audio_done(false, false, false));
        assert!(!unknown_duration_audio_done(false, false, true));
        assert!(!unknown_duration_audio_done(false, true, false));
        assert!(unknown_duration_audio_done(false, true, true));
        assert!(unknown_duration_audio_done(true, false, false));
        assert!(unknown_duration_audio_done(true, false, true));
    }

    #[test]
    fn unresponsive_audio_output_is_not_waited_on_forever() {
        let now = Instant::now();
        let mut state = audio_state_for_test();
        assert!(!audio_output_unresponsive(&state, now));

        state.play_requested_at = Some(now - Duration::from_millis(500));
        assert!(!audio_output_unresponsive(&state, now));

        state.play_requested_at = Some(now - Duration::from_secs(3));
        assert!(audio_output_unresponsive(&state, now));

        state.last_output_at = Some(now);
        assert!(!audio_output_unresponsive(&state, now));

        state.last_output_at = Some(now - Duration::from_secs(3));
        assert!(audio_output_unresponsive(&state, now));

        state.last_output_at = Some(now);
        state.output_failed = true;
        assert!(audio_output_unresponsive(&state, now));
    }

    #[test]
    fn delayed_audio_silence_covers_only_the_remaining_lead_in() {
        assert_eq!(audio_silence_frames(0.0, 1.0, 0.7, 48_000), 33_600);
        assert_eq!(audio_silence_frames(0.2, 1.0, 0.7, 48_000), 24_000);
        assert_eq!(audio_silence_frames(0.2, 2.0, 0.7, 48_000), 12_000);
        assert_eq!(audio_silence_frames(0.8, 1.0, 0.7, 48_000), 0);
    }

    #[test]
    fn ffmpeg_audio_reaches_the_output_callback() {
        let _audio_guard = audio_test_guard();
        let Some(path) = test_audio() else { return };
        let Ok(mut sink) = AudioSink::new(1.0, false) else {
            eprintln!("skipping audio output test: no default output device");
            remove_test_file(&path);
            return;
        };
        sink.restart(path.to_str().unwrap(), 0.0, 1.0, 0.0).unwrap();
        sink.play();
        let initial = sink.state.lock().unwrap().decoded_samples;
        let mut consumed = initial;
        for _ in 0..150 {
            thread::sleep(Duration::from_millis(10));
            consumed = sink.state.lock().unwrap().decoded_samples;
            if consumed > initial {
                break;
            }
        }
        assert!(
            consumed > initial,
            "audio output callback did not consume decoded PCM"
        );
        drop(sink);
        remove_test_file(&path);
    }

    #[test]
    fn atempo_filter_covers_media_rates() {
        assert_eq!(atempo_filter(1.0), "atempo=1.000000000");
        assert_eq!(atempo_filter(0.25), "atempo=0.5,atempo=0.500000000");
        assert_eq!(atempo_filter(2.0), "atempo=2.000000000");
    }

    #[test]
    fn clock_reads_minutes_and_seconds() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(75.9), "1:15");
        assert_eq!(clock(f64::NAN), "0:00");
    }
}
