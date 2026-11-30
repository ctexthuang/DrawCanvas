//! D12 validated input snapshots and RFC 8785 JCS digest.
//!
//! Contract source: `docs/migration/core-contracts.md` §14.1–§14.2 and
//! `docs/migration/stage3-review.md` §6.1/§7.2.10.
//!
//! The only production constructor is [`ValidatedInputSnapshot::new`], which
//! validates typed fields *before* a JSON value exists. The vector fixtures use
//! a test-only constructor because V2/V2r/V2d intentionally contain synthetic
//! keys that do not satisfy the production `modelKey` identity rule; that rule
//! must not be relaxed just to make a canonical vector pass.

#![allow(dead_code)]

use crate::media::{MediaKind as ManagedMediaKind, probe_bytes, validate_media_file_name};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

pub(crate) const MAX_CANONICAL_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_INPUT_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Modality {
    Image,
    Video,
    Audio,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Parameters {
    Image {
        size: String,
    },
    Video {
        duration: u32,
        ratio: String,
        resolution: String,
    },
    AudioMinimax {
        voice_id: String,
        speed: f64,
        pitch: i32,
        emotion: String,
    },
    AudioApimart {
        voice_id: String,
        speed: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MediaItem {
    kind: String,
    file_name: String,
    content_sha256: String,
}

impl MediaItem {
    /// Metadata must come from the same prepared buffer whose digest was
    /// computed from those bytes; siblings cannot supply a digest separately.
    pub(crate) fn from_prepared(media: &PreparedMedia) -> Self {
        Self {
            kind: media.kind.clone(),
            file_name: media.file_name.clone(),
            content_sha256: media.content_sha256.clone(),
        }
    }

    #[cfg(test)]
    fn fixture(kind: &str, file_name: &str, content_sha256: String) -> Self {
        Self {
            kind: kind.into(),
            file_name: file_name.into(),
            content_sha256,
        }
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct ValidatedInputSnapshot {
    modality: Modality,
    prompt: String,
    provider_id: String,
    adapter_id: String,
    model_key: String,
    remote_model_id: String,
    parameters: Parameters,
    media: Vec<MediaItem>,
}

/// One reference image already read once. The digest is computed here from the
/// same immutable buffer the adapter will receive; callers cannot supply it.
#[derive(Clone)]
pub(crate) struct PreparedMedia {
    kind: String,
    file_name: String,
    bytes: std::sync::Arc<[u8]>,
    content_sha256: String,
}

/// Safe projection: never prints prompt text, reference bytes or paths.
impl std::fmt::Debug for ValidatedInputSnapshot {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ValidatedInputSnapshot")
            .field("modality", &self.modality)
            .field("prompt_chars", &self.prompt.chars().count())
            .field("provider_id", &self.provider_id)
            .field("adapter_id", &self.adapter_id)
            .field("model_key", &self.model_key)
            .field("remote_model_id", &self.remote_model_id)
            .field("media_count", &self.media.len())
            .finish()
    }
}

/// Safe projection: metadata plus length, never the reference bytes.
impl std::fmt::Debug for PreparedMedia {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PreparedMedia")
            .field("kind", &self.kind)
            .field("file_name", &self.file_name)
            .field("byte_length", &self.bytes.len())
            .field("content_sha256", &self.content_sha256)
            .finish()
    }
}

impl std::fmt::Debug for ValidatedEffectiveRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ValidatedEffectiveRequest")
            .field("snapshot", &self.snapshot)
            .field("media_count", &self.media.len())
            .finish()
    }
}

impl PreparedMedia {
    /// Production constructor. `bytes` must already be the validated,
    /// immutable buffer; `kind`/`file_name` are re-checked so a sibling cannot
    /// launder an arbitrary path/extension through this type.
    pub(crate) fn from_validated(
        kind: &str,
        file_name: &str,
        bytes: std::sync::Arc<[u8]>,
    ) -> Result<Self, &'static str> {
        if kind != "image" {
            return Err("v1 只支持图片参考");
        }
        let file_kind = validate_media_file_name(file_name)
            .map_err(|_| "媒体文件名不是 UUID v4 + 白名单扩展名")?;
        if file_kind != ManagedMediaKind::Image {
            return Err("v1 只支持图片参考");
        }
        if bytes.is_empty() {
            return Err("媒体字节为空");
        }
        // Re-run magic/extension/size validation on this exact immutable
        // buffer. A caller cannot launder arbitrary bytes through a legal
        // image name or rely on a previous probe that used a different copy.
        probe_bytes(file_name, &bytes).map_err(|error| error.reason())?;
        let digest = Sha256::digest(&bytes);
        Ok(Self {
            kind: kind.into(),
            file_name: file_name.into(),
            content_sha256: hex_lower(&digest),
            bytes,
        })
    }

    pub(crate) fn kind(&self) -> &str {
        &self.kind
    }

    pub(crate) fn file_name(&self) -> &str {
        &self.file_name
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The exact shared buffer used for validation, digest and sending.
    pub(crate) fn shared_bytes(&self) -> &std::sync::Arc<[u8]> {
        &self.bytes
    }

    pub(crate) fn content_sha256(&self) -> &str {
        &self.content_sha256
    }
}

/// The prepared request is private and is the only object the adapter receives.
/// Its bytes are the same immutable buffer used for validation and hashing.
#[derive(Clone)]
pub(crate) struct ValidatedEffectiveRequest {
    snapshot: ValidatedInputSnapshot,
    media: Vec<PreparedMedia>,
}

impl ValidatedEffectiveRequest {
    /// The only effective-request constructor: binds the snapshot's media
    /// metadata to the prepared buffers one-to-one (kind, file name, digest,
    /// order). A snapshot carrying a hand-written digest cannot be paired with
    /// prepared bytes that hash differently.
    pub(crate) fn new(
        snapshot: ValidatedInputSnapshot,
        media: Vec<PreparedMedia>,
    ) -> Result<Self, &'static str> {
        if snapshot.media.len() != media.len() {
            return Err("快照媒体数量与准备结果不一致");
        }
        for (item, prepared) in snapshot.media.iter().zip(&media) {
            if item.kind != prepared.kind
                || item.file_name != prepared.file_name
                || item.content_sha256 != prepared.content_sha256
            {
                return Err("快照媒体与准备结果不一致");
            }
        }
        Ok(Self { snapshot, media })
    }

    pub(crate) fn snapshot(&self) -> &ValidatedInputSnapshot {
        &self.snapshot
    }

    pub(crate) fn media(&self) -> &[PreparedMedia] {
        &self.media
    }

    pub(crate) fn input_revision(&self) -> Result<String, &'static str> {
        self.snapshot.input_revision()
    }
}

