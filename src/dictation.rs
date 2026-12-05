//! Dictation: speech to text, on this computer, with whisper.cpp.
//!
//! The speech model is downloaded once, when the user turns dictation on, from the
//! whisper.cpp model repository on Hugging Face, and checked against a pinned SHA-256.
//! After that nothing leaves the machine. Transcription runs on a blocking worker; the
//! model is loaded for each dictation and dropped afterwards so idle memory stays low.
//!
//! The engine is behind the `dictation` cargo feature (it needs CMake and libclang to
//! build); without it `transcribe` explains that this build can't dictate.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Whisper expects 16 kHz mono.
pub const SAMPLE_RATE: u32 = 16_000;
/// Longest recording kept (anything longer is cut), in seconds.
pub const MAX_SECONDS: usize = 120;
/// Recordings shorter than this are treated as an accidental tap.
pub const MIN_SAMPLES: usize = SAMPLE_RATE as usize / 4;

/// A downloadable whisper.cpp model (multilingual).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Model {
    Tiny,
    #[default]
    Base,
    Small,
}

impl Model {
    pub const ALL: [Model; 3] = [Model::Tiny, Model::Base, Model::Small];

    pub fn file(self) -> &'static str {
        match self {
            Model::Tiny => "ggml-tiny.bin",
            Model::Base => "ggml-base.bin",
            Model::Small => "ggml-small.bin",
        }
    }

    pub fn bytes(self) -> u64 {
        match self {
            Model::Tiny => 77_691_713,
            Model::Base => 147_951_465,
            Model::Small => 487_601_967,
        }
    }

    pub fn sha256(self) -> &'static str {
        match self {
            Model::Tiny => "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
            Model::Base => "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
            Model::Small => "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
        }
    }

    pub fn url(self) -> String {
        format!(
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{}",
            self.file()
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Model::Tiny => "Fast (75 MB)",
            Model::Base => "Balanced (148 MB)",
            Model::Small => "Accurate (488 MB)",
        }
    }
}

impl std::fmt::Display for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// Where a model lives: `<data folder>/models/<file>`.
pub fn model_path(data_dir: &Path, model: Model) -> PathBuf {
    data_dir.join("models").join(model.file())
}

/// True when the model file exists with the expected size (the hash was checked on download).
pub fn is_installed(data_dir: &Path, model: Model) -> bool {
    std::fs::metadata(model_path(data_dir, model)).is_ok_and(|m| m.len() == model.bytes())
}

