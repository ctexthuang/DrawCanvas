//! Media file validation and container/codec probing (no decoding).
//!
//! Contract source: `docs/migration/core-contracts.md` §4.7.
//!
//! Scope:
//! - file name must be `{uuid-v4}.{png|jpg|webp|mp4|webm|mp3|wav}`;
//! - size caps: image 25 MB, video 300 MB, audio 50 MB;
//! - magic bytes must match the extension;
//! - container and (best effort) codec are reported for the stage-2 media
//!   report. This is **not** proof that the platform can play the file; actual
//!   decode/playback/seek evidence is recorded in `platform-spikes.md`.
//!
//! Known limits of the spiky probe:
//! - MP4 `moov` may sit after the first 64 KiB (non-faststart files). Small
//!   files are read whole; large ones report `codec = None` instead of guessing.
//! - WebM/Matroska is parsed with a bounded EBML walk for `DocType`/`CodecID`;
//!   it is not a full demuxer.
//! - `mp4a` is reported as "AAC"; object-type inspection inside `esds` is left
//!   to the real adapter.

use crate::error::{DesktopError, ErrorCode};
use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

pub const MAX_IMAGE_BYTES: u64 = 25 * 1024 * 1024;
pub const MAX_VIDEO_BYTES: u64 = 300 * 1024 * 1024;
pub const MAX_AUDIO_BYTES: u64 = 50 * 1024 * 1024;
pub const MAX_REFERENCE_IMAGES: usize = 16;
pub const MAX_REFERENCE_IMAGE_BYTES_TOTAL: u64 = 45 * 1024 * 1024;

const VIDEO_HEADER_READ_LIMIT: u64 = 64 * 1024;
const VIDEO_WHOLE_FILE_LIMIT: u64 = 16 * 1024 * 1024;
const MAX_BOX_DEPTH: usize = 16;
const MAX_EBML_DEPTH: usize = 24;
const MAX_STSD_ENTRIES: u32 = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
}

impl MediaKind {
    pub fn max_bytes(self) -> u64 {
        match self {
            MediaKind::Image => MAX_IMAGE_BYTES,
            MediaKind::Video => MAX_VIDEO_BYTES,
            MediaKind::Audio => MAX_AUDIO_BYTES,
        }
    }

    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension.to_ascii_lowercase().as_str() {
            "png" | "jpg" | "webp" => Some(MediaKind::Image),
            "mp4" | "webm" => Some(MediaKind::Video),
            "mp3" | "wav" => Some(MediaKind::Audio),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaProbe {
    pub kind: MediaKind,
    pub container: &'static str,
    pub codec: Option<String>,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaError {
    code: ErrorCode,
    reason: &'static str,
}

impl MediaError {
    fn invalid(reason: &'static str) -> Self {
        Self {
            code: ErrorCode::InvalidFile,
            reason,
        }
    }

    fn io(reason: &'static str) -> Self {
        Self {
            code: ErrorCode::IoError,
            reason,
        }
    }

    pub fn code(&self) -> ErrorCode {
        self.code
    }

    pub fn reason(&self) -> &'static str {
        self.reason
    }

    pub fn to_desktop_error(&self) -> DesktopError {
        DesktopError::new(self.code, None, self.reason)
    }
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason)
    }
}

impl std::error::Error for MediaError {}

/// Validate a generated media file name and return its kind.
///
/// The extension whitelist is exactly the frozen contract: `jpg`, not `jpeg`.
/// Reference-image import accepting `.jpeg` is a separate surface and would
/// need a contract update before being allowed here.
pub fn validate_media_file_name(file_name: &str) -> Result<MediaKind, MediaError> {
    if file_name.is_empty()
        || file_name.len() > 128
        || file_name.contains('/')
        || file_name.contains('\\')
        || file_name.contains('\0')
    {
        return Err(MediaError::invalid("媒体文件名无效"));
    }
    let (stem, extension) = file_name
        .rsplit_once('.')
        .ok_or_else(|| MediaError::invalid("媒体文件缺少扩展名"))?;
    let kind = MediaKind::from_extension(extension)
        .ok_or_else(|| MediaError::invalid("媒体扩展名不在白名单"))?;
    if !is_uuid_v4(stem) {
        return Err(MediaError::invalid("媒体文件名必须是 UUID v4"));
    }
    Ok(kind)
}

