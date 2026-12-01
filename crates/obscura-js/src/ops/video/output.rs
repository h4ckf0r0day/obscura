use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use obscura_render::video::{AudioFrame, AUDIO_SAMPLE_RATE};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const MAX_QUEUED_SAMPLES: usize = AUDIO_SAMPLE_RATE * 4;

#[derive(Default)]
struct Playback {
    queue: VecDeque<AudioFrame>,
    samples: usize,
    anchor: Option<(f64, Instant)>,
    gain: f32,
}

pub(super) struct AudioOutput {
    playback: Arc<Mutex<Playback>>,
    stream: Mutex<Option<Stream>>,
}

impl AudioOutput {
    pub fn requested() -> Option<Arc<Self>> {
        (std::env::var("OBSCURA_AUDIO_OUTPUT").as_deref() == Ok("1")).then(|| Arc::new(Self {
            playback: Arc::new(Mutex::new(Playback::default())),
            stream: Mutex::new(None),
        }))
    }

    pub fn open(&self) -> Result<(), String> {
        let device = cpal::default_host().default_output_device()
            .ok_or("No audio output device")?;
        let supported = device.default_output_config().map_err(|error| error.to_string())?;
        let config = supported.config();
        let playback = self.playback.clone();
        let stream = match supported.sample_format() {
            SampleFormat::F32 => output::<f32>(&device, config, playback),
            SampleFormat::F64 => output::<f64>(&device, config, playback),
            SampleFormat::I16 => output::<i16>(&device, config, playback),
            SampleFormat::I32 => output::<i32>(&device, config, playback),
            SampleFormat::U16 => output::<u16>(&device, config, playback),
            format => return Err(format!("Unsupported audio device sample format {format}")),
        }.map_err(|error| error.to_string())?;
        stream.play().map_err(|error| error.to_string())?;
        *self.stream.lock().unwrap() = Some(stream);
        Ok(())
    }

    pub fn push(&self, frame: AudioFrame) {
        let mut playback = self.playback.lock().unwrap();
        if playback.samples + frame.samples.len() <= MAX_QUEUED_SAMPLES {
            playback.samples += frame.samples.len();
            playback.queue.push_back(frame);
        }
    }

    pub fn control(&self, playing: bool, time: f64, gain: f32) {
        let mut playback = self.playback.lock().unwrap();
        match (playing, playback.anchor) {
            (true, None) => playback.anchor = Some((time, Instant::now())),
            (false, _) => playback.anchor = None,
            _ => {}
        }
        playback.gain = gain;
    }
}

fn output<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: StreamConfig,
    playback: Arc<Mutex<Playback>>,
) -> Result<Stream, cpal::Error> {
    let rate = f64::from(config.sample_rate);
    let channels = usize::from(config.channels);
    device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            let Ok(mut playback) = playback.try_lock() else {
                data.fill(T::from_sample(0.0));
                return;
            };
            let start = playback.anchor.map(|(time, anchor)| time + anchor.elapsed().as_secs_f64());
            for (index, output) in data.chunks_mut(channels).enumerate() {
                let stereo = start.map_or([0.0; 2], |start| playback.sample(start + index as f64 / rate));
                for (channel, sample) in output.iter_mut().enumerate() {
                    let value = match (channels, channel) {
                        (1, _) => (stereo[0] + stereo[1]) * 0.5,
                        (_, 0 | 1) => stereo[channel],
                        _ => 0.0,
                    };
                    *sample = T::from_sample(value);
                }
            }
        },
        |error| tracing::warn!(%error, "audio output stream failed"),
        None,
    )
}

impl Playback {
    fn sample(&mut self, time: f64) -> [f32; 2] {
        while let Some(frame) = self.queue.front() {
            let position = (time - frame.time) * f64::from(frame.sample_rate);
            if position < 0.0 {
                break;
            }
            let index = position as usize;
            if index >= frame.samples.len() / frame.channels {
                let frame = self.queue.pop_front().unwrap();
                self.samples -= frame.samples.len();
                continue;
            }
            let base = index * frame.channels;
            let next = if base + frame.channels < frame.samples.len() {
                base + frame.channels
            } else {
                base
            };
            let fraction = position.fract() as f32;
            let interpolate = |channel| {
                let first: f32 = frame.samples[base + channel];
                let last: f32 = frame.samples[next + channel];
                (first + (last - first) * fraction) * self.gain
            };
            return [interpolate(0), interpolate(frame.channels - 1)];
        }
        [0.0; 2]
    }
}