/// Downloads `model` into `data_dir/models`, verifying size and SHA-256 before it replaces
/// anything. `progress` gets the fraction done (0.0 to 1.0) about once per percent.
pub async fn download(
    data_dir: &Path,
    model: Model,
    mut progress: impl FnMut(f32),
) -> Result<PathBuf, String> {
    use tokio::io::AsyncWriteExt;
    let path = model_path(data_dir, model);
    let dir = path.parent().ok_or("Bad model folder.")?;
    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|e| format!("Couldn't create the model folder: {e}"))?;
    let part = path.with_extension("part");
    let client = reqwest::Client::builder()
        .user_agent(concat!("bloop/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let mut response = client
        .get(model.url())
        .send()
        .await
        .map_err(|e| format!("Couldn't reach the model download: {e}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Model download failed (HTTP {}).",
            response.status()
        ));
    }
    let total = model.bytes();
    let mut file = tokio::fs::File::create(&part)
        .await
        .map_err(|e| format!("Couldn't save the model: {e}"))?;
    let mut hasher = Sha256::new();
    let mut done: u64 = 0;
    let mut last = -1i32;
    let result: Result<(), String> = async {
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| format!("The model download was interrupted: {e}"))?
        {
            done += chunk.len() as u64;
            if done > total {
                return Err("The model download is larger than expected.".into());
            }
            hasher.update(&chunk);
            file.write_all(&chunk)
                .await
                .map_err(|e| format!("Couldn't save the model: {e}"))?;
            let pct = (done * 100 / total) as i32;
            if pct != last {
                last = pct;
                progress(done as f32 / total as f32);
            }
        }
        file.flush().await.map_err(|e| e.to_string())?;
        if done != total {
            return Err("The model download ended early.".into());
        }
        if hex(&hasher.finalize()) != model.sha256() {
            return Err("The downloaded model failed its checksum. Try again.".into());
        }
        Ok(())
    }
    .await;
    drop(file);
    if let Err(error) = result {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(error);
    }
    tokio::fs::rename(&part, &path)
        .await
        .map_err(|e| format!("Couldn't install the model: {e}"))?;
    Ok(path)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Mixes interleaved frames down to mono and resamples to 16 kHz (linear; speech only
/// needs the low band, and the capture is already low-passed by the device).
pub fn to_whisper_input(samples: &[f32], rate: u32, channels: u16) -> Vec<f32> {
    let channels = usize::from(channels.max(1));
    let mono: Vec<f32> = samples
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect();
    let mut out = if rate == SAMPLE_RATE || mono.is_empty() || rate == 0 {
        mono
    } else {
        let ratio = f64::from(rate) / f64::from(SAMPLE_RATE);
        let len = (mono.len() as f64 / ratio) as usize;
        (0..len)
            .map(|i| {
                let pos = i as f64 * ratio;
                let j = pos as usize;
                let frac = (pos - j as f64) as f32;
                let a = mono[j];
                let b = *mono.get(j + 1).unwrap_or(&a);
                a + (b - a) * frac
            })
            .collect()
    };
    out.truncate(MAX_SECONDS * SAMPLE_RATE as usize);
    out
}

/// Tidies whisper output: joins segments, drops non-speech tags like `[BLANK_AUDIO]` or
/// `(music)`, and collapses whitespace.
pub fn clean_text(segments: &[&str]) -> String {
    let joined = segments.join(" ");
    let mut out = String::with_capacity(joined.len());
    let mut depth = 0u32;
    for ch in joined.chars() {
        match ch {
            '[' | '(' => depth += 1,
            ']' | ')' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A loaded speech model. Dictation loads one per use; "Hey bloop" keeps one (the smallest
/// installed) while it listens.
#[cfg(feature = "dictation")]
pub struct Engine {
    context: whisper_rs::WhisperContext,
}

#[cfg(feature = "dictation")]
impl Engine {
    pub fn load(model: &Path) -> Result<Engine, String> {
        use whisper_rs::{WhisperContext, WhisperContextParameters};
        whisper_rs::install_logging_hooks();
        let model = model
            .to_str()
            .ok_or("The model path isn't valid Unicode.")?;
        let context = WhisperContext::new_with_params(model, WhisperContextParameters::default())
            .map_err(|e| format!("Couldn't load the speech model: {e}"))?;
        Ok(Engine { context })
    }

    /// Transcribes 16 kHz mono audio. `language` is a whisper code (`en`, …) or `auto`.
    pub fn transcribe(
        &self,
        audio: &[f32],
        language: &str,
        threads: usize,
    ) -> Result<String, String> {
        use whisper_rs::{FullParams, SamplingStrategy};
        if audio.len() < MIN_SAMPLES {
            return Ok(String::new());
        }
        let mut state = self.context.create_state().map_err(|e| e.to_string())?;
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_n_threads(threads.max(1) as i32);
        params.set_language(Some(language));
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_special(false);
        params.set_print_timestamps(false);
        params.set_no_timestamps(true);
        params.set_suppress_blank(true);
        state
            .full(params, audio)
            .map_err(|e| format!("Transcription failed: {e}"))?;
        let segments: Vec<String> = state
            .as_iter()
            .filter_map(|s| s.to_str_lossy().ok().map(|t| t.into_owned()))
            .collect();
        let refs: Vec<&str> = segments.iter().map(String::as_str).collect();
        Ok(clean_text(&refs))
    }
}

/// Threads for a one-off dictation: most of the machine, at most 8.
pub fn dictation_threads() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get().min(8))
}

/// Transcribes 16 kHz mono audio with a freshly loaded model (dropped afterwards).
#[cfg(feature = "dictation")]
pub fn transcribe(model: &Path, audio: &[f32], language: &str) -> Result<String, String> {
    if audio.len() < MIN_SAMPLES {
        return Ok(String::new());
    }
    Engine::load(model)?.transcribe(audio, language, dictation_threads())
}

#[cfg(not(feature = "dictation"))]
pub fn transcribe(_model: &Path, _audio: &[f32], _language: &str) -> Result<String, String> {
    Err("This build of bloop doesn't include dictation.".into())
}

/// Samples per VAD frame (30 ms at 16 kHz).
pub const FRAME: usize = 480;

/// A cheap energy-based voice detector that cuts the microphone stream into speech
/// segments. It adapts to the room's noise floor and keeps a short pre-roll so the first
/// syllable isn't clipped. Runs on every frame, so it must stay trivial.
#[derive(Debug)]
pub struct Vad {
    floor: f32,
    pending: Vec<f32>,
    preroll: std::collections::VecDeque<f32>,
    segment: Vec<f32>,
    speech_frames: u32,
    silent_frames: u32,
    in_speech: bool,
    /// Silence that ends a segment, in frames.
    hangover: u32,
    /// Longest segment kept, in samples (longer speech is cut and emitted).
    max_len: usize,
    /// The last segment was cut at `max_len` and no quiet frame has come since.
    after_cut: bool,
    /// The segment being gathered started straight after a cut one.
    continues: bool,
}

/// A piece of speech from `Vad::push_segments`.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub samples: Vec<f32>,
    /// It follows a piece cut at the length limit with no quiet frame in between: the same
    /// unbroken sound, so words may run across the cut.
    pub continues: bool,
}

/// Frames of speech needed to start a segment (60 ms).
const START_FRAMES: u32 = 2;
/// Pre-roll kept before a segment starts (300 ms).
const PREROLL: usize = 10 * FRAME;
/// Quietest level ever treated as speech, whatever the room.
const MIN_RMS: f32 = 0.003;

impl Vad {
    /// `hangover_ms` of silence ends a segment; segments are cut at `max_secs`.
    pub fn new(hangover_ms: u32, max_secs: f32) -> Vad {
        Vad {
            floor: 0.002,
            pending: Vec::with_capacity(FRAME),
            preroll: std::collections::VecDeque::with_capacity(PREROLL),
            segment: Vec::new(),
            speech_frames: 0,
            silent_frames: 0,
            in_speech: false,
            hangover: (hangover_ms / 30).max(1),
            max_len: (max_secs * SAMPLE_RATE as f32) as usize,
            after_cut: false,
            continues: false,
        }
    }

    /// Feeds samples; returns any segments that finished.
    pub fn push(&mut self, samples: &[f32]) -> Vec<Vec<f32>> {
        self.push_segments(samples)
            .into_iter()
            .map(|segment| segment.samples)
            .collect()
    }

    /// Like `push`, with each segment marked when it continues a cut one.
    pub fn push_segments(&mut self, samples: &[f32]) -> Vec<Segment> {
        let mut done = Vec::new();
        for &s in samples {
            self.pending.push(s);
            if self.pending.len() == FRAME {
                let frame = std::mem::replace(&mut self.pending, Vec::with_capacity(FRAME));
                if let Some(segment) = self.frame(&frame) {
                    done.push(segment);
                }
            }
        }
        done
    }

    fn frame(&mut self, frame: &[f32]) -> Option<Segment> {
        let rms = (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt();
        let loud = rms > (self.floor * 3.0).max(MIN_RMS);
        if !self.in_speech {
            // Track the noise floor only outside speech; rise slowly, fall quickly.
            let rate = if rms > self.floor { 0.01 } else { 0.2 };
            self.floor += (rms - self.floor) * rate;
            self.preroll.extend(frame);
            while self.preroll.len() > PREROLL {
                self.preroll.pop_front();
            }
            self.speech_frames = if loud { self.speech_frames + 1 } else { 0 };
            if !loud {
                // Any quiet frame breaks the run from a cut piece.
                self.after_cut = false;
            }
            if self.speech_frames >= START_FRAMES {
                self.in_speech = true;
                self.continues = std::mem::take(&mut self.after_cut);
                self.silent_frames = 0;
                self.segment = self.preroll.drain(..).collect();
            }
            return None;
        }
        self.segment.extend_from_slice(frame);
        self.silent_frames = if loud { 0 } else { self.silent_frames + 1 };
        if self.silent_frames >= self.hangover || self.segment.len() >= self.max_len {
            self.in_speech = false;
            self.speech_frames = 0;
            self.after_cut = self.silent_frames == 0;
            return Some(Segment {
                samples: std::mem::take(&mut self.segment),
                continues: self.continues,
            });
        }
        None
    }
}

/// If `heard` starts with the wake phrase ("hey bloop", also as whisper tends to hear it:
/// "hey blue", "hi bloop", "okay blub"…), returns what followed it, possibly empty.
pub fn wake_match(heard: &str) -> Option<String> {
    wake_find(heard, 2)
}

/// Like `wake_match`, but the wake phrase may start at any of the first `starts` words
/// (anywhere, for sound that never paused, such as speech over music).
pub fn wake_find(heard: &str, starts: usize) -> Option<String> {
    let cleaned: String = heard
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '\'' {
                c
            } else {
                ' '
            }
        })
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    // Whisper sometimes adds a filler first ("Oh, hey bloop").
    for start in 0..words.len().min(starts) {
        let (Some(greeting), Some(name)) = (words.get(start), words.get(start + 1)) else {
            break;
        };
        let greeting = greeting.to_lowercase();
        let name = name.to_lowercase();
        let greets = matches!(
            greeting.as_str(),
            "hey" | "hi" | "ok" | "okay" | "yo" | "hay"
        );
        // Tiny sometimes drops or substitutes Bloop's last consonant.
        let named = matches!(
            name.as_str(),
            "bloop" | "bloo" | "bloup" | "blup" | "blub" | "bloob" | "blop" | "blue" | "blueb"
        );
        if greets && named {
            // The rest as heard (keeping "6:30 p.m."): skip to the end of the name word.
            let mut seen = 0;
            let mut in_word = false;
            let mut cut = heard.len();
            for (i, ch) in heard.char_indices() {
                let part = ch.is_alphanumeric() || ch == '\'';
                if part && !in_word {
                    seen += 1;
                }
                if !part && in_word && seen == start + 2 {
                    cut = i;
                    break;
                }
                in_word = part;
            }
            let rest = heard[cut..].trim_start_matches(|c: char| {
                c.is_whitespace() || matches!(c, ',' | '.' | '!' | '?' | ':' | ';' | '-')
            });
            return Some(rest.trim_end().to_owned());
        }
    }
    None
}

/// Longest piece of sound checked for the wake phrase at once. The listener's voice
/// detector cuts longer sound (a long request, talk over music) into pieces of this length,
/// so none of it is skipped and the wake phrase is found within a few seconds.
pub const WAKE_CHUNK_SECS: f32 = 4.0;

/// What the wake listener made of the sound so far.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// "Hey bloop": listening for the request (or for the rest of it).
    Woke,
    /// What was asked after the wake phrase.
    Request(String),
    /// Woke, but nothing usable followed.
    Missed,
}