fn is_uuid_v4(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate() {
        match index {
            8 | 13 | 18 | 23 => {
                if *byte != b'-' {
                    return false;
                }
            }
            _ => {
                if !byte.is_ascii_hexdigit() {
                    return false;
                }
            }
        }
    }
    bytes[14] == b'4' && matches!(bytes[19], b'8' | b'9' | b'a' | b'b' | b'A' | b'B')
}

pub fn ensure_media_size(kind: MediaKind, bytes: u64) -> Result<(), MediaError> {
    if bytes > kind.max_bytes() {
        return Err(MediaError::invalid("媒体文件超过该类型大小上限"));
    }
    if bytes == 0 {
        return Err(MediaError::invalid("媒体文件为空"));
    }
    Ok(())
}

/// Probe a file on disk. Only the header (or the whole file for small videos)
/// is read; the full media is never loaded into memory here.
pub fn probe_file(path: &Path) -> Result<MediaProbe, MediaError> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| MediaError::invalid("媒体文件名无效"))?;
    let kind = validate_media_file_name(file_name)?;
    let metadata = fs::metadata(path).map_err(|_| MediaError::io("读取媒体文件信息失败"))?;
    if !metadata.is_file() {
        return Err(MediaError::invalid("媒体路径不是普通文件"));
    }
    let length = metadata.len();
    ensure_media_size(kind, length)?;

    let mut file = File::open(path).map_err(|_| MediaError::io("打开媒体文件失败"))?;
    let read_limit = if kind == MediaKind::Video && length <= VIDEO_WHOLE_FILE_LIMIT {
        length
    } else {
        VIDEO_HEADER_READ_LIMIT.min(length)
    };
    let mut bytes = Vec::with_capacity(read_limit as usize);
    file.by_ref()
        .take(read_limit)
        .read_to_end(&mut bytes)
        .map_err(|_| MediaError::io("读取媒体文件头失败"))?;

    let mut probe = probe_bytes(file_name, &bytes)?;
    probe.bytes = length;
    Ok(probe)
}

/// Probe an in-memory header. Used by unit tests and by import validation.
pub fn probe_bytes(file_name: &str, bytes: &[u8]) -> Result<MediaProbe, MediaError> {
    let kind = validate_media_file_name(file_name)?;
    ensure_media_size(kind, bytes.len() as u64)?;

    let detected = detect_container(bytes);
    let Some(detected) = detected else {
        return Err(MediaError::invalid("无法识别的媒体格式"));
    };
    let extension = file_name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    if detected.kind != kind || !extension_matches_container(&extension, detected.container) {
        return Err(MediaError::invalid("媒体扩展名与文件头不一致"));
    }

    let codec = match detected.container {
        "mp4" => join_codecs(mp4_codecs(bytes)),
        "webm" => join_codecs(ebml_codecs(bytes)),
        "mp3" => mp3_codec(bytes),
        "wav" => wav_codec(bytes),
        _ => None,
    };

    Ok(MediaProbe {
        kind,
        container: detected.container,
        codec,
        bytes: bytes.len() as u64,
    })
}

struct Detected {
    kind: MediaKind,
    container: &'static str,
}

fn detect_container(bytes: &[u8]) -> Option<Detected> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(Detected {
            kind: MediaKind::Image,
            container: "png",
        });
    }
    if bytes.starts_with(b"\xFF\xD8\xFF") {
        return Some(Detected {
            kind: MediaKind::Image,
            container: "jpeg",
        });
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(Detected {
            kind: MediaKind::Image,
            container: "webp",
        });
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return Some(Detected {
            kind: MediaKind::Audio,
            container: "wav",
        });
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        return Some(Detected {
            kind: MediaKind::Video,
            container: "mp4",
        });
    }
    if bytes.starts_with(b"\x1A\x45\xDF\xA3") {
        return match ebml_doc_type(bytes).as_deref() {
            Some("webm") => Some(Detected {
                kind: MediaKind::Video,
                container: "webm",
            }),
            Some("matroska") => Some(Detected {
                kind: MediaKind::Video,
                container: "matroska",
            }),
            _ => None,
        };
    }
    if bytes.starts_with(b"ID3") || is_mp3_frame_sync(bytes) {
        return Some(Detected {
            kind: MediaKind::Audio,
            container: "mp3",
        });
    }
    None
}

