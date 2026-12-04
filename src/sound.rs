//! Retro sound effects, synthesized in code: no audio files ship.
//!
//! `synth` is pure (samples in, samples out) so it's testable; `Audio`
//! owns the output stream, which opens on first use and pauses when idle
//! so retroTerm doesn't hold the sound device while nothing plays.

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sound {
    /// Relay thunk, static crackle and the flyback whine fading in.
    PowerOn,
    /// The picture collapsing: a falling zap and crackle.
    PowerOff,
    /// PC-speaker style square-wave beep.
    Bell,
    /// Short mechanical key click (one of a few variants).
    KeyClick(u8),
    /// The "bwong" of a degaussing coil.
    Degauss,
}

/// Distinct key-click variants, so typing doesn't sound like a loop.
pub const KEY_CLICK_VARIANTS: u8 = 4;

/// Deterministic noise, so sounds are the same every time (and testable).
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

/// One-pole low-pass filter.
struct LowPass {
    a: f32,
    y: f32,
}

impl LowPass {
    fn new(cutoff: f32, rate: f32) -> Self {
        LowPass {
            a: 1.0 - (-TAU * cutoff / rate).exp(),
            y: 0.0,
        }
    }
    fn run(&mut self, x: f32) -> f32 {
        self.y += self.a * (x - self.y);
        self.y
    }
}

/// Linear ramp from 0 at `a` to 1 at `b`, clamped.
fn ramp(t: f32, a: f32, b: f32) -> f32 {
    ((t - a) / (b - a)).clamp(0.0, 1.0)
}

/// Render `sound` as mono samples at `rate` Hz, peaking at or below 1.
pub fn synth(sound: Sound, rate: f32) -> Vec<f32> {
    let secs = match sound {
        Sound::PowerOn => 1.4,
        Sound::PowerOff => 0.6,
        Sound::Bell => 0.16,
        Sound::KeyClick(_) => 0.035,
        Sound::Degauss => 1.8,
    };
    let n = (secs * rate) as usize;
    let mut out = Vec::with_capacity(n);
    let seed = match sound {
        Sound::KeyClick(v) => 0x9E37_79B9 ^ (v as u32 + 1).wrapping_mul(0x85EB_CA6B),
        _ => 0x1234_5678,
    };
    let mut noise = Noise(seed);
    let mut lp = LowPass::new(2500.0, rate);
    let mut lp2 = LowPass::new(600.0, rate);
    let mut phase = 0.0f32;
    // Pops in the static: (start time, amplitude).
    let mut pop: (f32, f32) = (-1.0, 0.0);

    for i in 0..n {
        let t = i as f32 / rate;
        let s = match sound {
            Sound::PowerOn => {
                // Relay thunk: a sine sliding from 90 Hz down to 45 Hz.
                let f = 45.0 + 45.0 * (-t * 12.0).exp();
                phase += TAU * f / rate;
                let thunk = phase.sin() * (-t * 14.0).exp() * 0.9;
                // Static: a burst at switch-on, then sparse pops.
                let hiss = lp.run(noise.next()) * (-t * 20.0).exp() * 0.5;
                if t < 0.7 && noise.next() > 0.9985 {
                    pop = (t, 0.25 + 0.25 * noise.next().abs());
                }
                let crackle = if t >= pop.0 {
                    noise.next() * pop.1 * (-(t - pop.0) * 600.0).exp()
                } else {
                    0.0
                };
                // Flyback whine (half the 15.7 kHz line rate, kept faint).
                let whine = (TAU * 7867.0 * t).sin()
                    * 0.02
                    * ramp(t, 0.15, 0.5)
                    * (-(t - 0.5).max(0.0) * 2.5).exp();
                // Mains hum while the tube warms.
                let hum = ((TAU * 60.0 * t).sin() + 0.5 * (TAU * 120.0 * t).sin())
                    * 0.06
                    * ramp(t, 0.05, 0.2)
                    * (1.0 - ramp(t, 0.6, 1.4));
                thunk + hiss + crackle + whine + hum
            }
            Sound::PowerOff => {
                // A zap falling from 1.2 kHz, then a little static.
                let f = 70.0 + 1130.0 * (-t * 14.0).exp();
                phase += TAU * f / rate;
                let zap = phase.sin() * (-t * 7.0).exp() * 0.45;
                let hiss = lp.run(noise.next()) * (-t * 9.0).exp() * 0.3;
                (zap + hiss) * (1.0 - ramp(t, 0.5, 0.6))
            }
            Sound::Bell => {
                // ~900 Hz square, softened a little like a real speaker.
                let square = if (t * 896.0).fract() < 0.5 { 1.0 } else { -1.0 };
                let env = ramp(t, 0.0, 0.002) * (1.0 - ramp(t, 0.14, 0.16));
                lp.run(square) * env * 0.3
            }
            Sound::KeyClick(v) => {
                // Band-passed noise snap plus a tiny resonant tick.
                let x = noise.next();
                let band = lp.run(x) - lp2.run(x);
                let tick = (TAU * (1800.0 + 250.0 * v as f32) * t).sin() * (-t * 700.0).exp();
                (band * 1.6 + tick * 0.25) * (-t * 260.0).exp() * 0.5
            }
            Sound::Degauss => {
                // Relay clunk, then a big 60 Hz buzz that wobbles and dies.
                let clunk = lp.run(noise.next()) * (-t * 120.0).exp() * 0.6;
                let mut buzz = 0.0;
                for k in 1..=6 {
                    buzz += (TAU * 60.0 * k as f32 * t).sin() / k as f32;
                }
                let wobble = 1.0 + 0.25 * (TAU * 6.0 * t).sin();
                let env = ramp(t, 0.01, 0.06) * (-t * 2.4).exp();
                clunk + buzz * 0.32 * wobble * env
            }
        };
        out.push(s);
    }

    // Normalize down (never up) and fade the last few ms to avoid a click.
    let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if peak > 0.95 {
        out.iter_mut().for_each(|s| *s *= 0.95 / peak);
    }
    let fade = ((0.004 * rate) as usize).min(out.len());
    let len = out.len();
    for (k, s) in out[len - fade..].iter_mut().enumerate() {
        *s *= 1.0 - (k + 1) as f32 / fade as f32;
    }
    out
}

