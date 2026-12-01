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
  const initial = await page.evaluate(() => window.regressionDocument)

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
  assert.deepEqual(errors, [])
  console.log(`PASS: no browser exceptions; screenshots in ${outputDirectory}`)
} finally {
  await browser?.close()
  await server.close()
}
