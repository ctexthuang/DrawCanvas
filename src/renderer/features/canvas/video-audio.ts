import { MAX_IMPORTED_VIDEO_BYTES, MAX_VIDEO_AUDIO_DURATION, VIDEO_AUDIO_SAMPLE_RATE } from '../../../shared/domain/video-analysis'

export async function extractVideoAudio(bytes: Uint8Array, duration: number, signal: AbortSignal): Promise<Uint8Array> {
  signal.throwIfAborted()
  if (bytes.byteLength === 0 || bytes.byteLength > MAX_IMPORTED_VIDEO_BYTES || !Number.isFinite(duration) || duration <= 0) {
    throw new Error('视频音轨无效，请重新导入视频')
  }
  if (duration > MAX_VIDEO_AUDIO_DURATION) throw new Error('台词摘录当前支持 10 分钟以内的视频，请先截取片段')
  const context = new OfflineAudioContext(1, 1, VIDEO_AUDIO_SAMPLE_RATE)
  let audio: AudioBuffer
  try {
    audio = await context.decodeAudioData(Uint8Array.from(bytes).buffer)
  } catch {
    throw new Error('无法读取音轨，视频可能没有声音或音频编码不受支持，可手动填写台词')
  }
  signal.throwIfAborted()
  if (audio.numberOfChannels < 1 || audio.numberOfChannels > 8 || audio.sampleRate !== VIDEO_AUDIO_SAMPLE_RATE ||
      audio.length === 0 || audio.duration > MAX_VIDEO_AUDIO_DURATION || Math.abs(audio.duration - duration) > 0.5) {
    throw new Error('音轨长度或格式与视频不匹配，请转换为 H.264 / AAC MP4 后重试')
  }
  const result = new Uint8Array(44 + audio.length * 2)
  const view = new DataView(result.buffer)
  const tag = (offset: number, text: string) => [...text].forEach((character, index) => view.setUint8(offset + index, character.charCodeAt(0)))
  tag(0, 'RIFF')
  tag(8, 'WAVE')
  tag(12, 'fmt ')
  tag(36, 'data')
  view.setUint32(4, result.byteLength - 8, true)
  view.setUint32(16, 16, true)
  view.setUint16(20, 1, true)
  view.setUint16(22, 1, true)
  view.setUint32(24, VIDEO_AUDIO_SAMPLE_RATE, true)
  view.setUint32(28, VIDEO_AUDIO_SAMPLE_RATE * 2, true)
  view.setUint16(32, 2, true)
  view.setUint16(34, 16, true)
  view.setUint32(40, audio.length * 2, true)
  const channels = Array.from({ length: audio.numberOfChannels }, (_, index) => audio.getChannelData(index))
  for (let index = 0; index < audio.length; index += 1) {
    const sample = Math.max(-1, Math.min(1, channels.reduce((sum, channel) => sum + channel[index], 0) / channels.length))
    view.setInt16(44 + index * 2, Math.round(sample * (sample < 0 ? 32768 : 32767)), true)
  }
  return result
}