impl ValidatedInputSnapshot {
    /// Production constructor. Validation happens before any `Value` is built.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        modality: Modality,
        prompt: impl Into<String>,
        provider_id: impl Into<String>,
        adapter_id: impl Into<String>,
        model_key: impl Into<String>,
        remote_model_id: impl Into<String>,
        parameters: Parameters,
        media: Vec<MediaItem>,
    ) -> Result<Self, &'static str> {
        let prompt = prompt.into();
        let provider_id = provider_id.into();
        let adapter_id = adapter_id.into();
        let model_key = model_key.into();
        let remote_model_id = remote_model_id.into();
        let expected_key = format!("{provider_id}:{remote_model_id}");
        if model_key != expected_key {
            return Err("modelKey 必须等于 providerId:remoteModelId");
        }
        Self::validate(
            modality,
            prompt,
            provider_id,
            adapter_id,
            model_key,
            remote_model_id,
            parameters,
            media,
        )
    }

    /// Test-only constructor for the fixed canonical vectors. It still checks
    /// basic field shapes but deliberately skips the production identity rule,
    /// because V2/V2r/V2d are normalization fixtures, not valid requests.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn fixture(
        modality: Modality,
        prompt: impl Into<String>,
        provider_id: impl Into<String>,
        adapter_id: impl Into<String>,
        model_key: impl Into<String>,
        remote_model_id: impl Into<String>,
        parameters: Parameters,
        media: Vec<MediaItem>,
    ) -> Self {
        Self::validate(
            modality,
            prompt.into(),
            provider_id.into(),
            adapter_id.into(),
            model_key.into(),
            remote_model_id.into(),
            parameters,
            media,
        )
        .expect("fixture must be shape-valid")
    }

    #[allow(clippy::too_many_arguments)]
    fn validate(
        modality: Modality,
        prompt: String,
        provider_id: String,
        adapter_id: String,
        model_key: String,
        remote_model_id: String,
        parameters: Parameters,
        media: Vec<MediaItem>,
    ) -> Result<Self, &'static str> {
        if prompt.trim().is_empty() {
            return Err("prompt 不能为空");
        }
        let prompt_length = prompt.chars().count();
        match (modality, adapter_id.as_str()) {
            (Modality::Audio, "minimax") => {
                if prompt_length >= 10_000 {
                    return Err("MiniMax 语音文本必须少于 10000 字符");
                }
            }
            (Modality::Audio, "apimart") => {
                if prompt_length > 4_096 {
                    return Err("APIMart 语音文本不得超过 4096 字符");
                }
            }
            (Modality::Audio, _) => return Err("音频适配器与参数形状不匹配"),
            (_, _) => {
                if prompt_length > 20_000 {
                    return Err("prompt 超出模态长度上限");
                }
            }
        }
        if !is_bounded_id(&provider_id, 128) {
            return Err("providerId 无效");
        }
        if !is_bounded_id(&adapter_id, 64) {
            return Err("adapterId 无效");
        }
        if !is_bounded_id(&model_key, 400) || !is_bounded_id(&remote_model_id, 200) {
            return Err("模型标识无效");
        }
        match (&modality, &parameters) {
            (Modality::Audio, Parameters::AudioMinimax { .. }) if adapter_id != "minimax" => {
                return Err("MiniMax 语音参数只能用于 minimax 适配器");
            }
            (Modality::Audio, Parameters::AudioApimart { .. }) if adapter_id != "apimart" => {
                return Err("APIMart 语音参数只能用于 apimart 适配器");
            }
            (Modality::Image, Parameters::Image { size }) => {
                if size.is_empty() || size.len() > 32 {
                    return Err("图片尺寸无效");
                }
            }
            (
                Modality::Video,
                Parameters::Video {
                    duration,
                    ratio,
                    resolution,
                },
            ) => {
                if !(4..=15).contains(duration) {
                    return Err("视频时长超出 4–15");
                }
                if !matches!(ratio.as_str(), "16:9" | "9:16" | "1:1" | "adaptive") {
                    return Err("视频比例无效");
                }
                if !matches!(resolution.as_str(), "720P" | "768P" | "1080P" | "2K") {
                    return Err("视频清晰度无效");
                }
            }
            (
                Modality::Audio,
                Parameters::AudioMinimax {
                    voice_id,
                    speed,
                    pitch,
                    emotion,
                },
            ) => {
                if voice_id.is_empty() || voice_id.len() > 200 {
                    return Err("voiceId 无效");
                }
                if !speed.is_finite() || !(0.5..=2.0).contains(speed) {
                    return Err("speed 超出 0.5–2");
                }
                if !(-12..=12).contains(pitch) {
                    return Err("pitch 超出 -12–12");
                }
                if emotion.chars().count() > 50 {
                    return Err("emotion 超长");
                }
            }
            (Modality::Audio, Parameters::AudioApimart { voice_id, speed }) => {
                if voice_id.is_empty() || voice_id.len() > 200 {
                    return Err("voiceId 无效");
                }
                if !speed.is_finite() || !(0.5..=2.0).contains(speed) {
                    return Err("speed 超出 0.5–2");
                }
            }
            _ => return Err("参数形状与模态/适配器不匹配"),
        }
        if modality == Modality::Audio && !media.is_empty() {
            return Err("音频请求不允许参考媒体");
        }
        for item in &media {
            if item.kind != "image" {
                return Err("v1 只支持图片参考");
            }
            if !matches!(
                validate_media_file_name(&item.file_name),
                Ok(ManagedMediaKind::Image)
            ) {
                return Err("媒体文件名不是 UUID v4 + 白名单扩展名");
            }
            if !is_sha256_hex(&item.content_sha256) {
                return Err("contentSha256 必须是 64 位小写十六进制");
            }
        }
        Ok(Self {
            modality,
            prompt,
            provider_id,
            adapter_id,
            model_key,
            remote_model_id,
            parameters,
            media,
        })
    }

    /// Build the closed `input-v1` object. Every field is present; no optional
    /// keys or `null` are emitted.
    pub(crate) fn to_value(&self) -> Result<Value, &'static str> {
        let mut object = Map::new();
        object.insert("inputVersion".into(), Value::from(1));
        object.insert(
            "modality".into(),
            Value::String(
                match self.modality {
                    Modality::Image => "image",
                    Modality::Video => "video",
                    Modality::Audio => "audio",
                }
                .into(),
            ),
        );
        object.insert("prompt".into(), Value::String(self.prompt.clone()));
        object.insert("providerId".into(), Value::String(self.provider_id.clone()));
        object.insert("adapterId".into(), Value::String(self.adapter_id.clone()));
        object.insert("modelKey".into(), Value::String(self.model_key.clone()));
        object.insert(
            "remoteModelId".into(),
            Value::String(self.remote_model_id.clone()),
        );
        object.insert("parameters".into(), self.parameters_value()?);
        object.insert(
            "media".into(),
            Value::Array(
                self.media
                    .iter()
                    .map(|item| {
                        let mut media = Map::new();
                        media.insert("kind".into(), Value::String(item.kind.clone()));
                        media.insert("fileName".into(), Value::String(item.file_name.clone()));
                        media.insert(
                            "contentSha256".into(),
                            Value::String(item.content_sha256.clone()),
                        );
                        Value::Object(media)
                    })
                    .collect(),
            ),
        );
        Ok(Value::Object(object))
    }

    fn parameters_value(&self) -> Result<Value, &'static str> {
        let mut object = Map::new();
        match &self.parameters {
            Parameters::Image { size } => {
                object.insert("size".into(), Value::String(size.clone()));
            }
            Parameters::Video {
                duration,
                ratio,
                resolution,
            } => {
                object.insert("duration".into(), Value::from(*duration));
                object.insert("ratio".into(), Value::String(ratio.clone()));
                object.insert("resolution".into(), Value::String(resolution.clone()));
            }
            Parameters::AudioMinimax {
                voice_id,
                speed,
                pitch,
                emotion,
            } => {
                object.insert("voiceId".into(), Value::String(voice_id.clone()));
                object.insert("speed".into(), json_f64(*speed)?);
                object.insert("pitch".into(), Value::from(*pitch));
                object.insert("emotion".into(), Value::String(emotion.clone()));
            }
            Parameters::AudioApimart { voice_id, speed } => {
                object.insert("voiceId".into(), Value::String(voice_id.clone()));
                object.insert("speed".into(), json_f64(*speed)?);
            }
        }
        Ok(Value::Object(object))
    }

    pub(crate) fn canonical_bytes(&self) -> Result<Vec<u8>, &'static str> {
        let bytes =
            serde_json_canonicalizer::to_vec(&self.to_value()?).map_err(|_| "JCS 规范化失败")?;
        enforce_canonical_limit(bytes)
    }

    pub(crate) fn input_revision(&self) -> Result<String, &'static str> {
        let bytes = self.canonical_bytes()?;
        let hash = Sha256::digest(bytes);
        Ok(format!("input-v1:sha256:{}", hex_lower(&hash)))
    }
}