/// The wake listener's decisions, burst by burst, kept apart from the microphone and the
/// model so they can be tested. Using an unprompted transcript avoids biasing similar
/// greetings, such as "Hey Blake", toward the wake phrase.
#[derive(Debug, Default)]
pub struct Waker {
    /// Woke on a bare "Hey bloop"; the next burst is the request.
    awaiting: bool,
    /// The request so far, while it is still being spoken (pieces cut at the chunk length).
    collecting: Option<String>,
    /// The last words of a piece cut mid-sound, so a wake phrase split across two pieces
    /// ("… hey" | "bloop, …") is still found.
    carry: String,
    /// Tests: whether the last burst was cut (so the next one continues it).
    #[cfg(test)]
    test_after_cut: bool,
}

/// A request this long is enough; past it, collecting stops.
const LONGEST_REQUEST: usize = 1_000;

impl Waker {
    /// Woke and waiting for (more of) the request. The caller times this out.
    pub fn waiting(&self) -> bool {
        self.awaiting || self.collecting.is_some()
    }

    /// `continues`: the burst follows the last one with no pause (`Segment::continues`).
    pub fn burst(
        &mut self,
        burst: &[f32],
        continues: bool,
        transcribe: impl FnOnce(&[f32]) -> Result<String, String>,
    ) -> Result<Option<Heard>, String> {
        // A full-length piece was cut from sound that hadn't paused: more is coming.
        let cut = burst.len() >= (WAKE_CHUNK_SECS * SAMPLE_RATE as f32) as usize;
        // Words carried from the last piece only join one that runs straight on from it.
        let carry = std::mem::take(&mut self.carry);
        let carry = if continues { carry } else { String::new() };
        if self.waiting() {
            let mut request = self.collecting.take().unwrap_or_default();
            self.awaiting = false;
            let more = transcribe(burst)?;
            if !request.is_empty() && !more.is_empty() {
                request.push(' ');
            }
            request.push_str(more.trim());
            // A piece with no words (sound Bloop can't pause) ends the request.
            if cut && enough(&more) && request.len() < LONGEST_REQUEST {
                self.collecting = Some(request);
                return Ok(None);
            }
            return Ok(Some(finish(request)));
        }
        let heard = transcribe(burst)?;
        // Joined to the previous piece's last words when the sound never paused.
        let joined = if carry.is_empty() {
            heard
        } else {
            format!("{carry} {heard}")
        };
        let Some(rest) = wake_find(
            &joined,
            if cut || !carry.is_empty() {
                usize::MAX
            } else {
                2
            },
        ) else {
            if cut {
                let words: Vec<&str> = joined.split_whitespace().collect();
                self.carry = words[words.len().saturating_sub(2)..].join(" ");
            }
            return Ok(None);
        };
        if cut {
            // Still talking: the rest of the request comes in the next pieces.
            self.collecting = Some(rest);
            return Ok(Some(Heard::Woke));
        }
        if enough(&rest) {
            return Ok(Some(Heard::Request(rest)));
        }
        self.awaiting = true;
        Ok(Some(Heard::Woke))
    }