fn extension_matches_container(extension: &str, container: &str) -> bool {
    match extension {
        "png" => container == "png",
        "jpg" => container == "jpeg",
        "webp" => container == "webp",
        "mp4" => container == "mp4",
        "webm" => container == "webm",
        "mp3" => container == "mp3",
        "wav" => container == "wav",
        _ => false,
    }
}

fn join_codecs(codecs: Vec<String>) -> Option<String> {
    if codecs.is_empty() {
        None
    } else {
        Some(codecs.join(" + "))
    }
}

// ---------------------------------------------------------------------------
// MP4 / ISO BMFF
// ---------------------------------------------------------------------------

fn mp4_codecs(bytes: &[u8]) -> Vec<String> {
    let mut codecs = Vec::new();
    walk_boxes(bytes, 0, bytes.len(), 0, &mut codecs);
    dedupe(codecs)
}

fn walk_boxes(data: &[u8], start: usize, end: usize, depth: usize, codecs: &mut Vec<String>) {
    if depth > MAX_BOX_DEPTH || start >= end {
        return;
    }
    let mut offset = start;
    while offset + 8 <= end {
        let size = u32::from_be_bytes([
            data[offset],
            data[offset + 1],
            data[offset + 2],
            data[offset + 3],
        ]) as u64;
        let kind = &data[offset + 4..offset + 8];
        let (header, box_size): (usize, u64) = match size {
            1 => {
                if offset + 16 > end {
                    return;
                }
                let large = u64::from_be_bytes([
                    data[offset + 8],
                    data[offset + 9],
                    data[offset + 10],
                    data[offset + 11],
                    data[offset + 12],
                    data[offset + 13],
                    data[offset + 14],
                    data[offset + 15],
                ]);
                (16, large)
            }
            0 => (8, (end - offset) as u64),
            _ => (8, size),
        };
        if box_size < header as u64 {
            return;
        }
        let Some(box_end) = (offset as u64).checked_add(box_size) else {
            return;
        };
        if box_end > end as u64 {
            return;
        }
        let payload_start = offset + header;
        let payload_end = box_end as usize;
        match kind {
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" => {
                walk_boxes(data, payload_start, payload_end, depth + 1, codecs);
            }
            b"stsd" => parse_stsd(data, payload_start, payload_end, codecs),
            _ => {}
        }
        offset = payload_end;
    }
}

fn parse_stsd(data: &[u8], start: usize, end: usize, codecs: &mut Vec<String>) {
    if start + 8 > end {
        return;
    }
    let count = u32::from_be_bytes([
        data[start + 4],
        data[start + 5],
        data[start + 6],
        data[start + 7],
    ]);
    let mut offset = start + 8;
    for _ in 0..count.min(MAX_STSD_ENTRIES) {
        if offset + 8 > end {
            return;
        }
        let size = u32::from_be_bytes([
            data[offset],
            data[offset + 1],
            data[offset + 2],
            data[offset + 3],
        ]) as usize;
        if size < 8 || offset + size > end {
            return;
        }
        let fourcc = &data[offset + 4..offset + 8];
        if let Some(name) = mp4_codec_name(fourcc) {
            codecs.push(name.to_string());
        }
        offset += size;
    }
}

fn mp4_codec_name(fourcc: &[u8]) -> Option<&'static str> {
    match fourcc {
        b"avc1" | b"avc3" => Some("H.264"),
        b"hvc1" | b"hev1" => Some("HEVC"),
        b"vp09" => Some("VP9"),
        b"av01" => Some("AV1"),
        b"mp4v" => Some("MPEG-4 Visual"),
        b"mp4a" => Some("AAC"),
        b"Opus" => Some("Opus"),
        b"fLaC" => Some("FLAC"),
        b"alac" => Some("ALAC"),
        b"ac-3" => Some("AC-3"),
        b"ec-3" => Some("E-AC-3"),
        b"twos" | b"sowt" | b"lpcm" => Some("PCM"),
        _ => None,
    }
}

