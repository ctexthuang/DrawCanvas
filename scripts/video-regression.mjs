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
let dialoguePayload = { dialogue: 'Welcome back. Let us begin.', dialogueUnavailableReason: null }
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
      const body = JSON.parse(options.body)
      const hasAudio = (body.input ?? body.messages).some((message) => Array.isArray(message.content) && message.content.some((part) => part.type === 'input_audio'))
      const text = hasAudio ? JSON.stringify(dialoguePayload) : 'A cinematic video prompt.'
      const status = modelStatuses.shift() ?? modelStatus
      return Response.json(status === 200
        ? { output_text: text, choices: [{ message: { content: text } }] }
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
    { videoFileName: '../video.mp4' }, { duration: Infinity }, { duration: 3601 }, { extractDialogue: 'yes' }, { audio: new Uint8Array(100) }, { extractDialogue: true, audio: new Uint8Array(100) }, { audioError: 'Invalid' },
    { frames: [] }, { frames: [input.frames[0]] }, { frames: [input.frames[1], input.frames[0]] },
    { frames: [{ timestamp: 0, bytes: new Uint8Array(600000) }, input.frames[1]] },
    { frames: [{ timestamp: 0, bytes: new Uint8Array([1, 2, 3, 4]) }, input.frames[1]] },
  ]) assert.equal(domain.isAnalyzeVideoRequest({ ...input, ...patch }), false)
  const document = {
    version: 1, id: 'video-test', name: 'Video test', updatedAt: new Date().toISOString(),
    viewport: { x: 0, y: 0, zoom: 1 }, connections: [],
    nodes: [{ id: 'video', type: 'video-reference', title: 'Video', x: 0, y: 0, videoFileName: local.videoFileName, videoAnalysisPrompt: 'Saved prompt', videoDialogueModelKey: 'custom:dialogue' }],
  }
  assert.equal(isCanvasDocument(document), true)
  await state.saveAutosave(document)
  assert.equal((await state.loadAutosave()).nodes[0].videoAnalysisPrompt, 'Saved prompt')
  assert.equal((await state.loadAutosave()).nodes[0].videoDialogueModelKey, 'custom:dialogue')
  for (const videoDialogueModelKey of ['', 1, 'x'.repeat(401)]) {
    assert.equal(isCanvasDocument({ ...document, nodes: [{ ...document.nodes[0], videoDialogueModelKey }] }), false)
  }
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
    loadSettings: async () => settings, loadProviderApiKey: async (providerId) => providerId === 'dialogue-provider' ? 'fake-dialogue-key' : 'fake-key',
    resolveStoredVideoPath: (fileName) => state.resolveStoredVideoPath(fileName),
    loadStoredVideo: (fileName) => state.loadStoredVideo(fileName),
  })
  const result = await service.analyzeVideo(input)
  assert.equal(result.modelKey, 'custom:vision')
  assert.equal(result.duration, 4)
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

  modelStatus = 200
  const audio = Buffer.alloc(44 + 4 * 16000 * 2)
  audio.write('RIFF', 0); audio.write('WAVE', 8); audio.write('fmt ', 12); audio.write('data', 36)
  audio.writeUInt32LE(audio.length - 8, 4); audio.writeUInt32LE(16, 16)
  audio.writeUInt16LE(1, 20); audio.writeUInt16LE(1, 22)
  audio.writeUInt32LE(16000, 24); audio.writeUInt32LE(32000, 28)
  audio.writeUInt16LE(2, 32); audio.writeUInt16LE(16, 34); audio.writeUInt32LE(audio.length - 44, 40)
  const withDialogue = { ...input, extractDialogue: true, audio }
  assert.equal(domain.isAnalyzeVideoRequest(withDialogue), true)
  for (const patch of [{ duration: 30 }, { audio: new Uint8Array(domain.MAX_VIDEO_AUDIO_BYTES + 2) }, { audioError: 'Cannot decode' }, { extractDialogue: false }, { dialogueModelKey: '' }, { dialogueModelKey: 1 }, { dialogueModelKey: 'x'.repeat(401) }]) {
    assert.equal(domain.isAnalyzeVideoRequest({ ...withDialogue, ...patch }), false)
  }
  assert.equal(domain.isAnalyzeVideoRequest({ ...input, dialogueModelKey: 'custom:vision' }), false)
  for (const adapterId of ['openai', 'openai-sub2api', 'volcengine', 'apimart']) {
    settings.providers[0].adapterId = adapterId
    const before = requests.length
    const analyzed = await service.analyzeVideo(withDialogue)
    assert.equal(analyzed.dialogue.ok, true)
    assert.equal(analyzed.dialogue.content, dialoguePayload.dialogue)
    assert.equal(analyzed.dialogue.modelKey, analyzed.modelKey, 'An unset dialogue model follows the actual selected visual model')
    assert.equal(analyzed.content, 'A cinematic video prompt.')
    assert.equal(requests.length - before, 2, 'Visual and dialogue analysis must use separate, modality-specific requests')
    const visualParts = (JSON.parse(requests[before].body).input ?? JSON.parse(requests[before].body).messages).at(-1).content
    assert.equal(visualParts.filter((part) => part.type === 'input_image' || part.type === 'image_url').length, 2)
    assert.equal(visualParts.some((part) => part.type === 'input_audio'), false)
    const body = JSON.parse(requests.at(-1).body)
    assert.equal(body.model, 'vision')
    assert.match(requests.at(-1).url, /\/chat\/completions$/, 'Audio uses the documented Chat Completions audio-input protocol')
    const parts = (body.input ?? body.messages).at(-1).content
    assert.equal(parts.filter((part) => part.type === 'input_image' || part.type === 'image_url').length, 0, 'The audio model must not require vision support')
    assert.equal(parts.find((part) => part.type === 'input_audio').input_audio.format, 'wav')
    assert.deepEqual(Buffer.from(parts.find((part) => part.type === 'input_audio').input_audio.data, 'base64'), audio)
  }
  settings.providers.push({ id: 'dialogue-provider', adapterId: 'openai', enabled: true, hasApiKey: true, baseUrl: 'https://models.example/v1' })
  settings.models.push({ key: 'dialogue-provider:audio-chat', providerId: 'dialogue-provider', remoteModelId: 'audio-chat', displayName: 'Audio chat', kind: 'chat', enabled: true, available: true })
  const independent = { ...withDialogue, dialogueModelKey: 'dialogue-provider:audio-chat' }
  const beforeIndependent = requests.length
  const independentResult = await service.analyzeVideo(independent)
  assert.equal(independentResult.modelKey, 'custom:vision')
  assert.equal(independentResult.dialogue.modelKey, independent.dialogueModelKey)
  assert.deepEqual(requests.slice(beforeIndependent).map((request) => JSON.parse(request.body).model), ['vision', 'audio-chat'])
  assert.deepEqual(requests.slice(beforeIndependent).map((request) => request.headers.Authorization), ['Bearer fake-key', 'Bearer fake-dialogue-key'])
  dialoguePayload = { ...dialoguePayload, dialogue: '' }
  assert.equal((await service.analyzeVideo(withDialogue)).dialogue.content, '', 'No speech must not create invented lines')
  const savedDialoguePayload = dialoguePayload
  for (const invalid of [null, 'Not a dialogue object', {}, { dialogue: 1 }, { dialogue: 'x'.repeat(20_001) }]) {
    dialoguePayload = invalid
    const malformed = await service.analyzeVideo(independent)
    assert.equal(malformed.dialogue.ok, false)
    assert.equal(malformed.content, 'A cinematic video prompt.', 'Invalid dialogue responses must not discard visual results')
  }
  dialoguePayload = savedDialoguePayload
  dialoguePayload = { ...dialoguePayload, dialogue: null, dialogueUnavailableReason: 'Audio not supported' }
  const partial = await service.analyzeVideo(withDialogue)
  assert.equal(partial.dialogue.ok, false)
  assert.equal(partial.content, 'A cinematic video prompt.')
  for (const dialogue of ['', 'Invented text despite unavailable audio']) {
    dialoguePayload = { dialogue, dialogueUnavailableReason: 'Audio not supported' }
    const refused = await service.analyzeVideo(independent)
    assert.equal(refused.dialogue.ok, false, 'An explicit unavailable-audio reason must not be recorded as a successful transcript')
    assert.equal(refused.dialogue.error, 'Audio not supported')
    assert.equal(refused.content, 'A cinematic video prompt.')
  }
  dialoguePayload = { dialogue: 'Real speech', dialogueUnavailableReason: null }
  const noAudio = await service.analyzeVideo({ ...input, extractDialogue: true, audioError: 'No audio track' })
  assert.equal(noAudio.dialogue.error, 'No audio track')
  assert.equal(noAudio.content, 'A cinematic video prompt.')
  for (const status of [400, 401, 429, 502]) {
    modelStatuses = [200, status]
    const before = requests.length
    const partial = await service.analyzeVideo(independent)
    assert.equal(partial.dialogue.ok, false)
    assert.equal(partial.content, 'A cinematic video prompt.', 'A failed dialogue model must preserve the successful visual result')
    if (status === 400) assert.match(partial.dialogue.error, /不支持音频输入/)
    assert.equal(requests.length - before, 2, 'Audio failures must not retry, drop audio or invoke a backup model')
  }
  const beforeMissingModel = requests.length
  assert.equal((await service.analyzeVideo({ ...independent, dialogueModelKey: 'missing:audio' })).dialogue.ok, false)
  assert.equal(requests.length - beforeMissingModel, 1, 'Unavailable dialogue models must fail locally without losing the visual result')
  modelStatus = 400
  const beforeVisualFailure = requests.length
  await assert.rejects(service.analyzeVideo(independent), { code: 'PROVIDER_REMOTE' })
  assert.equal(requests.length - beforeVisualFailure, 1, 'Do not charge for dialogue extraction after visual analysis has already failed')
  modelStatus = 200
  console.log('PASS: independent visual and audio-chat models across OpenAI, compatible and Seed protocols; separate credentials, audio-only requests, partial failures and no hidden paid retries')

  const { videoGenerationOptionsForModel } = await server.ssrLoadModule('/src/shared/domain/models.ts')
  const { canConnect, duplicateSelection, sanitizeConnections } = await server.ssrLoadModule('/src/renderer/features/canvas/canvas-graph.ts')
  const workflow = await server.ssrLoadModule('/src/renderer/features/canvas/video-workflow.ts')

  const graph = {
    ...document, id: 'video-workflow',
    nodes: [
      { id: 'visual', type: 'prompt', title: 'Visual', subtitle: 'An edited visual prompt', sourceVideoDuration: 18.4, x: 0, y: 0 },
      { id: 'dialogue', type: 'dialogue', title: 'Dialogue', subtitle: 'Keep these exact words.', x: 0, y: 500 },
      { id: 'reference', type: 'image', title: 'Reference', imageFileName: 'ref.png', x: -400, y: 0 },
      { id: 'output', type: 'video', title: 'Video', x: 500, y: 0 },
    ],
    connections: [
      { id: 'ref-prompt', from: 'reference', to: 'visual' },
      { id: 'prompt-video', from: 'visual', to: 'output' },
      { id: 'dialogue-video', from: 'dialogue', to: 'output' },
    ],
  }
  assert.equal(isCanvasDocument(graph), true)
  assert.equal(sanitizeConnections(graph.nodes, graph.connections).length, 3)
  assert.equal(canConnect(graph.nodes, graph.connections, 'output', 'dialogue').ok, false)
  const output = graph.nodes.at(-1)
  const option = workflow.findVideoPromptOptions(graph, output)[0]
  assert.equal(option.duration, 18.4)
  assert.equal(option.durationSource, 'source-video')
  assert.equal(workflow.findVideoPromptOptions(graph, output).length, 1, 'Dialogue is a separate input, not a competing visual prompt')
  assert.equal(workflow.findVideoDialogue(graph, output), 'Keep these exact words.')
  assert.match(workflow.composeVideoPrompt(option.prompt, workflow.findVideoDialogue(graph, output)), /An edited visual prompt[\s\S]*Keep these exact words\./)
  const v2 = videoGenerationOptionsForModel('custom:doubao-seedance-2-0-260128', 'volcengine')
  const v25 = videoGenerationOptionsForModel('custom:doubao-seedance-2-5-260628', 'volcengine')
  assert.equal(workflow.resolveVideoDuration(output, option, v2).duration, 15)
  assert.equal(workflow.resolveVideoDuration(output, option, v25).duration, 18)
  assert.equal(workflow.resolveVideoDuration({ ...output, videoDuration: 6 }, option, v25).duration, 6)
  assert.equal(workflow.resolveVideoDuration(output, { ...option, duration: 6.5 }, v2).duration, 7)
  assert.equal(workflow.resolveVideoDuration(output, { ...option, duration: 0.1 }, v2).duration, 4)
  assert.equal(workflow.resolveVideoDuration(output, { ...option, duration: 3600 }, v25).duration, 30)
  assert.equal(workflow.resolveVideoDuration(output, { ...option, duration: 23.7 }, undefined).duration, 23.7, 'No model must not fabricate a five-second duration')
  assert.equal(workflow.resolveVideoDuration({ ...output, videoDuration: 120 }, option, undefined).duration, 120)
  assert.equal(workflow.resolveVideoDuration(output, { ...option, duration: 3600 }, undefined).duration, 120)
  for (const videoDuration of [1, 120]) assert.equal(isCanvasDocument({ ...graph, nodes: [{ ...output, videoDuration }] }), true)
  for (const videoDuration of [0, 121, 1.5, NaN, Infinity]) assert.equal(isCanvasDocument({ ...graph, nodes: [{ ...output, videoDuration }] }), false)
  const shotGraph = { ...graph, nodes: [output, { id: 'shots', type: 'shot-list', title: 'Shots', x: 0, y: 0,
    storyboardShots: [{ id: 'shot', index: 1, title: 'A single shot', prompt: 'Just this shot', durationSeconds: 7 }] }],
    connections: [{ id: 'shot-video', from: 'shots', to: output.id }] }
  const shotOption = workflow.findVideoPromptOptions(shotGraph, output)[0]
  const shotReferenceNodes = [...shotGraph.nodes, ...graph.nodes.filter((node) => node.type === 'image'), { id: 'folder', type: 'reference-folder', title: 'Folder', imageFileNames: ['folder.png'], x: -400, y: 350 }]
  assert.equal(canConnect(shotReferenceNodes, shotGraph.connections, 'reference', 'shots').ok, true)
  assert.equal(canConnect(shotReferenceNodes, shotGraph.connections, 'folder', 'shots').ok, true)
  assert.equal(shotOption.durationSource, 'storyboard-shot')
  assert.equal(shotOption.duration, 7)
  for (const sourceType of ['prompt', 'shot-list']) {
    const source = sourceType === 'prompt' ? graph.nodes[0] : { ...shotGraph.nodes[1], storyboardShots: [
      ...shotGraph.nodes[1].storyboardShots,
      { id: 'second-shot', index: 2, title: 'Second shot', prompt: 'Only the second shot', durationSeconds: 9 },
    ], storyboardSelectedShotIds: ['second-shot'] }
    const videoPromptId = sourceType === 'prompt' ? source.id : `${source.id}:second-shot`
    const bound = { ...graph, nodes: [source, { ...output, videoPromptId }], connections: [{ id: 'bound-input', from: source.id, to: output.id }] }
    const duplicated = duplicateSelection(bound, new Set(bound.nodes.map((node) => node.id)))
    const copies = duplicated.document.nodes.filter((node) => duplicated.selectedIds.has(node.id))
    const copiedSource = copies.find((node) => node.type === sourceType)
    const copiedVideo = copies.find((node) => node.type === 'video')
    const expectedId = sourceType === 'prompt' ? copiedSource.id : `${copiedSource.id}:second-shot`
    assert.equal(copiedVideo.videoPromptId, expectedId, 'Duplicated video bindings must follow the duplicated source, not the original source')
    const selected = workflow.findVideoPromptOptions(duplicated.document, copiedVideo).find((option) => option.id === copiedVideo.videoPromptId)
    assert.ok(selected)
    assert.equal(selected.sourceNodeId, copiedSource.id)
    assert.equal(selected.prompt, sourceType === 'prompt' ? source.subtitle : 'Only the second shot')
    assert.equal(duplicated.document.nodes.find((node) => node.id === output.id).videoPromptId, videoPromptId, 'Duplication must not change original bindings')
    const videoOnly = duplicateSelection(bound, new Set([output.id]))
    assert.equal(videoOnly.document.nodes.find((node) => videoOnly.selectedIds.has(node.id)).videoPromptId, videoPromptId, 'Do not silently select a different prompt when its source was not copied')
  }
  for (const generationStatus of ['queued', 'generating']) {
    const pending = { ...output, generationStatus, generationStartedAt: new Date().toISOString() }
    const duplicated = duplicateSelection({ ...graph, nodes: [pending], connections: [] }, new Set([pending.id]))
    const copied = duplicated.document.nodes.find((node) => duplicated.selectedIds.has(node.id))
    assert.equal(copied.generationStatus, undefined, 'A copied video must not pretend to own the original paid task')
    assert.equal(copied.generationStartedAt, undefined)
    assert.equal(duplicated.document.nodes.find((node) => node.id === pending.id).generationStatus, generationStatus)
  }
  console.log('PASS: copied prompt and storyboard chains preserve per-shot bindings; copied videos never inherit live paid tasks')
  await state.saveAutosave(graph)
  assert.equal((await state.loadAutosave()).nodes.find((node) => node.type === 'dialogue').subtitle, 'Keep these exact words.')
  for (const duration of [NaN, Infinity, -1, 3601]) assert.equal(isCanvasDocument({ ...graph, nodes: [{ ...graph.nodes[0], sourceVideoDuration: duration }] }), false)
  console.log('PASS: dialogue graph persistence, video/shot duration sources, honest unconfigured durations, manual overrides and 1–120 second node validation')
} finally {
  await server?.close()
  delete globalThis.__videoRegressionElectron
  await rm(temporaryDirectory, { recursive: true, force: true })
}
