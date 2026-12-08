//! Synthesized UI sound effects for the desktop app.
//!
//! Every tone is rendered into a mono `f32` PCM buffer in memory, so the
//! portable binary never needs an audio asset file or a media decoder. A
//! single low latency output stream is opened once on a dedicated thread and
//! fed from a tiny queue.
//!
//! Initialization is best effort by design. When the machine has no output
//! device, or the stream cannot be built, `play` becomes a no-op. Nothing in
//! this module panics and nothing is logged repeatedly.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::OnceLock;

/// Sample rate used by the unit tests and by the synthesis fallback.
#[cfg(any(test, target_os = "macos", target_os = "windows"))]
pub const DEFAULT_SAMPLE_RATE: u32 = 48_000;

/// Short, quiet sounds meant to confirm an action without drawing attention.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    ButtonClick,
    ServerStarted,
    ServerStopped,
    CopyLink,
    Error,
}

/// One partial of a cue: when it starts, its pitch, how long it rings and how
/// loud it is before the envelope is applied.
#[cfg(any(test, target_os = "macos", target_os = "windows"))]
#[derive(Clone, Copy, Debug)]
pub struct Note {
    pub start: f32,
    pub freq: f32,
    pub duration: f32,
    pub gain: f32,
}

#[cfg(any(test, target_os = "macos", target_os = "windows"))]
impl Note {
    const fn new(start: f32, freq: f32, duration: f32, gain: f32) -> Self {
        Self {
            start,
            freq,
            duration,
            gain,
        }
    }
}

/// Note layout for each cue. Kept public for tests so the musical shape
/// (ascending start chime, descending stop chime, and so on) is verifiable
/// without an audio device.
#[cfg(any(test, target_os = "macos", target_os = "windows"))]
pub fn cue_notes(cue: Cue) -> &'static [Note] {
    const CLICK: [Note; 1] = [Note::new(0.0, 880.0, 0.055, 0.16)];
    const STARTED: [Note; 3] = [
        Note::new(0.0, 523.25, 0.26, 0.13),
        Note::new(0.09, 659.25, 0.28, 0.13),
        Note::new(0.18, 783.99, 0.34, 0.12),
    ];
    const STOPPED: [Note; 3] = [
        Note::new(0.0, 783.99, 0.26, 0.13),
        Note::new(0.09, 659.25, 0.28, 0.13),
        Note::new(0.18, 523.25, 0.34, 0.12),
    ];
    const COPY: [Note; 2] = [
        Note::new(0.0, 1046.5, 0.07, 0.12),
        Note::new(0.075, 1318.51, 0.09, 0.11),
    ];
    const ERROR: [Note; 2] = [
        Note::new(0.0, 196.0, 0.24, 0.16),
        Note::new(0.02, 146.83, 0.26, 0.10),
    ];

    match cue {
        Cue::ButtonClick => &CLICK,
        Cue::ServerStarted => &STARTED,
        Cue::ServerStopped => &STOPPED,
        Cue::CopyLink => &COPY,
        Cue::Error => &ERROR,
    }
}

/// Total buffer length in seconds for each cue, including the release tail.
#[cfg(any(test, target_os = "macos", target_os = "windows"))]
pub fn cue_duration(cue: Cue) -> f32 {
    cue_notes(cue)
        .iter()
        .map(|n| n.start + n.duration)
        .fold(0.0, f32::max)
}

