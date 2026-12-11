import { useState } from 'react'
import { createRoot } from 'react-dom/client'
import { createInitialCanvas, InfiniteCanvas, type CanvasImageModelOption } from '../../src/renderer/features/canvas/InfiniteCanvas'
import '../../src/renderer/styles.css'
import type { AnalyzeVideoRequest, CanvasDocument, GenerateChatReplyRequest, GenerateImageRequest, GenerateStoryboardRequest, GenerateVideoRequest } from '../../src/shared/contracts/desktop'
import { sampleVideoFrames, droppedVideoUrls } from '../../src/renderer/features/canvas/video-frames'
import { extractVideoAudio } from '../../src/renderer/features/canvas/video-audio'

declare global {
  interface Window {
    regressionDocument: CanvasDocument
    setRegressionDocument: (document: CanvasDocument) => void
    regressionFiles: File[]
    regressionImageRequests: GenerateImageRequest[]
    regressionChatRequests: GenerateChatReplyRequest[]
    regressionChatDelay: number
    regressionChatActive: number
    setRegressionVideoModelsEnabled: (enabled: boolean) => void
    createRegressionCanvas: typeof createInitialCanvas
    sampleRegressionVideo: typeof sampleVideoFrames
    extractRegressionAudio: typeof extractVideoAudio
    regressionVideoRequests: AnalyzeVideoRequest[]
    regressionVideoGenerationRequests: GenerateVideoRequest[]
    regressionVideoGenerationDelay: number
    regressionVideoGenerationActive: number
    regressionVideoGenerationSuccess: boolean
    regressionStoryboardRequests: GenerateStoryboardRequest[]
    regressionStoryboardDelay: number
    regressionStoryboardFailure: boolean
    regressionNotifications: string[]
    regressionVideoFailure: boolean
    regressionDialogueFailure: boolean
    regressionVideoImports: Array<{ fileCount: number; urls: ReadonlyArray<string> }>
    regressionVideoDelay: number
    regressionVideoImportDelay: number
    regressionCanvasVisible: boolean
    setRegressionCanvasVisible: (visible: boolean) => void
    droppedRegressionVideoUrls: typeof droppedVideoUrls
  }
}

const raster = document.createElement('canvas')
raster.width = 1000
raster.height = 1000
const context = raster.getContext('2d')
if (!context) throw new Error('Canvas is unavailable')
context.fillStyle = '#f16a87'
context.fillRect(100, 100, 300, 350)
context.fillRect(110, 455, 8, 8)
context.fillStyle = '#47cbb8'
context.fillRect(550, 250, 200, 200)
const dataUrl = raster.toDataURL()
const noop = () => {}
const noResult = async () => ({ ok: false as const, error: 'No provider calls in regression tests' })
const noImages = async () => []
const loadImage = async () => dataUrl
const imageModels: ReadonlyArray<CanvasImageModelOption> = [
  { key: 'custom-openai:gpt-image-2.5-flare', label: 'GPT Image 2.5 Flare', adapterId: 'openai' },
  { key: 'custom-relay:gpt-image-2.5-sunburst', label: 'GPT Image 2.5 Sunburst', adapterId: 'openai-sub2api' },
  { key: 'custom-openai:gpt-image-1', label: 'GPT Image 1', adapterId: 'openai' },
]
window.regressionImageRequests = []
window.regressionChatRequests = []
window.regressionChatDelay = 0
window.regressionChatActive = 0
window.createRegressionCanvas = createInitialCanvas
window.sampleRegressionVideo = sampleVideoFrames
window.extractRegressionAudio = extractVideoAudio
window.droppedRegressionVideoUrls = droppedVideoUrls
window.regressionVideoRequests = []
window.regressionVideoGenerationRequests = []
window.regressionVideoGenerationDelay = 0
window.regressionVideoGenerationActive = 0
window.regressionVideoGenerationSuccess = false
window.regressionStoryboardRequests = []
window.regressionStoryboardDelay = 0
window.regressionStoryboardFailure = false
window.regressionNotifications = []
window.regressionVideoImports = []
window.regressionVideoFailure = false
window.regressionDialogueFailure = false
window.regressionVideoDelay = 0
window.regressionVideoImportDelay = 0

