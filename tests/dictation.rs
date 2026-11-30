//! Real dictation check (opt-in): downloads the tiny model through bloop's verified
//! downloader and transcribes a WAV file.
//!
//! `BLOOP_DICTATION_WAV=<16-bit PCM wav> cargo test --features dictation --test dictation -- --ignored`
#![cfg(feature = "dictation")]

use bloop::dictation::{self, Model};

#[cfg(windows)]
fn working_set() -> i64 {
    use windows::Win32::System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    // SAFETY: a valid, correctly sized out-struct for the current process.
    unsafe {
        let _ = K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut counters,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        );
    }
    counters.WorkingSetSize as i64
}

#[cfg(not(windows))]
fn working_set() -> i64 {
    0
}

fn read_wav(path: &str) -> (Vec<f32>, u32, u16) {
    let bytes = std::fs::read(path).expect("read wav");
    assert_eq!(&bytes[0..4], b"RIFF");
    let mut pos = 12;
    let (mut rate, mut channels, mut data) = (0, 0, Vec::new());
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let len = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let body = &bytes[pos + 8..(pos + 8 + len).min(bytes.len())];
        if id == b"fmt " {
            channels = u16::from_le_bytes([body[2], body[3]]);
            rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
            assert_eq!(
                u16::from_le_bytes([body[14], body[15]]),
                16,
                "16-bit PCM only"
            );
        } else if id == b"data" {
            data = body
                .chunks_exact(2)
                .map(|s| f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0)
                .collect();
        }
        pos += 8 + len + (len & 1);
    }
    (data, rate, channels)
}

#[tokio::test]
#[ignore = "downloads a 75 MB model and needs BLOOP_DICTATION_WAV"]
async fn downloads_verifies_and_transcribes() {
    let Ok(wav) = std::env::var("BLOOP_DICTATION_WAV") else {
        panic!("set BLOOP_DICTATION_WAV");
    };
    let dir = std::env::temp_dir().join("bloop-dictation-test");
    let model = if dictation::is_installed(&dir, Model::Tiny) {
        dictation::model_path(&dir, Model::Tiny)
    } else {
        let mut last = 0.0;
        let path = dictation::download(&dir, Model::Tiny, |p| last = p)
            .await
            .expect("download");
        assert!((last - 1.0).abs() < 1e-6);
        path
    };
    assert!(dictation::is_installed(&dir, Model::Tiny));
    let (samples, rate, channels) = read_wav(&wav);
    let audio = dictation::to_whisper_input(&samples, rate, channels);
    let started = std::time::Instant::now();
    let text = tokio::task::spawn_blocking(move || dictation::transcribe(&model, &audio, "en"))
        .await
        .unwrap()
        .expect("transcribe");
    println!("transcribed in {:?}: {text}", started.elapsed());
    let lower = text.to_lowercase();
    assert!(
        lower.contains("dictation") || lower.contains("test"),
        "{text}"
    );
}

/// Wake phrase check (opt-in): every `pos-*.wav` in `BLOOP_WAKE_DIR` must wake bloop and every
/// `neg-*.wav` must not, going through the same VAD and tiny-model pass the listener uses.
#[tokio::test]
#[ignore = "needs the tiny model (downloads it) and BLOOP_WAKE_DIR"]
async fn wake_phrase_through_vad_and_tiny_model() {
    let dir = std::path::PathBuf::from(std::env::var("BLOOP_WAKE_DIR").expect("BLOOP_WAKE_DIR"));
    let models = std::env::temp_dir().join("bloop-dictation-test");
    // BLOOP_WAKE_MODEL=base measures the default download instead of the smallest model.
    let model = match std::env::var("BLOOP_WAKE_MODEL").as_deref() {
        Ok("base") => Model::Base,
        Ok("small") => Model::Small,
        _ => Model::Tiny,
    };
    if !dictation::is_installed(&models, model) {
        dictation::download(&models, model, |_| {})
            .await
            .expect("download");
    }
    let before = working_set();
    let engine = dictation::Engine::load(&dictation::model_path(&models, model)).unwrap();
    println!(
        "{model:?} model resident: {:.0} MB",
        (working_set() - before) as f64 / 1e6
    );
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    files.sort();
    for path in files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let (samples, rate, channels) = read_wav(path.to_str().unwrap());
        // Room silence around the clip, as the microphone would hear it.
        let mut audio = vec![0.0005f32; 16_000];
        audio.extend(dictation::to_whisper_input(&samples, rate, channels));
        audio.extend(vec![0.0005f32; 16_000]);
        let mut vad = dictation::Vad::new(700, 4.0);
        let segments = vad.push(&audio);
        let started = std::time::Instant::now();
        let heard: Vec<String> = segments
            .iter()
            .map(|s| engine.transcribe(s, "en", Some("Hey bloop."), 2).unwrap())
            .collect();
        let woke = heard.iter().find_map(|h| dictation::wake_match(h));
        println!(
            "{name}: {} segment(s) in {:?}: {heard:?} -> {woke:?}",
            segments.len(),
            started.elapsed()
        );
        assert_eq!(
            woke.is_some(),
            name.starts_with("pos-"),
            "{name}: {heard:?}"
        );
    }
}
