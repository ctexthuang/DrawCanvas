import assert from 'node:assert/strict'
import { mkdtemp, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { createServer } from 'vite'

const root = fileURLToPath(new URL('..', import.meta.url))
const directory = await mkdtemp(join(tmpdir(), 'drawcanvas-storyboard-'))
const requests = []
let payload = []
globalThis.__storyboardElectron = {
  net: { fetch: async (url, options) => {
    assert.equal(new URL(url).hostname, 'storyboard.example')
    requests.push(JSON.parse(options.body))
    return Response.json({ output_text: JSON.stringify(payload) })
  } },
}
let server
try {
  server = await createServer({
    root, configFile: false, logLevel: 'error', ssr: { noExternal: ['electron'] },
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    plugins: [{
      name: 'storyboard-electron', enforce: 'pre',
      resolveId(id) { if (id === 'electron/main') return '\0storyboard-electron' },
      load(id) { if (id === '\0storyboard-electron') return 'export const {net} = globalThis.__storyboardElectron' },
    }],
  })
  const domain = await server.ssrLoadModule('/src/shared/domain/storyboard.ts')
  const { isCanvasDocument } = await server.ssrLoadModule('/src/shared/domain/canvas-document.ts')
  const { reconcileGenerationHistory } = await server.ssrLoadModule('/src/renderer/features/canvas/generation-history.ts')
  const { TextGenerationService } = await server.ssrLoadModule('/src/main/application/text-generation-service.ts')
  const settings = {
    providers: [{ id: 'test', adapterId: 'openai', enabled: true, hasApiKey: true, baseUrl: 'https://storyboard.example/v1' }],
    models: [{ key: 'test:chat', providerId: 'test', remoteModelId: 'custom-chat', displayName: 'Chat', kind: 'chat', enabled: true, available: true }],
    modelRoutes: { chat: { modelKeys: ['test:chat'] } },
  }
  const service = new TextGenerationService({ loadSettings: async () => settings, loadProviderApiKey: async () => 'fake-key' })
  const makeShots = (durations) => durations.map((durationSeconds, index) => ({ id: `shot-${index}`, index: index + 1, title: `Shot ${index}`, prompt: `Prompt ${index}`, durationSeconds }))
  for (const durations of [[60, 60], [1, 60, 60], Array(12).fill(60), [5, 10, 15], Array(12).fill(1)]) {
    const shots = makeShots(durations)
    const fitted = domain.fitStoryboardDurations(shots)
    assert.ok(domain.storyboardDuration(fitted) <= 60)
    assert.ok(fitted.every((shot) => Number.isInteger(shot.durationSeconds) && shot.durationSeconds >= 1))
    assert.deepEqual(fitted.map(({ durationSeconds, ...shot }) => shot), shots.map(({ durationSeconds, ...shot }) => shot))
    if (domain.storyboardDuration(shots) <= 60) assert.deepEqual(fitted, shots)
  }
  payload = makeShots([60, 60, 60, 60])
  const generated = await service.storyboard({ theme: 'A continuous story', shotCount: 4 })
  assert.equal(generated.shots.length, 4)
  assert.equal(domain.storyboardDuration(generated.shots), 60)
  const original = makeShots([8, 12, 10])
  const regeneration = { theme: 'Same story', shotCount: 1, modelKey: 'test:chat', regenerateShot: { shotId: 'shot-1', shots: original } }
  assert.equal(domain.isGenerateStoryboardRequest(regeneration), true)
  payload = [{ title: 'New title', prompt: 'A new single-shot prompt', durationSeconds: 60 }]
  const before = requests.length
  const regenerated = await service.storyboard(regeneration)
  assert.equal(requests.length - before, 1)
  assert.deepEqual(regenerated.shots, [{ ...original[1], title: 'New title', prompt: 'A new single-shot prompt' }])
  assert.deepEqual(original, makeShots([8, 12, 10]))
  const context = JSON.parse(requests.at(-1).input[0].content)
  assert.equal(context.targetShotId, 'shot-1')
  assert.deepEqual(context.shots, original)
  assert.equal(requests.at(-1).model, 'custom-chat')
  for (const invalid of [
    { ...regeneration, shotCount: 2 },
    { ...regeneration, regenerateShot: { shotId: 'missing', shots: original } },
    { ...regeneration, regenerateShot: { shotId: 'shot-0', shots: makeShots([31, 30]) } },
    { ...regeneration, regenerateShot: { shotId: 'shot-0', shots: [original[0], original[0]] } },
    { ...regeneration, regenerateShot: { shotId: 'shot-0', shots: [{ ...original[0], durationSeconds: NaN }] } },
    { theme: '', shotCount: 4 }, { theme: 'A story', shotCount: 1 },
  ]) {
    assert.equal(domain.isGenerateStoryboardRequest(invalid), false)
    const before = requests.length
    await assert.rejects(service.storyboard(invalid), { code: 'PROVIDER_INVALID_RESPONSE' })
    assert.equal(requests.length, before)
  }
  const document = {
    version: 1, id: 'storyboard', name: 'Storyboard', updatedAt: new Date().toISOString(),
    viewport: { x: 0, y: 0, zoom: 1 }, connections: [],
    nodes: [{ id: 'list', type: 'shot-list', title: 'Shots', storyboardShots: original, storyboardSelectedShotIds: ['shot-0', 'shot-2'], x: 0, y: 0 }],
  }
  assert.equal(isCanvasDocument(JSON.parse(JSON.stringify(document))), true)
  for (const selection of [['missing'], ['shot-0', 'shot-0'], [1]]) {
    assert.equal(isCanvasDocument({ ...document, nodes: [{ ...document.nodes[0], storyboardSelectedShotIds: selection }] }), false)
  }
  const startedAt = '2026-12-11T01:00:00.000Z'
  const pendingNode = { id: 'video', type: 'video', title: 'Video', x: 0, y: 0, generationStatus: 'queued', generationStartedAt: startedAt }
  const pendingDocument = { ...document, nodes: [pendingNode] }
  const emptyDocument = { ...document, nodes: [] }
  const task = { documentId: document.id, nodeId: pendingNode.id, startedAt, status: 'queued' }
  const orphaned = reconcileGenerationHistory(pendingDocument, emptyDocument, [])
  assert.equal(orphaned.nodes[0].generationStatus, 'failed')
  assert.match(orphaned.nodes[0].generationError, /不会自动提交/)
  for (const status of ['queued', 'generating']) {
    const live = reconcileGenerationHistory(pendingDocument, emptyDocument, [{ ...task, status }])
    assert.equal(live.nodes[0].generationStatus, status)
    assert.equal(live.nodes[0].generationError, undefined)
  }
  for (const unrelated of [{ ...task, documentId: 'different' }, { ...task, startedAt: 'earlier' }, { ...task, nodeId: 'other' }]) {
    assert.equal(reconcileGenerationHistory(pendingDocument, emptyDocument, [unrelated]).nodes[0].generationStatus, 'failed')
  }
  for (const generationStatus of ['succeeded', 'failed']) {
    const completedNode = { ...pendingNode, generationStatus, generationCompletedAt: '2026-12-11T01:01:00.000Z',
      ...(generationStatus === 'succeeded' ? { videoFileName: 'result.webm', videoResolution: '720p', videoRatio: '16:9' } : { generationError: 'Provider failed' }) }
    const restoredNode = reconcileGenerationHistory(pendingDocument, { ...document, nodes: [completedNode] }, []).nodes[0]
    assert.equal(restoredNode.generationStatus, generationStatus)
    assert.equal(restoredNode.videoFileName, completedNode.videoFileName)
    assert.equal(restoredNode.videoResolution, completedNode.videoResolution)
    assert.equal(restoredNode.generationError, completedNode.generationError)
  }
  const stopped = reconcileGenerationHistory({ ...document, nodes: [{ ...document.nodes[0], workflowStatus: 'running' }] }, document, [])
  assert.equal(stopped.nodes[0].workflowStatus, 'failed')
  assert.match(stopped.nodes[0].workflowError, /工作流已停止/)
  assert.equal(pendingNode.generationStatus, 'queued', 'History reconciliation must not mutate snapshots')
  console.log('PASS: history keeps live tasks and completed media, rejects unrelated tasks, stops orphaned queues and workflows without resubmission')
  console.log('PASS: total duration capped at 60 seconds; single-shot regeneration preserves IDs and duration, sends neighboring context and validates before network calls; selections survive serialization')
} finally {
  await server?.close()
  delete globalThis.__storyboardElectron
  await rm(directory, { recursive: true, force: true })
}
