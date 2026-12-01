import assert from 'node:assert/strict'
import { mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { createServer } from 'vite'

const root = fileURLToPath(new URL('..', import.meta.url))
const temporaryDirectory = await mkdtemp(join(tmpdir(), 'drawcanvas-video-regression-'))
const requests = []
const videoBytes = await readFile(join(root, 'scripts/fixtures/video-reference.webm'))
let remoteMode = 'video'
let privateResolution = false
let modelStatus = 200
let modelStatuses = []
const electron = {
  app: { isPackaged: false, getPath: () => temporaryDirectory, getAppPath: () => temporaryDirectory },
  safeStorage: {},
  net: {
    resolveHost: async () => ({ endpoints: [{ address: privateResolution ? '127.0.0.1' : '8.8.8.8' }] }),
    fetch: async (url, options = {}) => {
      assert.ok(['video.example', 'models.example'].includes(new URL(url).hostname), 'Only mocked endpoints are allowed')
      requests.push({ url, ...options })
      if (new URL(url).hostname === 'video.example') {
        if (remoteMode === 'redirect') return new Response(null, { status: 302, headers: { location: 'https://127.0.0.1/private.mp4' } })
        if (remoteMode === 'oversize') return new Response(videoBytes, { headers: { 'content-length': '200000000' } })
        if (remoteMode === 'html') return new Response('<html>Share page, not a video</html>')
        return new Response(videoBytes)
      }
      const status = modelStatuses.shift() ?? modelStatus
      return Response.json(status === 200
        ? { output_text: 'A cinematic video prompt.', choices: [{ message: { content: 'A cinematic video prompt.' } }] }
        : { error: { message: 'Rejected' } }, { status })
    },
  },
}
globalThis.__videoRegressionElectron = electron
let server
try {
  server = await createServer({
    root, configFile: false, logLevel: 'error', ssr: { noExternal: ['electron'] },
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    plugins: [{
      name: 'video-regression-electron', enforce: 'pre',
      resolveId(id) { if (id === 'electron/main') return '\0video-electron' },
      load(id) { if (id === '\0video-electron') return 'export const {app, safeStorage, net} = globalThis.__videoRegressionElectron' },
    }],
  })
  const domain = await server.ssrLoadModule('/src/shared/domain/video-analysis.ts')
  const { isCanvasDocument } = await server.ssrLoadModule('/src/shared/domain/canvas-document.ts')
  const { AppState } = await server.ssrLoadModule('/src/main/application/app-state.ts')
  const { TextGenerationService } = await server.ssrLoadModule('/src/main/application/text-generation-service.ts')
  const { generateTextWithModel } = await server.ssrLoadModule('/src/main/infrastructure/prompt-optimization-client.ts')
  const state = new AppState()
  await state.loadSettings()
  const sourcePath = join(temporaryDirectory, 'source.webm')
  await writeFile(sourcePath, videoBytes)
  const empty = { paths: [], videos: [], remoteUrls: [] }
  assert.equal(domain.isImportVideosRequest(empty), false)
  const [local] = await state.importVideos({ ...empty, paths: [sourcePath] })
  const [memory] = await state.importVideos({ ...empty, videos: [{ name: 'Chat video.webm', bytes: videoBytes }] })
  const [remote] = await state.importVideos({ ...empty, remoteUrls: ['https://video.example/sample.webm'] })
  assert.notEqual(local.videoFileName, memory.videoFileName)
  for (const asset of [local, memory, remote]) {
    assert.equal(domain.isStoredVideoFileName(asset.videoFileName), true)
    assert.deepEqual(Buffer.from(await state.loadStoredVideo(asset.videoFileName)), videoBytes)
  }
  assert.equal(requests.find((r) => r.url.includes('video.example')).credentials, 'omit')
  assert.equal((await state.loadVideoHistory()).length, 0, 'Imported references must not be mislabeled as generated videos')
  const directory = join(temporaryDirectory, 'Draw Canvas Data/library/videos')
  const storedBefore = await readdir(directory)
  await assert.rejects(state.importVideos({ ...empty, videos: [
    { name: 'valid.webm', bytes: videoBytes }, { name: 'fake.mp4', bytes: Buffer.alloc(20) },
  ] }))
  assert.deepEqual(await readdir(directory), storedBefore, 'Partial imports must roll back')
  await assert.rejects(state.loadStoredVideo('../../secret'))
  for (const mode of ['redirect', 'oversize', 'html']) {
    remoteMode = mode
    await assert.rejects(state.importVideos({ ...empty, remoteUrls: ['https://video.example/sample.webm'] }))
  }
  remoteMode = 'video'
  privateResolution = true
  const beforePrivate = requests.length
  await assert.rejects(state.importVideos({ ...empty, remoteUrls: ['https://video.example/sample.webm'] }))
  assert.equal(requests.length, beforePrivate, 'Private DNS results must be rejected before downloading')
  privateResolution = false
  console.log('PASS: local, memory and remote video import; rollback, bounds and private-network protection')

  const jpeg = Uint8Array.from([0xff, 0xd8, 0xff, 0xd9])
  const input = { videoFileName: local.videoFileName, duration: 4, frames: [{ timestamp: 0, bytes: jpeg }, { timestamp: 3.9, bytes: jpeg }] }
  assert.equal(domain.isAnalyzeVideoRequest(input), true)
  for (const patch of [
    { videoFileName: '../video.mp4' }, { duration: Infinity }, { duration: 3601 },
    { frames: [] }, { frames: [input.frames[0]] }, { frames: [input.frames[1], input.frames[0]] },
    { frames: [{ timestamp: 0, bytes: new Uint8Array(600000) }, input.frames[1]] },
    { frames: [{ timestamp: 0, bytes: new Uint8Array([1, 2, 3, 4]) }, input.frames[1]] },
  ]) assert.equal(domain.isAnalyzeVideoRequest({ ...input, ...patch }), false)
  const document = {
    version: 1, id: 'video-test', name: 'Video test', updatedAt: new Date().toISOString(),
    viewport: { x: 0, y: 0, zoom: 1 }, connections: [],
    nodes: [{ id: 'video', type: 'video-reference', title: 'Video', x: 0, y: 0, videoFileName: local.videoFileName, videoAnalysisPrompt: 'Saved prompt' }],
  }
  assert.equal(isCanvasDocument(document), true)
  await state.saveAutosave(document)
  assert.equal((await state.loadAutosave()).nodes[0].videoAnalysisPrompt, 'Saved prompt')
  console.log('PASS: frame validation and canvas persistence')

  const messages = [{ role: 'user', content: 'Analyze video frames', images: [{ url: 'data:image/jpeg;base64,/9j/2Q==', label: 'Time 0.00s' }] }]
  for (const profile of ['openai-responses', 'sub2api-compatible', 'chat-completions', 'apimart']) {
    const content = await generateTextWithModel('https://models.example/v1', 'fake-key', 'vision-model', messages, profile, 'Video instructions')
    assert.ok(content)
    const body = JSON.parse(requests.at(-1).body)
    const responseMode = profile === 'openai-responses' || profile === 'sub2api-compatible'
    const parts = responseMode ? body.input[0].content : body.messages[1].content
    assert.equal(parts[0].text, 'Analyze video frames')
    assert.equal(parts[1].text, 'Time 0.00s')
    assert.equal(parts[2].type, responseMode ? 'input_image' : 'image_url')
    assert.equal(responseMode ? parts[2].image_url : parts[2].image_url.url, messages[0].images[0].url)
    await generateTextWithModel('https://models.example/v1', 'fake-key', 'text-model', [{ role: 'user', content: 'Text-only chat' }], profile, 'Text instructions')
    const textBody = JSON.parse(requests.at(-1).body)
    assert.deepEqual(responseMode ? textBody.input[0] : textBody.messages[1], { role: 'user', content: 'Text-only chat' })
  }
  const settings = {
    providers: [{ id: 'custom', adapterId: 'openai', enabled: true, hasApiKey: true, baseUrl: 'https://models.example/v1' }],
    models: [{ key: 'custom:vision', providerId: 'custom', remoteModelId: 'vision', displayName: 'Vision', kind: 'chat', enabled: true, available: true }],
    modelRoutes: { chat: { modelKeys: ['custom:vision'] } },
  }
  const service = new TextGenerationService({
    loadSettings: async () => settings, loadProviderApiKey: async () => 'fake-key',
    resolveStoredVideoPath: (fileName) => state.resolveStoredVideoPath(fileName),
  })
  const result = await service.analyzeVideo(input)
  assert.equal(result.modelKey, 'custom:vision')
  const body = JSON.parse(requests.at(-1).body)
  assert.equal(body.input[0].content.filter((p) => p.type === 'input_image').length, 2)
  assert.match(body.input[0].content[3].text, /3\.90/)
  modelStatus = 401
  const beforeAuth = requests.length
  await assert.rejects(service.analyzeVideo(input), { code: 'PROVIDER_AUTHENTICATION' })
  assert.equal(requests.length - beforeAuth, 1)
  modelStatus = 400
  const beforeRejected = requests.length
  await assert.rejects(service.analyzeVideo(input), { code: 'PROVIDER_REMOTE' })
  assert.equal(requests.length - beforeRejected, 1, 'A rejected vision request must not be resent to alternate endpoints')
  modelStatuses = [404, 200]
  const beforeMissingEndpoint = requests.length
  await service.analyzeVideo(input)
  assert.equal(requests.length - beforeMissingEndpoint, 2, 'Missing endpoints should still fall back to a supported protocol')
  const fallbackBody = JSON.parse(requests.at(-1).body)
  assert.equal(fallbackBody.messages[1].content.filter((part) => part.type === 'image_url').length, 2)
  settings.models.push({ ...settings.models[0], key: 'custom:backup', remoteModelId: 'vision-backup' })
  settings.modelRoutes.chat.modelKeys.push('custom:backup')
  modelStatuses = [503, 200]
  const beforeFallback = requests.length
  const fallbackResult = await service.analyzeVideo(input)
  assert.equal(fallbackResult.modelKey, 'custom:backup')
  assert.equal(requests.length - beforeFallback, 2, 'Retryable failures should use the configured backup model')
  modelStatus = 400
  const beforeNonRetryable = requests.length
  await assert.rejects(service.analyzeVideo(input), { code: 'PROVIDER_REMOTE' })
  assert.equal(requests.length - beforeNonRetryable, 1, 'Parameter rejections must not fall through to backup models')
  console.log('PASS: multimodal requests preserve timestamped frames across all chat profiles; default routing and auth errors')
} finally {
  await server?.close()
  delete globalThis.__videoRegressionElectron
  await rm(temporaryDirectory, { recursive: true, force: true })
}
