import type { AnalyzeVideoRequest } from '../../../shared/contracts/desktop'
import { MAX_IMPORTED_VIDEO_BYTES, MAX_VIDEO_DURATION, MAX_VIDEO_FRAME_BYTES, MAX_VIDEO_FRAMES } from '../../../shared/domain/video-analysis'

export async function sampleVideoFrames(bytes: Uint8Array, signal: AbortSignal): Promise<Pick<AnalyzeVideoRequest, 'duration' | 'frames'>> {
  if (bytes.byteLength === 0 || bytes.byteLength > MAX_IMPORTED_VIDEO_BYTES) throw new Error('视频为空或超过 100 MB')
  const source = URL.createObjectURL(new Blob([Uint8Array.from(bytes).buffer]))
  const video = document.createElement('video')
  const canvas = document.createElement('canvas')
  const deadline = setTimeout(() => video.dispatchEvent(new Event('error')), 90_000)
  video.muted = true
  video.preload = 'auto'
  video.playsInline = true
  try {
    const loaded = waitForVideoEvent(video, 'loadeddata', signal)
    video.src = source
    await loaded
    const duration = video.duration
    if (!Number.isFinite(duration) || duration < 0.01 || duration > MAX_VIDEO_DURATION || video.videoWidth === 0 || video.videoHeight === 0) {
      throw new Error('视频时长无效或超过 60 分钟，请截取片段后重试')
    }
    const scale = Math.min(1, 960 / Math.max(video.videoWidth, video.videoHeight))
    canvas.width = Math.max(1, Math.round(video.videoWidth * scale))
    canvas.height = Math.max(1, Math.round(video.videoHeight * scale))
    const context = canvas.getContext('2d')
    if (!context) throw new Error('无法创建视频采样画布')
    const count = Math.max(3, Math.min(MAX_VIDEO_FRAMES, Math.ceil(duration / 2) + 1))
    const frames: Array<AnalyzeVideoRequest['frames'][number]> = []
    for (let index = 0; index < count; index += 1) {
      signal.throwIfAborted()
      const timestamp = duration * 0.99 * index / (count - 1)
      if (timestamp > 0) {
        const seeked = waitForVideoEvent(video, 'seeked', signal)
        video.currentTime = timestamp
        await seeked
      }
      context.drawImage(video, 0, 0, canvas.width, canvas.height)
      const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, 'image/jpeg', 0.75))
      if (!blob || blob.size > MAX_VIDEO_FRAME_BYTES) throw new Error('视频采样帧过大，请压缩视频后重试')
      frames.push({ timestamp, bytes: new Uint8Array(await blob.arrayBuffer()) })
    }
    signal.throwIfAborted()
    return { duration, frames }
  } finally {
    clearTimeout(deadline)
    video.pause()
    video.removeAttribute('src')
    video.load()
    URL.revokeObjectURL(source)
    canvas.width = canvas.height = 0
  }
}

function waitForVideoEvent(video: HTMLVideoElement, eventName: string, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal.aborted) { reject(new Error('视频分析已取消')); return }
    const cleanup = () => {
      clearTimeout(timer)
      video.removeEventListener(eventName, done)
      video.removeEventListener('error', failed)
      signal.removeEventListener('abort', aborted)
    }
    const done = () => { cleanup(); resolve() }
    const failed = () => { cleanup(); reject(new Error('无法解码视频，请使用 H.264 MP4 或 VP8/VP9 WEBM 格式')) }
    const aborted = () => { cleanup(); reject(new Error('视频分析已取消')) }
    const timer = setTimeout(() => { cleanup(); reject(new Error('视频读取超时，请压缩或截取视频后重试')) }, 15_000)
    video.addEventListener(eventName, done, { once: true })
    video.addEventListener('error', failed, { once: true })
    signal.addEventListener('abort', aborted, { once: true })
  })
}

export function droppedVideoUrls(data: DataTransfer): ReadonlyArray<string> {
  const candidates = data.getData('text/uri-list').split(/\r?\n/).filter((line) => !line.startsWith('#'))
  candidates.push(...data.getData('text/plain').split(/\r?\n/).map((line) => line.trim()))
  const html = data.getData('text/html')
  if (html) {
    const document = new DOMParser().parseFromString(html, 'text/html')
    for (const element of document.querySelectorAll('video[src], source[src], a[href]')) {
      candidates.push(element.getAttribute('src') ?? element.getAttribute('href') ?? '')
    }
  }
  return [...new Set(candidates.filter((value) => {
    try {
      const url = new URL(value)
      return url.protocol === 'https:' && !url.username && !url.password && /\.(mp4|m4v|mov|webm)$/i.test(url.pathname) && value.length <= 4096
    } catch { return false }
  }))].slice(0, 5)
}

export function isDroppedVideo(file: File): boolean {
  return /^video\/(mp4|webm|quicktime|x-m4v)$/i.test(file.type) || /\.(mp4|m4v|mov|webm)$/i.test(file.name)
}
