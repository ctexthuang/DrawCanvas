import assert from 'node:assert/strict'
import { mkdir } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { createRequire } from 'node:module'
import { fileURLToPath } from 'node:url'
import { createServer } from 'vite'
import react from '@vitejs/plugin-react'

// Reuse an installed Playwright runtime; this test does not install dependencies.
const require = createRequire(import.meta.url)
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright')
const outputDirectory = process.env.CANVAS_TEST_OUTPUT || join(tmpdir(), 'drawcanvas-regression')
await mkdir(outputDirectory, { recursive: true })
const root = fileURLToPath(new URL('..', import.meta.url))
const server = await createServer({
  configFile: false,
  root,
  logLevel: 'error',
  define: { __APP_VERSION__: '"regression"' },
  plugins: [
    react(),
    {
      name: 'canvas-regression-fixture',
      configureServer(vite) {
        vite.middlewares.use('/__canvas_test', (_request, response, next) => {
          void vite.transformIndexHtml('/__canvas_test', '<div id="root"></div><script type="module" src="/scripts/fixtures/canvas-regression.tsx"></script>').then((html) => {
            response.setHeader('Content-Type', 'text/html')
            response.end(html)
          }).catch(next)
        })
      },
    },
  ],
  server: { host: '127.0.0.1', port: 0 },
})
let browser
try {
  await server.listen()
  const address = server.httpServer.address()
  browser = await chromium.launch({ headless: true, channel: process.env.PLAYWRIGHT_CHANNEL || 'chrome' })
  const page = await browser.newPage({ viewport: { width: 1600, height: 1050 }, deviceScaleFactor: 2 })
  const errors = []
  page.on('pageerror', (error) => errors.push(error.message))
  await page.goto(`http://127.0.0.1:${address.port}/__canvas_test`)
  await page.locator('.image-layer-preview-stage img').waitFor()
  assert.equal(await page.getByRole('button', { name: '运行工作流', exact: true }).count(), 0)
  assert.equal(await page.locator('.workflow-retry-button').count(), 0)
  const initial = await page.evaluate(() => window.regressionDocument)

  for (const sourceType of ['prompt', 'shot-list']) {
    for (const withReferences of [false, true]) {
      await page.evaluate(({ sourceType, withReferences }) => window.setRegressionDocument({
        version: 1, id: `prompt-format-${sourceType}-${withReferences}`, name: 'Prompt formatting', updatedAt: new Date().toISOString(),
        viewport: { x: 20, y: 20, zoom: 1 },
        nodes: [{ id: 'format-source', type: sourceType, title: 'Formatting', x: 20, y: 20, width: 400, height: 500,
          ...(sourceType === 'prompt' ? { subtitle: 'Before' } : { storyboardShots: [{ id: 'format-shot', index: 1, title: 'Shot', prompt: 'Before', durationSeconds: 6 }] }) },
        ...(withReferences ? [{ id: 'format-folder', type: 'reference-folder', title: 'References', imageFileNames: ['format-a.png', 'format-b.png'], x: -400, y: 20 }] : [])],
        connections: withReferences ? [{ id: 'format-reference', from: 'format-folder', to: 'format-source' }] : [],
      }), { sourceType, withReferences })
      const source = page.locator('article[data-node-id="format-source"]')
      const editor = source.getByLabel(sourceType === 'prompt' ? '提示词' : '镜头 1 提示词', { exact: true })
      const formattedPrompt = 'Two  spaces\n\tIndented  line @参考图2'
      await editor.fill(formattedPrompt)
      assert.equal(await editor.inputValue(), formattedPrompt, 'Editing prompts must preserve indentation and repeated spaces')
      await source.getByRole('textbox', { name: '节点标题', exact: true }).fill('Updated title')
      assert.equal(await editor.inputValue(), formattedPrompt, 'Unrelated canvas updates must not rewrite prompt formatting')
      if (withReferences) {
        await source.getByRole('button', { name: '移除参考图 1', exact: true }).click()
        assert.equal(await editor.inputValue(), formattedPrompt.replace('@参考图2', '@参考图1'), 'Reference renumbering must not change surrounding whitespace')
        await page.getByTitle(/^撤销/).click()
        assert.equal(await editor.inputValue(), formattedPrompt)
      }
    }
  }
  console.log('PASS: prompt and shot text preserve whitespace during edits, unrelated updates, reference renumbering and undo')

  async function reset(zoom, patch = {}) {
    await page.evaluate(({ initial, zoom, patch }) => window.setRegressionDocument({
      ...initial, id: `regression-${zoom}-${Math.random()}`,
      viewport: { x: 40, y: 30, zoom },
      nodes: initial.nodes.map((node) => node.id === 'split' ? { ...node, ...patch } : node),
    }), { initial, zoom, patch })
    await page.waitForTimeout(100)
  }

  for (const zoom of [0.5, 0.75, 1, 1.5]) {
    await reset(zoom)
    const geometry = await page.evaluate(() => {
      const card = document.querySelector('article[data-node-id="split"]')
      const rect = card.getBoundingClientRect()
      const port = card.querySelector('[data-port="output"]').getBoundingClientRect()
      const line = document.querySelector('.is-layer-split-output .connection-line')
      const start = line.getPointAtLength(0)
      const screen = new DOMPoint(start.x, start.y).matrixTransform(line.getScreenCTM())
      return {
        width: rect.width,
        error: Math.hypot(screen.x - port.left - port.width / 2, screen.y - port.top - port.height / 2),
      }
    })
    assert.ok(Math.abs(geometry.width - 430 * zoom) < 0.1, `Card width differs from graph width at ${zoom}: ${JSON.stringify(geometry)}`)
    assert.ok(geometry.error < 0.1, `Detached output port at ${zoom}: ${geometry.error}`)

    // Select only the right edge; this fails when the drawn and hit-test widths disagree.
    const box = await page.locator('article[data-node-id="split"]').boundingBox()
    const x = box.x + box.width - 4 * zoom
    await page.mouse.move(x, box.y - 15)
    await page.mouse.down()
    await page.mouse.move(box.x + box.width + 15, box.y + 60 * zoom, { steps: 8 })
    await page.mouse.up()
    assert.equal(await page.locator('article[data-node-id="split"].is-selected').count(), 1, `Right-edge marquee misses at ${zoom}`)

    await page.mouse.move(box.x + box.width + 20, box.y - 15)
    await page.mouse.down()
    await page.mouse.move(box.x + box.width + 45, box.y + 60 * zoom, { steps: 8 })
    await page.mouse.up()
    assert.equal(await page.locator('article[data-node-id="split"].is-selected').count(), 0, `Empty-space marquee selects card at ${zoom}`)
    console.log(`PASS: port alignment and marquee selection at ${zoom * 100}%`)
  }

  for (const zoom of [0.2, 0.45]) {
    await reset(zoom)
    const contentVisibility = await page.locator('article[data-node-id="split"] .image-layer-node-body').evaluate((element) => ({
      display: getComputedStyle(element).display,
      visibility: getComputedStyle(element).visibility,
    }))
    assert.notEqual(contentVisibility.display, 'none', `Node content display is hidden at ${zoom}`)
    assert.notEqual(contentVisibility.visibility, 'hidden', `Node content visibility is hidden at ${zoom}`)
    console.log(`PASS: node content remains visible at ${zoom * 100}%`)
  }

  for (const width of [220, 430, 700]) {
    await reset(0.75, { width })
    const stage = await page.locator('.image-layer-preview-stage').boundingBox()
    assert.ok(Math.abs(stage.width - stage.height) < 0.1, `Square preview distorted at card width ${width}`)
    const before = await page.evaluate(() => window.regressionDocument.nodes.find((node) => node.id === 'split').imageLayers[0].bounds)
    const layerBox = await page.locator('.image-layer-box').first().boundingBox()
    await page.mouse.move(layerBox.x + layerBox.width / 2, layerBox.y + layerBox.height / 2)
    await page.mouse.down()
    await page.mouse.move(layerBox.x + layerBox.width / 2 + stage.width * 0.05, layerBox.y + layerBox.height / 2 + stage.height * 0.04, { steps: 10 })
    await page.mouse.up()
    const after = await page.evaluate(() => window.regressionDocument.nodes.find((node) => node.id === 'split').imageLayers[0].bounds)
    assert.ok(Math.abs(after.x - before.x - 50) <= 1, `Layer x drifts at width ${width}`)
    assert.ok(Math.abs(after.y - before.y - 40) <= 1, `Layer y drifts at width ${width}`)
    console.log(`PASS: undistorted preview and crop drag at width ${width}`)
  }

  await reset(0.75)
  await page.getByRole('button', { name: '生成 2 个图片节点' }).click()
  await page.waitForFunction(() => window.regressionFiles?.length === 2)
  const crops = await page.evaluate(async () => {
    return Promise.all(window.regressionFiles.map(async (file) => {
      const bitmap = await createImageBitmap(file)
      const canvas = document.createElement('canvas')
      canvas.width = bitmap.width
      canvas.height = bitmap.height
      const context = canvas.getContext('2d')
      context.drawImage(bitmap, 0, 0)
      const pixel = (x, y) => [...context.getImageData(x, y, 1, 1).data]
      return {
        width: canvas.width,
        height: canvas.height,
        corner: pixel(0, 0),
        center: pixel(40, 40),
        detachedAccent: pixel(23, 368),
      }
    }))
  })
  assert.equal(crops[0].width, 330)
  assert.equal(crops[1].width, 220)
  for (const crop of crops) {
    assert.equal(crop.corner[3], 0)
    assert.equal(crop.center[3], 255)
  }
  assert.equal(crops[0].detachedAccent[3], 255, 'Detached illustration details must not be discarded')
  console.log('PASS: independent PNG crop sizes and transparent backgrounds')
  await reset(0.75)
  await page.screenshot({ path: join(outputDirectory, 'canvas-connections.png') })
  const sample = await page.evaluate(() => {
    const line = document.querySelector('.is-layer-split-output .connection-line')
    const local = line.getPointAtLength(0)
    const point = new DOMPoint(local.x, local.y).matrixTransform(line.getScreenCTM())
    return { x: point.x, y: point.y }
  })
  await page.screenshot({
    path: join(outputDirectory, 'connection-port.png'),
    clip: { x: sample.x - 20, y: sample.y - 65, width: 200, height: 130 },
  })

  await page.evaluate(() => {
    window.regressionImageRequests = []
    window.setRegressionDocument({
      version: 1, id: 'image-model-regression', name: 'Image models',
      updatedAt: new Date().toISOString(), viewport: { x: 20, y: 20, zoom: 1 },
      nodes: [
        { id: 'prompt', type: 'prompt', title: 'Prompt', subtitle: 'Test image', x: 0, y: 0 },
        { id: 'generator', type: 'generator', title: 'Image generation', x: 330, y: 0, imageSize: '1536x1024' },
        {
          id: 'compositor', type: 'compositor', title: 'Image editing', x: 660, y: 0,
          subtitle: 'Combine the references', modelKey: 'custom-relay:gpt-image-2.5-sunburst', imageSize: 'auto',
        },
        { id: 'reference-1', type: 'image', title: 'Reference 1', x: 0, y: 360, imageFileName: 'source.png' },
        { id: 'reference-2', type: 'image', title: 'Reference 2', x: 330, y: 360, imageFileName: 'reference-2.png' },
      ],
      connections: [
        { id: 'prompt-generator', from: 'prompt', to: 'generator' },
        { id: 'reference-1-compositor', from: 'reference-1', to: 'compositor' },
        { id: 'reference-2-compositor', from: 'reference-2', to: 'compositor' },
      ],
    })
  })
  const generator = page.locator('article[data-node-id="generator"]')
  const compositor = page.locator('article[data-node-id="compositor"]')
  const modelSelect = generator.getByRole('combobox', { name: /^模型/ })
  const sizeSelect = generator.getByRole('combobox', { name: /^尺寸/ })
  await generator.waitFor()
  assert.equal(await sizeSelect.inputValue(), '1536x1024', 'Default custom-provider model preserves landscape size')
  const expectedSizes = ['auto', '1024x1024', '1536x1024', '1024x1536', '2048x2048', '2048x1152', '3840x2160', '2160x3840']
  assert.deepEqual(await sizeSelect.locator('option').evaluateAll((items) => items.map((item) => item.value)), expectedSizes)
  await sizeSelect.selectOption('auto')
  await generator.getByRole('button', { name: '生成图片', exact: true }).click()
  await page.waitForFunction(() => window.regressionImageRequests.length === 1)
  const defaultRequest = await page.evaluate(() => window.regressionImageRequests[0])
  assert.equal(defaultRequest.modelKey, undefined, 'Following the default must leave fallback routing enabled')
  assert.equal(defaultRequest.size, 'auto')

  await modelSelect.selectOption('custom-relay:gpt-image-2.5-sunburst')
  assert.equal(await sizeSelect.inputValue(), 'auto')
  await sizeSelect.selectOption('3840x2160')
  await generator.getByRole('button', { name: '生成图片', exact: true }).click()
  await page.waitForFunction(() => window.regressionImageRequests.length === 2)
  const explicitRequest = await page.evaluate(() => window.regressionImageRequests[1])
  assert.equal(explicitRequest.modelKey, 'custom-relay:gpt-image-2.5-sunburst')
  assert.equal(explicitRequest.size, '3840x2160')
  await modelSelect.selectOption('custom-openai:gpt-image-1')
  assert.equal(await sizeSelect.inputValue(), '1536x1024', 'Older models should normalize to a supported size')
  assert.equal(await sizeSelect.locator('option[value="3840x2160"]').count(), 0)

  await compositor.getByRole('button', { name: '合成图片', exact: true }).click()
  await page.waitForFunction(() => window.regressionImageRequests.length === 3)
  const editRequest = await page.evaluate(() => window.regressionImageRequests[2])
  assert.equal(editRequest.modelKey, 'custom-relay:gpt-image-2.5-sunburst')
  assert.equal(editRequest.size, 'auto')
  assert.deepEqual(editRequest.referenceImageFileNames, ['source.png', 'reference-2.png'])
  await modelSelect.selectOption('custom-openai:gpt-image-2.5-flare')
  await page.screenshot({ path: join(outputDirectory, 'image-models.png') })
  console.log('PASS: canvas image-model switching, custom-provider sizes, default routing and reference-image requests')

  const initialGenerator = await page.evaluate(() => window.createRegressionCanvas(
    'Custom provider', 'Test prompt', 'custom-volcengine:doubao-seedream-5-0-260128', 'Seedream', 'volcengine',
  ).nodes.find((node) => node.type === 'generator'))
  assert.equal(initialGenerator.imageSize, '2048x2048', 'New canvases must use the actual adapter when selecting a default size')
  assert.match(initialGenerator.subtitle, /2048/)
  assert.equal(initialGenerator.modelKey, undefined, 'New canvases must keep following the default route')
  console.log('PASS: new-canvas model defaults match custom-provider capabilities')

  await page.evaluate(() => window.setRegressionDocument({
    version: 1, id: 'video-reference-regression', name: 'Video reference', updatedAt: new Date().toISOString(),
    viewport: { x: 30, y: 30, zoom: 1 }, nodes: [], connections: [],
  }))
  await page.locator('.canvas-node').waitFor({ state: 'detached' })
  const dropVideo = async (urlOnly = false) => {
    await page.evaluate(async (urlOnly) => {
      const transfer = new DataTransfer()
      if (urlOnly) transfer.setData('text/uri-list', 'https://video.example/sample.webm')
      else {
        const bytes = await (await fetch('/scripts/fixtures/video-reference.webm')).arrayBuffer()
        transfer.items.add(new File([bytes], 'Reference.webm', { type: 'video/webm' }))
      }
      document.querySelector('.canvas-stage').dispatchEvent(new DragEvent('drop', {
        bubbles: true, cancelable: true, dataTransfer: transfer, clientX: 260, clientY: 180,
      }))
    }, urlOnly)
  }
  await dropVideo()
  const videoNode = page.locator('.node-video-reference').first()
  await videoNode.waitFor()
  assert.equal(await page.evaluate(() => window.regressionVideoImports[0].fileCount), 1)
  const metadata = await page.evaluate(async () => {
    const bytes = new Uint8Array(await (await fetch('/scripts/fixtures/video-reference.webm')).arrayBuffer())
    const sample = await window.sampleRegressionVideo(bytes, new AbortController().signal)
    const pixels = []
    for (const frame of sample.frames) {
      const bitmap = await createImageBitmap(new Blob([Uint8Array.from(frame.bytes).buffer], { type: 'image/jpeg' }))
      const canvas = document.createElement('canvas')
      canvas.width = bitmap.width
      canvas.height = bitmap.height
      const context = canvas.getContext('2d')
      context.drawImage(bitmap, 0, 0)
      const data = context.getImageData(0, 0, canvas.width, canvas.height).data
      let checksum = 0
      for (let index = 0; index < data.length; index += 16) checksum += data[index]
      pixels.push(checksum)
      bitmap.close()
    }
    return { duration: sample.duration, timestamps: sample.frames.map((frame) => frame.timestamp), pixels }
  })
  assert.ok(Math.abs(metadata.duration - 4) < 0.15)
  assert.ok(metadata.timestamps.length >= 3 && metadata.timestamps.at(-1) > 3.8)
  assert.ok(new Set(metadata.pixels).size > 1, 'Sampled frames must show different points in the real video')
  await page.evaluate(() => { window.regressionVideoFailure = true })
  await videoNode.getByRole('button', { name: '反推提示词', exact: true }).click()
  await videoNode.getByRole('alert').filter({ hasText: 'Simulated vision failure' }).waitFor()
  assert.equal(await page.locator('.node-prompt').count(), 0)
  await page.evaluate(() => { window.regressionVideoFailure = false })
  await videoNode.getByRole('button', { name: '反推提示词', exact: true }).click()
  await page.locator('.node-prompt').waitFor()
  const videoResult = await page.evaluate(() => ({
    node: window.regressionDocument.nodes.find((node) => node.type === 'video-reference'),
    prompt: window.regressionDocument.nodes.find((node) => node.type === 'prompt'),
    connections: window.regressionDocument.connections,
    request: { modelKey: window.regressionVideoRequests.at(-1).modelKey, frameCount: window.regressionVideoRequests.at(-1).frames.length },
  }))
  assert.match(videoResult.prompt.subtitle, /cinematic/)
  assert.equal(videoResult.node.videoAnalysisPrompt, videoResult.prompt.subtitle)
  assert.equal(videoResult.connections[0].from, videoResult.node.id)
  assert.equal(videoResult.connections[0].to, videoResult.prompt.id)
  assert.equal(videoResult.request.modelKey, undefined, 'Default chat fallback must remain enabled')
  await videoNode.getByLabel('视频分析模型').selectOption('test:vision')
  await videoNode.getByRole('button', { name: '重新反推提示词', exact: true }).click()
  await page.waitForFunction(() => window.regressionVideoRequests.at(-1).modelKey === 'test:vision' && window.regressionDocument.nodes.filter((node) => node.type === 'prompt').length === 2)
  await dropVideo(true)
  await page.waitForFunction(() => window.regressionVideoImports.length === 2)
  assert.deepEqual(await page.evaluate(() => window.regressionVideoImports[1].urls), ['https://video.example/sample.webm'])
  await page.evaluate(() => {
    const transfer = new DataTransfer()
    transfer.setData('text/plain', 'https://video.example/plain.webm\nhttps://video.example/second.mp4')
    document.querySelector('.canvas-stage').dispatchEvent(new DragEvent('drop', {
      bubbles: true, cancelable: true, dataTransfer: transfer, clientX: 260, clientY: 180,
    }))
  })
  await page.waitForFunction(() => window.regressionVideoImports.length === 3)
  assert.deepEqual(await page.evaluate(() => window.regressionVideoImports[2].urls), ['https://video.example/plain.webm', 'https://video.example/second.mp4'])
  const ordinaryText = await page.evaluate(() => {
    const transfer = new DataTransfer()
    transfer.setData('text/plain', 'An ordinary prompt, not a video URL')
    const event = new DragEvent('drop', { bubbles: true, cancelable: true, dataTransfer: transfer })
    document.querySelector('.canvas-stage').dispatchEvent(event)
    return { prevented: event.defaultPrevented, imports: window.regressionVideoImports.length }
  })
  assert.deepEqual(ordinaryText, { prevented: false, imports: 3 })
  await page.evaluate(() => { window.regressionVideoDelay = 700 })
  await videoNode.getByRole('button', { name: '重新反推提示词', exact: true }).click()
  await page.waitForFunction(() => window.regressionVideoRequests.length === 4)
  await page.evaluate(() => window.setRegressionDocument({
    version: 1, id: 'another-canvas', name: 'Another canvas', updatedAt: new Date().toISOString(),
    viewport: { x: 0, y: 0, zoom: 1 }, nodes: [], connections: [],
  }))
  await page.waitForTimeout(900)
  assert.equal(await page.evaluate(() => window.regressionDocument.nodes.length), 0, 'Late analysis must not write into another canvas')
  console.log('PASS: video drop, timed frame pixels, reverse prompts, retry, fixed/default models, URL import and late-result isolation')

  const resetReference = async () => {
    await page.evaluate(() => window.setRegressionDocument({
      version: 1, id: 'video-lifecycle', name: 'Video lifecycle', updatedAt: new Date().toISOString(),
      viewport: { x: 30, y: 30, zoom: 1 }, connections: [],
      nodes: [{ id: 'reference', type: 'video-reference', title: 'Reference', videoFileName: '12345678-1234-4123-8123-123456789abc.webm', x: 50, y: 50 }],
    }))
    await page.locator('article[data-node-id="reference"]').waitFor()
  }
  await resetReference()
  await page.evaluate(() => {
    window.regressionVideoDelay = 700
    window.regressionVideoImportDelay = 400
  })
  await page.getByRole('button', { name: '反推提示词', exact: true }).click()
  await page.waitForFunction(() => window.regressionVideoRequests.length === 5)
  await page.evaluate(() => window.setRegressionCanvasVisible(false))
  await page.waitForFunction(() => window.regressionDocument.nodes[0].generationStatus === 'failed', null, { timeout: 2000 })
  await page.evaluate(() => window.setRegressionCanvasVisible(true))
  await page.locator('article[data-node-id="reference"]').waitFor()
  await page.waitForTimeout(800)
  assert.equal(await page.locator('.node-prompt').count(), 0)
  assert.equal(await page.getByRole('button', { name: '更换视频', exact: true }).isEnabled(), true)

  await page.getByRole('button', { name: '更换视频', exact: true }).click()
  await page.evaluate(() => window.setRegressionDocument({ ...window.regressionDocument, nodes: [], connections: [] }))
  await page.waitForTimeout(600)
  assert.equal(await page.evaluate(() => window.regressionDocument.nodes.length), 0, 'Finishing an import must not recreate a deleted target node')
  await resetReference()
  const importsBeforeRace = await page.evaluate(() => {
    window.regressionVideoImportDelay = 650
    return window.regressionVideoImports.length
  })
  await page.getByRole('button', { name: '更换视频', exact: true }).click()
  await page.waitForFunction((count) => window.regressionVideoImports.length === count + 1, importsBeforeRace)
  await page.evaluate(() => { window.regressionVideoImportDelay = 40 })
  await page.getByRole('button', { name: '更换视频', exact: true }).click()
  const newerFileName = `12345678-1234-4123-8123-${String(importsBeforeRace + 2).padStart(12, '0')}.webm`
  await page.waitForFunction((fileName) => window.regressionDocument.nodes[0].videoFileName === fileName, newerFileName)
  await page.waitForTimeout(800)
  assert.equal(await page.evaluate(() => window.regressionDocument.nodes[0].videoFileName), newerFileName, 'An older import must not overwrite a newer replacement')
  await page.evaluate(() => window.setRegressionDocument({
    ...window.regressionDocument,
    nodes: window.regressionDocument.nodes.map((node) => ({ ...node, generationStatus: 'generating' })),
  }))
  await page.waitForFunction(() => window.regressionDocument.nodes[0].generationStatus === 'failed')
  console.log('PASS: interrupted analysis recovers its status and deleted import targets remain deleted')

  await page.evaluate(() => window.setRegressionDocument({
    version: 1, id: 'video-reference-count', name: 'Reference count', updatedAt: new Date().toISOString(),
    viewport: { x: 20, y: 20, zoom: 1 },
    nodes: [
      { id: 'video-prompt', type: 'prompt', title: 'Prompt', subtitle: 'A cinematic scene', x: 0, y: 0 },
      { id: 'video-generator', type: 'video', title: 'Video', modelKey: 'test-ark:doubao-seedance-2-5-260628', x: 380, y: 0, height: 650 },
      ...Array.from({ length: 13 }, (_, index) => ({ id: `reference-${index}`, type: 'image', title: `Reference ${index}`, imageFileName: `ref-${index}.png`, x: -600, y: index * 300 })),
    ],
    connections: [
      { id: 'prompt-video', from: 'video-prompt', to: 'video-generator' },
      ...Array.from({ length: 13 }, (_, index) => ({ id: `reference-link-${index}`, from: `reference-${index}`, to: 'video-generator' })),
    ],
  }))
  const videoGenerator = page.locator('article[data-node-id="video-generator"]')
  await videoGenerator.getByRole('button', { name: '生成视频', exact: true }).click()
  await page.waitForFunction(() => window.regressionNotifications.at(-1)?.includes('12 张参考图'))
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests.length), 0, 'Do not silently truncate 13 references into a paid 12-image request')
  await page.evaluate(() => window.setRegressionDocument({
    ...window.regressionDocument,
    nodes: window.regressionDocument.nodes.filter((node) => node.id !== 'reference-12'),
    connections: window.regressionDocument.connections.filter((connection) => connection.from !== 'reference-12'),
  }))
  await videoGenerator.getByRole('button', { name: '生成视频', exact: true }).click()
  await page.waitForFunction(() => window.regressionVideoGenerationRequests.length === 1)
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests[0].referenceImageFileNames.length), 12)
  await videoGenerator.getByRole('combobox', { name: /^模型/ }).selectOption('test-ark:doubao-seedance-2-0-260128')
  await videoGenerator.getByRole('button', { name: '生成视频', exact: true }).click()
  await page.waitForFunction(() => window.regressionNotifications.at(-1)?.includes('9 张参考图'))
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests.length), 1)
  await videoGenerator.getByRole('combobox', { name: /^模型/ }).selectOption('test-mini:MiniMax-H3')
  await videoGenerator.getByRole('button', { name: '生成视频', exact: true }).click()
  await page.waitForFunction(() => window.regressionNotifications.at(-1)?.includes('9 张参考图'))
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests.length), 1)
  await videoGenerator.getByRole('combobox', { name: /^模型/ }).selectOption('test-mini:MiniMax-Hailuo-2.3')
  await videoGenerator.getByRole('button', { name: '生成视频', exact: true }).click()
  await page.waitForFunction(() => window.regressionNotifications.at(-1)?.includes('1 张参考图'))
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests.length), 1)
  await videoGenerator.getByRole('combobox', { name: /^模型/ }).selectOption('')
  await videoGenerator.getByRole('button', { name: '生成视频', exact: true }).click()
  await page.waitForFunction(() => window.regressionVideoGenerationRequests.length === 2)
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests[1].modelKey), undefined, 'Default routing must remain enabled to find a compatible fallback')
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests[1].referenceImageFileNames.length), 12)
  console.log('PASS: plain-text video links import without intercepting ordinary text; excessive references stop before generation instead of truncating')

  await page.evaluate(() => {
    window.regressionVideoDelay = 0
    window.regressionDialogueFailure = false
    window.regressionVideoGenerationRequests = []
    window.setRegressionDocument({
      version: 1, id: 'video-dialogue-workflow', name: 'Video dialogue', updatedAt: new Date().toISOString(),
      viewport: { x: 30, y: 30, zoom: 0.85 }, connections: [],
      nodes: [{ id: 'workflow-source', type: 'video-reference', title: 'Source video', videoFileName: '12345678-1234-4123-8123-123456789abc.webm', x: 20, y: 20 }],
    })
  })
  const workflowSource = page.locator('article[data-node-id="workflow-source"]')
  await workflowSource.getByRole('checkbox', { name: '摘录台词', exact: true }).check()
  await workflowSource.getByRole('combobox', { name: '台词提取模型', exact: true }).selectOption('test:dialogue')
  await workflowSource.getByRole('button', { name: '反推提示词', exact: true }).click()
  await page.locator('.node-dialogue').waitFor()
  const chain = await page.evaluate(() => ({
    prompt: window.regressionDocument.nodes.find((node) => node.type === 'prompt'),
    dialogue: window.regressionDocument.nodes.find((node) => node.type === 'dialogue'),
    video: window.regressionDocument.nodes.find((node) => node.type === 'video'),
    connections: window.regressionDocument.connections,
    request: window.regressionVideoRequests.at(-1),
  }))
  assert.equal(chain.request.extractDialogue, true)
  assert.equal(chain.request.dialogueModelKey, 'test:dialogue')
  assert.equal(chain.dialogue.modelKey, 'test:dialogue')
  assert.equal(await workflowSource.getByRole('combobox', { name: '视频分析模型', exact: true }).inputValue(), '')
  assert.equal(await page.evaluate(() => window.regressionDocument.nodes.find((node) => node.id === 'workflow-source').videoDialogueModelKey), 'test:dialogue')
  const actualAudio = await page.evaluate(() => {
    const audio = window.regressionVideoRequests.at(-1).audio
    return { length: audio?.length, header: audio ? String.fromCharCode(...audio.slice(0, 4)) : '', nonzero: audio?.slice(44).some((value) => value !== 0) }
  })
  assert.ok(actualAudio.length > 120_000, JSON.stringify(chain.request.audioError))
  assert.equal(actualAudio.header, 'RIFF')
  assert.equal(actualAudio.nonzero, true, 'Send a decoded real audio track, not a silent placeholder')
  assert.equal(await workflowSource.getByRole('combobox').count(), 2, 'Visual and dialogue models must be independently selectable')
  const audioErrors = await page.evaluate(async () => {
    const bytes = new Uint8Array(await (await fetch('/scripts/fixtures/video-reference.webm')).arrayBuffer())
    const errors = []
    for (const [duration, aborted] of [[4, false], [601, false], [4, true]]) {
      const controller = new AbortController()
      if (aborted) controller.abort()
      try { await window.extractRegressionAudio(bytes, duration, controller.signal); errors.push('unexpected success') }
      catch (error) { errors.push(error.message) }
    }
    return errors
  })
  assert.match(audioErrors[0], /无法读取音轨/)
  assert.match(audioErrors[1], /10 分钟/)
  assert.doesNotMatch(audioErrors[2], /unexpected success/)
  assert.ok(Math.abs(chain.prompt.sourceVideoDuration - 4) < 0.15)
  assert.match(chain.dialogue.subtitle, /Welcome back/)
  assert.equal(chain.connections.filter((connection) => connection.to === chain.video.id).length, 2)
  const workflowPrompt = page.locator(`article[data-node-id="${chain.prompt.id}"]`)
  const workflowDialogue = page.locator(`article[data-node-id="${chain.dialogue.id}"]`)
  const workflowVideo = page.locator(`article[data-node-id="${chain.video.id}"]`)
  await page.evaluate(({ promptId }) => window.setRegressionDocument({
    ...window.regressionDocument,
    nodes: [...window.regressionDocument.nodes,
      { id: 'workflow-reference', type: 'image', title: 'Reference', imageFileName: 'workflow.png', x: -400, y: 0 },
      { id: 'workflow-folder', type: 'reference-folder', title: 'Folder', imageFileNames: ['folder.png'], x: -400, y: 340 },
    ],
    connections: [...window.regressionDocument.connections,
      { id: 'image-prompt', from: 'workflow-reference', to: promptId },
      { id: 'folder-prompt', from: 'workflow-folder', to: promptId },
    ],
  }), { promptId: chain.prompt.id })
  const editedVisual = 'A red sports car based on @参考图1 and @参考图2, following the same camera movement.'
  const editedDialogue = 'We can change the dialogue independently.'
  await workflowPrompt.getByLabel('提示词', { exact: true }).fill(editedVisual)
  await workflowDialogue.getByRole('textbox', { name: '台词', exact: true }).fill(editedDialogue)
  assert.equal(await workflowPrompt.locator('.connected-reference-item').count(), 2)
  assert.equal(await workflowVideo.locator('.connected-reference-item').count(), 2)
  await workflowVideo.getByRole('button', { name: '生成视频', exact: true }).click()
  await page.waitForFunction(() => window.regressionVideoGenerationRequests.length === 1)
  const workflowRequest = await page.evaluate(() => window.regressionVideoGenerationRequests[0])
  assert.ok(workflowRequest.prompt.startsWith(editedVisual))
  assert.ok(workflowRequest.prompt.includes(editedDialogue))
  assert.deepEqual(workflowRequest.referenceImageFileNames, ['workflow.png', 'folder.png'])
  assert.equal(workflowRequest.duration, 4, 'The generated video must follow the analyzed source duration, not the old five-second default')
  assert.equal(workflowRequest.modelKey, undefined)

  await page.evaluate((promptId) => window.setRegressionDocument({
    ...window.regressionDocument,
    nodes: window.regressionDocument.nodes.map((node) => node.id === promptId ? { ...node, sourceVideoDuration: 19 } : node),
  }), chain.prompt.id)
  await workflowVideo.getByRole('status').filter({ hasText: '视频描述 19 秒，当前模型可生成 15 秒' }).waitFor()
  const durationMode = workflowVideo.getByRole('combobox', { name: '视频时长模式', exact: true })
  const durationInput = workflowVideo.getByRole('spinbutton', { name: '视频时长', exact: true })
  assert.equal(await durationInput.inputValue(), '19', 'The control must display the source duration, not the matched model duration')
  await durationMode.selectOption('manual')
  await durationInput.fill('6')
  await workflowVideo.getByRole('combobox', { name: /^模型/ }).selectOption('test-ark:doubao-seedance-2-5-260628')
  assert.equal(await durationInput.inputValue(), '6', 'Explicit user duration must not be overwritten by inherited source metadata')
  await durationInput.fill('120')
  assert.equal(await durationInput.inputValue(), '120')
  await workflowVideo.getByRole('alert').filter({ hasText: '当前模型不支持 120 秒' }).waitFor()
  assert.equal(await workflowVideo.getByRole('button', { name: '生成视频', exact: true }).isDisabled(), true, 'Manual duration must not silently downgrade before paid submission')
  await workflowVideo.locator('.video-node-body').evaluate((body) => { body.scrollTop = body.scrollHeight })
  await page.screenshot({ path: join(outputDirectory, 'video-duration-manual-120.png'), animations: 'disabled' })
  await durationInput.fill('121')
  await durationMode.focus()
  assert.equal(await durationInput.inputValue(), '120', 'A single video node is capped at 120 seconds')
  await durationMode.selectOption('description')
  assert.equal(await durationInput.inputValue(), '19')
  assert.equal(await durationInput.getAttribute('readonly'), '')
  await page.evaluate((promptId) => {
    window.setRegressionVideoModelsEnabled(false)
    window.setRegressionDocument({ ...window.regressionDocument,
      nodes: window.regressionDocument.nodes.map((node) => node.id === promptId ? { ...node, sourceVideoDuration: 23.7 } : node) })
  }, chain.prompt.id)
  assert.equal(await durationInput.inputValue(), '23.7')
  await workflowVideo.getByRole('status').filter({ hasText: '尚未配置可用视频模型' }).waitFor()
  await page.evaluate((promptId) => {
    window.setRegressionVideoModelsEnabled(true)
    window.setRegressionDocument({ ...window.regressionDocument,
      nodes: window.regressionDocument.nodes.map((node) => node.id === promptId ? { ...node, sourceVideoDuration: 19 } : node) })
  }, chain.prompt.id)

  await workflowVideo.getByRole('button', { name: '移除参考图 1', exact: true }).click()
  await page.waitForFunction((promptId) => !window.regressionDocument.connections.some((connection) => connection.from === 'workflow-reference' && connection.to === promptId), chain.prompt.id)
  assert.equal(await workflowPrompt.locator('.connected-reference-item').count(), 1)
  assert.equal(await workflowVideo.locator('.connected-reference-item').count(), 1)
  assert.match(await workflowPrompt.getByLabel('提示词', { exact: true }).inputValue(), /@参考图1/)
  assert.doesNotMatch(await workflowPrompt.getByLabel('提示词', { exact: true }).inputValue(), /@参考图2/)
  await page.evaluate(({ videoId }) => window.setRegressionDocument({
    ...window.regressionDocument,
    nodes: [...window.regressionDocument.nodes,
      { id: 'alternate-prompt', type: 'prompt', title: 'Alternate', subtitle: 'A completely different prompt', sourceVideoDuration: 8, x: 430, y: 850 },
      { id: 'alternate-reference', type: 'image', title: 'Alternate reference', imageFileName: 'alternate.png', x: -400, y: 850 },
    ],
    connections: [...window.regressionDocument.connections,
      { id: 'alternate-image-prompt', from: 'alternate-reference', to: 'alternate-prompt' },
      { id: 'alternate-prompt-video', from: 'alternate-prompt', to: videoId },
    ],
  }), { videoId: chain.video.id })
  await workflowVideo.getByRole('combobox', { name: '提示词来源', exact: true }).selectOption('alternate-prompt')
  await workflowVideo.getByRole('button', { name: '生成视频', exact: true }).click()
  await page.waitForFunction(() => window.regressionVideoGenerationRequests.length === 2)
  const alternateRequest = await page.evaluate(() => window.regressionVideoGenerationRequests[1])
  assert.ok(alternateRequest.prompt.startsWith('A completely different prompt'))
  assert.deepEqual(alternateRequest.referenceImageFileNames, ['alternate.png'], 'Only inherit references from the selected prompt')
  assert.equal(alternateRequest.duration, 8)
  await workflowVideo.getByRole('combobox', { name: '提示词来源', exact: true }).selectOption(chain.prompt.id)
  for (const [width, height, zoom] of [[1600, 1050, 0.85], [1080, 720, 0.65]]) {
    await page.setViewportSize({ width, height })
    await page.evaluate((zoom) => window.setRegressionDocument({ ...window.regressionDocument, viewport: { x: 30, y: 30, zoom } }), zoom)
    const cards = await page.locator('.canvas-node').evaluateAll((nodes) => nodes.filter((node) => !['alternate-prompt', 'alternate-reference', 'workflow-reference', 'workflow-folder'].includes(node.dataset.nodeId)).map((node) => ({ id: node.dataset.nodeId, rect: node.getBoundingClientRect().toJSON() })))
    for (let index = 0; index < cards.length; index += 1) for (const other of cards.slice(index + 1)) {
      const a = cards[index].rect, b = other.rect
      assert.ok(a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top, `Generated workflow cards overlap: ${cards[index].id} ${other.id}`)
    }
    const screenshotPage = await browser.newPage({ viewport: { width, height }, deviceScaleFactor: 1 })
    await screenshotPage.goto(page.url())
    await screenshotPage.locator('.canvas-stage').waitFor()
    await screenshotPage.evaluate((document) => window.setRegressionDocument(document), await page.evaluate(() => window.regressionDocument))
    await screenshotPage.locator('.node-dialogue').waitFor()
    const referenceLayout = await screenshotPage.locator('.node-video .connected-reference-strip').evaluate((strip) => {
      const rect = strip.getBoundingClientRect()
      return [...strip.children].every((child) => { const bounds = child.getBoundingClientRect(); return bounds.top >= rect.top && bounds.bottom <= rect.bottom })
    })
    assert.equal(referenceLayout, true, 'Reference-strip contents must not overlap the model controls')
    await screenshotPage.screenshot({ path: join(outputDirectory, `video-dialogue-${width}.png`), animations: 'disabled' })
    await screenshotPage.close()
  }
  await page.setViewportSize({ width: 1600, height: 1050 })
  await page.evaluate(() => { window.regressionDialogueFailure = true })
  await workflowSource.getByRole('button', { name: '重新反推提示词', exact: true }).click()
  await page.locator('.node-dialogue.is-failed').getByRole('alert').filter({ hasText: 'Simulated transcription failure' }).waitFor()
  assert.equal(await page.evaluate(() => window.regressionDocument.nodes.filter((node) => node.type === 'video').length), 2, 'A failed transcript must still preserve the visual-generation chain')
  console.log('PASS: editable reverse prompts and dialogue, automatic connected video, prompt-owned references, selected-prompt isolation, duration inheritance, manual override and partial failures')

  await page.evaluate(() => {
    window.regressionStoryboardRequests = []
    window.setRegressionDocument({
      version: 1, id: 'storyboard-generator', name: 'Storyboard generator', updatedAt: new Date().toISOString(),
      viewport: { x: 20, y: 20, zoom: 1 }, connections: [],
      nodes: [{ id: 'storyboard-source', type: 'storyboard', title: 'Storyboard', subtitle: 'A continuous short story', x: 20, y: 20, storyboardShotCount: 4 }],
    })
  })
  await page.getByRole('button', { name: '生成分镜节点', exact: true }).click()
  const shotList = page.locator('.node-shot-list')
  await shotList.waitFor()
  const beforeRegeneration = await page.evaluate(() => window.regressionDocument.nodes.find((node) => node.type === 'shot-list').storyboardShots)
  await shotList.getByRole('button', { name: '重新生成镜头 2 提示词', exact: true }).click()
  await page.waitForFunction(() => window.regressionDocument.nodes.find((node) => node.type === 'shot-list').storyboardShots[1].prompt.endsWith('Regenerated.'))
  const regenerated = await page.evaluate(() => ({ shots: window.regressionDocument.nodes.find((node) => node.type === 'shot-list').storyboardShots, request: window.regressionStoryboardRequests.at(-1) }))
  assert.equal(regenerated.request.shotCount, 1)
  assert.deepEqual(regenerated.request.regenerateShot.shots, beforeRegeneration)
  assert.equal(regenerated.request.modelKey, undefined)
  assert.deepEqual(regenerated.shots.filter((_, index) => index !== 1), beforeRegeneration.filter((_, index) => index !== 1))
  assert.equal(regenerated.shots[1].durationSeconds, beforeRegeneration[1].durationSeconds)
  await page.evaluate(() => { window.regressionStoryboardDelay = 300 })
  await shotList.getByRole('button', { name: '重新生成镜头 2 提示词', exact: true }).click()
  await shotList.getByLabel('镜头 2 提示词', { exact: true }).fill('Manually edited while regeneration is pending')
  await page.waitForFunction(() => window.regressionNotifications.at(-1)?.includes('未覆盖当前内容'))
  assert.equal(await shotList.getByLabel('镜头 2 提示词', { exact: true }).inputValue(), 'Manually edited while regeneration is pending')
  await page.evaluate(() => { window.regressionStoryboardFailure = true; window.regressionStoryboardDelay = 0 })
  await shotList.getByRole('button', { name: '重新生成镜头 2 提示词', exact: true }).click()
  await page.waitForFunction(() => window.regressionNotifications.at(-1)?.includes('No provider calls'))
  assert.equal(await shotList.getByLabel('镜头 2 提示词', { exact: true }).inputValue(), 'Manually edited while regeneration is pending')
  await page.evaluate(() => { window.regressionStoryboardFailure = false })
  await shotList.getByLabel('镜头 1 时长', { exact: true }).fill('100')
  assert.equal(await shotList.getByLabel('镜头 1 时长', { exact: true }).inputValue(), '45')
  assert.equal(await page.evaluate(() => window.regressionDocument.nodes.find((node) => node.type === 'shot-list').storyboardShots.reduce((sum, shot) => sum + shot.durationSeconds, 0)), 60)
  await shotList.getByLabel('镜头 1 时长', { exact: true }).fill('5')
  await shotList.getByRole('checkbox', { name: '选择镜头 1', exact: true }).check()
  await shotList.getByRole('checkbox', { name: '选择镜头 3', exact: true }).check()
  await page.evaluate(() => { window.regressionVideoGenerationRequests = []; window.regressionVideoGenerationSuccess = true })
  await shotList.getByRole('button', { name: '按所选分镜创建视频节点 · 2 镜', exact: true }).click()
  assert.equal(await page.locator('.node-video').count(), 2)
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests.length), 0)
  await page.locator('.node-video').getByRole('button', { name: '生成视频', exact: true }).evaluateAll((buttons) => buttons.forEach((button) => button.click()))
  await page.waitForFunction(() => window.regressionVideoGenerationRequests.length === 2 && window.regressionVideoGenerationActive === 0)
  const batch = await page.evaluate(() => ({ requests: window.regressionVideoGenerationRequests, nodes: window.regressionDocument.nodes.filter((node) => node.type === 'video') }))
  assert.deepEqual(batch.requests.map((request) => request.prompt), [beforeRegeneration[0].prompt, beforeRegeneration[2].prompt])
  assert.ok(batch.nodes[0].videoPromptId.endsWith(`:${beforeRegeneration[0].id}`))
  assert.ok(batch.nodes[1].videoPromptId.endsWith(`:${beforeRegeneration[2].id}`))
  assert.deepEqual(batch.requests.map((request) => request.duration), [5, 5])
  assert.ok(batch.nodes.every((node) => node.generationStatus === 'succeeded' && node.videoFileName.endsWith('.webm')))
  await shotList.getByRole('button', { name: '删除镜头 1', exact: true }).click()
  const deletedShotVideo = page.locator(`article[data-node-id="${batch.nodes[0].id}"]`)
  assert.equal(await deletedShotVideo.getByRole('button', { name: '重新生成视频', exact: true }).isDisabled(), true, 'Deleting a shot must not silently switch its video to another shot')

  const resetShotBatch = async (durations = Array(6).fill(6)) => {
    const documentId = await page.evaluate((durations) => {
      window.regressionVideoGenerationRequests = []
      window.regressionVideoGenerationDelay = 1200
      window.regressionVideoGenerationSuccess = false
      const id = `batch-${crypto.randomUUID()}`
      window.setRegressionDocument({
        version: 1, id, name: 'Selected shot videos', updatedAt: new Date().toISOString(),
        viewport: { x: 20, y: 20, zoom: 0.85 }, connections: [],
        nodes: [{ id: 'batch-shots', type: 'shot-list', title: 'Shot list', subtitle: 'A continuous story', x: 20, y: 20, width: 400, height: 620,
          storyboardShots: durations.map((durationSeconds, index) => ({ id: `batch-shot-${index}`, index: index + 1, title: `Shot ${index + 1}`, prompt: `Shot ${index + 1} original prompt`, durationSeconds })),
        }],
      })
      return id
    }, durations)
    await page.waitForFunction((id) => window.regressionDocument.id === id, documentId)
    await page.locator('.node-shot-list').getByRole('checkbox', { name: '选择全部镜头', exact: true }).check()
    await page.waitForFunction((count) => window.regressionDocument.nodes.find((node) => node.type === 'shot-list')?.storyboardSelectedShotIds?.length === count, durations.length)
  }
  const createAndSubmitShotVideos = async (count = 6) => {
    const button = page.locator('.node-shot-list').getByRole('button', { name: `按所选分镜创建视频节点 · ${count} 镜`, exact: true })
    assert.equal(await button.isEnabled(), true, JSON.stringify(await page.evaluate(() => window.regressionDocument.nodes.find((node) => node.type === 'shot-list'))))
    await button.click()
    assert.equal(await page.locator('.node-video').count(), count)
    assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests.length), 0, 'Creating nodes must not start video generation')
    await page.locator('.node-video').getByRole('button', { name: '生成视频', exact: true }).evaluateAll((buttons) => buttons.forEach((button) => button.click()))
  }
  await resetShotBatch([4, 7, 12])
  await page.evaluate(() => {
    window.setRegressionVideoModelsEnabled(false)
    window.setRegressionDocument({ ...window.regressionDocument,
      nodes: [...window.regressionDocument.nodes.map((node) => ({ ...node, storyboardShots: node.storyboardShots.map((shot) => ({ ...shot, prompt: `${shot.prompt} with @参考图1 and @参考图2` })) })),
        { id: 'shot-reference', type: 'image', title: 'Shot reference', imageFileName: 'shot.png', x: -400, y: 20 },
        { id: 'shot-folder', type: 'reference-folder', title: 'Shot folder', imageFileNames: ['shot-folder.png'], x: -400, y: 360 }],
      connections: [{ id: 'shot-reference-input', from: 'shot-reference', to: 'batch-shots' }, { id: 'shot-folder-input', from: 'shot-folder', to: 'batch-shots' }],
    })
  })
  const menuShotList = page.locator('.node-shot-list')
  await menuShotList.locator('.connected-reference-item').first().waitFor()
  assert.equal(await menuShotList.locator('.connected-reference-item').count(), 2)
  await menuShotList.getByRole('checkbox', { name: '选择镜头 2', exact: true }).uncheck()
  await menuShotList.locator('[data-port="output"]').click()
  const shotMenu = page.locator('.connection-node-menu')
  await shotMenu.getByRole('button', { name: /按所选分镜创建视频节点/ }).click()
  const menuCreatedVideos = await page.evaluate(() => window.regressionDocument.nodes.filter((node) => node.type === 'video'))
  assert.equal(menuCreatedVideos.length, 2)
  assert.deepEqual(menuCreatedVideos.map((node) => node.videoPromptId), ['batch-shots:batch-shot-0', 'batch-shots:batch-shot-2'])
  assert.ok(menuCreatedVideos.every((node) => node.generationStatus === undefined && node.generationStartedAt === undefined))
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests.length), 0, 'Creating video nodes must not submit paid requests or require configured video models')
  await page.getByTitle(/^撤销/).click()
  assert.equal(await page.locator('.node-video').count(), 0)
  const createShotVideosButton = menuShotList.getByRole('button', { name: '按所选分镜创建视频节点 · 2 镜', exact: true })
  assert.equal(await createShotVideosButton.isEnabled(), true, 'The bottom create button must not require a video model')
  await createShotVideosButton.click()
  const createdShotVideos = await page.evaluate(() => window.regressionDocument.nodes.filter((node) => node.type === 'video'))
  const creationFields = (nodes) => nodes.map(({ id, ...node }) => node)
  assert.deepEqual(creationFields(createdShotVideos), creationFields(menuCreatedVideos), 'Bottom button and output menu must create equivalent per-shot nodes')
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests.length), 0, 'The bottom button must not submit paid requests')
  for (const [index, seconds] of [4, 12].entries()) {
    const video = page.locator(`article[data-node-id="${createdShotVideos[index].id}"]`)
    assert.match(await video.getByRole('combobox', { name: '视频时长模式', exact: true }).locator('option:checked').textContent(), /跟随分镜描述/)
    assert.equal(await video.getByRole('spinbutton', { name: '视频时长', exact: true }).inputValue(), String(seconds))
    assert.equal(await video.getByRole('combobox', { name: '提示词来源', exact: true }).inputValue(), createdShotVideos[index].videoPromptId)
    assert.equal(await video.locator('.connected-reference-item').count(), 2)
  }
  await page.getByTitle(/^撤销/).click()
  assert.equal(await page.locator('.node-video').count(), 0)
  await page.getByTitle(/^重做/).click()
  assert.equal(await page.locator('.node-video').count(), 2)
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests.length), 0)
  await menuShotList.getByRole('button', { name: '移除参考图 1', exact: true }).click()
  assert.equal(await menuShotList.locator('.connected-reference-item').count(), 1)
  const remappedShotPrompts = await page.evaluate(() => window.regressionDocument.nodes.find((node) => node.id === 'batch-shots').storyboardShots.map((shot) => shot.prompt))
  assert.ok(remappedShotPrompts.every((prompt) => prompt.includes('@参考图1') && !prompt.includes('@参考图2')), 'Removing shot references must remap all shot prompts only once')
  await page.evaluate(() => window.setRegressionVideoModelsEnabled(true))
  const firstShotVideo = page.locator(`article[data-node-id="${createdShotVideos[0].id}"]`)
  await firstShotVideo.getByRole('button', { name: '生成视频', exact: true }).click()
  await page.waitForFunction(() => window.regressionVideoGenerationActive === 0 && window.regressionVideoGenerationRequests.length === 1)
  assert.deepEqual(await page.evaluate(() => window.regressionVideoGenerationRequests[0].referenceImageFileNames), ['shot-folder.png'])
  await page.evaluate(() => window.setRegressionVideoModelsEnabled(false))
  await menuShotList.getByRole('checkbox', { name: '选择全部镜头', exact: true }).check()
  await menuShotList.getByRole('checkbox', { name: '选择全部镜头', exact: true }).uncheck()
  assert.equal(await menuShotList.getByRole('button', { name: '按所选分镜创建视频节点 · 0 镜', exact: true }).isDisabled(), true)
  await menuShotList.locator('[data-port="output"]').click()
  assert.equal(await shotMenu.getByRole('button', { name: /按所选分镜创建视频节点/ }).isDisabled(), true)
  const shotMenuDocument = await page.evaluate(() => window.regressionDocument)
  for (const [width, height] of [[1600, 1050], [1080, 720]]) {
    const screenshotPage = await browser.newPage({ viewport: { width, height }, deviceScaleFactor: 1 })
    await screenshotPage.goto(page.url())
    await screenshotPage.locator('.canvas-stage').waitFor()
    await screenshotPage.evaluate((document) => { window.setRegressionVideoModelsEnabled(false); window.setRegressionDocument(document) }, shotMenuDocument)
    await screenshotPage.locator('.node-shot-list [data-port="output"]').click()
    const menuBounds = await screenshotPage.locator('.canvas-connection-node-menu').boundingBox()
    assert.ok(menuBounds.x >= 0 && menuBounds.x + menuBounds.width <= width && menuBounds.y >= 0 && menuBounds.y + menuBounds.height <= height)
    await screenshotPage.screenshot({ path: join(outputDirectory, `shot-node-menu-${width}.png`), animations: 'disabled' })
    await screenshotPage.close()
  }
  await shotMenu.getByRole('button', { name: '关闭节点选择', exact: true }).click()
  await page.evaluate(() => window.setRegressionVideoModelsEnabled(true))
  await page.setViewportSize({ width: 1600, height: 1050 })
  console.log('PASS: bottom button and output menu create equivalent bound videos without models or API calls; references inherit and remap; undo/redo remains local')
  await resetShotBatch()
  const batchList = page.locator('.node-shot-list')
  for (const width of [400, 260, 220]) {
    await page.evaluate((width) => window.setRegressionDocument({ ...window.regressionDocument, nodes: window.regressionDocument.nodes.map((node) => ({ ...node, width })) }), width)
    const headerLayout = await batchList.locator('.shot-list-item-header').evaluateAll((headers) => headers.every((header) => {
      const outer = header.getBoundingClientRect()
      return [...header.children].every((child) => { const rect = child.getBoundingClientRect(); return rect.left >= outer.left - 1 && rect.right <= outer.right + 1 })
    }))
    assert.equal(headerLayout, true, `Shot header must fit at node width ${width}`)
    assert.equal(await batchList.locator('.shot-list-create-videos').evaluate((button) => button.scrollWidth <= button.clientWidth), true, `Create button text must fit at node width ${width}`)
  }
  await page.evaluate(() => window.setRegressionDocument({ ...window.regressionDocument, nodes: window.regressionDocument.nodes.map((node) => ({ ...node, width: 400 })) }))
  await createAndSubmitShotVideos()
  await page.waitForFunction(() => window.regressionVideoGenerationRequests.length === 4)
  assert.equal(await page.evaluate(() => window.regressionDocument.nodes.filter((node) => node.generationStatus === 'queued').length), 2)
  assert.equal(await batchList.getByRole('button', { name: '按所选分镜创建视频节点 · 6 镜', exact: true }).isEnabled(), true, 'Active video tasks must not disable local node creation')
  await batchList.getByLabel('镜头 5 提示词', { exact: true }).fill('Changed after the batch was queued')
  await page.waitForFunction(() => window.regressionVideoGenerationRequests.length === 6 && window.regressionVideoGenerationActive === 0)
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests[4].prompt), 'Shot 5 original prompt', 'Queued videos must use the prompt snapshot from the click')
  assert.equal(await page.evaluate(() => window.regressionDocument.nodes.filter((node) => node.type === 'video' && node.generationStatus === 'failed').length), 6)
  const blockedVideoConnections = await page.locator('.connections-layer .connection-line').evaluateAll((paths) => {
    const nodes = [...document.querySelectorAll('.canvas-node')].map((node) => node.getBoundingClientRect())
    return paths.some((path) => {
      const matrix = path.getScreenCTM()
      const length = path.getTotalLength()
      for (let step = 2; step < 100; step += 1) {
        const point = path.getPointAtLength(length * step / 100).matrixTransform(matrix)
        if (nodes.some((rect) => point.x > rect.left + 3 && point.x < rect.right - 3 && point.y > rect.top + 3 && point.y < rect.bottom - 3)) return true
      }
      return false
    })
  })
  assert.equal(blockedVideoConnections, false, 'Batch video nodes must not cover other shot connections')
  const batchDocument = await page.evaluate(() => window.regressionDocument)
  for (const [width, height] of [[1600, 1050], [1080, 720]]) {
    const screenshotPage = await browser.newPage({ viewport: { width, height }, deviceScaleFactor: 1 })
    await screenshotPage.goto(page.url())
    await screenshotPage.locator('.canvas-stage').waitFor()
    await screenshotPage.evaluate((document) => window.setRegressionDocument(document), { ...batchDocument, viewport: { x: 20, y: 20, zoom: 0.65 } })
    await screenshotPage.locator('.node-shot-list').waitFor()
    await screenshotPage.screenshot({ path: join(outputDirectory, `storyboard-batch-${width}.png`), animations: 'disabled' })
    await screenshotPage.close()
  }
  await resetShotBatch()
  await createAndSubmitShotVideos()
  await page.waitForFunction(() => window.regressionVideoGenerationRequests.length === 4)
  await page.evaluate(() => {
    const queued = window.regressionDocument.nodes.find((node) => node.generationStatus === 'queued')
    window.setRegressionDocument({ ...window.regressionDocument,
      nodes: window.regressionDocument.nodes.filter((node) => node.id !== queued.id),
      connections: window.regressionDocument.connections.filter((connection) => connection.to !== queued.id),
    })
  })
  await page.waitForFunction(() => window.regressionVideoGenerationRequests.length === 5 && window.regressionVideoGenerationActive === 0)
  await resetShotBatch()
  await createAndSubmitShotVideos()
  await page.waitForFunction(() => window.regressionVideoGenerationRequests.length === 4)
  for (let index = 0; index < 7; index += 1) await page.getByTitle(/^撤销/).click()
  assert.equal(await page.locator('.node-video').count(), 0)
  await page.waitForFunction(() => window.regressionVideoGenerationActive === 0)
  for (let index = 0; index < 7; index += 1) await page.getByTitle(/^重做/).click()
  assert.equal(await page.locator('.node-video').count(), 6)
  assert.equal(await page.evaluate(() => window.regressionDocument.nodes.filter((node) => node.generationStatus === 'queued' || node.generationStatus === 'generating').length), 0)
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests.length), 4, 'Redo must not restore queued paid submissions')
  assert.equal(await page.evaluate(() => window.regressionDocument.nodes.filter((node) => node.type === 'video' && node.generationStatus === 'failed').length), 6)
  await resetShotBatch()
  await createAndSubmitShotVideos()
  await page.waitForFunction(() => window.regressionVideoGenerationRequests.length === 4)
  await page.evaluate(() => window.setRegressionDocument({ ...window.regressionDocument, id: 'switched-away-from-video-batch', nodes: [], connections: [] }))
  await page.waitForFunction(() => window.regressionVideoGenerationActive === 0)
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests.length), 4, 'Switching documents must discard queued paid submissions')
  assert.equal(await page.locator('.canvas-node').count(), 0)
  await resetShotBatch([...Array(8).fill(1), 26, 26])
  await batchList.getByRole('button', { name: '按所选分镜创建视频节点 · 10 镜', exact: true }).click()
  assert.equal(await page.locator('.node-video').count(), 10, 'Model duration matching must not prevent local node creation for a valid storyboard')
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests.length), 0)
  for (const sourceType of ['prompt', 'shot-list']) {
    await page.evaluate((sourceType) => {
      const source = { id: 'shared-source', type: sourceType, title: 'Shared source', x: 20, y: 20, width: 400, height: 500,
        ...(sourceType === 'prompt' ? { subtitle: 'Keep @参考图2' } : { storyboardShots: [{ id: 'shared-shot', index: 1, title: 'Shot', prompt: 'Keep @参考图2', durationSeconds: 6 }] }) }
      window.setRegressionDocument({
        version: 1, id: `shared-references-${sourceType}`, name: 'Shared references', updatedAt: new Date().toISOString(),
        viewport: { x: 20, y: 20, zoom: 0.85 },
        nodes: [source, { id: 'shared-folder', type: 'reference-folder', title: 'Shared folder', imageFileNames: ['shared-a.png', 'shared-b.png'], x: -400, y: 20 },
          ...[1, 2].map((index) => ({ id: `shared-video-${index}`, type: 'video', title: `Video ${index}`, x: 550, y: (index - 1) * 650, videoPromptId: sourceType === 'prompt' ? source.id : `${source.id}:shared-shot` }))],
        connections: [1, 2].flatMap((index) => [
          { id: `shared-prompt-${index}`, from: source.id, to: `shared-video-${index}` },
          { id: `shared-image-${index}`, from: 'shared-folder', to: `shared-video-${index}` },
        ]),
      })
    }, sourceType)
    const sharedSource = page.locator('article[data-node-id="shared-source"]')
    const sharedVideo = page.locator('article[data-node-id="shared-video-1"]')
    await sharedVideo.locator('.connected-reference-item').nth(1).waitFor()
    await sharedVideo.getByRole('button', { name: '移除参考图 1', exact: true }).click()
    const editor = sharedSource.getByLabel(sourceType === 'prompt' ? '提示词' : '镜头 1 提示词', { exact: true })
    assert.equal(await editor.inputValue(), 'Keep @参考图1', 'Shared reference removal must remap each source once, not once per downstream video')
    await sharedVideo.getByRole('button', { name: '移除参考图 1', exact: true }).click()
    assert.equal(await editor.inputValue(), 'Keep ', 'Removing the last shared reference must clear its mention')
  }
  await page.evaluate(() => {
    window.regressionVideoGenerationRequests = []
    window.regressionVideoGenerationDelay = 0
    window.setRegressionDocument({ version: 1, id: 'hailuo-exact-duration', name: 'Hailuo settings', updatedAt: new Date().toISOString(),
      viewport: { x: 20, y: 20, zoom: 0.85 },
      nodes: [{ id: 'hailuo-prompt', type: 'prompt', title: 'Prompt', subtitle: 'A continuous scene', x: 20, y: 20 },
        { id: 'hailuo-video', type: 'video', title: 'Video', modelKey: 'test-mini:MiniMax-Hailuo-2.3', x: 400, y: 20, width: 380, height: 600 }],
      connections: [{ id: 'hailuo-input', from: 'hailuo-prompt', to: 'hailuo-video' }],
    })
  })
  const hailuo = page.locator('article[data-node-id="hailuo-video"]')
  const hailuoDuration = hailuo.getByRole('spinbutton', { name: '视频时长', exact: true })
  await hailuoDuration.waitFor()
  assert.equal(await hailuoDuration.inputValue(), '6', 'A source-less node must display its actual initial generation duration')
  await hailuoDuration.fill('5')
  await hailuo.getByRole('alert').filter({ hasText: '当前模型不支持 5 秒' }).waitFor()
  assert.equal(await hailuo.getByRole('button', { name: '生成视频', exact: true }).isDisabled(), true)
  await hailuoDuration.fill('10')
  const hailuoResolution = hailuo.getByRole('combobox', { name: '清晰度', exact: true })
  assert.deepEqual(await hailuoResolution.locator('option').allTextContents(), ['768P'])
  await hailuo.getByRole('button', { name: '生成视频', exact: true }).click()
  await page.waitForFunction(() => window.regressionVideoGenerationRequests.length === 1 && window.regressionVideoGenerationActive === 0)
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests[0].duration), 10)
  assert.equal(await page.evaluate(() => window.regressionVideoGenerationRequests[0].resolution), '768P')
  console.log('PASS: shared references remap once across multiple video outputs; Hailuo displayed durations and resolution choices match requests')
  await page.evaluate(() => {
    window.regressionChatRequests = []
    window.regressionChatDelay = 600
    window.regressionStoryboardRequests = []
    window.setRegressionDocument({
      version: 1, id: 'closing-text-workflow', name: 'Closing workflow', updatedAt: new Date().toISOString(),
      viewport: { x: 20, y: 20, zoom: 0.85 },
      nodes: [
        { id: 'workflow-chat', type: 'chat', title: 'Chat', chatMessages: [{ id: 'input', role: 'user', content: 'A continuous story', createdAt: new Date().toISOString() }], x: 20, y: 20 },
        { id: 'workflow-prompt', type: 'prompt', title: 'Prompt', subtitle: 'A continuous story', x: 420, y: 20 },
        { id: 'workflow-storyboard', type: 'storyboard', title: 'Storyboard', subtitle: 'A continuous story', storyboardShotCount: 4, x: 820, y: 20 },
      ],
      connections: [{ id: 'chat-prompt', from: 'workflow-chat', to: 'workflow-prompt' }, { id: 'prompt-storyboard', from: 'workflow-prompt', to: 'workflow-storyboard' }],
    })
  })
  assert.equal(await page.getByRole('button', { name: '运行工作流', exact: true }).count(), 0)
  const closingChat = page.locator('article[data-node-id="workflow-chat"]')
  await closingChat.locator('.chat-composer textarea').fill('A continuous story')
  await closingChat.getByTitle('发送', { exact: true }).click()
  await page.waitForFunction(() => window.regressionChatActive === 1)
  await page.evaluate(() => window.setRegressionCanvasVisible(false))
  await page.locator('.canvas-stage').waitFor({ state: 'detached' })
  const closedDocument = await page.evaluate(() => window.regressionDocument)
  await page.waitForFunction(() => window.regressionChatActive === 0)
  assert.equal(await page.evaluate(() => window.regressionStoryboardRequests.length), 0, 'Closing a workflow must prevent subsequent provider requests')
  assert.deepEqual(await page.evaluate(() => window.regressionDocument), closedDocument, 'Late chat responses must not overwrite a closed canvas')
  console.log('PASS: workflow controls stay hidden; undo/redo cannot revive orphaned paid tasks; closing a chat blocks late document writes')
  console.log('PASS: individual shot regeneration with conflict protection, 60-second budget, selected-only video batches, bounded queue concurrency, frozen requests, deletion and document-switch isolation')
  assert.deepEqual(errors, [])
  console.log(`PASS: no browser exceptions; screenshots in ${outputDirectory}`)
} finally {
  await browser?.close()
  await server.close()
}
