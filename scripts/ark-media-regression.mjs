import assert from 'node:assert/strict'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { createServer } from 'vite'

const root = fileURLToPath(new URL('..', import.meta.url))
const directory = await mkdtemp(join(tmpdir(), 'drawcanvas-ark-media-'))
const requests = []
const videoBytes = await readFile(join(root, 'scripts/fixtures/video-reference.webm'))
const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAusB9Wl6RF8AAAAASUVORK5CYII=', 'base64')
let taskStatus = 'succeeded'
let status = 200
let failurePhase
let failureKind
let failureOnce = false
const electron = {
  app: { isPackaged: false, getPath: () => directory, getAppPath: () => directory }, safeStorage: {},
  net: { fetch: async (url, options = {}) => {
    const parsed = new URL(url)
    assert.ok(['ark.cn-beijing.volces.com', 'media.example', 'minimax.example', 'apimart.example'].includes(parsed.hostname), 'No real upstream calls are allowed')
    requests.push({ url, ...options })
    const phase = parsed.hostname === 'media.example' ? 'download' : options.method === 'POST' ? 'create' : 'poll'
    if (failurePhase === phase) {
      if (failureOnce) { failurePhase = undefined; failureOnce = false }
      if (failureKind === 'network') throw new Error('Mock connection loss')
      if (failureKind === 'timeout') return new Promise((_resolve, reject) => {
        if (options.signal.aborted) reject(options.signal.reason)
        else options.signal.addEventListener('abort', () => reject(options.signal.reason), { once: true })
      })
      return Response.json({ error: { message: 'Mock transient failure' } }, { status: failureKind })
    }
    if (parsed.hostname === 'media.example') return new Response(parsed.pathname.endsWith('.png') ? png : videoBytes)
    if (status !== 200) return Response.json({ error: { message: 'Mock rejection' } }, { status })
    if (parsed.hostname === 'minimax.example') return Response.json(options.method === 'POST'
      ? { task_id: 'mock-mini' }
      : parsed.pathname.includes('/v1/query/video_generation') ? { status: 'Success', file_id: 'mock-legacy-file' }
        : parsed.pathname.includes('/v1/files/retrieve') ? { file: { download_url: 'https://media.example/video.webm' } }
          : { task: { status: 'succeeded', content: { url: 'https://media.example/video.webm' } } })
    if (parsed.hostname === 'apimart.example') return Response.json(options.method === 'POST'
      ? { data: [{ task_id: parsed.pathname.includes('/images/') ? 'mock-image' : 'mock-api' }] }
      : { data: { status: 'completed', result: { videos: [{ url: 'https://media.example/video.webm' }], images: [{ url: 'https://media.example/image.png' }] } } })
    if (parsed.pathname.endsWith('/images/generations')) return Response.json({ data: [{ b64_json: png.toString('base64') }] })
    if (options.method === 'POST') return Response.json({ id: 'mock-task' })
    return Response.json({ status: taskStatus, content: { video_url: 'https://media.example/video.webm' }, error: { message: 'Mock task ended' } })
  } },
}
globalThis.__arkMediaElectron = electron
const setTimeout = globalThis.setTimeout
// Only accelerate polling and explicitly simulated network timeouts.
globalThis.setTimeout = (callback, delay, ...args) => setTimeout(callback, delay === 10_000 || (delay === 60_000 && failureKind === 'timeout') ? 0 : delay, ...args)
let server
try {
  server = await createServer({
    root, configFile: false, logLevel: 'error', ssr: { noExternal: ['electron'] },
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    plugins: [{ name: 'ark-media-electron', enforce: 'pre',
      resolveId(id) { if (id === 'electron/main') return '\0ark-media-electron' },
      load(id) { if (id === '\0ark-media-electron') return 'export const {app, safeStorage, net} = globalThis.__arkMediaElectron' },
    }],
  })
  const { ARK_MODEL_PRESETS: presets, ARK_OFFICIAL_BASE_URL: baseUrl } = await server.ssrLoadModule('/src/shared/domain/ark-models.ts')
  const domain = await server.ssrLoadModule('/src/shared/domain/models.ts')
  const { AppState } = await server.ssrLoadModule('/src/main/application/app-state.ts')
  const { ImageGenerationService } = await server.ssrLoadModule('/src/main/application/image-generation-service.ts')
  const { VideoGenerationService } = await server.ssrLoadModule('/src/main/application/video-generation-service.ts')
  const state = new AppState()
  const created = await state.createProvider({ name: 'Ark', adapterId: 'volcengine', baseUrl })
  assert.deepEqual(created.models, [])
  assert.deepEqual(created.modelRoutes, {})
  const providerId = created.providers[0].id
  for (const model of presets) await state.addProviderModel({ providerId, ...model })
  const bases = [
    { remoteModelId: 'ep-legacy-image', capabilityModelId: 'doubao-seedream-4-5-251128', kind: 'image' },
    { remoteModelId: 'ep-legacy-video', capabilityModelId: 'doubao-seedance-1-5-pro-251215', kind: 'video' },
    { remoteModelId: 'ep-new-video', capabilityModelId: 'doubao-seedance-2-5-260628', kind: 'video' },
  ]
  for (const model of bases) await state.addProviderModel({ providerId, ...model, displayName: model.remoteModelId })
  let settings = await new AppState().loadSettings()
  assert.equal(new Set(domain.BUILTIN_PROVIDER_MODELS.map((model) => model.key)).size, domain.BUILTIN_PROVIDER_MODELS.length)
  assert.equal(settings.models.length, presets.length + bases.length)
  assert.deepEqual(settings.modelRoutes, {})
  for (const model of bases) assert.equal(settings.models.find((item) => item.remoteModelId === model.remoteModelId).capabilityModelId, model.capabilityModelId)
  settings = { ...settings, providers: settings.providers.map((provider) => ({ ...provider, hasApiKey: true })) }
  const adapter = {
    loadSettings: async () => settings, loadProviderApiKey: async () => 'fake-test-key',
    loadStoredImages: async (names) => names.map((fileName) => ({ fileName, bytes: png, mediaType: 'image/png' })),
    saveGeneratedImage: async (input) => ({ ...input, id: 'test-image', imageFileName: 'test.png' }),
    saveGeneratedVideo: async (input) => ({ ...input, id: 'test-video', videoFileName: 'test.webm' }),
  }
  const images = new ImageGenerationService(adapter)
  const videos = new VideoGenerationService(adapter)
  for (const model of settings.models.filter((model) => model.kind === 'image')) {
    const key = domain.modelCapabilityKey(model.key, model.capabilityModelId)
    const sizes = domain.imageGenerationSizeOptionsForModel(key, 'volcengine')
    assert.ok(sizes.some((size) => size.value === '2048x2048'))
    const references = (model.capabilityModelId ?? model.remoteModelId).includes('-t2i-') ? [] : ['reference.png']
    await images.generate({ modelKey: model.key, prompt: 'Test image', size: sizes[0].value, referenceImageFileNames: references })
    const request = requests.at(-1)
    assert.equal(request.url, `${baseUrl}/images/generations`)
    const body = JSON.parse(request.body)
    assert.equal(body.model, model.remoteModelId, 'Never silently migrate a legacy ID or replace an endpoint ID with its capability model')
    assert.equal(body.response_format, 'b64_json')
    assert.equal(body.image?.length ?? 0, references.length)
  }
  const pro = settings.models.find((model) => model.remoteModelId === 'doubao-seedream-5-0-pro-260628')
  const beforeLimits = requests.length
  await assert.rejects(images.generate({ modelKey: pro.key, prompt: 'Too many images', size: '2048x2048', referenceImageFileNames: Array.from({ length: 11 }, (_, i) => `${i}.png`) }), { code: 'PROVIDER_REQUEST' })
  await assert.rejects(images.generate({ modelKey: pro.key, prompt: 'Unsupported 4K', size: '3840x2160' }), { code: 'PROVIDER_REQUEST' })
  assert.equal(requests.length, beforeLimits)
  console.log('PASS: current and historical Seedream IDs, explicit opt-in catalog, endpoint capabilities, exact upstream IDs and pre-request image limits')

  for (const model of settings.models.filter((model) => model.kind === 'video')) {
    const options = domain.videoGenerationOptionsForModel(domain.modelCapabilityKey(model.key, model.capabilityModelId), 'volcengine')
    const family = model.capabilityModelId ?? model.remoteModelId
    const references = options.maximumReferences > 0 ? ['reference.png'] : []
    const duration = options.durations.at(-1)
    const resolution = options.resolutions.at(-1)
    const result = await videos.generate({ modelKey: model.key, prompt: 'Test video', duration, resolution, ratio: '16:9', referenceImageFileNames: references })
    assert.deepEqual(Buffer.from(result.video.bytes), videoBytes)
    const request = requests.filter((request) => request.method === 'POST').at(-1)
    assert.equal(request.url, `${baseUrl}/contents/generations/tasks`)
    const body = JSON.parse(request.body)
    assert.equal(body.model, model.remoteModelId)
    assert.equal(body.content[0].text, 'Test video')
    assert.equal(body.duration, duration)
    assert.equal(body.resolution, resolution.toLowerCase())
    assert.equal(body.ratio, '16:9')
    assert.equal(body.content[1]?.role, references.length ? family.startsWith('doubao-seedance-1-') ? 'first_frame' : 'reference_image' : undefined)
  }
  const flash = settings.models.find((model) => model.remoteModelId === 'doubao-seedance-2-5-flash-261115')
  const latest = settings.models.find((model) => model.remoteModelId === 'doubao-seedance-2-5-260628')
  const beforeUnsupported = requests.length
  await assert.rejects(videos.generate({ modelKey: flash.key, prompt: 'No downgrade', duration: 30, resolution: '4K', ratio: '16:9' }), { code: 'PROVIDER_REQUEST' })
  await assert.rejects(videos.generate({ modelKey: latest.key, prompt: 'No fake 2K', duration: 5, resolution: '2K', ratio: '16:9' }), { code: 'PROVIDER_REQUEST' })
  await assert.rejects(videos.generate({ modelKey: latest.key, prompt: 'Do not shorten manual duration', duration: 120, resolution: '720P', ratio: '16:9' }), { code: 'PROVIDER_REQUEST' })
  assert.equal(requests.length, beforeUnsupported)
  settings.modelRoutes = { video: { modelKeys: [flash.key, latest.key] } }
  const fallback = await videos.generate({ prompt: 'Capability fallback', duration: 30, resolution: '4K', ratio: '16:9' })
  assert.equal(fallback.video.modelKey, latest.key)
  console.log('PASS: Seedance 2.5/2.0/1.x and endpoint serialization, structured dimensions, legacy first-frame roles and capability-aware fallback without downgrading')

  for (const ended of ['failed', 'cancelled', 'expired']) {
    taskStatus = ended
    await assert.rejects(videos.generate({ modelKey: latest.key, prompt: 'Terminal failure', duration: 5, resolution: '720P', ratio: '16:9' }), { code: 'PROVIDER_REQUEST' })
  }
  taskStatus = 'succeeded'
  status = 401
  const beforeAuth = requests.length
  await assert.rejects(videos.generate({ modelKey: latest.key, prompt: 'Rejected', duration: 5, resolution: '720P', ratio: '16:9' }), { code: 'PROVIDER_REQUEST' })
  assert.equal(requests.length - beforeAuth, 1)
  console.log('PASS: terminal task failures stop polling; authentication failures do not create another paid task')

  status = 200
  const backup = settings.models.find((model) => model.remoteModelId === 'doubao-seedance-2-0-260128')
  settings.modelRoutes = { video: { modelKeys: [latest.key, backup.key] } }
  for (const [phase, kind] of [['poll', 503], ['poll', 429], ['poll', 'network'], ['poll', 'timeout'], ['download', 503], ['download', 'network'], ['create', 'network'], ['create', 'timeout'], ['create', 503]]) {
    failurePhase = phase
    failureKind = kind
    const before = requests.length
    await assert.rejects(videos.generate({ prompt: 'Do not duplicate a paid task', duration: 5, resolution: '720P', ratio: '16:9' }), { code: 'PROVIDER_REQUEST' })
    assert.equal(requests.slice(before).filter((request) => request.method === 'POST').length, 1, `${phase} ${kind} must not create a second potentially paid task`)
  }
  failurePhase = 'create'
  failureKind = 429
  failureOnce = true
  const arkRecovered = await videos.generate({ prompt: 'Explicit rejection can fall back', duration: 5, resolution: '720P', ratio: '16:9' })
  assert.equal(arkRecovered.video.modelKey, backup.key)
  failurePhase = undefined
  failureKind = undefined
  console.log('PASS: accepted tasks and uncertain submissions never create a second task on another model')

  for (const [id, adapterId, remoteModelId] of [['mini', 'minimax', 'MiniMax-H3'], ['api', 'apimart', 'api-video']]) {
    settings.providers.push({ ...settings.providers[0], id, adapterId, baseUrl: `https://${adapterId}.example/v1` })
    const model = { ...latest, key: `${id}:${remoteModelId}`, providerId: id, remoteModelId }
    settings.models.push(model)
    settings.modelRoutes = { video: { modelKeys: [model.key, latest.key] } }
    for (const [phase, kind] of [['poll', 503], ['poll', 429], ['poll', 'timeout'], ['download', 'network'], ['create', 'network'], ['create', 'timeout']]) {
      failurePhase = phase
      failureKind = kind
      const before = requests.length
      await assert.rejects(videos.generate({ prompt: 'Do not duplicate', duration: 5, resolution: '720P', ratio: '16:9' }), { code: 'PROVIDER_REQUEST' })
      assert.equal(requests.slice(before).filter((request) => request.method === 'POST').length, 1, `${adapterId} ${phase} must not submit a fallback task`)
    }
    failurePhase = 'create'
    failureKind = 429
    failureOnce = true
    const recovered = await videos.generate({ prompt: 'Explicit rejection can fall back', duration: 5, resolution: '720P', ratio: '16:9' })
    assert.equal(recovered.video.modelKey, latest.key)
  }
  failurePhase = undefined
  const apiImage = { ...pro, key: 'api:api-image', providerId: 'api', remoteModelId: 'api-image' }
  const apiImageBackup = { ...apiImage, key: 'api:api-image-backup', remoteModelId: 'api-image-backup' }
  settings.models.push(apiImage, apiImageBackup)
  settings.modelRoutes = { image: { modelKeys: [apiImage.key, apiImageBackup.key] } }
  for (const [phase, kind] of [['poll', 503], ['poll', 429], ['poll', 'timeout'], ['download', 'network'], ['download', 503], ['create', 'network'], ['create', 'timeout'], ['create', 503]]) {
    failurePhase = phase
    failureKind = kind
    const before = requests.length
    await assert.rejects(images.generate({ prompt: 'Do not duplicate an image task', size: '1024x1024' }))
    assert.equal(requests.slice(before).filter((request) => request.method === 'POST').length, 1)
  }
  failurePhase = 'create'
  failureKind = 429
  failureOnce = true
  const imageRecovered = await images.generate({ prompt: 'Explicit image rejection can fall back', size: '1024x1024' })
  assert.equal(imageRecovered.artwork.modelKey, apiImageBackup.key)
  failurePhase = undefined
  failureKind = undefined
  console.log('PASS: MiniMax and API Mart accepted media tasks do not resubmit; explicit creation rate limits retain safe fallback')

  const miniModel = settings.models.find((model) => model.remoteModelId === 'MiniMax-H3')
  const legacyMini = { ...miniModel, key: 'mini:MiniMax-Hailuo-2.3', remoteModelId: 'MiniMax-Hailuo-2.3' }
  settings.models.push(legacyMini)
  assert.deepEqual(domain.videoGenerationOptionsForModel(legacyMini.key, 'minimax').durations, [6, 10])
  assert.deepEqual(domain.videoGenerationOptionsForModel(legacyMini.key, 'minimax', 10).resolutions, ['768P'])
  const beforeInvalidHailuo = requests.length
  for (const [duration, resolution] of [[5, '768P'], [10, '1080P'], [6, '2K']]) {
    await assert.rejects(videos.generate({ modelKey: legacyMini.key, prompt: 'No hidden parameter changes', duration, resolution, ratio: '16:9' }), { code: 'PROVIDER_REQUEST' })
  }
  assert.equal(requests.length, beforeInvalidHailuo, 'Unsupported Hailuo durations and resolutions must stop before paid requests')
  for (const [duration, resolution] of [[6, '1080P'], [10, '768P']]) {
    const result = await videos.generate({ modelKey: legacyMini.key, prompt: 'Keep exact settings', duration, resolution, ratio: '16:9' })
    const sent = JSON.parse(requests.filter((request) => request.method === 'POST').at(-1).body)
    assert.equal(sent.duration, duration)
    assert.equal(sent.resolution, resolution)
    assert.equal(result.video.duration, duration)
    assert.equal(result.video.resolution, resolution)
  }
  console.log('PASS: Hailuo exposes 6/10 seconds with duration-aware resolutions; saved and sent parameters match without silent changes')
  for (const [model, count] of [[miniModel, 10], [legacyMini, 2]]) {
    const before = requests.length
    await assert.rejects(videos.generate({
      modelKey: model.key, prompt: 'Never discard references', duration: 5, resolution: '768P', ratio: '16:9',
      referenceImageFileNames: Array.from({ length: count }, (_, index) => `ref-${index}.png`),
    }), { code: 'PROVIDER_REQUEST' })
    assert.equal(requests.length, before, `${model.remoteModelId} must reject excess references before submitting a paid task`)
  }
  settings.modelRoutes = { video: { modelKeys: [miniModel.key, latest.key] } }
  const referenceFileNames = Array.from({ length: 10 }, (_, index) => `ref-${index}.png`)
  const referenceFallback = await videos.generate({ prompt: 'Keep all references', duration: 5, resolution: '720P', ratio: '16:9', referenceImageFileNames: referenceFileNames })
  assert.equal(referenceFallback.video.modelKey, latest.key)
  assert.deepEqual(referenceFallback.video.referenceImageFileNames, referenceFileNames)
  assert.equal(JSON.parse(requests.filter((request) => request.method === 'POST').at(-1).body).content.length, 11)
  console.log('PASS: MiniMax reference limits reject without truncation; compatible fallback preserves every reference')
} finally {
  globalThis.setTimeout = setTimeout
  await server?.close()
  delete globalThis.__arkMediaElectron
  await rm(directory, { recursive: true, force: true })
}