const initial: CanvasDocument = {
  version: 1,
  id: 'canvas-regression',
  name: 'Canvas regression',
  updatedAt: new Date().toISOString(),
  viewport: { x: 40, y: 30, zoom: 1 },
  nodes: [
    { id: 'source', type: 'image', title: 'Source', x: -400, y: 100, imageFileName: 'source.png' },
    {
      id: 'split', type: 'layer-split', title: 'Layer split', x: 100, y: 100, color: '#2dd4bf',
      imageLayerSourceFileName: 'source.png', imageLayerSourceWidth: 1000, imageLayerSourceHeight: 1000,
      imageLayers: [
        { id: 'pink', kind: 'illustration', name: 'Pink', bounds: { x: 90, y: 90, width: 330, height: 380 } },
        { id: 'green', kind: 'icon', name: 'Green', bounds: { x: 540, y: 240, width: 220, height: 220 } },
      ],
    },
    ...[0, 1, 2, 3].map((index) => ({
      id: `output-${index}`, type: 'image' as const, title: `Output ${index}`,
      x: 700, y: index * 340 - 120, imageFileName: 'source.png', color: '#23c8ff',
    })),
  ],
  connections: [
    { id: 'input', from: 'source', to: 'split' },
    ...[0, 1, 2, 3].map((index) => ({ id: `out-${index}`, from: 'split', to: `output-${index}` })),
  ],
}