/// A sound being played.
struct Voice {
    samples: Arc<[f32]>,
    pos: usize,
    gain: f32,
}

/// Mix `voices` into an interleaved buffer with `channels` channels,
/// dropping finished voices.
fn mix<T: SizedSample + FromSample<f32>>(out: &mut [T], channels: usize, voices: &mut Vec<Voice>) {
    for frame in out.chunks_mut(channels) {
        let mut acc = 0.0f32;
        for v in voices.iter_mut() {
            if let Some(s) = v.samples.get(v.pos) {
                acc += s * v.gain;
                v.pos += 1;
            }
        }
        // Soft clip, so stacked sounds saturate instead of wrapping.
        let value = T::from_sample(acc.tanh());
        frame.iter_mut().for_each(|s| *s = value);
    }
    voices.retain(|v| v.pos < v.samples.len());
}

struct Output {
    stream: cpal::Stream,
    rate: f32,
    voices: Arc<Mutex<Vec<Voice>>>,
    playing: bool,
}

impl Output {
    fn open() -> anyhow::Result<Output> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or_else(|| anyhow::anyhow!("no audio output device"))?;
        let supported = device.default_output_config()?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let voices: Arc<Mutex<Vec<Voice>>> = Arc::default();
        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, &config, voices.clone()),
            SampleFormat::I16 => build::<i16>(&device, &config, voices.clone()),
            SampleFormat::U16 => build::<u16>(&device, &config, voices.clone()),
            SampleFormat::I32 => build::<i32>(&device, &config, voices.clone()),
            SampleFormat::F64 => build::<f64>(&device, &config, voices.clone()),
            other => anyhow::bail!("unsupported sample format {other}"),
        }?;
        Ok(Output {
            stream,
            rate: config.sample_rate as f32,
            voices,
            playing: false,
        })
    }
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    voices: Arc<Mutex<Vec<Voice>>>,
) -> anyhow::Result<cpal::Stream> {
    let channels = config.channels as usize;
    let stream = device.build_output_stream(
        *config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            // Never block the audio thread: on contention, one buffer of silence.
            match voices.try_lock() {
                Ok(mut v) => mix(data, channels, &mut v),
                Err(_) => data.iter_mut().for_each(|s| *s = T::from_sample(0.0f32)),
            }
        },
        |e| log::warn!("audio stream: {e}"),
        None,
    )?;
    Ok(stream)
}