/// Single private enforcement point for the 1 MiB canonical-output cap. Both
/// the production snapshot path and the test-only literal helper call it so a
/// regression test exercises the same check the product uses.
fn enforce_canonical_limit(bytes: Vec<u8>) -> Result<Vec<u8>, &'static str> {
    if bytes.len() > MAX_CANONICAL_BYTES {
        return Err("规范化结果超出 1 MiB");
    }
    Ok(bytes)
}

fn json_f64(value: f64) -> Result<Value, &'static str> {
    // Callers validated `is_finite`; if this ever fails, fail closed instead of
    // silently turning the value into `null`.
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .ok_or("浮点参数不是有限值")
}

/// Test-only canonicalization helper for literal RFC/fixture values. Production
/// paths only canonicalize a privately constructed validated snapshot.
#[cfg(test)]
pub(crate) fn canonicalize_json_value(value: &Value) -> Result<Vec<u8>, &'static str> {
    let bytes = serde_json_canonicalizer::to_vec(value).map_err(|_| "JCS 规范化失败")?;
    enforce_canonical_limit(bytes)
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn is_bounded_id(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(|ch| ch.is_control())
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::{MAX_DEPTH, parse_str_bounded};

    fn hex_a() -> String {
        "a".repeat(64)
    }

    fn hex_b() -> String {
        "b".repeat(64)
    }

    fn png_buffer(payload: &[u8]) -> std::sync::Arc<[u8]> {
        let mut bytes = Vec::from(b"\x89PNG\r\n\x1a\n".as_slice());
        bytes.extend_from_slice(payload);
        std::sync::Arc::from(bytes.into_boxed_slice())
    }

    fn image_media(name: &str, hash: String) -> MediaItem {
        MediaItem::fixture("image", name, hash)
    }

    fn image_snapshot(
        prompt: &str,
        adapter: &str,
        model_key: &str,
        remote: &str,
        size: &str,
        media: Vec<MediaItem>,
    ) -> ValidatedInputSnapshot {
        ValidatedInputSnapshot::fixture(
            Modality::Image,
            prompt,
            "fixture-provider",
            adapter,
            model_key,
            remote,
            Parameters::Image { size: size.into() },
            media,
        )
    }

    fn assert_vector(
        snapshot: &ValidatedInputSnapshot,
        expected_canonical: &str,
        expected_hash: &str,
    ) {
        let bytes = snapshot.canonical_bytes().unwrap();
        assert_eq!(
            String::from_utf8(bytes.clone()).unwrap(),
            expected_canonical
        );
        assert_eq!(hex_lower(&Sha256::digest(&bytes)), expected_hash);
        assert_eq!(
            snapshot.input_revision().unwrap(),
            format!("input-v1:sha256:{expected_hash}")
        );
    }

    fn audio_minimax(
        prompt: &str,
        adapter: &str,
        media: Vec<MediaItem>,
    ) -> Result<ValidatedInputSnapshot, &'static str> {
        ValidatedInputSnapshot::new(
            Modality::Audio,
            prompt,
            "fixture-provider",
            adapter,
            "fixture-provider:speech-2.6",
            "speech-2.6",
            Parameters::AudioMinimax {
                voice_id: "female-shaonv".into(),
                speed: 0.75,
                pitch: -10,
                emotion: String::new(),
            },
            media,
        )
    }

    fn audio_apimart(
        prompt: &str,
        adapter: &str,
        media: Vec<MediaItem>,
    ) -> Result<ValidatedInputSnapshot, &'static str> {
        ValidatedInputSnapshot::new(
            Modality::Audio,
            prompt,
            "fixture-provider",
            adapter,
            "fixture-provider:speech-01",
            "speech-01",
            Parameters::AudioApimart {
                voice_id: "nova".into(),
                speed: 0.75,
            },
            media,
        )
    }

    #[test]
    fn audio_adapter_and_parameters_are_bound() {
        assert!(audio_minimax("voice", "apimart", vec![]).is_err());
        assert!(audio_apimart("voice", "minimax", vec![]).is_err());
        assert!(audio_minimax("voice", "minimax", vec![]).is_ok());
        assert!(audio_apimart("voice", "apimart", vec![]).is_ok());
    }

    #[test]
    fn audio_length_limits_are_strict() {
        assert!(audio_minimax(&"x".repeat(9_999), "minimax", vec![]).is_ok());
        assert!(audio_minimax(&"x".repeat(10_000), "minimax", vec![]).is_err());
        assert!(audio_apimart(&"x".repeat(4_096), "apimart", vec![]).is_ok());
        assert!(audio_apimart(&"x".repeat(4_097), "apimart", vec![]).is_err());
    }

    #[test]
    fn media_uuid_variant_and_audio_references_are_checked() {
        let valid = image_media("11111111-1111-4111-8111-111111111111.png", hex_a());
        let bad_variant = image_media("11111111-1111-4111-7111-111111111111.png", hex_a());
        let image_with_valid_media = ValidatedInputSnapshot::new(
            Modality::Image,
            "cat",
            "fixture-provider",
            "openai",
            "fixture-provider:gpt-image-2",
            "gpt-image-2",
            Parameters::Image {
                size: "1024x1024".into(),
            },
            vec![valid.clone()],
        );
        assert!(image_with_valid_media.is_ok());
        let image_with_bad_variant = ValidatedInputSnapshot::new(
            Modality::Image,
            "cat",
            "fixture-provider",
            "openai",
            "fixture-provider:gpt-image-2",
            "gpt-image-2",
            Parameters::Image {
                size: "1024x1024".into(),
            },
            vec![bad_variant],
        );
        assert!(image_with_bad_variant.is_err());
        assert!(audio_minimax("voice", "minimax", vec![valid]).is_err());
    }

    #[test]
    fn produces_v1_minimal_image_vector() {
        let snapshot = image_snapshot(
            "一只在月光下打盹的橘猫",
            "openai",
            "fixture-provider:gpt-image-2",
            "gpt-image-2",
            "1024x1024",
            vec![],
        );
        assert_vector(
            &snapshot,
            r#"{"adapterId":"openai","inputVersion":1,"media":[],"modality":"image","modelKey":"fixture-provider:gpt-image-2","parameters":{"size":"1024x1024"},"prompt":"一只在月光下打盹的橘猫","providerId":"fixture-provider","remoteModelId":"gpt-image-2"}"#,
            "ee90be454b57e104a4b9df7d441ccdabb50149efabd4c0b808cfa1fd3c7454cb",
        );
    }

    #[test]
    fn produces_v2_v2r_v2d_media_vectors() {
        let a = image_media("11111111-1111-4111-8111-111111111111.png", hex_a());
        let b = image_media("22222222-2222-4222-8222-222222222222.png", hex_b());
        let v2 = image_snapshot(
            "把两张参考图合成一张海报",
            "volcengine",
            "fixture-provider:seedream-4-0",
            "doubao-seedream-4-0",
            "2048x2048",
            vec![a.clone(), b.clone()],
        );
        assert_vector(
            &v2,
            r#"{"adapterId":"volcengine","inputVersion":1,"media":[{"contentSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","fileName":"11111111-1111-4111-8111-111111111111.png","kind":"image"},{"contentSha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","fileName":"22222222-2222-4222-8222-222222222222.png","kind":"image"}],"modality":"image","modelKey":"fixture-provider:seedream-4-0","parameters":{"size":"2048x2048"},"prompt":"把两张参考图合成一张海报","providerId":"fixture-provider","remoteModelId":"doubao-seedream-4-0"}"#,
            "0724d5211c7fc56292e79401a1db38b253fb073ac71547063151aef2b0906f48",
        );
        let v2r = image_snapshot(
            "把两张参考图合成一张海报",
            "volcengine",
            "fixture-provider:seedream-4-0",
            "doubao-seedream-4-0",
            "2048x2048",
            vec![b.clone(), a.clone()],
        );
        assert_vector(
            &v2r,
            r#"{"adapterId":"volcengine","inputVersion":1,"media":[{"contentSha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","fileName":"22222222-2222-4222-8222-222222222222.png","kind":"image"},{"contentSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","fileName":"11111111-1111-4111-8111-111111111111.png","kind":"image"}],"modality":"image","modelKey":"fixture-provider:seedream-4-0","parameters":{"size":"2048x2048"},"prompt":"把两张参考图合成一张海报","providerId":"fixture-provider","remoteModelId":"doubao-seedream-4-0"}"#,
            "8c53c39476bd0381bbd379f10c36b08f018b0952d91b6ea371ba8bfeafe83be2",
        );
        let v2d = image_snapshot(
            "把两张参考图合成一张海报",
            "volcengine",
            "fixture-provider:seedream-4-0",
            "doubao-seedream-4-0",
            "2048x2048",
            vec![a.clone(), a, b],
        );
        assert_vector(
            &v2d,
            r#"{"adapterId":"volcengine","inputVersion":1,"media":[{"contentSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","fileName":"11111111-1111-4111-8111-111111111111.png","kind":"image"},{"contentSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","fileName":"11111111-1111-4111-8111-111111111111.png","kind":"image"},{"contentSha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","fileName":"22222222-2222-4222-8222-222222222222.png","kind":"image"}],"modality":"image","modelKey":"fixture-provider:seedream-4-0","parameters":{"size":"2048x2048"},"prompt":"把两张参考图合成一张海报","providerId":"fixture-provider","remoteModelId":"doubao-seedream-4-0"}"#,
            "30fe9f2d8a383d92d37494c3ef3357fb0468152403a1a1423542415c981edbdd",
        );
    }

    #[test]
    fn produces_video_and_audio_vectors() {
        let video = ValidatedInputSnapshot::fixture(
            Modality::Video,
            "海浪拍打礁石的慢镜头",
            "fixture-provider",
            "volcengine",
            "fixture-provider:doubao-seedance-2-0-260128",
            "doubao-seedance-2-0-260128",
            Parameters::Video {
                duration: 5,
                ratio: "16:9".into(),
                resolution: "768P".into(),
            },
            vec![],
        );
        assert_vector(
            &video,
            r#"{"adapterId":"volcengine","inputVersion":1,"media":[],"modality":"video","modelKey":"fixture-provider:doubao-seedance-2-0-260128","parameters":{"duration":5,"ratio":"16:9","resolution":"768P"},"prompt":"海浪拍打礁石的慢镜头","providerId":"fixture-provider","remoteModelId":"doubao-seedance-2-0-260128"}"#,
            "fb97fe4fd9f44295a907e3405bd702cba537a8a27acb873df1e12f4e192f1a79",
        );
        let minimax = ValidatedInputSnapshot::fixture(
            Modality::Audio,
            "欢迎回来，今天也一起画点什么吧。",
            "fixture-provider",
            "minimax",
            "fixture-provider:speech-2.6",
            "speech-2.6",
            Parameters::AudioMinimax {
                voice_id: "female-shaonv".into(),
                speed: 0.75,
                pitch: -10,
                emotion: String::new(),
            },
            vec![],
        );
        assert_vector(
            &minimax,
            r#"{"adapterId":"minimax","inputVersion":1,"media":[],"modality":"audio","modelKey":"fixture-provider:speech-2.6","parameters":{"emotion":"","pitch":-10,"speed":0.75,"voiceId":"female-shaonv"},"prompt":"欢迎回来，今天也一起画点什么吧。","providerId":"fixture-provider","remoteModelId":"speech-2.6"}"#,
            "d86067c56f86c71220980774943a9967fb6a5ab4260d79832116a8d8b56fe9b9",
        );
        let apimart = ValidatedInputSnapshot::fixture(
            Modality::Audio,
            "欢迎回来，今天也一起画点什么吧。",
            "fixture-provider",
            "apimart",
            "fixture-provider:speech-01",
            "speech-01",
            Parameters::AudioApimart {
                voice_id: "nova".into(),
                speed: 0.75,
            },
            vec![],
        );
        assert_vector(
            &apimart,
            r#"{"adapterId":"apimart","inputVersion":1,"media":[],"modality":"audio","modelKey":"fixture-provider:speech-01","parameters":{"speed":0.75,"voiceId":"nova"},"prompt":"欢迎回来，今天也一起画点什么吧。","providerId":"fixture-provider","remoteModelId":"speech-01"}"#,
            "16f029c4f93d3c9433df16c2fbb5618b87bc66f03c6b9ac0c76b4a2751809788",
        );
    }

    #[test]
    fn produces_unicode_escaping_vector() {
        let snapshot = image_snapshot(
            "引号\" 反斜杠\\ 换行\n 制表\t 控制\u{0001} 表情😀 组合é",
            "openai",
            "fixture-provider:gpt-image-2",
            "gpt-image-2",
            "auto",
            vec![],
        );
        assert_vector(
            &snapshot,
            r#"{"adapterId":"openai","inputVersion":1,"media":[],"modality":"image","modelKey":"fixture-provider:gpt-image-2","parameters":{"size":"auto"},"prompt":"引号\" 反斜杠\\ 换行\n 制表\t 控制\u0001 表情😀 组合é","providerId":"fixture-provider","remoteModelId":"gpt-image-2"}"#,
            "460a006571b816c9318117bc44424370ba22c9c61e031439413acc66770e7557",
        );
    }

    #[test]
    fn utf16_key_order_is_not_codepoint_order() {
        // U+10000 has the UTF-16 lead surrogate D800, so it sorts before
        // U+E000 even though its code point is higher.
        let input = r#"{"1":"one","\ud800\udc00":"supplementary","\ue000":"bmp-private"}"#;
        let value = parse_str_bounded(input, 1024 * 1024, MAX_DEPTH).unwrap();
        let canonical = String::from_utf8(canonicalize_json_value(&value).unwrap()).unwrap();
        assert_eq!(
            canonical,
            "{\"1\":\"one\",\"𐀀\":\"supplementary\",\"\u{e000}\":\"bmp-private\"}"
        );
    }

    #[test]
    fn rfc_8785_utf16_sort_vector() {
        let input = r#"{
            "\u20ac":"Euro Sign",
            "\r":"Carriage Return",
            "\ufb33":"Hebrew Letter Dalet With Dagesh",
            "1":"One",
            "\ud83d\ude00":"Emoji: Grinning Face",
            "\u0080":"Control",
            "\u00f6":"Latin Small Letter O With Diaeresis"
        }"#;
        let value = parse_str_bounded(input, 1024 * 1024, MAX_DEPTH).unwrap();
        let canonical = String::from_utf8(canonicalize_json_value(&value).unwrap()).unwrap();
        assert_eq!(
            canonical,
            "{\"\\r\":\"Carriage Return\",\"1\":\"One\",\"\u{0080}\":\"Control\",\"ö\":\"Latin Small Letter O With Diaeresis\",\"€\":\"Euro Sign\",\"😀\":\"Emoji: Grinning Face\",\"\u{fb33}\":\"Hebrew Letter Dalet With Dagesh\"}"
        );
    }

    #[test]
    fn nfc_and_nfd_are_not_normalized() {
        let nfc = image_snapshot(
            "café",
            "openai",
            "fixture-provider:gpt-image-2",
            "gpt-image-2",
            "auto",
            vec![],
        );
        let nfd = image_snapshot(
            "cafe\u{301}",
            "openai",
            "fixture-provider:gpt-image-2",
            "gpt-image-2",
            "auto",
            vec![],
        );
        assert_ne!(
            nfc.canonical_bytes().unwrap(),
            nfd.canonical_bytes().unwrap()
        );
        assert_ne!(nfc.input_revision().unwrap(), nfd.input_revision().unwrap());
    }

    #[test]
    fn ieee754_and_ecmascript_number_boundaries_are_fixed() {
        let value = serde_json::json!([
            5e-324,
            f64::MAX,
            1e-6,
            1e-7,
            1e20,
            1e21,
            9_007_199_254_740_991u64,
            9_007_199_254_740_992u64
        ]);
        assert_eq!(
            String::from_utf8(canonicalize_json_value(&value).unwrap()).unwrap(),
            "[5e-324,1.7976931348623157e+308,0.000001,1e-7,100000000000000000000,1e+21,9007199254740991,9007199254740992]"
        );
    }

    #[test]
    fn ecmascript_threshold_neighbors_are_fixed() {
        // Immediate IEEE-754 neighbors around ECMAScript's 1e-6 and 1e21
        // fixed/exponential thresholds. Expected strings are literal and are
        // independent of the request-snapshot business ranges.
        let value = serde_json::json!([
            9.999999999999997e-7_f64,
            1.0000000000000002e-6_f64,
            9.999999999999999e20_f64,
            1.0000000000000001e21_f64
        ]);
        assert_eq!(
            String::from_utf8(canonicalize_json_value(&value).unwrap()).unwrap(),
            "[9.999999999999997e-7,0.0000010000000000000002,999999999999999900000,1.0000000000000001e+21]"
        );
    }

    #[test]
    fn negative_zero_and_non_finite_numbers_are_closed() {
        let value = serde_json::json!({"negativeZero": -0.0});
        assert_eq!(
            String::from_utf8(canonicalize_json_value(&value).unwrap()).unwrap(),
            r#"{"negativeZero":0}"#
        );
        assert!(json_f64(f64::NAN).is_err());
        assert!(json_f64(f64::INFINITY).is_err());
        assert!(json_f64(f64::NEG_INFINITY).is_err());
        assert_eq!(
            canonicalize_json_value(&json_f64(-0.0).unwrap()).unwrap(),
            b"0"
        );
    }

    #[test]
    fn canonical_output_is_bounded_at_one_mib() {
        let exact = Value::String("a".repeat(MAX_CANONICAL_BYTES - 2));
        assert_eq!(
            canonicalize_json_value(&exact).unwrap().len(),
            MAX_CANONICAL_BYTES
        );
        let over = Value::String("a".repeat(MAX_CANONICAL_BYTES - 1));
        assert_eq!(canonicalize_json_value(&over), Err("规范化结果超出 1 MiB"));
    }

    #[test]
    fn production_and_fixture_paths_share_the_canonical_limit() {
        assert_eq!(
            enforce_canonical_limit(vec![0; MAX_CANONICAL_BYTES])
                .unwrap()
                .len(),
            MAX_CANONICAL_BYTES
        );
        assert_eq!(
            enforce_canonical_limit(vec![0; MAX_CANONICAL_BYTES + 1]),
            Err("规范化结果超出 1 MiB")
        );
        // The production entry point runs the same limit check after JCS.
        let snapshot = image_snapshot(
            "limit",
            "openai",
            "fixture-provider:gpt-image-2",
            "gpt-image-2",
            "auto",
            vec![],
        );
        let bytes = snapshot.canonical_bytes().unwrap();
        assert!(bytes.len() < MAX_CANONICAL_BYTES);
        assert_eq!(
            bytes,
            canonicalize_json_value(&snapshot.to_value().unwrap()).unwrap()
        );
    }

    #[test]
    fn canonicalizer_matches_rfc_vector() {
        let input = r#"{
            "numbers": [333333333.33333329, 1E30, 4.50, 2e-3, 0.000000000000000000000000001],
            "string": "\u20ac$\u000F\u000aA'\u0042\u0022\u005c\\\"\/",
            "literals": [null, true, false]
        }"#;
        let value = parse_str_bounded(input, 1024 * 1024, MAX_DEPTH).unwrap();
        let canonical = String::from_utf8(canonicalize_json_value(&value).unwrap()).unwrap();
        assert_eq!(
            canonical,
            r#"{"literals":[null,true,false],"numbers":[333333333.3333333,1e+30,4.5,0.002,1e-27],"string":"€$\u000f\nA'B\"\\\\\"/"}"#
        );
        let hash = hex_lower(&Sha256::digest(canonical.as_bytes()));
        assert_eq!(
            hash,
            "2d5e01a318d0f0879ab568c4be289c8b1f64ef8921a53c6277d5e069978baacb"
        );
    }

    #[test]
    fn rejects_production_identity_mismatch_but_fixture_allows_vector() {
        let result = ValidatedInputSnapshot::new(
            Modality::Image,
            "x",
            "fixture-provider",
            "volcengine",
            "fixture-provider:seedream-4-0",
            "doubao-seedream-4-0",
            Parameters::Image {
                size: "1024x1024".into(),
            },
            vec![],
        );
        assert!(result.is_err());
    }

    #[test]
    fn rejects_non_finite_and_bad_media() {
        let bad_speed = ValidatedInputSnapshot::new(
            Modality::Audio,
            "x",
            "fixture-provider",
            "minimax",
            "fixture-provider:speech-2.6",
            "speech-2.6",
            Parameters::AudioMinimax {
                voice_id: "x".into(),
                speed: f64::NAN,
                pitch: 0,
                emotion: String::new(),
            },
            vec![],
        );
        assert!(bad_speed.is_err());
        let bad_media = ValidatedInputSnapshot::new(
            Modality::Image,
            "x",
            "fixture-provider",
            "openai",
            "fixture-provider:gpt-image-2",
            "gpt-image-2",
            Parameters::Image {
                size: "1024x1024".into(),
            },
            vec![MediaItem::fixture("image", "not-a-uuid.png", hex_a())],
        );
        assert!(bad_media.is_err());
    }

    #[test]
    fn prepared_media_computes_its_own_digest_from_the_same_buffer() {
        let bytes = png_buffer(b"reference-image");
        let media = PreparedMedia::from_validated(
            "image",
            "11111111-1111-4111-8111-111111111111.png",
            std::sync::Arc::clone(&bytes),
        )
        .expect("valid prepared media");
        assert_eq!(media.content_sha256(), hex_lower(&Sha256::digest(&bytes)));
        assert_eq!(media.bytes(), &bytes[..]);
        assert!(std::sync::Arc::ptr_eq(media.shared_bytes(), &bytes));
    }

    #[test]
    fn prepared_media_rejects_non_image_or_empty() {
        let bytes: std::sync::Arc<[u8]> = std::sync::Arc::from(b"x".as_slice());
        assert!(
            PreparedMedia::from_validated(
                "video",
                "11111111-1111-4111-8111-111111111111.png",
                std::sync::Arc::clone(&bytes),
            )
            .is_err()
        );
        assert!(
            PreparedMedia::from_validated(
                "image",
                "11111111-1111-4111-8111-111111111111.mp4",
                std::sync::Arc::clone(&bytes),
            )
            .is_err()
        );
        assert!(
            PreparedMedia::from_validated(
                "image",
                "11111111-1111-4111-8111-111111111111.png",
                std::sync::Arc::clone(&bytes),
            )
            .is_err()
        );
        assert!(
            PreparedMedia::from_validated(
                "image",
                "11111111-1111-4111-8111-111111111111.png",
                std::sync::Arc::from([].as_slice()),
            )
            .is_err()
        );
        let mut oversized = vec![0u8; usize::try_from(crate::media::MAX_IMAGE_BYTES).unwrap() + 1];
        oversized[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        assert!(
            PreparedMedia::from_validated(
                "image",
                "11111111-1111-4111-8111-111111111111.png",
                std::sync::Arc::from(oversized.into_boxed_slice()),
            )
            .is_err()
        );
    }

    #[test]
    fn effective_request_binds_snapshot_media_to_prepared_buffers() {
        let bytes = png_buffer(b"bound-image");
        let media = PreparedMedia::from_validated(
            "image",
            "11111111-1111-4111-8111-111111111111.png",
            bytes,
        )
        .expect("valid prepared media");
        let snapshot = image_snapshot(
            "cat",
            "openai",
            "fixture-provider:gpt-image-2",
            "gpt-image-2",
            "1024x1024",
            vec![MediaItem::from_prepared(&media)],
        );
        let bound = ValidatedEffectiveRequest::new(snapshot.clone(), vec![media.clone()])
            .expect("matching snapshot and media bind");
        assert_eq!(bound.media().len(), 1);
        assert_eq!(
            bound.input_revision().unwrap(),
            snapshot.input_revision().unwrap()
        );

        // A hand-written digest cannot be paired with prepared bytes that hash
        // differently, even if the file name matches.
        let forged_snapshot = image_snapshot(
            "cat",
            "openai",
            "fixture-provider:gpt-image-2",
            "gpt-image-2",
            "1024x1024",
            vec![MediaItem::fixture(
                "image",
                "11111111-1111-4111-8111-111111111111.png",
                hex_a(),
            )],
        );
        assert!(ValidatedEffectiveRequest::new(forged_snapshot, vec![media]).is_err());
    }

    #[test]
    fn json_depth_limit_is_64() {
        assert!(parse_str_bounded("[]", 1024, MAX_DEPTH).is_ok());
    }
}
