import assert from 'node:assert/strict'
import { mkdtemp, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { createServer } from 'vite'

const root = fileURLToPath(new URL('..', import.meta.url))
const directory = await mkdtemp(join(tmpdir(), 'drawcanvas-seed-'))
const requests = []
let status = 200
let content = 'Seed test reply'
let malformed = false
const electron = {
  app: { isPackaged: false, getPath: () => directory, getAppPath: () => directory },
  safeStorage: {},
  net: { fetch: async (url, options) => {
    assert.ok(['ark.cn-beijing.volces.com', 'models.example'].includes(new URL(url).hostname))
    requests.push({ url, ...options })
    return Response.json(status !== 200 ? { error: { message: 'Test rejection' } }
      : malformed ? {} : url.endsWith('/models') ? { data: [{ id: 'test-chat' }] }
        : { choices: [{ message: { content } }] }, { status })
  } },
}
globalThis.__seedRegressionElectron = electron
let server
try {
  server = await createServer({
    root, configFile: false, logLevel: 'error', ssr: { noExternal: ['electron'] },
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    plugins: [{
      name: 'seed-electron', enforce: 'pre',
      resolveId(id) { if (id === 'electron/main') return '\0seed-electron' },
      load(id) { if (id === '\0seed-electron') return 'export const {app, safeStorage, net} = globalThis.__seedRegressionElectron' },
    }],
  })
  const { ARK_CHAT_MODEL_PRESETS: presets, ARK_OFFICIAL_BASE_URL: baseUrl } = await server.ssrLoadModule('/src/shared/domain/ark-models.ts')
  const domain = await server.ssrLoadModule('/src/shared/domain/models.ts')
  const { AppState } = await server.ssrLoadModule('/src/main/application/app-state.ts')
  const { TextGenerationService } = await server.ssrLoadModule('/src/main/application/text-generation-service.ts')
  const { PromptOptimizationService } = await server.ssrLoadModule('/src/main/application/prompt-optimization-service.ts')
  const { testProvider } = await server.ssrLoadModule('/src/main/infrastructure/provider-client.ts')
  const state = new AppState()
  const initial = await state.loadSettings()
  assert.deepEqual(initial.models, [])
  assert.deepEqual(initial.providers, [])
  const created = await state.createProvider({ name: 'Seed', adapterId: 'volcengine', baseUrl })
  const provider = created.providers[0]
  assert.deepEqual(created.models, [])
  assert.deepEqual(created.modelRoutes, {})
  const ids = [...presets.map((model) => model.remoteModelId), 'ep-test-custom']
  for (const remoteModelId of ids) {
    const definition = domain.findBuiltinModelByKey(domain.createProviderModelKey(provider.id, remoteModelId), 'volcengine')
    if (!remoteModelId.startsWith('ep-')) assert.equal(definition.kind, 'chat')
    await state.addProviderModel({ providerId: provider.id, remoteModelId, displayName: remoteModelId, kind: 'chat' })
  }
  let settings = await new AppState().loadSettings()
  assert.deepEqual(settings.models.map((model) => model.remoteModelId), ids)
  assert.ok(settings.models.every((model) => model.source === 'manual' && model.enabled && model.available && model.kind === 'chat'))
  assert.deepEqual(settings.modelRoutes, {}, 'Adding a preset must not silently set a default')
  const key = settings.models[0].key
  await state.updateSettings({ modelRoutes: { chat: { modelKeys: [key] } } })
  await state.updateProvider({ id: provider.id, name: 'Seed renamed', adapterId: 'volcengine', baseUrl })
  settings = await new AppState().loadSettings()
  assert.deepEqual(settings.modelRoutes, { chat: { modelKeys: [key] } })
  settings = { ...settings, providers: settings.providers.map((item) => ({ ...item, hasApiKey: true })) }
  console.log('PASS: Seed presets remain opt-in, persist as manual models and preserve default routes')

  const serviceState = { loadSettings: async () => settings, loadProviderApiKey: async () => 'test-only-key', resolveStoredVideoPath: async () => '/mock-video.webm' }
  const service = new TextGenerationService(serviceState)
  const optimizer = new PromptOptimizationService(serviceState)
  const jpeg = Uint8Array.from([0xff, 0xd8, 0xff, 0xd9])
  for (const model of settings.models) {
    const requestCount = requests.length
    const chat = await service.chat({ modelKey: model.key, messages: [{ role: 'user', content: 'Hello Seed' }] })
    assert.equal(chat.modelKey, model.key)
    const optimized = await optimizer.optimize({ modelKey: model.key, prompt: 'A landscape' })
    assert.equal(optimized.modelKey, model.key)
    const video = await service.analyzeVideo({
      modelKey: model.key, videoFileName: '00000000-0000-4000-8000-000000000000.webm', duration: 4,
      frames: [{ timestamp: 0, bytes: jpeg }, { timestamp: 3.9, bytes: jpeg }],
    })
    assert.equal(video.modelKey, model.key)
    for (const request of requests.slice(requestCount)) {
      assert.equal(request.url, `${baseUrl}/chat/completions`)
      assert.equal(request.method, 'POST')
      assert.equal(request.headers.Authorization, 'Bearer test-only-key')
      assert.equal(JSON.parse(request.body).model, model.remoteModelId)
    }
    const parts = JSON.parse(requests.at(-1).body).messages[1].content
    assert.equal(parts.filter((part) => part.type === 'image_url').length, 2)
    assert.match(parts[3].text, /3\.90/)
  }
  content = JSON.stringify([{ title: 'Test shot', prompt: 'A wide landscape', durationSeconds: 5 }])
  assert.equal((await service.storyboard({ theme: 'Landscape', shotCount: 1 })).shots.length, 1)
  console.log('PASS: official Seed and custom endpoint IDs use Chat Completions for chat, optimization, storyboard and timestamped video frames')

  content = 'OK'
  const result = await testProvider('volcengine', baseUrl, 'test-only-key', ids[0])
  assert.deepEqual(result.availableModels, [], 'A test response must not impersonate model discovery')
  const body = JSON.parse(requests.at(-1).body)
  assert.equal(body.model, ids[0])
  assert.equal(body.max_tokens, 16)
  assert.equal(body.thinking.type, 'disabled')
  assert.equal(body.stream, false)
  const beforeMissing = requests.length
  await assert.rejects(testProvider('volcengine', baseUrl, 'test-only-key'), { code: 'INVALID_RESPONSE' })
  assert.equal(requests.length, beforeMissing)
  for (const failureStatus of [400, 401, 403, 429, 500]) {
    status = failureStatus
    const before = requests.length
    await assert.rejects(testProvider('volcengine', baseUrl, 'test-only-key', ids[0]), {
      code: [401, 403].includes(status) ? 'AUTHENTICATION' : 'REMOTE',
    })
    assert.equal(requests.length - before, 1)
  }
  status = 200
  malformed = true
  await assert.rejects(testProvider('volcengine', baseUrl, 'test-only-key', ids[0]), { code: 'INVALID_RESPONSE' })
  malformed = false
  const generic = await testProvider('openai-sub2api', 'https://models.example/v1', 'test-only-key')
  assert.equal(generic.availableModels[0].remoteModelId, 'test-chat')
  assert.equal(requests.at(-1).method, 'GET')
  assert.equal(requests.at(-1).url, 'https://models.example/v1/models')
  console.log('PASS: bounded explicit Seed chat test, failure translation, no fake discovery, unchanged compatible-service discovery')
} finally {
  await server?.close()
  delete globalThis.__seedRegressionElectron
  await rm(directory, { recursive: true, force: true })
}
