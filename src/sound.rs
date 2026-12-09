//! Retro sound effects, synthesized in code: no audio files ship.
//!
//! `synth` is pure (samples in, samples out) so it's testable; `Audio`
//! owns the output stream, which opens on first use and pauses when idle
//! so retroTerm doesn't hold the sound device while nothing plays.

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicU32, Ordering};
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
    /// A monitor changing video mode: a relay clack, then a softer one as
    /// the deflection locks on.
    Relay,
    /// A static tick from the glass when the picture suddenly brightens.
    Tick,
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
        Sound::Relay => 0.3,
        Sound::Tick => 0.03,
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
            Sound::Relay => {
                // Two clacks: band-passed noise with a woody 300 Hz knock.
                let clack = |t0: f32, amp: f32, noise: &mut Noise| {
                    if t < t0 {
                        return 0.0;
                    }
                    let d = t - t0;
                    let knock = (TAU * 300.0 * d).sin() * (-d * 90.0).exp();
                    (noise.next() * 0.8 + knock) * (-d * 160.0).exp() * amp
                };
                let x = clack(0.0, 0.8, &mut noise) + clack(0.14, 0.45, &mut noise);
                lp.run(x) - lp2.run(x) * 0.5
            }
            Sound::Tick => {
                // A dry electrostatic crack, mostly treble.
                let x = noise.next();
                let hp = x - lp.run(x);
                hp * (-t * 300.0).exp() * 0.7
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

/// The idle sound of a running CRT: the flyback transformer's whine at the
/// NTSC line rate (15.734 kHz), a subharmonic from the yoke at half that,
/// and a little mains buzz. One second long, every partial a whole number
/// of hertz, so it loops seamlessly. Partials the sample rate can't carry
/// are left out rather than aliased.
pub fn synth_hum(rate: f32) -> Vec<f32> {
    let n = rate.round() as usize;
    let partials: [(f32, f32); 5] = [
        (15_734.0, 0.030),
        (7_867.0, 0.016),
        (60.0, 0.010),
        (120.0, 0.008),
        (180.0, 0.004),
    ];
    (0..n)
        .map(|i| {
            let t = i as f32 / n as f32;
            // A slow shimmer, as the whine beats against the room.
            let shimmer = 1.0 + 0.15 * (TAU * 3.0 * t).sin();
            partials
                .iter()
                .filter(|(f, _)| *f < rate * 0.45)
                .map(|&(f, a)| {
                    let a = if f > 1000.0 { a * shimmer } else { a };
                    // Phase from the whole-cycle count keeps f32 precise.
                    (TAU * (f * t).fract()).sin() * a
                })
                .sum()
        })
        .collect()
}

/// A sound being played.
struct Voice {
    samples: Arc<[f32]>,
    pos: usize,
    gain: f32,
    /// The gain moves toward this by `step` per sample, so looped sounds
    /// fade in and out instead of clicking.
    target: f32,
    step: f32,
    /// Plays until faded out to silence.
    looped: bool,
    /// Looped voices only: position in samples (fractional, for the pitch
    /// change under load) and the smoothed load.
    fpos: f64,
    load: f32,
}

impl Voice {
    fn once(samples: Arc<[f32]>, gain: f32) -> Self {
        Voice {
            samples,
            pos: 0,
            gain,
            target: gain,
            step: 0.0,
            looped: false,
            fpos: 0.0,
            load: 0.0,
        }
    }

    fn done(&self) -> bool {
        if self.looped {
            self.target == 0.0 && self.gain == 0.0
        } else {
            self.pos >= self.samples.len()
        }
    }
}

/// Mix `voices` into an interleaved buffer with `channels` channels,
/// dropping finished voices. `load` (0..1, the picture's brightness) works
/// on looped voices like the beam current on a flyback transformer: a
/// brighter picture makes the hum louder and a touch lower.
fn mix<T: SizedSample + FromSample<f32>>(
    out: &mut [T],
    channels: usize,
    voices: &mut Vec<Voice>,
    load: f32,
) {
    for frame in out.chunks_mut(channels) {
        let mut acc = 0.0f32;
        for v in voices.iter_mut() {
            v.gain = if v.gain < v.target {
                (v.gain + v.step).min(v.target)
            } else {
                (v.gain - v.step).max(v.target)
            };
            if v.looped {
                let n = v.samples.len();
                if n == 0 {
                    continue;
                }
                v.load += (load - v.load) * 0.0005;
                let i = v.fpos as usize % n;
                let frac = (v.fpos - v.fpos.floor()) as f32;
                let s = v.samples[i] + (v.samples[(i + 1) % n] - v.samples[i]) * frac;
                acc += s * v.gain * (1.0 + 0.7 * v.load);
                v.fpos += 1.0 - 0.005 * v.load as f64;
                if v.fpos >= n as f64 {
                    v.fpos -= n as f64;
                }
            } else if let Some(s) = v.samples.get(v.pos) {
                acc += s * v.gain;
                v.pos += 1;
            }
        }
        // Soft clip, so stacked sounds saturate instead of wrapping.
        let value = T::from_sample(acc.tanh());
        frame.iter_mut().for_each(|s| *s = value);
    }
    voices.retain(|v| !v.done());
}

struct Output {
    stream: cpal::Stream,
    rate: f32,
    voices: Arc<Mutex<Vec<Voice>>>,
    /// The picture's brightness (f32 bits), read by the audio thread.
    load: Arc<AtomicU32>,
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
        let load: Arc<AtomicU32> = Arc::default();
        let (v, l) = (voices.clone(), load.clone());
        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, &config, v, l),
            SampleFormat::I16 => build::<i16>(&device, &config, v, l),
            SampleFormat::U16 => build::<u16>(&device, &config, v, l),
            SampleFormat::I32 => build::<i32>(&device, &config, v, l),
            SampleFormat::F64 => build::<f64>(&device, &config, v, l),
            other => anyhow::bail!("unsupported sample format {other}"),
        }?;
        Ok(Output {
            stream,
            rate: config.sample_rate as f32,
            voices,
            load,
            playing: false,
        })
    }
}

