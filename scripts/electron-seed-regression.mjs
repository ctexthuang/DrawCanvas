import assert from 'node:assert/strict'
import { mkdtemp, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { createRequire } from 'node:module'
import { fileURLToPath, pathToFileURL } from 'node:url'

const require = createRequire(import.meta.url)
const { _electron } = require(process.env.PLAYWRIGHT_MODULE || 'playwright')
const root = fileURLToPath(new URL('..', import.meta.url))
const directory = await mkdtemp(join(tmpdir(), 'drawcanvas-electron-seed-'))
const bootstrap = join(directory, 'bootstrap.cjs')
// Keep keys, storage, network and external-browser actions isolated from the user's environment.
await writeFile(bootstrap, `
const { app, net, shell, safeStorage } = require('electron');
app.setPath('userData', ${JSON.stringify(directory)});
safeStorage.isAsyncEncryptionAvailable = async () => true;
safeStorage.encryptStringAsync = async (text) => Buffer.from(text);
safeStorage.decryptStringAsync = async (bytes) => ({ result: bytes.toString(), shouldReEncrypt: false });
globalThis.seedTest = { requests: [], external: [] };
shell.openExternal = async (url) => { globalThis.seedTest.external.push(url); };
const fetch = net.fetch.bind(net);
net.fetch = async (url, options = {}) => {
  if (new URL(url).protocol === 'file:') return fetch(url, options);
  globalThis.seedTest.requests.push({ url, method: options.method, body: options.body });
  if (url === 'https://models.example/v1/models') return Response.json({ data: [{ id: 'mock-discovered-chat' }] });
  if (url === 'https://ark.cn-beijing.volces.com/api/v3/chat/completions') return Response.json({ choices: [{ message: { content: 'OK' } }] });
  throw new Error('Unexpected test endpoint');
};
import(${JSON.stringify(pathToFileURL(join(root, 'out/main/index.js')).toString())});
`)
const env = { ...process.env }
delete env.ELECTRON_RUN_AS_NODE
delete env.ELECTRON_RENDERER_URL
let application
try {
  application = await _electron.launch({ executablePath: require('electron'), args: [bootstrap], env })
  const page = await application.firstWindow()
  const errors = []
  page.on('pageerror', (error) => errors.push(error.message))
  await page.waitForFunction(() => Boolean(window.desktop))
  const initial = await page.evaluate(() => window.desktop.settings.load())
  assert.deepEqual(initial.value.models, [])
  assert.deepEqual(initial.value.providers, [])
  const existing = await page.evaluate(async () => {
    const created = await window.desktop.models.createProvider({
      name: 'Existing service', adapterId: 'openai-sub2api', baseUrl: 'https://models.example/v1', apiKey: 'fake-regression-key',
    })
    const id = created.value.providers[0].id
    const added = await window.desktop.models.addModel({ providerId: id, remoteModelId: 'existing-chat', displayName: 'Existing chat', kind: 'chat' })
    const key = added.value.models[0].key
    await window.desktop.settings.update({ modelRoutes: { chat: { modelKeys: [key] } } })
    return { id, key }
  })
  await page.reload()
  await page.getByRole('button', { name: '模型设置', exact: true }).click()
  await page.getByRole('button', { name: /^API 服务/ }).click()
  await page.getByRole('button', { name: '新增服务', exact: true }).click()
  await page.waitForFunction(() => document.querySelector('.provider-form-grid select')?.value === 'volcengine')
  assert.equal(await page.getByLabel('模型服务').inputValue(), 'volcengine')
  assert.equal(await page.getByLabel('服务名称').inputValue(), '火山方舟')
  assert.equal(await page.getByLabel('接口地址').inputValue(), 'https://ark.cn-beijing.volces.com/api/v3')
  await page.getByRole('button', { name: '获取 API Key', exact: true }).click()
  await page.getByRole('button', { name: '开通模型', exact: true }).click()
  assert.deepEqual(await application.evaluate(() => globalThis.seedTest.external), [
    'https://ark.volcengine.com/region:cn-beijing/apiKey',
    'https://ark.volcengine.com/region:cn-beijing/openManagement',
  ])
  const invalidConsole = await page.evaluate(() => window.desktop.models.openArkConsole({ page: 'https://attacker.example' }))
  assert.equal(invalidConsole.error.code, 'INVALID_INPUT')
  assert.equal((await application.evaluate(() => globalThis.seedTest.external)).length, 2)
  await page.getByLabel('火山方舟 API Key').fill('fake-regression-key')
  await page.getByRole('button', { name: '保存', exact: true }).click()
  await page.getByRole('heading', { name: '火山方舟', exact: true }).waitFor()
  assert.equal(await page.locator('.provider-directory > button.is-active strong').textContent(), '火山方舟')
  let settings = (await page.evaluate(() => window.desktop.settings.load())).value
  const provider = settings.providers.find((item) => item.adapterId === 'volcengine')
  assert.ok(provider.hasApiKey)
  assert.equal(settings.models.length, 1)
  assert.deepEqual(settings.modelRoutes.chat.modelKeys, [existing.key])
  assert.equal(await page.getByRole('button', { name: '获取模型', exact: true }).count(), 0)
  assert.equal(await page.getByRole('button', { name: '测试对话', exact: true }).isDisabled(), true)
  const beforeDiscovery = (await application.evaluate(() => globalThis.seedTest.requests)).length
  const discovery = await page.evaluate((id) => window.desktop.models.discoverProviderModels({ id }), provider.id)
  assert.equal(discovery.error.code, 'UNSUPPORTED_PROVIDER')
  assert.equal((await application.evaluate(() => globalThis.seedTest.requests)).length, beforeDiscovery)
  console.log('PASS: real sandboxed preload, empty catalog, beginner Seed form, new-service selection and allowlisted console IPC')

  await page.getByRole('button', { name: '添加模型', exact: true }).click()
  await page.getByRole('button', { name: '已添加', exact: true }).waitFor()
  settings = (await page.evaluate(() => window.desktop.settings.load())).value
  const lite = settings.models.find((item) => item.providerId === provider.id)
  assert.equal(lite.remoteModelId, 'doubao-seed-2-1-lite-260915')
  assert.equal(lite.source, 'manual')
  assert.deepEqual(settings.modelRoutes.chat.modelKeys, [existing.key])
  await page.getByRole('button', { name: '设为默认对话模型', exact: true }).click()
  await page.waitForFunction(async (key) => (await window.desktop.settings.load()).value.modelRoutes.chat.modelKeys[0] === key, lite.key)
  settings = (await page.evaluate(() => window.desktop.settings.load())).value
  assert.deepEqual(settings.modelRoutes.chat.modelKeys, [lite.key, existing.key])
  await page.getByRole('combobox', { name: '火山方舟模型', exact: true }).selectOption('doubao-seed-2-1-pro-260915')
  await page.getByRole('button', { name: '添加模型', exact: true }).click()
  await page.getByRole('button', { name: '已添加', exact: true }).waitFor()
  await page.getByRole('button', { name: '测试对话', exact: true }).click()
  await page.locator('.connection-result.is-success').waitFor()
  const chatRequest = (await application.evaluate(() => globalThis.seedTest.requests)).at(-1)
  assert.equal(JSON.parse(chatRequest.body).model, 'doubao-seed-2-1-pro-260915', 'Test the selected model, not the first model added')
  assert.equal(JSON.parse(chatRequest.body).max_tokens, 16)
  assert.equal(chatRequest.url, 'https://ark.cn-beijing.volces.com/api/v3/chat/completions')
  const foreignModel = await page.evaluate(({ id, modelKey }) => window.desktop.models.testProvider({ id, modelKey }), { id: provider.id, modelKey: existing.key })
  assert.equal(foreignModel.error.code, 'INVALID_INPUT')
  const invalidKey = await page.evaluate((id) => window.desktop.models.testProvider({ id, modelKey: 123 }), provider.id)
  assert.equal(invalidKey.error.code, 'INVALID_INPUT')
  await page.getByRole('combobox', { name: '火山方舟模型', exact: true }).selectOption('custom')
  await page.getByRole('textbox', { name: '火山方舟模型 ID', exact: true }).fill('ep-regression-custom')
  await page.getByRole('textbox', { name: '火山方舟模型名称', exact: true }).fill('My Seed endpoint')
  await page.getByRole('button', { name: '添加模型', exact: true }).click()
  await page.getByRole('button', { name: '已添加', exact: true }).waitFor()
  settings = (await page.evaluate(() => window.desktop.settings.load())).value
  assert.ok(settings.models.some((model) => model.remoteModelId === 'ep-regression-custom' && model.source === 'manual'))
  console.log('PASS: manual Seed presets, explicit default with retained fallback, selected-model test and custom endpoint IDs')

  const chatRoute = settings.modelRoutes.chat
  await page.getByRole('tab', { name: '图片 Seedream', exact: true }).click()
  assert.equal(await page.getByRole('combobox', { name: '火山方舟模型', exact: true }).inputValue(), 'doubao-seedream-5-5-261028')
  assert.equal(await page.getByRole('button', { name: '测试对话', exact: true }).count(), 0, 'Do not send a paid chat test to image models')
  await page.getByRole('button', { name: '添加模型', exact: true }).click()
  await page.getByRole('button', { name: '已添加', exact: true }).waitFor()
  assert.equal((await page.evaluate(() => window.desktop.settings.load())).value.modelRoutes.image, undefined)
  await page.getByRole('button', { name: '设为默认图片模型', exact: true }).click()
  await page.waitForFunction(async () => Boolean((await window.desktop.settings.load()).value.modelRoutes.image))
  await page.getByRole('combobox', { name: '火山方舟模型', exact: true }).selectOption('doubao-seedream-4-5-251128')
  await page.locator('.ark-model-lifecycle').filter({ hasText: '已下线' }).waitFor()
  await page.getByRole('button', { name: '添加模型', exact: true }).click()
  await page.getByRole('button', { name: '已添加', exact: true }).waitFor()
  await page.getByRole('tab', { name: '视频 Seedance', exact: true }).click()
  await page.getByRole('button', { name: '添加模型', exact: true }).click()
  await page.getByRole('button', { name: '已添加', exact: true }).waitFor()
  await page.getByRole('button', { name: '设为默认视频模型', exact: true }).click()
  await page.waitForFunction(async () => Boolean((await window.desktop.settings.load()).value.modelRoutes.video))
  await page.getByRole('combobox', { name: '火山方舟模型', exact: true }).selectOption('custom')
  await page.getByRole('textbox', { name: '火山方舟模型 ID', exact: true }).fill('ep-legacy-video-ui')
  await page.getByRole('textbox', { name: '火山方舟模型名称', exact: true }).fill('Legacy endpoint')
  await page.getByRole('combobox', { name: '接口兼容型号', exact: true }).selectOption('doubao-seedance-1-5-pro-251215')
  await page.getByRole('button', { name: '添加模型', exact: true }).click()
  await page.getByRole('button', { name: '已添加', exact: true }).waitFor()
  settings = (await page.evaluate(() => window.desktop.settings.load())).value
  assert.deepEqual(settings.modelRoutes.chat, chatRoute)
  const latestVideo = settings.models.find((model) => model.remoteModelId === 'doubao-seedance-2-5-260628')
  const legacyImage = settings.models.find((model) => model.remoteModelId === 'doubao-seedream-4-5-251128')
  const legacyEndpoint = settings.models.find((model) => model.remoteModelId === 'ep-legacy-video-ui')
  assert.equal(legacyImage.badge, '已下线')
  assert.equal(legacyEndpoint.capabilityModelId, 'doubao-seedance-1-5-pro-251215')
  assert.equal(settings.modelRoutes.image.modelKeys[0], `${provider.id}:doubao-seedream-5-5-261028`)
  assert.equal(settings.modelRoutes.video.modelKeys[0], latestVideo.key)
  await page.getByRole('combobox', { name: '接口兼容型号', exact: true }).selectOption('doubao-seedance-2-5-260628')
  await page.getByRole('button', { name: '更新兼容型号', exact: true }).click()
  await page.waitForFunction(async (key) => (await window.desktop.settings.load()).value.models.find((model) => model.key === key).capabilityModelId === 'doubao-seedance-2-5-260628', legacyEndpoint.key)
  const remapped = (await page.evaluate(() => window.desktop.settings.load())).value.models.find((model) => model.key === legacyEndpoint.key)
  assert.equal(remapped.remoteModelId, 'ep-legacy-video-ui')
  assert.equal(remapped.badge, undefined, 'Updating an endpoint to a current capability must clear the old retirement badge')
  await page.getByRole('combobox', { name: '接口兼容型号', exact: true }).selectOption('doubao-seedance-1-5-pro-251215')
  await page.getByRole('button', { name: '更新兼容型号', exact: true }).click()
  await page.waitForFunction(async (key) => (await window.desktop.settings.load()).value.models.find((model) => model.key === key).capabilityModelId === 'doubao-seedance-1-5-pro-251215', legacyEndpoint.key)
  const invalidBasis = await page.evaluate((providerId) => window.desktop.models.addModel({ providerId, remoteModelId: 'ep-invalid', displayName: 'Invalid mapping', kind: 'video', capabilityModelId: 'doubao-seedream-5-5-261028' }), provider.id)
  assert.equal(invalidBasis.error.code, 'INVALID_INPUT')
  const invalidUpdate = await page.evaluate((key) => window.desktop.models.updateModel({ key, displayName: 'Legacy endpoint', kind: 'video', capabilityModelId: 'doubao-seedream-5-5-261028' }), legacyEndpoint.key)
  assert.equal(invalidUpdate.error.code, 'INVALID_INPUT')
  await page.getByRole('tab', { name: '图片 Seedream', exact: true }).click()
  console.log('PASS: unified Ark chat/image/video tabs, opt-in media defaults, historical warnings, preserved IDs and validated endpoint capability mappings')

  for (const [width, height, theme] of [[1600, 1000, 'light'], [1080, 720, 'light'], [1600, 1000, 'dark']]) {
    await page.setViewportSize({ width, height })
    await page.evaluate((theme) => window.desktop.settings.update({ theme }), theme)
    await page.evaluate((theme) => { document.querySelector('.app-root').className = `app-root theme-${theme}` }, theme)
    const layout = await page.locator('.provider-editor').evaluate((editor) => {
      const parent = editor.getBoundingClientRect()
      return [...editor.querySelectorAll('button, input, select')].filter((item) => item.getClientRects().length).map((item) => {
        const rect = item.getBoundingClientRect()
        return { name: item.textContent || item.getAttribute('aria-label'), inside: rect.left >= parent.left - 1 && rect.right <= parent.right + 1, width: rect.width }
      })
    })
    assert.ok(layout.every((item) => item.inside && item.width > 0), JSON.stringify(layout))
    await page.screenshot({ path: join(tmpdir(), `drawcanvas-seed-${width}-${theme}.png`) })
  }
  await page.setViewportSize({ width: 1600, height: 1000 })
  await page.locator('.provider-directory > button').filter({ hasText: 'Existing service' }).click()
  assert.equal(await page.getByLabel('Base URL').inputValue(), 'https://models.example/v1')
  await page.getByRole('button', { name: '获取模型', exact: true }).click()
  await page.waitForFunction(async () => (await window.desktop.settings.load()).value.models.some((model) => model.remoteModelId === 'mock-discovered-chat'))
  await page.evaluate(async () => {
    const created = await window.desktop.models.createProvider({ name: 'Pro only', adapterId: 'volcengine', baseUrl: 'https://ark.cn-beijing.volces.com/api/v3' })
    await window.desktop.models.addModel({ providerId: created.value.providers.at(-1).id, remoteModelId: 'doubao-seed-2-1-pro-260915', displayName: 'Seed Pro', kind: 'chat' })
  })
  await page.reload()
  settings = (await page.evaluate(() => window.desktop.settings.load())).value
  assert.deepEqual(settings.modelRoutes.chat.modelKeys, [lite.key, existing.key])
  assert.ok(settings.models.some((model) => model.remoteModelId === 'ep-regression-custom'))
  await page.getByRole('button', { name: '模型设置', exact: true }).click()
  await page.getByRole('button', { name: /^API 服务/ }).click()
  await page.locator('.provider-directory > button').filter({ hasText: 'Pro only' }).click()
  assert.equal(await page.getByRole('combobox', { name: '火山方舟模型', exact: true }).inputValue(), 'doubao-seed-2-1-pro-260915')
  const canvas = {
    version: 1, id: 'ark-video-options', name: 'Ark video options', updatedAt: new Date().toISOString(), viewport: { x: 20, y: 20, zoom: 1 },
    nodes: [
      { id: 'prompt', type: 'prompt', title: 'Test prompt', subtitle: 'A moving scene', x: 10, y: 10 },
      { id: 'video', type: 'video', title: 'Ark video', modelKey: latestVideo.key, x: 360, y: 10 },
    ], connections: [{ id: 'prompt-video', from: 'prompt', to: 'video' }],
  }
  const saved = await page.evaluate((canvas) => window.desktop.canvas.saveAutosave(canvas), canvas)
  assert.equal(saved.ok, true)
  await page.reload()
  await page.locator('.project-card-open').filter({ hasText: 'Ark video options' }).click()
  const videoNode = page.locator('article[data-node-id="video"]')
  const resolutions = videoNode.getByRole('combobox', { name: /^清晰度/ })
  const durations = videoNode.getByRole('combobox', { name: /^时长/ })
  await resolutions.waitFor()
  assert.deepEqual(await resolutions.locator('option').evaluateAll((options) => options.map((option) => option.value)), ['480P', '720P', '1080P', '4K'])
  assert.equal(await durations.locator('option').last().getAttribute('value'), '30')
  await videoNode.getByRole('combobox', { name: /^模型/ }).selectOption(legacyEndpoint.key)
  await page.waitForFunction(() => document.querySelectorAll('.node-video .video-fields label:first-child option').length === 3)
  assert.deepEqual(await resolutions.locator('option').evaluateAll((options) => options.map((option) => option.value)), ['720P', '1080P'])
  assert.deepEqual(await durations.locator('option').evaluateAll((options) => options.map((option) => option.value)), ['5', '6', '10'])
  assert.deepEqual(errors, [])
  console.log('PASS: desktop and minimum-window layout, light/dark screenshots, compatible-service discovery and persisted settings after reload')
} finally {
  await application?.close()
  await rm(directory, { recursive: true, force: true })
}