    /// The wait for the request ran out: send what was heard, or say nothing was.
    pub fn timeout(&mut self) -> Option<Heard> {
        let was_waiting = self.waiting();
        self.awaiting = false;
        self.carry.clear();
        let request = self.collecting.take().unwrap_or_default();
        was_waiting.then(|| finish(request))
    }
}

fn enough(request: &str) -> bool {
    request.chars().filter(|c| c.is_alphanumeric()).count() >= 2
}

fn finish(request: String) -> Heard {
    if enough(&request) {
        Heard::Request(request)
    } else {
        Heard::Missed
    }
}

/// Whether this build can transcribe.
pub const AVAILABLE: bool = cfg!(feature = "dictation");

#[cfg(test)]
mod wake_tests {
    use super::*;

    fn tone(secs: f32, amp: f32) -> Vec<f32> {
        (0..(secs * SAMPLE_RATE as f32) as usize)
            .map(|i| amp * (i as f32 * 0.07).sin())
            .collect()
    }

    #[test]
    fn vad_cuts_speech_bursts() {
        let mut vad = Vad::new(600, 10.0);
        let mut audio = vec![0.0005; 16_000];
        audio.extend(tone(1.0, 0.2));
        audio.extend(vec![0.0005; 16_000]);
        audio.extend(tone(0.5, 0.2));
        audio.extend(vec![0.0005; 16_000]);
        let segments = vad.push(&audio);
        assert_eq!(segments.len(), 2);
        // Each holds the burst plus pre-roll and hangover, not the long silences.
        assert!((16_000..=16_000 + PREROLL + 12_000).contains(&segments[0].len()));
        assert!(segments[1].len() < segments[0].len());
    }