fn build<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    voices: Arc<Mutex<Vec<Voice>>>,
    load: Arc<AtomicU32>,
) -> anyhow::Result<cpal::Stream> {
    let channels = config.channels as usize;
    let stream = device.build_output_stream(
        *config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            // Never block the audio thread: on contention, one buffer of silence.
            match voices.try_lock() {
                Ok(mut v) => {
                    let load = f32::from_bits(load.load(Ordering::Relaxed));
                    mix(data, channels, &mut v, load)
                }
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
    /// The CRT hum's volume while it's on.
    hum: Option<f32>,
}

/// How long the hum takes to fade in or out.
const HUM_FADE: Duration = Duration::from_millis(600);

impl Audio {
    pub fn new() -> Self {
        Audio {
            out: None,
            failed: false,
            cache: HashMap::new(),
            busy_until: Instant::now(),
            hum: None,
        }
    }

    /// The output stream, opened on first use.
    fn output(&mut self) -> Option<&mut Output> {
        if self.out.is_none() && !self.failed {
            match Output::open() {
                Ok(o) => self.out = Some(o),
                Err(e) => {
                    log::warn!("sound disabled: {e:#}");
                    self.failed = true;
                }
            }
        }
        self.out.as_mut()
    }

    fn start(out: &mut Output) {
        if !out.playing {
            match out.stream.play() {
                Ok(()) => out.playing = true,
                Err(e) => log::warn!("audio play: {e}"),
            }
        }
    }

    pub fn play(&mut self, sound: Sound, volume: f32) {
        let Some(out) = self.output() else {
            return;
        };
        let rate = out.rate;
        let samples = self
            .cache
            .entry(sound)
            .or_insert_with(|| synth(sound, rate).into())
            .clone();
        let secs = samples.len() as f32 / rate;
        let out = self.out.as_mut().expect("opened above");
        if let Ok(mut v) = out.voices.lock() {
            // Cap the pile-up when keys repeat fast (never dropping the hum).
            if v.len() >= 16
                && let Some(i) = v.iter().position(|v| !v.looped)
            {
                v.remove(i);
            }
            v.push(Voice::once(samples, volume.clamp(0.0, 1.0)));
        }
        Self::start(out);
        let end = Instant::now() + Duration::from_secs_f32(secs) + Duration::from_millis(250);
        self.busy_until = self.busy_until.max(end);
    }

    /// Turn the CRT hum on at `volume`, or fade it out with `None`.
    /// Cheap to call often: it does nothing unless the setting changed.
    pub fn set_hum(&mut self, volume: Option<f32>) {
        let volume = volume.map(|v| v.clamp(0.0, 1.0));
        if volume == self.hum {
            return;
        }
        if volume.is_some() && self.output().is_none() {
            return;
        }
        self.hum = volume;
        let Some(out) = self.out.as_mut() else {
            return;
        };
        let rate = out.rate;
        let target = volume.unwrap_or(0.0);
        if let Ok(mut v) = out.voices.lock() {
            match v.iter_mut().find(|v| v.looped) {
                Some(hum) => hum.target = target,
                None if target > 0.0 => v.push(Voice {
                    samples: synth_hum(rate).into(),
                    pos: 0,
                    gain: 0.0,
                    target,
                    step: 1.0 / (HUM_FADE.as_secs_f32() * rate),
                    looped: true,
                    fpos: 0.0,
                    load: 0.0,
                }),
                None => {}
            }
        }
        if volume.is_some() {
            Self::start(out);
        } else {
            let end = Instant::now() + HUM_FADE + Duration::from_millis(250);
            self.busy_until = self.busy_until.max(end);
        }
    }

    /// Tell the hum how bright the picture is (0..1).
    pub fn set_load(&self, level: f32) {
        if let Some(out) = &self.out {
            out.load
                .store(level.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        }
    }

    /// Pause the stream once everything has finished playing.
    pub fn idle(&mut self, now: Instant) {
        if let Some(out) = self.out.as_mut()
            && out.playing
            && self.hum.is_none()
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

    const ALL: [Sound; 7] = [
        Sound::PowerOn,
        Sound::PowerOff,
        Sound::Bell,
        Sound::KeyClick(0),
        Sound::Degauss,
        Sound::Relay,
        Sound::Tick,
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
        assert!(secs <= crate::animation::POWER_OFF_SECS, "{secs}");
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
            Voice::once(vec![0.5, 0.5].into(), 1.0),
            Voice::once(vec![0.5, 0.5, 0.5, 0.5].into(), 1.0),
        ];
        let mut buf = [0.0f32; 6]; // 3 stereo frames
        mix(&mut buf, 2, &mut voices, 0.0);
        assert!((buf[0] - 1.0f32.tanh()).abs() < 1e-6);
        assert_eq!(buf[0], buf[1], "both channels get the same sample");
        assert!((buf[4] - 0.5f32.tanh()).abs() < 1e-6);
        assert_eq!(voices.len(), 1, "the short voice is done");
        let mut buf = [0i16; 4];
        mix(&mut buf, 1, &mut voices, 0.0);
        assert!(buf[0] > 0 && buf[1] == 0);
        assert!(voices.is_empty());
    }

    #[test]
    fn hum_loops_seamlessly_and_stays_faint() {
        for rate in [44_100.0, 48_000.0] {
            let v = synth_hum(rate);
            assert_eq!(v.len(), rate as usize, "one second");
            let peak = v.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            assert!(peak > 0.02 && peak < 0.1, "peak {peak}");
            // The wrap from the end back to the start is no bigger a jump
            // than the waveform makes anywhere inside the loop.
            let max_step = v.windows(2).fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()));
            let wrap = (v[0] - v[v.len() - 1]).abs();
            assert!(wrap <= max_step * 1.01, "wrap {wrap} vs {max_step}");
        }
        // Too low a rate for the whine: it's dropped, not aliased.
        let peak = |v: Vec<f32>| v.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        let (low, full) = (peak(synth_hum(22_050.0)), peak(synth_hum(48_000.0)));
        assert!(low < full - 0.02, "{low} vs {full}");
    }

    #[test]
    fn looped_voice_fades_in_wraps_and_fades_out() {
        let mut voices = vec![Voice {
            samples: vec![1.0, 1.0, 1.0].into(),
            pos: 0,
            gain: 0.0,
            target: 0.5,
            step: 0.25,
            looped: true,
            fpos: 0.0,
            load: 0.0,
        }];
        let mut buf = [0.0f32; 8];
        mix(&mut buf, 1, &mut voices, 0.0);
        assert!((buf[0] - 0.25f32.tanh()).abs() < 1e-6, "fading in");
        assert!((buf[7] - 0.5f32.tanh()).abs() < 1e-6, "full, past the wrap");
        assert_eq!(voices.len(), 1);
        voices[0].target = 0.0;
        mix(&mut buf, 1, &mut voices, 0.0);
        assert!(buf[1] == 0.0, "faded out");
        assert!(voices.is_empty(), "and dropped");
    }

    #[test]
    fn load_makes_the_hum_louder() {
        let hum = || Voice {
            samples: vec![0.1; 64].into(),
            pos: 0,
            gain: 1.0,
            target: 1.0,
            step: 0.0,
            looped: true,
            fpos: 0.0,
            load: 0.0,
        };
        let run = |load| {
            let mut voices = vec![hum()];
            let mut buf = vec![0.0f32; 48_000];
            mix(&mut buf, 1, &mut voices, load);
            buf[47_999]
        };
        assert!(run(1.0) > run(0.0) * 1.5);
    }
}
