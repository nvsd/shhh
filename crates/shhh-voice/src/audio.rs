//! The microphone and the speaker for conversations: one echo-cancelled duplex call through
//! Rune's [`rune::Voice`] (Apple's voice-processing audio unit on macOS), so the microphone
//! doesn't hear the assistant's own voice from the speakers and take it for the user talking
//! over it.
//!
//! Dictation doesn't use these: Hex records with the microphone the user chose in Hex.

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
/// How often the microphone's buffer is drained into the session.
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
    let stop = Arc::new(AtomicBool::new(false));
    let pump = {
        let stop = stop.clone();
        std::thread::Builder::new()
            .name("shhh-mic".into())
            .spawn(move || pump(mic, &sink, &stop))
            .map_err(|e| format!("Couldn't open the microphone: {e}"))?
    };
    let speaker = Speaker {
        out: Mutex::new(Out { speaker, last: 0.0, buf: Vec::with_capacity(4096) }),
        _call: call.clone(),
    };
    Ok((Mic { call, stop, pump: Some(pump) }, speaker))
}

/// Moves the microphone's audio into the session until the call stops.
fn pump(mut mic: VoiceMic, sink: &AudioSink, stop: &AtomicBool) {
    let mut raw = vec![0.0f32; CALL_RATE as usize / 10];
    let mut pcm = Vec::with_capacity(raw.len() / MIC_STEP + 1);
    // Samples left over from a read that didn't end on a whole step.
    let mut carry = [0.0f32; MIC_STEP];
    let mut carried = 0;
    while !stop.load(Ordering::Relaxed) && !mic.is_closed() {
        std::thread::sleep(PUMP_EVERY);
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
    out: Mutex<Out>,
    /// The call stays up while the reply plays, even after the microphone closes.
    _call: Arc<rune::Voice>,
}

struct Out {
    speaker: VoiceSpeaker,
    /// The last sample played, to blend the next reply chunk in from.
    last: f32,
    buf: Vec<f32>,
}

impl Speaker {
    /// Queues some of the reply ([`LiveEvent::AUDIO_RATE`] mono). Audio past the 10 s buffer is
    /// dropped rather than waited for.
    pub fn play(&self, pcm: &[i16]) {
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        let Out { speaker, last, buf } = &mut *out;
        buf.clear();
        for &s in pcm {
            let s = f32::from(s) / f32::from(i16::MAX);
            for i in 1..=SPEAKER_STEP {
                buf.push(*last + (s - *last) * i as f32 / SPEAKER_STEP as f32);
            }
            *last = s;
        }
        let _ = speaker.push(buf);
        if buf.capacity() > 1 << 16 {
            buf.shrink_to(4096);
        }
    }

    /// Drops everything queued: the user spoke over the assistant.
    pub fn flush(&self) {
        let mut out = self.out.lock().unwrap_or_else(|e| e.into_inner());
        out.speaker.clear();
        out.last = 0.0;
    }
}