    #[test]
    fn vad_ignores_steady_noise_and_cuts_long_speech() {
        let mut vad = Vad::new(600, 2.0);
        // A steady hum becomes the floor rather than speech.
        assert!(vad.push(&tone(5.0, 0.004)).is_empty());
        let segments = vad.push(&tone(5.0, 0.3));
        assert!(!segments.is_empty());
        assert!(segments.iter().all(|s| s.len() <= 2 * 16_000 + FRAME));
    }

    #[test]
    fn vad_keeps_quiet_speech_above_the_room_floor() {
        let mut vad = Vad::new(700, WAKE_CHUNK_SECS);
        assert!(vad.push(&tone(1.0, 0.001)).is_empty());
        // A quiet two-frame onset must survive even if the rest falls below threshold.
        assert!(vad.push(&tone(0.06, 0.006)).is_empty());
        assert_eq!(vad.push(&tone(1.0, 0.001)).len(), 1);
    }

    /// A fake model: each burst is a test sentence, one sample per character.
    fn said(text: &str) -> Vec<f32> {
        text.chars().map(|c| c as u32 as f32).collect()
    }

    /// One burst; a burst right after a cut one continues it (no pause in between).
    fn hear(waker: &mut Waker, text: &str, cut: bool) -> Option<Heard> {
        let continues = waker.test_after_cut;
        hear_after(waker, text, cut, continues)
    }

