//! Smoke test for the cross-platform audio output path used by the media backend.
//!
//! Plays a quiet 440 Hz sine wave for a fraction of a second and prints how many
//! output callbacks ran. A nonzero callback count proves the host accepted and
//! serviced the stream even in environments where audible verification is not
//! possible.

#[cfg(not(target_os = "macos"))]
mod imp {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{FromSample, OutputCallbackInfo, SampleFormat, SizedSample};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    pub fn run() {
        let device = cpal::default_host()
            .default_output_device()
            .expect("no default output device");
        let supported = device
            .default_output_config()
            .expect("no default output config");
        println!(
            "device={} config={supported:?}",
            device.id().map(|id| id.to_string()).unwrap_or_default()
        );
        let callbacks = Arc::new(AtomicU64::new(0));
        let config = supported.config();
        match supported.sample_format() {
            SampleFormat::I8 => play::<i8>(&device, config, callbacks.clone()),
            SampleFormat::I16 => play::<i16>(&device, config, callbacks.clone()),
            SampleFormat::I24 => play::<cpal::I24>(&device, config, callbacks.clone()),
            SampleFormat::I32 => play::<i32>(&device, config, callbacks.clone()),
            SampleFormat::I64 => play::<i64>(&device, config, callbacks.clone()),
            SampleFormat::U8 => play::<u8>(&device, config, callbacks.clone()),
            SampleFormat::U16 => play::<u16>(&device, config, callbacks.clone()),
            SampleFormat::U24 => play::<cpal::U24>(&device, config, callbacks.clone()),
            SampleFormat::U32 => play::<u32>(&device, config, callbacks.clone()),
            SampleFormat::U64 => play::<u64>(&device, config, callbacks.clone()),
            SampleFormat::F32 => play::<f32>(&device, config, callbacks.clone()),
            SampleFormat::F64 => play::<f64>(&device, config, callbacks.clone()),
            other => panic!("unsupported sample format {other}"),
        }
        let callbacks = callbacks.load(Ordering::SeqCst);
        println!("callbacks={callbacks}");
        assert!(callbacks > 0, "audio output callbacks did not run");
    }

    fn play<T>(device: &cpal::Device, config: cpal::StreamConfig, callbacks: Arc<AtomicU64>)
    where
        T: SizedSample + FromSample<f32>,
    {
        let sample_rate = config.sample_rate as f32;
        let channels = config.channels as usize;
        let mut clock = 0f32;
        let stream = device
            .build_output_stream(
                config,
                move |data: &mut [T], _: &OutputCallbackInfo| {
                    callbacks.fetch_add(1, Ordering::SeqCst);
                    for frame in data.chunks_mut(channels) {
                        let value =
                            (clock * 440.0 * 2.0 * std::f32::consts::PI / sample_rate).sin() * 0.1;
                        clock = (clock + 1.0) % sample_rate;
                        let sample = T::from_sample(value);
                        for out in frame.iter_mut() {
                            *out = sample;
                        }
                    }
                },
                |error| eprintln!("audio stream error: {error}"),
                None,
            )
            .expect("failed to build audio output stream");
        stream.play().expect("failed to start audio output stream");
        std::thread::sleep(Duration::from_millis(600));
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    imp::run();
}

#[cfg(target_os = "macos")]
fn main() {
    eprintln!("audio-probe exercises the non-macOS FFmpeg media backend");
}
