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

/// Transcribes 16 kHz mono audio. `language` is a whisper code (`en`, `de`, …) or `auto`.
#[cfg(feature = "dictation")]
pub fn transcribe(model: &Path, audio: &[f32], language: &str) -> Result<String, String> {
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};
    if audio.len() < MIN_SAMPLES {
        return Ok(String::new());
    }
    whisper_rs::install_logging_hooks();
    let model = model
        .to_str()
        .ok_or("The model path isn't valid Unicode.")?;
    let context = WhisperContext::new_with_params(model, WhisperContextParameters::default())
        .map_err(|e| format!("Couldn't load the speech model: {e}"))?;
    let mut state = context.create_state().map_err(|e| e.to_string())?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    params.set_n_threads(threads as i32);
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

#[cfg(not(feature = "dictation"))]
pub fn transcribe(_model: &Path, _audio: &[f32], _language: &str) -> Result<String, String> {
    Err("This build of bloop doesn't include dictation.".into())
}

/// Whether this build can transcribe.
pub const AVAILABLE: bool = cfg!(feature = "dictation");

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