fn dedupe(codecs: Vec<String>) -> Vec<String> {
    let mut unique = Vec::new();
    for codec in codecs {
        if !unique.contains(&codec) {
            unique.push(codec);
        }
    }
    unique
}

// ---------------------------------------------------------------------------
// WebM / Matroska (bounded EBML walk)
// ---------------------------------------------------------------------------

fn ebml_doc_type(bytes: &[u8]) -> Option<String> {
    let mut doc_type = None;
    let mut codecs = Vec::new();
    walk_ebml(bytes, 0, bytes.len(), 0, &mut doc_type, &mut codecs);
    doc_type
}

fn ebml_codecs(bytes: &[u8]) -> Vec<String> {
    let mut doc_type = None;
    let mut codecs = Vec::new();
    walk_ebml(bytes, 0, bytes.len(), 0, &mut doc_type, &mut codecs);
    dedupe(codecs)
}

fn walk_ebml(
    data: &[u8],
    start: usize,
    end: usize,
    depth: usize,
    doc_type: &mut Option<String>,
    codecs: &mut Vec<String>,
) {
    if depth > MAX_EBML_DEPTH || start >= end {
        return;
    }
    let mut offset = start;
    let mut elements = 0usize;
    while offset < end && elements < 10_000 {
        let Some((id, id_len)) = read_ebml_id(data, offset, end) else {
            return;
        };
        let Some((size, size_len, unknown)) = read_ebml_size(data, offset + id_len, end) else {
            return;
        };
        let payload_start = offset + id_len + size_len;
        if payload_start > end {
            return;
        }
        let payload_end = if unknown {
            end
        } else {
            match (payload_start as u64).checked_add(size) {
                Some(end_candidate) if end_candidate <= end as u64 => end_candidate as usize,
                _ => return,
            }
        };
        match id {
            0x4282 => {
                if let Some(value) = read_ascii(data, payload_start, payload_end) {
                    *doc_type = Some(value.to_ascii_lowercase());
                }
            }
            0x86 => {
                if let Some(value) = read_ascii(data, payload_start, payload_end) {
                    codecs.push(webm_codec_name(&value));
                }
            }
            0x1A45_DFA3 | 0x1853_8067 | 0x1654_AE6B | 0xAE => {
                walk_ebml(
                    data,
                    payload_start,
                    payload_end,
                    depth + 1,
                    doc_type,
                    codecs,
                );
            }
            _ => {}
        }
        if payload_end <= offset {
            return;
        }
        offset = payload_end;
        elements += 1;
    }
}

fn read_ebml_id(data: &[u8], start: usize, end: usize) -> Option<(u32, usize)> {
    let first = *data.get(start)?;
    if first == 0 {
        return None;
    }
    let mut length = 1usize;
    let mut mask = 0x80u8;
    while length <= 4 && (first & mask) == 0 {
        mask >>= 1;
        length += 1;
    }
    if length > 4 || start + length > end {
        return None;
    }
    let mut id = 0u32;
    for byte in &data[start..start + length] {
        id = (id << 8) | *byte as u32;
    }
    Some((id, length))
}

/// Returns `(value, encoded_length, is_unknown_size)`.
fn read_ebml_size(data: &[u8], start: usize, end: usize) -> Option<(u64, usize, bool)> {
    let first = *data.get(start)?;
    if first == 0 {
        return None;
    }
    let mut length = 1usize;
    let mut mask = 0x80u8;
    while length <= 8 && (first & mask) == 0 {
        mask >>= 1;
        length += 1;
    }
    if length > 8 || start + length > end {
        return None;
    }
    let mut value = (first & (mask - 1)) as u64;
    let mut all_ones = value == (mask - 1) as u64;
    for byte in &data[start + 1..start + length] {
        value = (value << 8) | *byte as u64;
        if *byte != 0xFF {
            all_ones = false;
        }
    }
    Some((value, length, all_ones))
}