/// Plays sounds. Opening the device is deferred to the first sound, and a
/// device that can't be opened just means silence.
pub struct Audio {
    out: Option<Output>,
    failed: bool,
    cache: HashMap<Sound, Arc<[f32]>>,
    /// When the last sound finishes; the stream pauses after that.
    busy_until: Instant,
}

impl Audio {
    pub fn new() -> Self {
        Audio {
            out: None,
            failed: false,
            cache: HashMap::new(),
            busy_until: Instant::now(),
        }
    }

    pub fn play(&mut self, sound: Sound, volume: f32) {
        if self.out.is_none() && !self.failed {
            match Output::open() {
                Ok(o) => self.out = Some(o),
                Err(e) => {
                    log::warn!("sound disabled: {e:#}");
                    self.failed = true;
                }
            }
        }
        let Some(out) = self.out.as_mut() else {
            return;
        };
        let samples = self
            .cache
            .entry(sound)
            .or_insert_with(|| synth(sound, out.rate).into())
            .clone();
        let secs = samples.len() as f32 / out.rate;
        if let Ok(mut v) = out.voices.lock() {
            // Cap the pile-up when keys repeat fast.
            if v.len() >= 16 {
                v.remove(0);
            }
            v.push(Voice {
                samples,
                pos: 0,
                gain: volume.clamp(0.0, 1.0),
            });
        }
        let end = Instant::now() + Duration::from_secs_f32(secs) + Duration::from_millis(250);
        self.busy_until = self.busy_until.max(end);
        if !out.playing {
            match out.stream.play() {
                Ok(()) => out.playing = true,
                Err(e) => log::warn!("audio play: {e}"),
            }
        }
    }

    /// Pause the stream once everything has finished playing.
    pub fn idle(&mut self, now: Instant) {
        if let Some(out) = self.out.as_mut()
            && out.playing
            && now >= self.busy_until
        {
            let _ = out.stream.pause();
            out.playing = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Sound; 5] = [
        Sound::PowerOn,
        Sound::PowerOff,
        Sound::Bell,
        Sound::KeyClick(0),
        Sound::Degauss,
    ];

    #[test]
    fn sounds_are_audible_bounded_and_end_silent() {
        for rate in [44_100.0, 48_000.0] {
            for s in ALL {
                let v = synth(s, rate);
                assert!(!v.is_empty(), "{s:?}");
                let peak = v.iter().fold(0.0f32, |m, x| m.max(x.abs()));
                assert!(peak <= 0.951, "{s:?} peak {peak}");
                assert!(peak > 0.05, "{s:?} is too quiet: {peak}");
                assert!(v.iter().all(|x| x.is_finite()), "{s:?}");
                assert!(v.last().unwrap().abs() < 1e-3, "{s:?} ends with a click");
            }
        }
    }

    #[test]
    fn power_off_fits_the_power_off_animation() {
        // The process exits when the animation ends; the sound must be done.
        let secs = synth(Sound::PowerOff, 48_000.0).len() as f32 / 48_000.0;
        assert!(secs <= crate::app::POWER_OFF_SECS, "{secs}");
    }

    #[test]
    fn synthesis_is_deterministic_and_clicks_vary() {
        assert_eq!(synth(Sound::Bell, 48_000.0), synth(Sound::Bell, 48_000.0));
        assert_ne!(
            synth(Sound::KeyClick(0), 48_000.0),
            synth(Sound::KeyClick(1), 48_000.0)
        );
    }

    #[test]
    fn mixer_sums_soft_clips_and_drops_finished_voices() {
        let mut voices = vec![
            Voice {
                samples: vec![0.5, 0.5].into(),
                pos: 0,
                gain: 1.0,
            },
            Voice {
                samples: vec![0.5, 0.5, 0.5, 0.5].into(),
                pos: 0,
                gain: 1.0,
            },
        ];
        let mut buf = [0.0f32; 6]; // 3 stereo frames
        mix(&mut buf, 2, &mut voices);
        assert!((buf[0] - 1.0f32.tanh()).abs() < 1e-6);
        assert_eq!(buf[0], buf[1], "both channels get the same sample");
        assert!((buf[4] - 0.5f32.tanh()).abs() < 1e-6);
        assert_eq!(voices.len(), 1, "the short voice is done");
        let mut buf = [0i16; 4];
        mix(&mut buf, 1, &mut voices);
        assert!(buf[0] > 0 && buf[1] == 0);
        assert!(voices.is_empty());
    }
}