    fn hear_after(waker: &mut Waker, text: &str, cut: bool, continues: bool) -> Option<Heard> {
        let mut samples = said(text);
        if cut {
            samples.resize((WAKE_CHUNK_SECS * SAMPLE_RATE as f32) as usize, 0.0);
        }
        waker.test_after_cut = cut;
        waker
            .burst(&samples, continues, |s| {
                Ok(s.iter()
                    .take_while(|&&x| x != 0.0)
                    .map(|&x| char::from_u32(x as u32).unwrap())
                    .collect())
            })
            .unwrap()
    }

    #[test]
    fn the_waker_hears_short_long_and_split_requests() {
        let mut w = Waker::default();
        assert_eq!(hear(&mut w, "the blue jacket", false), None);
        assert_eq!(
            hear(&mut w, "Hey bloop, what's a monad?", false),
            Some(Heard::Request("what's a monad?".into()))
        );
        // A bare wake, then the request.
        assert_eq!(hear(&mut w, "Hey bloop.", false), Some(Heard::Woke));
        assert!(w.waiting());
        assert_eq!(
            hear(&mut w, "Tell me a joke.", false),
            Some(Heard::Request("Tell me a joke.".into()))
        );
        // A long request is cut into pieces and joined, not skipped.
        assert_eq!(
            hear(&mut w, "Hey bloop, can you explain", true),
            Some(Heard::Woke)
        );
        assert_eq!(hear(&mut w, "what a monad is in", true), None);
        assert_eq!(
            hear(&mut w, "simple terms?", false),
            Some(Heard::Request(
                "can you explain what a monad is in simple terms?".into()
            ))
        );
        // Over music the wake phrase can be anywhere in a piece.
        assert_eq!(
            hear(&mut w, "la la love you hey bloop", true),
            Some(Heard::Woke)
        );
        assert_eq!(w.timeout(), Some(Heard::Missed));
        assert_eq!(w.timeout(), None);
        // A pause mid-request: what was heard so far is sent.
        assert_eq!(
            hear(&mut w, "Hey bloop, what time", true),
            Some(Heard::Woke)
        );
        assert_eq!(w.timeout(), Some(Heard::Request("what time".into())));
        // Not at the start of a burst that began after a pause: no wake.
        assert_eq!(hear(&mut w, "I said hey bloop yesterday", false), None);
        // A wake phrase split across two pieces of unbroken sound.
        assert_eq!(hear(&mut w, "music music hey", true), None);
        assert_eq!(
            hear(&mut w, "bloop tell me a joke", false),
            Some(Heard::Request("tell me a joke".into()))
        );
        // Only straight after a cut: a pause in between drops the carried words, however
        // long the next utterance waits.
        assert_eq!(hear(&mut w, "la la hey", true), None);
        assert_eq!(hear_after(&mut w, "bloop is a name", false, false), None);
        assert_eq!(hear(&mut w, "la la hey", true), None);
        assert_eq!(hear_after(&mut w, "the blue jacket", false, false), None);
        assert_eq!(hear(&mut w, "bloop is a name", false), None);
        // A wordless piece (music Bloop couldn't pause) ends the request.
        assert_eq!(hear(&mut w, "Hey bloop, play", true), Some(Heard::Woke));
        assert_eq!(hear(&mut w, "", true), Some(Heard::Request("play".into())));
    }