fn read_ascii(data: &[u8], start: usize, end: usize) -> Option<String> {
    if start >= end || end > data.len() {
        return None;
    }
    let value = std::str::from_utf8(&data[start..end]).ok()?;
    let value = value.trim_end_matches(['\0', ' ']);
    if value.is_empty() || !value.chars().all(|ch| ch.is_ascii_graphic()) {
        return None;
    }
    Some(value.to_string())
}

fn webm_codec_name(value: &str) -> String {
    match value {
        "V_VP8" => "VP8".to_string(),
        "V_VP9" => "VP9".to_string(),
        "V_AV1" => "AV1".to_string(),
        "A_OPUS" => "Opus".to_string(),
        "A_VORBIS" => "Vorbis".to_string(),
        "A_AAC" => "AAC".to_string(),
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// MP3 / WAV
// ---------------------------------------------------------------------------

fn is_mp3_frame_sync(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0
}

fn mp3_codec(bytes: &[u8]) -> Option<String> {
    let mut offset = 0usize;
    if bytes.starts_with(b"ID3") && bytes.len() >= 10 {
        let size = ((bytes[6] as usize & 0x7F) << 21)
            | ((bytes[7] as usize & 0x7F) << 14)
            | ((bytes[8] as usize & 0x7F) << 7)
            | (bytes[9] as usize & 0x7F);
        let footer = if bytes[5] & 0x10 != 0 { 10 } else { 0 };
        offset = (10 + size + footer).min(bytes.len());
    }
    let search_end = (offset + 4096).min(bytes.len());
    let mut index = offset;
    while index + 4 <= search_end {
        if bytes[index] == 0xFF
            && (bytes[index + 1] & 0xE0) == 0xE0
            && let Some(codec) = parse_mp3_frame(&bytes[index..index + 4])
        {
            return Some(codec);
        }
        index += 1;
    }
    None
}

fn parse_mp3_frame(header: &[u8]) -> Option<String> {
    let version = match (header[1] >> 3) & 0x03 {
        0 => "MPEG-2.5",
        2 => "MPEG-2",
        3 => "MPEG-1",
        _ => return None,
    };
    let layer = match (header[1] >> 1) & 0x03 {
        1 => "Layer III",
        2 => "Layer II",
        3 => "Layer I",
        _ => return None,
    };
    let bitrate_index = (header[2] >> 4) & 0x0F;
    let sample_rate_index = (header[2] >> 2) & 0x03;
    if bitrate_index == 0 || bitrate_index == 0x0F || sample_rate_index == 0x03 {
        return None;
    }
    Some(format!("{version} {layer}"))
}

fn wav_codec(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut offset = 12usize;
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let payload_start = offset + 8;
        let payload_end = payload_start.checked_add(size)?;
        if payload_end > bytes.len() {
            return None;
        }
        if id == b"fmt " && size >= 16 {
            let format = u16::from_le_bytes([bytes[payload_start], bytes[payload_start + 1]]);
            let bits = u16::from_le_bytes([bytes[payload_start + 14], bytes[payload_start + 15]]);
            let name = if format == 0xFFFE && size >= 40 {
                let sub_format =
                    u16::from_le_bytes([bytes[payload_start + 24], bytes[payload_start + 25]]);
                wav_format_name(sub_format)
            } else {
                wav_format_name(format)
            };
            return Some(format!("{name} {bits}-bit"));
        }
        offset = payload_end + (size & 1);
    }
    None
}

fn wav_format_name(format: u16) -> &'static str {
    match format {
        1 => "PCM",
        3 => "IEEE float",
        6 => "A-law",
        7 => "μ-law",
        _ => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const UUID: &str = "11111111-1111-4111-8111-111111111111";

    fn name(extension: &str) -> String {
        format!("{UUID}.{extension}")
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "drawcanvas-core-media-{}-{}",
            std::process::id(),
            label
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn box_bytes(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(payload.len() + 8);
        bytes.extend(((payload.len() + 8) as u32).to_be_bytes());
        bytes.extend(kind);
        bytes.extend(payload);
        bytes
    }

    fn sample_mp4() -> Vec<u8> {
        let mut ftyp_payload = Vec::new();
        ftyp_payload.extend(b"isom");
        ftyp_payload.extend(0u32.to_be_bytes());
        ftyp_payload.extend(b"isom");
        ftyp_payload.extend(b"mp41");
        let ftyp = box_bytes(b"ftyp", &ftyp_payload);

        let entry = box_bytes(b"avc1", &[0u8; 8]);
        let mut stsd_payload = Vec::new();
        stsd_payload.extend(0u32.to_be_bytes());
        stsd_payload.extend(1u32.to_be_bytes());
        stsd_payload.extend(entry);
        let stsd = box_bytes(b"stsd", &stsd_payload);
        let stbl = box_bytes(b"stbl", &stsd);
        let minf = box_bytes(b"minf", &stbl);
        let mdia = box_bytes(b"mdia", &minf);
        let trak = box_bytes(b"trak", &mdia);
        let moov = box_bytes(b"moov", &trak);

        let mut file = ftyp;
        file.extend(moov);
        file
    }

    fn ebml_size(value: usize) -> Vec<u8> {
        // 8-byte vint: marker 0x01 followed by a 56-bit value.
        let bytes = (value as u64).to_be_bytes();
        let mut out = Vec::with_capacity(8);
        out.push(0x01);
        out.extend(&bytes[1..]);
        out
    }

    fn ebml_element(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.extend(ebml_size(payload.len()));
        out.extend(payload);
        out
    }

    fn sample_webm() -> Vec<u8> {
        let doc_type = ebml_element(&[0x42, 0x82], b"webm");
        let header = ebml_element(&[0x1A, 0x45, 0xDF, 0xA3], &doc_type);

        let codec_id = ebml_element(&[0x86], b"V_VP9");
        let track_entry = ebml_element(&[0xAE], &codec_id);
        let tracks = ebml_element(&[0x16, 0x54, 0xAE, 0x6B], &track_entry);
        let segment = ebml_element(&[0x18, 0x53, 0x80, 0x67], &tracks);

        let mut file = header;
        file.extend(segment);
        file
    }

    fn sample_wav() -> Vec<u8> {
        let mut fmt = Vec::new();
        fmt.extend(1u16.to_le_bytes()); // PCM
        fmt.extend(1u16.to_le_bytes()); // mono
        fmt.extend(44_100u32.to_le_bytes());
        fmt.extend(88_200u32.to_le_bytes());
        fmt.extend(2u16.to_le_bytes());
        fmt.extend(16u16.to_le_bytes());
        assert_eq!(fmt.len(), 16);

        let mut file = Vec::new();
        file.extend(b"RIFF");
        file.extend(36u32.to_le_bytes());
        file.extend(b"WAVE");
        file.extend(b"fmt ");
        file.extend(16u32.to_le_bytes());
        file.extend(fmt);
        file.extend(b"data");
        file.extend(0u32.to_le_bytes());
        file
    }

    fn sample_mp3() -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xFB, 0x90, 0x00];
        bytes.extend(vec![0u8; 64]);
        bytes
    }

    #[test]
    fn validates_uuid_v4_file_names_and_contract_extensions() {
        for extension in ["png", "jpg", "webp", "mp4", "webm", "mp3", "wav"] {
            assert!(validate_media_file_name(&name(extension)).is_ok());
        }
        assert_eq!(
            validate_media_file_name(&name("jpeg")).unwrap_err().code(),
            ErrorCode::InvalidFile
        );
        assert!(validate_media_file_name(&name("PNG")).is_ok());
        assert!(validate_media_file_name("not-a-uuid.png").is_err());
        assert!(validate_media_file_name("11111111-1111-3111-8111-111111111111.png").is_err());
        assert!(validate_media_file_name("11111111-1111-4111-7111-111111111111.png").is_err());
        assert!(validate_media_file_name("../11111111-1111-4111-8111-111111111111.png").is_err());
        assert!(validate_media_file_name("/tmp/11111111-1111-4111-8111-111111111111.png").is_err());
    }

    #[test]
    fn image_containers_are_detected_by_magic() {
        let png = b"\x89PNG\r\n\x1a\n".to_vec();
        let probe = probe_bytes(&name("png"), &png).unwrap();
        assert_eq!(probe.kind, MediaKind::Image);
        assert_eq!(probe.container, "png");
        assert_eq!(probe.codec, None);

        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0];
        jpeg.extend(vec![0u8; 16]);
        assert_eq!(probe_bytes(&name("jpg"), &jpeg).unwrap().container, "jpeg");

        let mut webp = b"RIFF".to_vec();
        webp.extend(20u32.to_le_bytes());
        webp.extend(b"WEBPVP8 ");
        webp.extend(vec![0u8; 16]);
        assert_eq!(probe_bytes(&name("webp"), &webp).unwrap().container, "webp");
    }

    #[test]
    fn mp4_container_and_codec_are_detected() {
        let probe = probe_bytes(&name("mp4"), &sample_mp4()).unwrap();
        assert_eq!(probe.kind, MediaKind::Video);
        assert_eq!(probe.container, "mp4");
        assert_eq!(probe.codec.as_deref(), Some("H.264"));
    }

    #[test]
    fn webm_container_and_codec_are_detected() {
        let probe = probe_bytes(&name("webm"), &sample_webm()).unwrap();
        assert_eq!(probe.kind, MediaKind::Video);
        assert_eq!(probe.container, "webm");
        assert_eq!(probe.codec.as_deref(), Some("VP9"));
    }

    #[test]
    fn wav_and_mp3_codecs_are_detected() {
        let wav = probe_bytes(&name("wav"), &sample_wav()).unwrap();
        assert_eq!(wav.container, "wav");
        assert_eq!(wav.codec.as_deref(), Some("PCM 16-bit"));

        let mp3 = probe_bytes(&name("mp3"), &sample_mp3()).unwrap();
        assert_eq!(mp3.container, "mp3");
        assert_eq!(mp3.codec.as_deref(), Some("MPEG-1 Layer III"));
    }

    #[test]
    fn extension_must_match_magic_bytes() {
        let error = probe_bytes(&name("mp4"), &sample_webm()).unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidFile);
        assert_eq!(error.reason(), "媒体扩展名与文件头不一致");

        let error = probe_bytes(&name("png"), b"not an image").unwrap_err();
        assert_eq!(error.code(), ErrorCode::InvalidFile);
    }

    #[test]
    fn size_limits_are_enforced() {
        assert!(ensure_media_size(MediaKind::Image, MAX_IMAGE_BYTES).is_ok());
        assert!(ensure_media_size(MediaKind::Image, MAX_IMAGE_BYTES + 1).is_err());
        assert!(ensure_media_size(MediaKind::Video, MAX_VIDEO_BYTES).is_ok());
        assert!(ensure_media_size(MediaKind::Video, MAX_VIDEO_BYTES + 1).is_err());
        assert!(ensure_media_size(MediaKind::Audio, MAX_AUDIO_BYTES).is_ok());
        assert!(ensure_media_size(MediaKind::Audio, MAX_AUDIO_BYTES + 1).is_err());
        assert!(ensure_media_size(MediaKind::Image, 0).is_err());
    }

    #[test]
    fn probe_file_reports_full_size_and_validates_name() {
        let dir = temp_dir("probe-file");
        let file = dir.join(name("wav"));
        fs::write(&file, sample_wav()).unwrap();
        let probe = probe_file(&file).unwrap();
        assert_eq!(probe.bytes, sample_wav().len() as u64);
        assert_eq!(probe.container, "wav");

        let bad_name = dir.join("no-uuid.wav");
        fs::write(&bad_name, sample_wav()).unwrap();
        assert_eq!(
            probe_file(&bad_name).unwrap_err().code(),
            ErrorCode::InvalidFile
        );

        let missing = dir.join(name("mp4"));
        assert_eq!(probe_file(&missing).unwrap_err().code(), ErrorCode::IoError);
        fs::remove_dir_all(&dir).unwrap();
    }
}
