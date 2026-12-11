import assert from 'node:assert/strict'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { createRequire } from 'node:module'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { setTimeout } from 'node:timers/promises'

const require = createRequire(import.meta.url)
const { _electron } = require(process.env.PLAYWRIGHT_MODULE || 'playwright')
const root = fileURLToPath(new URL('..', import.meta.url))
const directory = await mkdtemp(join(tmpdir(), 'drawcanvas-electron-video-'))
const bootstrap = join(directory, 'bootstrap.cjs')
await writeFile(bootstrap, `
const {app,net,safeStorage}=require('electron');
app.setPath('userData',${JSON.stringify(directory)});
safeStorage.isAsyncEncryptionAvailable=async()=>true;
safeStorage.encryptStringAsync=async(text)=>Buffer.from(text);
safeStorage.decryptStringAsync=async(bytes)=>({result:bytes.toString(),shouldReEncrypt:false});
globalThis.videoWorkflowTest={requests:[]};
const originalFetch=net.fetch.bind(net);
net.fetch=async(url,options={})=>{
  const parsed=new URL(url);
  if(parsed.protocol==='file:')return originalFetch(url,options);
  if(parsed.hostname!=='workflow.example')throw new Error('Unexpected test endpoint');
  const body=JSON.parse(options.body);
  if((body.instructions??body.messages?.[0]?.content??'').includes('专业分镜设计师')){
    const user=(body.input??body.messages).at(-1).content;
    let context;try{context=JSON.parse(user)}catch{}
    const shots=context?.targetShotId?[{title:'Regenerated shot',prompt:'Regenerated single-shot visual prompt.',durationSeconds:60}]:Array.from({length:3},(_,index)=>({title:'Shot '+(index+1),prompt:'Visual shot '+(index+1),durationSeconds:60}));
    globalThis.videoWorkflowTest.requests.push({url,model:body.model,storyboard:true});
    return Response.json({output_text:JSON.stringify(shots),choices:[{message:{content:JSON.stringify(shots)}}]});
  }
  const audio=(body.input??body.messages).at(-1).content.find(part=>part.type==='input_audio');
  const bytes=audio?Buffer.from(audio.input_audio.data,'base64'):null;
  globalThis.videoWorkflowTest.requests.push({url,model:body.model,imageCount:(body.input??body.messages).at(-1).content.filter(part=>part.type==='input_image'||part.type==='image_url').length,audioBytes:bytes?.length,audioHeader:bytes?.subarray(0,4).toString(),nonzero:bytes?.subarray(44).some(value=>value!==0)});
  const content=audio?JSON.stringify({dialogue:'We can edit this dialogue.'}):'A detailed visual prompt with continuous camera motion.';
  return Response.json({output_text:content,choices:[{message:{content}}]});
};
import(${JSON.stringify(pathToFileURL(join(root, 'out/main/index.js')).toString())});
`)
const bytes = [...await readFile(join(root, 'scripts/fixtures/video-dialogue.webm'))]
const env = { ...process.env }
delete env.ELECTRON_RUN_AS_NODE
delete env.ELECTRON_RENDERER_URL
let application
async function waitForAutosave(page, predicate) {
  const deadline = Date.now() + 10_000
  do {
    const result = await page.evaluate(() => window.desktop.canvas.loadAutosave())
    if (result.ok && result.value && predicate(result.value)) return result.value
    await setTimeout(50)
  } while (Date.now() < deadline)
  throw new Error('The expected canvas changes were not autosaved')
}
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
  await page.locator('#native-video-probe').setInputFiles(join(root, 'scripts/fixtures/video-dialogue.webm'))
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
  const invalidAudio = await page.evaluate((videoFileName) => window.desktop.generation.analyzeVideo({
    videoFileName, duration: 4, extractDialogue: true, audio: new Uint8Array(100),
    frames: [0, 3.9].map((timestamp) => ({ timestamp, bytes: new Uint8Array([255, 216, 255, 217]) })),
  }), asset.videoFileName)
  assert.equal(invalidAudio.error.code, 'INVALID_INPUT')
  const invalidDialogueModel = await page.evaluate((videoFileName) => window.desktop.generation.analyzeVideo({
    videoFileName, duration: 4, extractDialogue: true, dialogueModelKey: 1,
    frames: [0, 3.9].map((timestamp) => ({ timestamp, bytes: new Uint8Array([255, 216, 255, 217]) })),
  }), asset.videoFileName)
  assert.equal(invalidDialogueModel.error.code, 'INVALID_INPUT')
  for (const duration of [0, 121]) {
    const result = await page.evaluate((duration) => window.desktop.generation.generateVideo({ prompt: 'Duration boundary', duration, resolution: '720P', ratio: '16:9', referenceImageFileNames: [] }), duration)
    assert.equal(result.error.code, 'INVALID_INPUT')
  }
  const acceptedDuration = await page.evaluate(() => window.desktop.generation.generateVideo({ prompt: 'Duration boundary', duration: 120, resolution: '720P', ratio: '16:9', referenceImageFileNames: [] }))
  assert.equal(acceptedDuration.ok, false)
  assert.notEqual(acceptedDuration.error.code, 'INVALID_INPUT', 'The IPC duration ceiling must accept 120 seconds; model availability is checked separately')
  await page.evaluate(async () => {
    const provider = await window.desktop.models.createProvider({ name: 'Workflow test', adapterId: 'openai-sub2api', baseUrl: 'https://workflow.example/v1', apiKey: 'fake-workflow-key' })
    const providerId = provider.value.providers[0].id
    const visual = await window.desktop.models.addModel({ providerId, remoteModelId: 'gpt-6.1-sol', displayName: 'GPT 6.1 Sol', kind: 'chat' })
    const visualKey = visual.value.models.find((model) => model.remoteModelId === 'gpt-6.1-sol').key
    await window.desktop.models.addModel({ providerId, remoteModelId: 'audio-dialogue', displayName: 'Audio dialogue', kind: 'chat' })
    const ark = await window.desktop.models.createProvider({ name: 'Video test', adapterId: 'volcengine', baseUrl: 'https://ark.cn-beijing.volces.com/api/v3' })
    const videoProvider = ark.value.providers.find((item) => item.adapterId === 'volcengine').id
    const video = await window.desktop.models.addModel({ providerId: videoProvider, remoteModelId: 'doubao-seedance-2-0-260128', displayName: 'Video model', kind: 'video' })
    const videoKey = video.value.models.find((model) => model.kind === 'video').key
    await window.desktop.settings.update({ modelRoutes: { chat: { modelKeys: [visualKey] }, video: { modelKeys: [videoKey] } } })
  })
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
    return video && video.currentTime >= 2 && !video.seeking
  })
  const bounds = await page.locator('.node-video-reference').boundingBox()
  const button = await page.getByRole('button', { name: '反推提示词', exact: true }).boundingBox()
  assert.ok(button.y + button.height <= bounds.y + bounds.height, 'Controls must remain inside the video node')
  const screenshot = join(process.env.VIDEO_TEST_OUTPUT || tmpdir(), 'drawcanvas-video-electron.png')
  await page.screenshot({ path: screenshot })

  const settings = (await page.evaluate(() => window.desktop.settings.load())).value
  assert.equal(settings.models.some((model) => model.kind === 'audio'), false)
  const sourceNode = page.locator('article[data-node-id="reference"]')
  await sourceNode.getByRole('checkbox', { name: '摘录台词', exact: true }).check()
  const dialogueModelKey = settings.models.find((model) => model.remoteModelId === 'audio-dialogue').key
  await sourceNode.getByRole('combobox', { name: '台词提取模型', exact: true }).selectOption(dialogueModelKey)
  const extractionLayout = await sourceNode.evaluate((node) => {
    const outer = node.getBoundingClientRect()
    const action = node.querySelector('.video-reference-actions').getBoundingClientRect()
    const content = node.querySelector('.video-reference-content').getBoundingClientRect()
    return action.top >= content.bottom && action.bottom <= outer.bottom
  })
  assert.equal(extractionLayout, true, 'Adding the dialogue model selector must not hide or overlap the action buttons')
  await sourceNode.getByRole('button', { name: '反推提示词', exact: true }).click()
  await page.locator('.node-dialogue').waitFor()
  assert.equal(await page.locator('.node-dialogue').getByRole('textbox', { name: '台词', exact: true }).inputValue(), 'We can edit this dialogue.')
  const generated = page.locator('.node-video')
  assert.ok(Math.abs(Number(await generated.getByRole('spinbutton', { name: '视频时长', exact: true }).inputValue()) - 4) < 0.15)
  assert.match(await generated.getByRole('combobox', { name: '视频时长模式', exact: true }).locator('option:checked').textContent(), /跟随视频描述/)
  const requests = await application.evaluate(() => globalThis.videoWorkflowTest.requests)
  assert.equal(requests.length, 2)
  assert.equal(requests[0].model, 'gpt-6.1-sol')
  assert.ok(requests[0].imageCount >= 2 && requests[0].imageCount <= 12)
  assert.equal(requests[0].audioBytes, undefined)
  assert.equal(requests[1].model, 'audio-dialogue')
  assert.equal(requests[1].imageCount, 0)
  assert.ok(requests[1].audioBytes > 120_000)
  assert.equal(requests[1].audioHeader, 'RIFF')
  assert.equal(requests[1].nonzero, true)
  assert.equal(await sourceNode.getByRole('combobox').count(), 2)
  await page.locator('.node-dialogue').getByRole('textbox', { name: '台词', exact: true }).fill('Edited dialogue persists after reopening.')
  await waitForAutosave(page, (document) => document.nodes.some((node) => node.type === 'dialogue' && node.subtitle === 'Edited dialogue persists after reopening.'))
  await page.reload()
  await page.locator('.project-card-open').filter({ hasText: 'Video smoke test' }).click()
  assert.equal(await page.locator('.node-dialogue').getByRole('textbox', { name: '台词', exact: true }).inputValue(), 'Edited dialogue persists after reopening.')
  assert.equal(await sourceNode.getByRole('combobox', { name: '台词提取模型', exact: true }).inputValue(), dialogueModelKey)
  const savedDialogue = (await page.evaluate(() => window.desktop.canvas.loadAutosave())).value
  assert.equal(savedDialogue.nodes.find((node) => node.type === 'dialogue').modelKey, dialogueModelKey)
  await page.screenshot({ path: join(process.env.VIDEO_TEST_OUTPUT || tmpdir(), 'drawcanvas-video-workflow-electron.png') })
  const storyboardChecks = await page.evaluate(async () => {
    const shots = [0, 1, 2].map((index) => ({ id: `native-shot-${index}`, index: index + 1, title: `Shot ${index + 1}`, prompt: `Original prompt ${index + 1}`, durationSeconds: 6 }))
    const invalid = await window.desktop.generation.generateStoryboard({ theme: 'A story', shotCount: 1, regenerateShot: { shotId: 'native-shot-0', shots: [{ ...shots[0], durationSeconds: 61 }] } })
    const generated = await window.desktop.generation.generateStoryboard({ theme: 'A story', shotCount: 3 })
    const regenerated = await window.desktop.generation.generateStoryboard({ theme: 'A story', shotCount: 1, regenerateShot: { shotId: 'native-shot-1', shots } })
    const saved = await window.desktop.canvas.saveAutosave({
      version: 1, id: 'native-storyboard', name: 'Storyboard smoke test', updatedAt: new Date().toISOString(),
      viewport: { x: 50, y: 30, zoom: 1 }, connections: [],
      nodes: [{ id: 'native-shots', type: 'shot-list', title: 'Shot list', subtitle: 'A continuous story', x: 30, y: 40, width: 420, height: 600,
        storyboardShots: shots, storyboardSelectedShotIds: ['native-shot-0', 'native-shot-2'] }],
    })
    return { invalid, generated, regenerated, saved }
  })
  assert.equal(storyboardChecks.invalid.error.code, 'INVALID_INPUT')
  assert.equal(storyboardChecks.generated.value.shots.reduce((sum, shot) => sum + shot.durationSeconds, 0), 60)
  assert.equal(storyboardChecks.regenerated.value.shots[0].id, 'native-shot-1')
  assert.equal(storyboardChecks.regenerated.value.shots[0].durationSeconds, 6)
  assert.equal(storyboardChecks.saved.ok, true)
  await page.reload()
  await page.locator('.project-card-open').filter({ hasText: 'Storyboard smoke test' }).click()
  const list = page.locator('.node-shot-list')
  assert.equal(await list.getByRole('checkbox', { name: '选择镜头 1', exact: true }).isChecked(), true)
  assert.equal(await list.getByRole('checkbox', { name: '选择镜头 2', exact: true }).isChecked(), false)
  assert.equal(await list.getByRole('checkbox', { name: '选择镜头 3', exact: true }).isChecked(), true)
  await list.getByRole('button', { name: '重新生成镜头 2 提示词', exact: true }).click()
  await waitForAutosave(page, (document) => document.id === 'native-storyboard' && document.nodes[0].storyboardShots[1].prompt === 'Regenerated single-shot visual prompt.')
  await page.reload()
  await page.locator('.project-card-open').filter({ hasText: 'Storyboard smoke test' }).click()
  assert.equal(await list.getByLabel('镜头 2 提示词', { exact: true }).inputValue(), 'Regenerated single-shot visual prompt.')
  assert.equal(await list.getByRole('checkbox', { name: '选择镜头 3', exact: true }).isChecked(), true)
  await page.screenshot({ path: join(process.env.VIDEO_TEST_OUTPUT || tmpdir(), 'drawcanvas-storyboard-electron.png') })
  assert.deepEqual(errors, [])
  console.log(`PASS: Electron import and playback, real audio extraction through sandboxed IPC, independent visual/dialogue model requests, model-choice persistence and editable dialogue workflow; screenshot: ${screenshot}`)
  console.log('PASS: real storyboard IPC validation, total-duration normalization, single-shot regeneration, and selected-shot persistence after reopening')
} catch (error) {
  if (application) {
    const page = await application.firstWindow()
    console.error('Electron video test state:', await page.evaluate(() => ({ url: location.href, text: document.body.innerText.slice(0, 400), nodes: [...document.querySelectorAll('.canvas-node')].map((node) => node.getAttribute('data-node-id')) })))
    await page.screenshot({ path: join(process.env.VIDEO_TEST_OUTPUT || tmpdir(), 'drawcanvas-video-failure.png') })
  }
  throw error
} finally {
  await application?.close()
  await rm(directory, { recursive: true, force: true })
}