function Fixture() {
  const [value, setValue] = useState(initial)
  const [visible, setVisible] = useState(true)
  const [videoModelsEnabled, setVideoModelsEnabled] = useState(true)
  window.setRegressionVideoModelsEnabled = setVideoModelsEnabled
  window.regressionCanvasVisible = visible
  window.setRegressionCanvasVisible = setVisible
  window.regressionDocument = value
  window.setRegressionDocument = setValue
  return <div style={{ height: '100vh' }}>
    {visible && <InfiniteCanvas
      document={value} onChange={setValue} audioModels={[]} chatModels={[{ key: 'test:vision', label: 'Vision', adapterId: 'openai' }, { key: 'test:dialogue', label: 'Audio chat', adapterId: 'openai' }]} imageModels={imageModels} videoModels={videoModelsEnabled ? [
        { key: 'test-ark:doubao-seedance-2-5-260628', label: 'Seedance 2.5', adapterId: 'volcengine' },
        { key: 'test-ark:doubao-seedance-2-0-260128', label: 'Seedance 2.0', adapterId: 'volcengine' },
        { key: 'test-mini:MiniMax-H3', label: 'MiniMax H3', adapterId: 'minimax' },
        { key: 'test-mini:MiniMax-Hailuo-2.3', label: 'MiniMax Hailuo', adapterId: 'minimax' },
      ] : []}
      defaultAudioModelKey="" defaultChatModelKey="test:vision" defaultImageModelKey={imageModels[0].key} defaultVideoModelKey="test-ark:doubao-seedance-2-0-260128"
      onAnalyzeImageLayers={noResult}
      onAnalyzeVideo={async (request) => {
        window.regressionVideoRequests.push(request)
        if (window.regressionVideoDelay) await new Promise((resolve) => setTimeout(resolve, window.regressionVideoDelay))
        return window.regressionVideoFailure
          ? { ok: false, error: 'Simulated vision failure' }
          : { ok: true, value: {
              content: 'A cinematic video with continuous motion and changing composition.', modelKey: 'test:vision', modelName: 'Vision', duration: request.duration,
              ...(request.extractDialogue ? { dialogue: window.regressionDialogueFailure
                ? { ok: false as const, error: 'Simulated transcription failure' }
                : { ok: true as const, content: 'Welcome back. Let us begin.', modelKey: request.dialogueModelKey ?? request.modelKey ?? 'test:vision', modelName: 'Audio chat' } } : {}),
            } }
      }}
      onImportVideos={async (files = [], urls = []) => {
        window.regressionVideoImports.push({ fileCount: files.length, urls })
        const importNumber = window.regressionVideoImports.length
        if (window.regressionVideoImportDelay) await new Promise((resolve) => setTimeout(resolve, window.regressionVideoImportDelay))
        return Array.from({ length: files.length + urls.length || 1 }, (_, index) => ({
          id: `video-${index}`, title: files[index]?.name || 'Reference video', videoFileName: `12345678-1234-4123-8123-${String(importNumber).padStart(12, '0')}.webm`,
        }))
      }}
      onLoadVideo={async () => new Uint8Array(await (await fetch('/scripts/fixtures/video-dialogue.webm')).arrayBuffer())}
      onGenerateAudio={noResult} onGenerateChatReply={async (request) => {
        window.regressionChatRequests.push(request)
        window.regressionChatActive += 1
        try {
          if (window.regressionChatDelay) await new Promise((resolve) => setTimeout(resolve, window.regressionChatDelay))
          return { ok: true, value: { content: 'A continuous short story', modelKey: 'test:vision', modelName: 'Vision' } }
        } finally { window.regressionChatActive -= 1 }
      }}
      onGenerateImage={async (request) => {
        window.regressionImageRequests.push(request)
        return noResult()
      }} onGenerateStoryboard={async (request) => {
        window.regressionStoryboardRequests.push(request)
        if (window.regressionStoryboardDelay) await new Promise((resolve) => setTimeout(resolve, window.regressionStoryboardDelay))
        if (window.regressionStoryboardFailure) return noResult()
        const original = request.regenerateShot?.shots.find((shot) => shot.id === request.regenerateShot?.shotId)
        return { ok: true, value: {
          modelKey: 'test:vision', modelName: 'Vision',
          shots: original ? [{ ...original, prompt: `${original.prompt} Regenerated.` }] : Array.from({ length: request.shotCount }, (_, index) => ({
            id: `fixture-shot-${index}`, index: index + 1, title: `Scene ${index + 1}`, prompt: `Scene ${index + 1} visual prompt`, durationSeconds: 5,
          })),
        } }
      }} onGenerateVideo={async (request) => {
        window.regressionVideoGenerationRequests.push(request)
        window.regressionVideoGenerationActive += 1
        try {
          if (window.regressionVideoGenerationDelay) await new Promise((resolve) => setTimeout(resolve, window.regressionVideoGenerationDelay))
          if (window.regressionVideoGenerationSuccess) return { ok: true, value: { video: {
            id: crypto.randomUUID(), title: 'Generated shot video', prompt: request.prompt, model: 'Regression video',
            modelKey: request.modelKey ?? 'test-ark:doubao-seedance-2-0-260128', duration: request.duration,
            resolution: request.resolution, ratio: request.ratio, createdAt: new Date().toISOString(),
            videoFileName: `${crypto.randomUUID()}.webm`, referenceImageFileNames: request.referenceImageFileNames ?? [],
          } } }
          return noResult()
        } finally { window.regressionVideoGenerationActive -= 1 }
      }}
      onOptimizePrompt={noResult} onImportImages={noImages} onImportDroppedImages={noImages}
      onImportPastedImages={async (files) => {
        window.regressionFiles = [...files]
        return files.map((file, index) => ({
          id: `export-${index}`, title: file.name, imageFileName: `export-${index}.png`,
          prompt: '', model: 'regression', size: 'original', createdAt: new Date().toISOString(),
          palette: '', tags: [],
        }))
      }}
      onLoadImage={loadImage} onOpen={noop} onClose={noop} onSave={noop} notify={(message) => window.regressionNotifications.push(message)}
    />}
  </div>
}

const root = document.getElementById('root')
if (!root) throw new Error('Fixture root is unavailable')
createRoot(root).render(<Fixture/>)
