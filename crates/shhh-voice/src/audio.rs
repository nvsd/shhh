//! The microphone and the speaker for conversations: one echo-cancelled duplex call through
//! Rune's [`rune::Voice`] (Apple's voice-processing audio unit on macOS), so the microphone
//! doesn't hear the assistant's own voice from the speakers and take it for the user talking
//! over it.
//!
//! Dictation doesn't use these: Hex records with the microphone the user chose in Hex.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use rune::{VoiceMic, VoiceSpec, VoiceSpeaker};

use crate::engine::{AudioSink, INPUT_RATE, LiveEvent};

/// The call runs at 48 kHz: three times the microphone rate the engines take and twice the
/// rate their replies come at, so both conversions are whole steps.
const CALL_RATE: u32 = 48_000;
const MIC_STEP: usize = (CALL_RATE / INPUT_RATE) as usize;
const SPEAKER_STEP: usize = (CALL_RATE / LiveEvent::AUDIO_RATE) as usize;
/// Reply audio held beyond the call's own 10 s buffer, at the reply rate: Gemini sends a long
/// answer much faster than it plays. A minute of it is 2.9 MB.
const PENDING_CAP: usize = LiveEvent::AUDIO_RATE as usize * 60;
/// How often the microphone's buffer is drained into the session (and the reply topped up).
const PUMP_EVERY: Duration = Duration::from_millis(20);

/// Opens the call: echo-cancelled microphone and speaker together. The microphone feeds `sink`
/// with mono 16 kHz audio.
pub fn open(sink: AudioSink) -> Result<(Mic, Speaker), String> {
    let spec = VoiceSpec::new(CALL_RATE, 1)
        .echo_cancellation(true)
        .mic_buffer(Duration::from_millis(500))
        .speaker_buffer(Duration::from_secs(10));
    let (call, mic, speaker) =
        rune::Voice::open(spec).map_err(|e| format!("Couldn't open the microphone: {e}"))?;
    call.start();
    let call = Arc::new(call);
    let out = Arc::new(Mutex::new(Out {
        speaker,
        last: 0.0,
        buf: Vec::with_capacity(4096),
        pending: VecDeque::new(),
    }));
    let stop = Arc::new(AtomicBool::new(false));
    let pump = {
        let stop = stop.clone();
        let out = out.clone();
        std::thread::Builder::new()
            .name("shhh-mic".into())
            .spawn(move || pump(mic, &sink, &out, &stop))
            .map_err(|e| format!("Couldn't open the microphone: {e}"))?
    };
    let speaker = Speaker { out, _call: call.clone() };
    Ok((Mic { call, stop, pump: Some(pump) }, speaker))
}

/// Moves the microphone's audio into the session until the call stops.
fn pump(mut mic: VoiceMic, sink: &AudioSink, out: &Mutex<Out>, stop: &AtomicBool) {
    let mut raw = vec![0.0f32; CALL_RATE as usize / 10];
    let mut pcm = Vec::with_capacity(raw.len() / MIC_STEP + 1);
    // Samples left over from a read that didn't end on a whole step.
    let mut carry = [0.0f32; MIC_STEP];
    let mut carried = 0;
    while !stop.load(Ordering::Relaxed) && !mic.is_closed() {
        std::thread::sleep(PUMP_EVERY);
        lock(out).feed();
        loop {
            let n = mic.read(&mut raw);
            if n == 0 {
                break;
            }
            pcm.clear();
            for &s in &raw[..n] {
                carry[carried] = s;
                carried += 1;
                if carried == MIC_STEP {
                    carried = 0;
                    // Averaging the three is the low-pass that keeps the step from aliasing.
                    let avg = carry.iter().sum::<f32>() / MIC_STEP as f32;
                    pcm.push((avg.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16);
                }
            }
            if !pcm.is_empty() {
                sink(&pcm);
            }
        }
    }
}

/// The open microphone, feeding a conversation. Closing it (dropping it) stops the capture.
pub struct Mic {
    call: Arc<rune::Voice>,
    stop: Arc<AtomicBool>,
    pump: Option<JoinHandle<()>>,
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.call.set_muted(true);
        self.stop.store(true, Ordering::Relaxed);
        if let Some(pump) = self.pump.take() {
            let _ = pump.join();
        }
    }
}

/// The assistant's voice.
pub struct Speaker {
    out: Arc<Mutex<Out>>,
    /// The call stays up while the reply plays, even after the microphone closes.
    _call: Arc<rune::Voice>,
}

struct Out {
    speaker: VoiceSpeaker,
    /// The last sample played, to blend the next reply chunk in from.
    last: f32,
    buf: Vec<f32>,
    /// Reply audio waiting for room in the call's buffer.
    pending: VecDeque<i16>,
}

fn lock(out: &Mutex<Out>) -> std::sync::MutexGuard<'_, Out> {
    out.lock().unwrap_or_else(|e| e.into_inner())
}

impl Out {
    /// Moves as much waiting reply audio into the call as fits, stepped up to the call's rate.
    fn feed(&mut self) {
        let room = self.speaker.free_frames() / SPEAKER_STEP;
        let n = room.min(self.pending.len());
        if n == 0 {
            return;
        }
        self.buf.clear();
        for s in self.pending.drain(..n) {
            let s = f32::from(s) / f32::from(i16::MAX);
            for i in 1..=SPEAKER_STEP {
                self.buf.push(self.last + (s - self.last) * i as f32 / SPEAKER_STEP as f32);
            }
            self.last = s;
        }
        let _ = self.speaker.push(&self.buf);
        if self.buf.capacity() > 1 << 16 {
            self.buf.shrink_to(4096);
        }
        if self.pending.is_empty() && self.pending.capacity() > 1 << 16 {
            self.pending.shrink_to(0);
        }
    }
}

impl Speaker {
    /// Queues some of the reply ([`LiveEvent::AUDIO_RATE`] mono). What doesn't fit in the call's
    /// buffer waits, up to a minute; past that it is dropped rather than held.
    pub fn play(&self, pcm: &[i16]) {
        let mut out = lock(&self.out);
        let fits = PENDING_CAP.saturating_sub(out.pending.len()).min(pcm.len());
        out.pending.extend(&pcm[..fits]);
        out.feed();
    }

    /// Drops everything queued: the user spoke over the assistant.
    pub fn flush(&self) {
        let mut out = lock(&self.out);
        out.pending.clear();
        out.speaker.clear();
        out.last = 0.0;
    }
}
