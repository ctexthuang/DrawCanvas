import assert from 'node:assert/strict'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { createRequire } from 'node:module'
import { fileURLToPath, pathToFileURL } from 'node:url'

const require = createRequire(import.meta.url)
const { _electron } = require(process.env.PLAYWRIGHT_MODULE || 'playwright')
const root = fileURLToPath(new URL('..', import.meta.url))
const directory = await mkdtemp(join(tmpdir(), 'drawcanvas-electron-video-'))
const bootstrap = join(directory, 'bootstrap.cjs')
await writeFile(bootstrap, `const {app}=require('electron'); app.setPath('userData',${JSON.stringify(directory)}); import(${JSON.stringify(pathToFileURL(join(root, 'out/main/index.js')).toString())});`)
const bytes = [...await readFile(join(root, 'scripts/fixtures/video-reference.webm'))]
const env = { ...process.env }
delete env.ELECTRON_RUN_AS_NODE
delete env.ELECTRON_RENDERER_URL
let application
try {
  application = await _electron.launch({ executablePath: require('electron'), args: [bootstrap], env })
  const page = await application.firstWindow()
  await page.waitForFunction(() => Boolean(window.desktop))
  const errors = []
  page.on('pageerror', (error) => errors.push(error.message))
  const imported = await page.evaluate(async (bytes) => {
    const file = new File([new Uint8Array(bytes)], 'Desktop test.webm', { type: 'video/webm' })
    return window.desktop.library.importDroppedVideos([file], [])
  }, bytes)
  assert.equal(imported.ok, true, JSON.stringify(imported))
  const asset = imported.value[0]
  await page.evaluate(() => {
    const input = document.createElement('input')
    input.type = 'file'
    input.id = 'native-video-probe'
    input.hidden = true
    document.body.append(input)
  })
  await page.locator('#native-video-probe').setInputFiles(join(root, 'scripts/fixtures/video-reference.webm'))
  const nativeImport = await page.evaluate(() => window.desktop.library.importDroppedVideos([
    document.querySelector('#native-video-probe').files[0],
  ], []))
  assert.equal(nativeImport.ok, true, JSON.stringify(nativeImport))
  const loaded = await page.evaluate(async (fileName) => {
    const result = await window.desktop.library.loadVideo({ fileName })
    return result.ok ? { ok: true, bytes: [...result.value] } : result
  }, asset.videoFileName)
  assert.deepEqual(loaded.bytes, bytes, 'Sandboxed preload must import memory-backed Files and round-trip bytes')
  const invalid = await page.evaluate(() => window.desktop.library.loadVideo({ fileName: '../private.mp4' }))
  assert.equal(invalid.error.code, 'INVALID_INPUT')
  const invalidAnalysis = await page.evaluate(() => window.desktop.generation.analyzeVideo({ frames: [] }))
  assert.equal(invalidAnalysis.error.code, 'INVALID_INPUT')
  const document = {
    version: 1, id: 'electron-video-test', name: 'Video smoke test', updatedAt: new Date().toISOString(),
    viewport: { x: 50, y: 30, zoom: 1 }, connections: [],
    nodes: [{ id: 'reference', type: 'video-reference', title: 'Video reference', videoFileName: asset.videoFileName, x: 50, y: 60 }],
  }
  const saved = await page.evaluate((document) => window.desktop.canvas.saveAutosave(document), document)
  assert.equal(saved.ok, true)
  await page.reload()
  await page.locator('.project-card-open').filter({ hasText: 'Video smoke test' }).click()
  const video = page.locator('.node-video-reference video')
  await video.waitFor()
  await page.waitForFunction(() => document.querySelector('.node-video-reference video')?.readyState >= 2)
  const playback = await video.evaluate((element) => ({ duration: element.duration, width: element.videoWidth, error: element.error?.message }))
  assert.equal(playback.error, undefined)
  assert.ok(Math.abs(playback.duration - 4) < 0.15)
  assert.equal(playback.width, 320)
  const beforePlaybackInteraction = await page.locator('.node-video-reference').boundingBox()
  const videoBounds = await video.boundingBox()
  await page.mouse.move(videoBounds.x + videoBounds.width * 0.2, videoBounds.y + videoBounds.height * 0.3)
  await page.mouse.down()
  await page.mouse.move(videoBounds.x + videoBounds.width * 0.7, videoBounds.y + videoBounds.height * 0.3, { steps: 8 })
  await page.mouse.up()
  await page.mouse.move(videoBounds.x + videoBounds.width * 0.2, videoBounds.y + videoBounds.height - 20)
  await page.mouse.down()
  await page.mouse.move(videoBounds.x + videoBounds.width * 0.7, videoBounds.y + videoBounds.height - 20, { steps: 8 })
  await page.mouse.up()
  const afterPlaybackInteraction = await page.locator('.node-video-reference').boundingBox()
  assert.ok(Math.abs(beforePlaybackInteraction.x - afterPlaybackInteraction.x) < 0.1 &&
    Math.abs(beforePlaybackInteraction.y - afterPlaybackInteraction.y) < 0.1, 'Video controls must not drag the whole node')
  await video.evaluate((element) => { element.currentTime = 2 })
  await page.waitForFunction(() => {
    const video = document.querySelector('.node-video-reference video')
    return video.currentTime >= 2 && !video.seeking
  })
  const bounds = await page.locator('.node-video-reference').boundingBox()
  const button = await page.getByRole('button', { name: '反推提示词', exact: true }).boundingBox()
  assert.ok(button.y + button.height <= bounds.y + bounds.height, 'Controls must remain inside the video node')
  const screenshot = join(tmpdir(), 'drawcanvas-video-electron.png')
  await page.screenshot({ path: screenshot })
  assert.deepEqual(errors, [])
  console.log(`PASS: Electron native and memory File import, IPC validation, persisted video preview and seeking; screenshot: ${screenshot}`)
} finally {
  await application?.close()
  await rm(directory, { recursive: true, force: true })
}
