import type { AnalyzeVideoRequest, ImportVideosRequest } from '../contracts/desktop'

export const MAX_IMPORTED_VIDEO_BYTES = 100 * 1024 * 1024
export const MAX_VIDEO_IMPORT_COUNT = 5
export const MAX_VIDEO_IMPORT_TOTAL_BYTES = 200 * 1024 * 1024
export const MAX_VIDEO_FRAMES = 12
export const MAX_VIDEO_FRAME_BYTES = 512 * 1024
export const MAX_VIDEO_DURATION = 3600
export const MAX_VIDEO_AUDIO_DURATION = 600
export const VIDEO_AUDIO_SAMPLE_RATE = 16_000
export const MAX_VIDEO_AUDIO_BYTES = 44 + MAX_VIDEO_AUDIO_DURATION * VIDEO_AUDIO_SAMPLE_RATE * 2

export function isStoredVideoFileName(value: unknown): value is string {
  return typeof value === 'string' && /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\.(mp4|webm|mov)$/i.test(value)
}

export function isAnalyzeVideoRequest(value: unknown): value is AnalyzeVideoRequest {
  if (!isRecord(value) || !isStoredVideoFileName(value.videoFileName) ||
      !isNumberInRange(value.duration, 0.01, MAX_VIDEO_DURATION) ||
      (value.modelKey !== undefined && !isText(value.modelKey, 400)) ||
      (value.extractDialogue !== undefined && typeof value.extractDialogue !== 'boolean') ||
      (value.dialogueModelKey !== undefined && (!value.extractDialogue || !isText(value.dialogueModelKey, 400))) ||
      (value.audioError !== undefined && (!value.extractDialogue || value.audio !== undefined || !isText(value.audioError, 1000))) ||
      (value.audio !== undefined && (!value.extractDialogue || !isVideoAnalysisAudio(value.audio, value.duration))) ||
      !Array.isArray(value.frames) || value.frames.length < 2 || value.frames.length > MAX_VIDEO_FRAMES) return false
  let previous = -1
  const duration = value.duration
  return value.frames.every((frame: unknown) => {
    if (!isRecord(frame) || !isNumberInRange(frame.timestamp, 0, duration) || frame.timestamp <= previous ||
        !(frame.bytes instanceof Uint8Array) || frame.bytes.byteLength < 4 || frame.bytes.byteLength > MAX_VIDEO_FRAME_BYTES ||
        frame.bytes[0] !== 0xff || frame.bytes[1] !== 0xd8 ||
        frame.bytes.at(-2) !== 0xff || frame.bytes.at(-1) !== 0xd9) return false
    previous = frame.timestamp
    return true
  })
}

export function isVideoAnalysisAudio(value: unknown, duration: number): value is Uint8Array {
  if (!(value instanceof Uint8Array) || value.byteLength < 46 || value.byteLength > MAX_VIDEO_AUDIO_BYTES ||
      value.byteLength % 2 !== 0 || duration > MAX_VIDEO_AUDIO_DURATION) return false
  const header = new DataView(value.buffer, value.byteOffset, value.byteLength)
  const tag = (offset: number, text: string) => [...text].every((character, index) => value[offset + index] === character.charCodeAt(0))
  const samples = (value.byteLength - 44) / 2
  return tag(0, 'RIFF') && tag(8, 'WAVE') && tag(12, 'fmt ') && tag(36, 'data') &&
    header.getUint32(4, true) === value.byteLength - 8 && header.getUint32(16, true) === 16 &&
    header.getUint16(20, true) === 1 && header.getUint16(22, true) === 1 &&
    header.getUint32(24, true) === VIDEO_AUDIO_SAMPLE_RATE && header.getUint32(28, true) === VIDEO_AUDIO_SAMPLE_RATE * 2 &&
    header.getUint16(32, true) === 2 && header.getUint16(34, true) === 16 &&
    header.getUint32(40, true) === value.byteLength - 44 && Math.abs(samples / VIDEO_AUDIO_SAMPLE_RATE - duration) <= 0.5
}

export function isImportVideosRequest(value: unknown): value is ImportVideosRequest {
  if (!isRecord(value) || !Array.isArray(value.paths) || !Array.isArray(value.videos) || !Array.isArray(value.remoteUrls)) return false
  const count = value.paths.length + value.videos.length + value.remoteUrls.length
  if (count < 1 || count > MAX_VIDEO_IMPORT_COUNT || !value.paths.every((path: unknown) => isText(path, 4096)) ||
      !value.remoteUrls.every((url: unknown) => isText(url, 4096))) return false
  let total = 0
  return value.videos.every((video: unknown) => {
    if (!isRecord(video) || !isText(video.name, 260) || !(video.bytes instanceof Uint8Array) ||
        video.bytes.byteLength < 16 || video.bytes.byteLength > MAX_IMPORTED_VIDEO_BYTES) return false
    total += video.bytes.byteLength
    return total <= MAX_VIDEO_IMPORT_TOTAL_BYTES
  })
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value && typeof value === 'object' && !Array.isArray(value))
}

function isText(value: unknown, max: number): value is string {
  return typeof value === 'string' && value.trim().length > 0 && value.length <= max && !value.includes('\0')
}

function isNumberInRange(value: unknown, min: number, max: number): value is number {
  return typeof value === 'number' && Number.isFinite(value) && value >= min && value <= max
}
