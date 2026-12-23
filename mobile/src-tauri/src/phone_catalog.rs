//! Pins are per distribution, not a second catalog: keep the desktop tensor layouts,
//! labels, licenses and voice metadata. New desktop families are never opted in implicitly.
#[cfg(target_os = "ios")]
use crate::voice::catalog;
// Desktop tests exercise the real catalog without compiling either inference engine.
#[cfg(not(target_os = "ios"))]
#[allow(dead_code)] // Only curated_models is used for phone preference validation.
#[path = "../../../src-tauri/src/voice/catalog.rs"]
mod catalog;

const KOKORO: &str = "kokoro-82m";
const PHONON: &str = "phonon-40m-es";
const PHONON_VOICES: &str =
    "https://huggingface.co/gradium/phonon-voices/resolve/6eb682034a8b7ddf8b0cc14664975b93f1bcb403";
const KOKORO_PACKS: &[&str] = &[
    "ef_dora",
    "em_alex",
    "em_santa",
    "af_heart",
    "am_adam",
    "bf_emma",
    "bm_george",
];

fn pin(mut spec: catalog::VoiceModelSpec) -> Option<catalog::VoiceModelSpec> {
    // Exact lengths from the respective Hugging Face model manifests. The iOS
    // downloader enforces these limits before committing a .part file.
    let (revision, files): (&str, &[(&str, u64)]) = match spec.id.as_str() {
        PHONON => (
            "9eedfd90e9a06a2e4a47dc57473b2997f155c005",
            &[
                ("model.q8.gguf", 74_553_568),
                ("tokenizer.json", 277_749),
                ("config.json", 4_674),
            ],
        ),
        KOKORO => (
            "1939ad2a8e416c0acfeecc08a694d14ef25f2231",
            &[
                ("onnx/model_quantized.onnx", 92_361_116),
                ("tokenizer.json", 3_497),
            ],
        ),
        "moonshine-tiny-es" => (
            "8779ea4b55053cb4ed0343399e2f30d02ba2f994",
            &[
                ("frontend.onnx", 8_307_058),
                ("encoder_int8.onnx", 7_937_712),
                ("adapter_int8.onnx", 5_249_620),
                ("cross_kv_int8.onnx", 1_283_179),
                ("decoder_kv_int8.onnx", 27_416_345),
                ("streaming_config.json", 841),
                ("tokenizer.json", 476_245),
            ],
        ),
        "moonshine-tiny-en" => (
            "a6da1241cd305dcd64eab1edbd615f2bb9aabb95",
            &[
                ("onnx/encoder_model_quantized.onnx", 7_937_661),
                ("onnx/decoder_model_merged_quantized.onnx", 20_243_286),
                ("tokenizer.json", 3_761_754),
            ],
        ),
        _ => return None,
    };
    if spec.files.len() != files.len() {
        return None;
    }
    let url = |relative: &str| {
        format!(
            "https://huggingface.co/{}/resolve/{revision}/{relative}",
            spec.repo_id
        )
    };
    for file in &mut spec.files {
        let (_, len) = files.iter().find(|(path, _)| *path == file.rel_path)?;
        file.approx_bytes = *len;
        file.url = url(&file.rel_path);
    }
    spec.approx_bytes = spec.files.iter().map(|f| f.approx_bytes).sum();
    // Gradium distributes the packs from a different repository than the GGUF.
    if spec.id == PHONON {
        for voice in &mut spec.voices {
            voice.approx_bytes = 256_136;
            voice.url = format!("{PHONON_VOICES}/{}", voice.rel_path);
        }
    } else if spec.id == KOKORO {
        spec.voices
            .retain(|v| KOKORO_PACKS.contains(&v.id.as_str()));
        for voice in &mut spec.voices {
            voice.approx_bytes = 522_240;
            voice.url = url(&voice.rel_path);
        }
    }
    Some(spec)
}

pub fn specs() -> impl Iterator<Item = catalog::VoiceModelSpec> {
    catalog::curated_models().into_iter().filter_map(pin)
}

/// Empty voice is allowed while choosing a pack, never for actual synthesis.
pub fn valid_selection(model: &str, pack: &str) -> bool {
    if model.is_empty() {
        return pack.is_empty();
    }
    specs().any(|s| {
        s.kind == catalog::VoiceModelKind::Tts
            && s.id == model
            && (pack.is_empty() || s.voices.iter().any(|v| v.id == pack))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phone_catalog_is_pinned_complete_and_has_no_custom_or_large_models() {
        let catalog: Vec<_> = specs().collect();
        assert_eq!(catalog.len(), 4);
        for model in &catalog {
            assert!(model.runtime_ready && !model.custom);
            assert!(model.approx_bytes < 100_000_000);
            assert!(
                model
                    .files
                    .iter()
                    .all(|f| f.url.starts_with("https://huggingface.co/")
                        && !f.url.contains("/main/")
                        && f.approx_bytes > 0)
            );
            if model.id == KOKORO {
                assert_eq!(model.voices.len(), 7);
                assert!(
                    model
                        .voices
                        .iter()
                        .all(|v| v.url.ends_with(&format!("/voices/{}.bin", v.id))
                            && valid_selection(KOKORO, &v.id))
                );
            } else if model.id == "phonon-40m-es" {
                assert_eq!(model.approx_bytes, 74_835_991);
                assert_eq!(model.voices.len(), 31);
                assert!(model.files.iter().all(|f| f.url.starts_with(
                    "https://huggingface.co/empyrealworks/Phonon-40M-multilingual/resolve/"
                )));
                for voice in &model.voices {
                    assert!(
                        voice
                            .url
                            .starts_with("https://huggingface.co/gradium/phonon-voices/resolve/")
                    );
                    assert!(!voice.url.contains("/main/"));
                    assert!(
                        voice
                            .url
                            .ends_with(&format!("/voices/{}.safetensors", voice.id))
                    );
                    assert_eq!(voice.approx_bytes, 256_136);
                }
            } else {
                assert!(crate::preferences::stt_supported(&model.id));
            }
        }
        let mut changed = catalog[0].clone();
        changed.files[0].rel_path = "../unexpected.onnx".into();
        assert!(pin(changed).is_none());
    }
}