/// Render a cue into a mono buffer at `sample_rate`.
///
/// The envelope is a short linear attack followed by a squared cosine decay,
/// ending at exactly zero so the buffer cannot click when it stops. The result
/// is peak normalized below full scale, which guards against clipping even if
/// two notes overlap.
#[cfg(any(test, target_os = "macos", target_os = "windows"))]
pub fn render(cue: Cue, sample_rate: u32) -> Vec<f32> {
    let sample_rate = sample_rate.max(8_000);
    let total = (cue_duration(cue) * sample_rate as f32).ceil() as usize;
    let mut buffer = vec![0.0_f32; total.max(1)];

    for note in cue_notes(cue) {
        let start_idx = (note.start * sample_rate as f32).round() as usize;
        let note_len = (note.duration * sample_rate as f32).round() as usize;
        let attack = (0.004 * sample_rate as f32).round().max(1.0);
        let two_pi_f = std::f32::consts::TAU * note.freq;

        for offset in 0..note_len {
            let idx = start_idx + offset;
            if idx >= buffer.len() {
                break;
            }
            let t = offset as f32 / sample_rate as f32;
            let u = offset as f32 / note_len.max(1) as f32;
            // Linear attack, cosine shaped release that reaches zero at the end.
            let attack_gain = (offset as f32 / attack).min(1.0);
            let release = 0.5 * (1.0 + (std::f32::consts::PI * u).cos());
            let envelope = attack_gain * release * release;
            buffer[idx] += (two_pi_f * t).sin() * note.gain * envelope;
        }
    }

    // Trim the tail to a true zero so the stream never pops on hand-off.
    if let Some(last) = buffer.last_mut() {
        *last = 0.0;
    }

    let peak = buffer.iter().fold(0.0_f32, |acc, s| acc.max(s.abs()));
    if peak > 0.95 {
        let scale = 0.95 / peak;
        for sample in buffer.iter_mut() {
            *sample *= scale;
        }
    }

    buffer
}

/// Render the cue with a short fade at both ends, ready to be mixed into the
/// output queue.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn render_cue(cue: Cue, sample_rate: u32) -> Vec<f32> {
    let sample_rate = if sample_rate == 0 {
        DEFAULT_SAMPLE_RATE
    } else {
        sample_rate
    };
    render(cue, sample_rate)
}

// ---------------------------------------------------------------------------
// Output stream
// ---------------------------------------------------------------------------

static SENDER: OnceLock<Option<mpsc::SyncSender<Cue>>> = OnceLock::new();
static INIT: std::sync::Once = std::sync::Once::new();

/// Counts non silent samples handed to the device. Used by the CLI probe to
/// prove the mixer actually consumed a cue.
static NON_SILENT_SAMPLES: AtomicU64 = AtomicU64::new(0);

/// Total non silent samples written to the output stream since startup.
pub fn non_silent_samples() -> u64 {
    NON_SILENT_SAMPLES.load(Ordering::Relaxed)
}

/// Starts the audio backend on a background thread. Safe to call from the UI
/// thread: it never waits for the device, so the first click cannot freeze the
/// interface while CoreAudio or WASAPI warms up.
pub fn prewarm() {
    INIT.call_once(|| {
        std::thread::Builder::new()
            .name("xshared-audio-init".to_string())
            .spawn(|| {
                let state = backend::start();
                let _ = SENDER.set(state);
            })
            .ok();
    });
}

