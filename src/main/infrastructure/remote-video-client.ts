import { isIP } from 'node:net'
import { net } from 'electron/main'
import { MAX_IMPORTED_VIDEO_BYTES } from '../../shared/domain/video-analysis'
import { isPublicRemoteMediaAddress, parseSafeRemoteMediaUrl } from './remote-media-url'

export class VideoImportError extends Error {
  constructor(message: string) {
    super(message)
    this.name = 'VideoImportError'
  }
}

export async function downloadRemoteVideo(value: string, maximumBytes: number): Promise<Readonly<{ bytes: Uint8Array; name: string }>> {
  const controller = new AbortController()
  const timeout = setTimeout(() => controller.abort(), 120_000)
  try {
    const initialUrl = parseSafeRemoteMediaUrl(value)
    if (!initialUrl) throw new VideoImportError('仅支持公开可访问的 HTTPS 视频直链')
    let url: URL = initialUrl
    const limit = Math.min(maximumBytes, MAX_IMPORTED_VIDEO_BYTES)
    if (limit <= 0) throw new VideoImportError('本次视频总大小不能超过 200 MB')
    for (let redirects = 0; redirects <= 5; redirects += 1) {
      const hostname = url.hostname.replace(/^\[|\]$/g, '')
      const addresses = isIP(hostname) ? [{ address: hostname }] : (await net.resolveHost(hostname)).endpoints
      if (addresses.length === 0 || addresses.some(({ address }) => !isPublicRemoteMediaAddress(address))) {
        throw new VideoImportError('视频地址不能指向本机或非公开网络')
      }
      const response = await net.fetch(url.toString(), {
        method: 'GET', credentials: 'omit', redirect: 'manual', referrerPolicy: 'no-referrer',
        headers: { Accept: 'video/mp4,video/webm,video/quicktime', 'User-Agent': 'DrawCanvas/1.0' },
        signal: controller.signal, bypassCustomProtocolHandlers: true,
      })
      if (response.status >= 300 && response.status < 400) {
        const location = response.headers.get('location')
        await response.body?.cancel()
        const nextUrl: URL | null = location ? parseSafeRemoteMediaUrl(new URL(location, url).toString()) : null
        if (!nextUrl || redirects === 5) throw new VideoImportError('视频重定向地址无效或次数过多')
        url = nextUrl
        continue
      }
      if (!response.ok) {
        await response.body?.cancel()
        throw new VideoImportError(`网络视频下载失败（HTTP ${response.status}）`)
      }
      if (Number(response.headers.get('content-length')) > limit) {
        await response.body?.cancel()
        throw new VideoImportError('视频超过单个 100 MB 或本次 200 MB 限制')
      }
      if (!response.body) throw new VideoImportError('网络视频内容为空')
      const reader = response.body.getReader()
      const chunks: Uint8Array[] = []
      let total = 0
      while (true) {
        const chunk = await reader.read()
        if (chunk.done) break
        total += chunk.value.byteLength
        if (total > limit) {
          await reader.cancel()
          throw new VideoImportError('视频超过单个 100 MB 或本次 200 MB 限制')
        }
        chunks.push(chunk.value)
      }
      const name = decodeURIComponent(url.pathname.split('/').at(-1) || '网络视频.mp4').slice(0, 260)
      return { bytes: Buffer.concat(chunks), name }
    }
    throw new VideoImportError('视频重定向次数过多')
  } catch (error) {
    if (error instanceof VideoImportError) throw error
    throw new VideoImportError(controller.signal.aborted ? '网络视频下载超时' : '无法下载视频，请使用公开的视频直链或本地文件')
  } finally {
    clearTimeout(timeout)
  }
}