    #[test]
    fn vad_marks_pieces_that_run_straight_on_from_a_cut() {
        let tone = |secs: f32, level: f32| -> Vec<f32> {
            (0..(secs * SAMPLE_RATE as f32) as usize)
                .map(|i| level * (i as f32 * 0.3).sin())
                .collect()
        };
        let mut vad = Vad::new(600, 2.0);
        let mut audio = tone(1.0, 0.0001);
        audio.extend(tone(5.0, 0.3));
        audio.extend(tone(1.0, 0.0001));
        audio.extend(tone(1.0, 0.3));
        audio.extend(tone(1.0, 0.0001));
        let marks: Vec<bool> = vad
            .push_segments(&audio)
            .iter()
            .map(|s| s.continues)
            .collect();
        // Two cut pieces and the rest of the unbroken tone, then a new burst after a pause.
        assert_eq!(marks, [false, true, true, false]);
    }

    #[test]
    fn wake_phrases() {
        assert_eq!(wake_match("Hey bloop."), Some(String::new()));
        assert_eq!(
            wake_match("Hey bloop, remind me at 6:30 p.m. to call Sam."),
            Some("remind me at 6:30 p.m. to call Sam.".into())
        );
        assert_eq!(
            wake_match("Hey Blue, remind me at 6 to call Sam."),
            Some("remind me at 6 to call Sam.".into())
        );
        assert_eq!(wake_match("Hey, Blueb."), Some(String::new()));
        assert_eq!(
            wake_match("Oh, hey bloop what's the time"),
            Some("what's the time".into())
        );
        assert_eq!(
            wake_match("Okay, blub. todo milk"),
            Some("todo milk".into())
        );
        for miss in [
            "",
            "Hello there",
            "hey there bloop",
            "the blue jacket",
            "hey blueberry pancakes",
            "hey Black, hold the door",
            "hey Blake, how are you?",
            "hey, blind review starts today",
            "hey, blood pressure is normal",
            "hi Blair, see you later",
        ] {
            assert_eq!(wake_match(miss), None, "{miss}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_and_resamples() {
        // 48 kHz stereo, one second of a constant: 16k mono of the same value.
        let stereo = vec![0.5f32; 48_000 * 2];
        let out = to_whisper_input(&stereo, 48_000, 2);
        assert_eq!(out.len(), 16_000);
        assert!(out.iter().all(|s| (s - 0.5).abs() < 1e-6));
        // Already 16 kHz mono passes through.
        let same = vec![0.1f32; 100];
        assert_eq!(to_whisper_input(&same, 16_000, 1), same);
        // Left and right average.
        assert_eq!(to_whisper_input(&[1.0, 0.0], 16_000, 2), vec![0.5]);
        // Long recordings are cut.
        let long = vec![0.0f32; (MAX_SECONDS + 5) * 16_000];
        assert_eq!(
            to_whisper_input(&long, 16_000, 1).len(),
            MAX_SECONDS * 16_000
        );
    }

    #[test]
    fn cleans_whisper_text() {
        assert_eq!(
            clean_text(&[" Hello there.", "  How are   you? "]),
            "Hello there. How are you?"
        );
        assert_eq!(clean_text(&["[BLANK_AUDIO]"]), "");
        assert_eq!(clean_text(&["(music) Okay [laughs] go"]), "Okay go");
    }

    #[test]
    fn models_are_pinned() {
        for model in Model::ALL {
            assert_eq!(model.sha256().len(), 64);
            assert!(model.url().ends_with(model.file()));
        }
        assert_eq!(
            model_path(Path::new("d"), Model::Base),
            Path::new("d").join("models").join("ggml-base.bin")
        );
        assert!(!is_installed(Path::new("missing-dir"), Model::Tiny));
    }

    #[test]
    fn hex_is_lowercase() {
        assert_eq!(hex(&[0x0a, 0xff]), "0aff");
    }
}