/// Waits for initialization and reports whether an output stream is ready.
/// Used by the `--audio-probe` CLI so it can print a definitive status.
pub fn probe(timeout: std::time::Duration) -> bool {
    prewarm();
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        if let Some(state) = SENDER.get() {
            return state.is_some();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    false
}

/// Queue a cue. Silently ignored when sound is disabled, the queue is full,
/// or no output device is available.
pub fn play(cue: Cue, enabled: bool) {
    if !enabled {
        return;
    }
    prewarm();
    if let Some(Some(tx)) = SENDER.get() {
        // A bounded queue keeps a stuck device from growing memory forever.
        let _ = tx.try_send(cue);
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod backend {
    use super::{render_cue, Cue, NON_SILENT_SAMPLES};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use std::collections::VecDeque;
    use std::sync::atomic::Ordering;
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    pub fn start() -> Option<mpsc::SyncSender<Cue>> {
        let (tx, rx) = mpsc::sync_channel::<Cue>(8);
        let (ready_tx, ready_rx) = mpsc::channel::<bool>();

        let spawned = std::thread::Builder::new()
            .name("xshared-audio".to_string())
            .spawn(move || match build_stream(rx) {
                Ok(_stream) => {
                    let _ = ready_tx.send(true);
                    // Keep the stream (and this thread) alive for the whole
                    // process lifetime. Parking costs nothing.
                    loop {
                        std::thread::park();
                    }
                }
                Err(_) => {
                    let _ = ready_tx.send(false);
                }
            });

        if spawned.is_err() {
            return None;
        }

        // CoreAudio can take a moment on a cold start, especially under load.
        match ready_rx.recv_timeout(Duration::from_millis(3000)) {
            Ok(true) => Some(tx),
            _ => None,
        }
    }

    /// One line per failed attempt, and only in debug builds, so a machine
    /// without a usable device stays quiet in release.
    fn log_failure(message: &str) {
        #[cfg(debug_assertions)]
        eprintln!("xshared audio: {message}");
        #[cfg(not(debug_assertions))]
        let _ = message;
    }

    fn build_stream(rx: mpsc::Receiver<Cue>) -> Result<cpal::Stream, ()> {
        let host = cpal::default_host();
        let device = match host.default_output_device() {
            Some(device) => device,
            None => {
                log_failure("no default output device");
                return Err(());
            }
        };
        let supported = device
            .default_output_config()
            .map_err(|e| log_failure(&format!("default_output_config: {e}")))?;
        let sample_rate = supported.sample_rate();
        let channels = supported.channels().max(1) as usize;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();

        let queue: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::new()));
        let producer = queue.clone();
        let sample_capacity = sample_rate as usize * 2;

        std::thread::Builder::new()
            .name("xshared-audio-mix".to_string())
            .spawn(move || {
                while let Ok(cue) = rx.recv() {
                    let rendered = render_cue(cue, sample_rate);
                    let mut q = producer.lock().unwrap_or_else(|p| p.into_inner());
                    if q.len() + rendered.len() > sample_capacity {
                        q.clear();
                    }
                    q.extend(rendered);
                }
            })
            .map_err(|_| ())?;

        let callback_queue = queue.clone();
        let err_fn = |_err| {};

        let stream = match format {
            cpal::SampleFormat::F32 => device.build_output_stream(
                config.clone(),
                move |data: &mut [f32], _| fill(data, channels, &callback_queue),
                err_fn,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_output_stream(
                config.clone(),
                move |data: &mut [i16], _| {
                    let mut scratch = vec![0.0_f32; data.len()];
                    fill(&mut scratch, channels, &callback_queue);
                    for (dst, src) in data.iter_mut().zip(scratch) {
                        *dst = (src.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                    }
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::U16 => device.build_output_stream(
                config.clone(),
                move |data: &mut [u16], _| {
                    let mut scratch = vec![0.0_f32; data.len()];
                    fill(&mut scratch, channels, &callback_queue);
                    for (dst, src) in data.iter_mut().zip(scratch) {
                        let scaled = (src.clamp(-1.0, 1.0) + 1.0) * 0.5;
                        *dst = (scaled * u16::MAX as f32) as u16;
                    }
                },
                err_fn,
                None,
            ),
            _ => return Err(()),
        }
        .map_err(|e| log_failure(&format!("build_output_stream: {e}")))?;

        stream
            .play()
            .map_err(|e| log_failure(&format!("start stream: {e}")))?;
        Ok(stream)
    }

    fn fill(data: &mut [f32], channels: usize, queue: &Arc<Mutex<VecDeque<f32>>>) {
        let mut q = queue.lock().unwrap_or_else(|p| p.into_inner());
        for frame in data.chunks_mut(channels) {
            let sample = q.pop_front().unwrap_or(0.0);
            if sample != 0.0 {
                NON_SILENT_SAMPLES.fetch_add(1, Ordering::Relaxed);
            }
            for slot in frame.iter_mut() {
                *slot = sample;
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod backend {
    use super::Cue;
    use std::sync::mpsc;

    /// Linux and other targets keep the portable binary building without
    /// system audio headers. Every cue becomes a no-op.
    pub fn start() -> Option<mpsc::SyncSender<Cue>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffers_have_expected_lengths() {
        for cue in [
            Cue::ButtonClick,
            Cue::ServerStarted,
            Cue::ServerStopped,
            Cue::CopyLink,
            Cue::Error,
        ] {
            let buffer = render(cue, DEFAULT_SAMPLE_RATE);
            let expected = (cue_duration(cue) * DEFAULT_SAMPLE_RATE as f32).ceil() as usize;
            assert!(
                buffer.len().abs_diff(expected) <= 1,
                "unexpected length for {cue:?}: {} vs {}",
                buffer.len(),
                expected
            );
            assert!(!buffer.is_empty());
        }
    }

    #[test]
    fn click_is_short_and_ends_silent() {
        let buffer = render(Cue::ButtonClick, DEFAULT_SAMPLE_RATE);
        assert!(buffer.len() < DEFAULT_SAMPLE_RATE as usize / 10);
        assert_eq!(buffer.last().copied(), Some(0.0));
        // The very first samples ramp in instead of jumping straight to peak.
        assert!(buffer[0].abs() < 0.02);
    }

    #[test]
    fn envelopes_decay_to_zero_without_clipping() {
        for cue in [
            Cue::ButtonClick,
            Cue::ServerStarted,
            Cue::ServerStopped,
            Cue::CopyLink,
            Cue::Error,
        ] {
            let buffer = render(cue, DEFAULT_SAMPLE_RATE);
            for sample in &buffer {
                assert!(sample.is_finite());
                assert!(sample.abs() <= 1.0, "clipping in {cue:?}");
            }
            let peak = buffer.iter().fold(0.0_f32, |acc, s| acc.max(s.abs()));
            assert!(peak > 0.0, "silent buffer for {cue:?}");
            // The final 5 ms must be effectively silent so playback can stop
            // without an audible click.
            let tail = (DEFAULT_SAMPLE_RATE as usize / 200).max(1);
            let tail_peak = buffer[buffer.len() - tail..]
                .iter()
                .fold(0.0_f32, |acc, s| acc.max(s.abs()));
            assert!(tail_peak < 0.01, "tail not silent for {cue:?}: {tail_peak}");
            assert_eq!(buffer.last().copied(), Some(0.0));
        }
    }

    #[test]
    fn chimes_move_in_the_expected_direction() {
        let start = cue_notes(Cue::ServerStarted);
        assert!(start.len() >= 3);
        assert!(start[0].freq < start[1].freq && start[1].freq < start[2].freq);

        let stop = cue_notes(Cue::ServerStopped);
        assert!(stop.len() >= 3);
        assert!(stop[0].freq > stop[1].freq && stop[1].freq > stop[2].freq);

        let copy = cue_notes(Cue::CopyLink);
        assert_eq!(copy.len(), 2);
        assert!(copy[1].freq > copy[0].freq);
    }

    #[test]
    fn waveform_follows_the_oscillator() {
        // A single tone at a known frequency should complete roughly
        // `freq * duration` cycles, which is `2 * freq * duration` sign changes.
        let buffer = render(Cue::ButtonClick, DEFAULT_SAMPLE_RATE);
        let sign_changes = buffer
            .windows(2)
            .filter(|pair| (pair[0] >= 0.0) != (pair[1] >= 0.0))
            .count();
        let expected_cycles = 880.0 * cue_duration(Cue::ButtonClick);
        let observed_cycles = sign_changes as f32 / 2.0;
        assert!(
            (observed_cycles - expected_cycles).abs() < expected_cycles * 0.35,
            "expected about {expected_cycles} cycles, observed {observed_cycles}"
        );
    }
}
