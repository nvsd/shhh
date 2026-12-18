//! The microphone and the speaker for conversations, through Rune's audio streams.
//!
//! Dictation doesn't use these: Hex records with the microphone the user chose in Hex.

use std::sync::Mutex;
use std::time::Duration;

use rune::{AudioInputConfig, AudioInputStream, AudioOutput, AudioOutputSpec, SampleFormat};

use crate::engine::{AudioSink, INPUT_RATE, LiveEvent};

/// The open microphone, feeding a conversation. Closing it (dropping it) stops the capture.
pub struct Mic {
    stream: AudioInputStream,
}

impl Mic {
    /// Opens the default microphone as mono 16 kHz and hands every buffer to `sink` from the
    /// audio thread.
    pub fn open(sink: AudioSink) -> Result<Mic, String> {
        let scratch = Mutex::new(Vec::<i16>::with_capacity(2048));
        let config = AudioInputConfig::new(INPUT_RATE, 1).on_samples(move |samples: &[f32]| {
            // Only the audio thread takes this lock, so it never waits.
            let mut pcm = scratch.lock().unwrap_or_else(|e| e.into_inner());
            pcm.clear();
            pcm.extend(
                samples
                    .iter()
                    .map(|s| (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16),
            );
            sink(&pcm);
        });
        let stream = AudioInputStream::open(config)
            .map_err(|e| format!("Couldn't open the microphone: {e}"))?;
        Ok(Mic { stream })
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.stream.stop();
    }
}

/// The assistant's voice.
pub struct Speaker {
    out: AudioOutput,
}

impl Speaker {
    /// Opens the default output for [`LiveEvent::AUDIO_RATE`] mono audio.
    pub fn open() -> Result<Speaker, String> {
        let spec = AudioOutputSpec::new(SampleFormat::I16, LiveEvent::AUDIO_RATE, 1)
            .buffer_duration(Duration::from_secs(10))
            .app_name("Shhh")
            .stream_name("Assistant");
        let out = AudioOutput::open(spec).map_err(|e| format!("Couldn't open the speaker: {e}"))?;
        out.play();
        Ok(Speaker { out })
    }

    /// Queues some of the reply. Audio past the 10 s buffer is dropped rather than waited for.
    pub fn play(&self, pcm: &[i16]) {
        let _ = self.out.push_i16(pcm);
    }

    /// Drops everything queued: the user spoke over the assistant.
    pub fn flush(&self) {
        self.out.flush();
        self.out.play();
    }
}
