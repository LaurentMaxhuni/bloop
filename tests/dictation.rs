//! Real dictation check (opt-in): downloads the tiny model through bloop's verified
//! downloader and transcribes a WAV file.
//!
//! `BLOOP_DICTATION_WAV=<16-bit PCM wav> cargo test --features dictation --test dictation -- --ignored`
#![cfg(feature = "dictation")]

use bloop::dictation::{self, Model};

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
