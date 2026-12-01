// Sandboxed preload scripts run as bundled CommonJS and use Electron's preload-safe polyfill.
import { contextBridge, ipcRenderer, webUtils } from 'electron'
import type {
  AddProviderModelRequest,
  AnalyzeImageLayersRequest,
  AnalyzeVideoRequest,
  CanvasDocument,
  CheckForUpdatesRequest,
  ClearProviderApiKeyRequest,
  CreateProviderRequest,
  DeleteRecentCanvasProjectRequest,
  DesktopApi,
  DiscoverProviderModelsRequest,
  ExportGeneratedAudioRequest,
  ExportGeneratedVideoRequest,
  ExportHistoryBatchRequest,
  GenerateAudioRequest,
  GenerateChatReplyRequest,
  GenerateImageRequest,
  GenerateStoryboardRequest,
  GenerateVideoRequest,
  GeneratedArtwork,
  ImportDroppedImagesRequest,
  ImportPastedImagesRequest,
  ImportVideosRequest,
  LoadStoredVideoRequest,
  LoadGeneratedImageRequest,
  LoadRecentCanvasProjectRequest,
  OptimizePromptRequest,
  OpenArkConsoleRequest,
  RemoveGeneratedVideoRequest,
  RemoveGeneratedAudioRequest,
  RemoveHistoryArtworkRequest,
  RemoveLibraryImageRequest,
  RemoveProviderModelRequest,
  RemoveProviderRequest,
  RemoveResourceRequest,
  SavePromptRequest,
  SaveWorkflowRequest,
  SetProviderModelEnabledRequest,
  SetProviderEnabledRequest,
  TestProviderRequest,
  UpdateProviderModelRequest,
  UpdateProviderRequest,
  UpdateSettingsRequest,
  WriteCanvasClipboardMarkerRequest,
} from '../shared/contracts/desktop'
import { MAX_IMPORTED_VIDEO_BYTES, MAX_VIDEO_IMPORT_COUNT, MAX_VIDEO_IMPORT_TOTAL_BYTES } from '../shared/domain/video-analysis'
import {
  CANVAS_IPC_CHANNELS,
  GENERATION_IPC_CHANNELS,
  HISTORY_IPC_CHANNELS,
  LIBRARY_IPC_CHANNELS,
  MODEL_IPC_CHANNELS,
  RESOURCE_IPC_CHANNELS,
  UPDATE_IPC_CHANNELS,
} from '../shared/contracts/ipc-channels'

type FileDropDesktopApi = DesktopApi & Readonly<{
  library: DesktopApi['library'] & Readonly<{
    importDroppedImages: (
      files: ReadonlyArray<File>,
    ) => ReturnType<DesktopApi['library']['importImages']>
    importDroppedVideos: (
      files: ReadonlyArray<File>, remoteUrls: ReadonlyArray<string>,
    ) => ReturnType<DesktopApi['library']['importVideos']>
  }>
}>

const desktopApi: FileDropDesktopApi = {
  updates: {
    check: (request: CheckForUpdatesRequest) => ipcRenderer.invoke(UPDATE_IPC_CHANNELS.check, request),
    openLatestRelease: () => ipcRenderer.invoke(UPDATE_IPC_CHANNELS.openLatestRelease),
  },
  settings: {
    load: () => ipcRenderer.invoke('settings:load'),
    update: (request: UpdateSettingsRequest) => ipcRenderer.invoke('settings:update', request),
  },
  models: {
    openArkConsole: (request: OpenArkConsoleRequest) => ipcRenderer.invoke(MODEL_IPC_CHANNELS.openArkConsole, request),
    createProvider: (request: CreateProviderRequest) =>
      ipcRenderer.invoke(MODEL_IPC_CHANNELS.createProvider, request),
    updateProvider: (request: UpdateProviderRequest) =>
      ipcRenderer.invoke(MODEL_IPC_CHANNELS.updateProvider, request),
    removeProvider: (request: RemoveProviderRequest) =>
      ipcRenderer.invoke(MODEL_IPC_CHANNELS.removeProvider, request),
    testProvider: (request: TestProviderRequest) =>
      ipcRenderer.invoke(MODEL_IPC_CHANNELS.testProvider, request),
    discoverProviderModels: (request: DiscoverProviderModelsRequest) =>
      ipcRenderer.invoke(MODEL_IPC_CHANNELS.discoverProviderModels, request),
    clearApiKey: (request: ClearProviderApiKeyRequest) =>
      ipcRenderer.invoke(MODEL_IPC_CHANNELS.clearApiKey, request),
    setProviderEnabled: (request: SetProviderEnabledRequest) =>
      ipcRenderer.invoke(MODEL_IPC_CHANNELS.setProviderEnabled, request),
    addModel: (request: AddProviderModelRequest) =>
      ipcRenderer.invoke(MODEL_IPC_CHANNELS.addModel, request),
    updateModel: (request: UpdateProviderModelRequest) =>
      ipcRenderer.invoke(MODEL_IPC_CHANNELS.updateModel, request),
    removeModel: (request: RemoveProviderModelRequest) =>
      ipcRenderer.invoke(MODEL_IPC_CHANNELS.removeModel, request),
    setModelEnabled: (request: SetProviderModelEnabledRequest) =>
      ipcRenderer.invoke(MODEL_IPC_CHANNELS.setModelEnabled, request),
  },
  history: {
    load: () => ipcRenderer.invoke(HISTORY_IPC_CHANNELS.load),
    loadVideos: () => ipcRenderer.invoke(HISTORY_IPC_CHANNELS.loadVideos),
    loadAudios: () => ipcRenderer.invoke(HISTORY_IPC_CHANNELS.loadAudios),
    record: (artwork: GeneratedArtwork) => ipcRenderer.invoke(HISTORY_IPC_CHANNELS.record, artwork),
    remove: (request: RemoveHistoryArtworkRequest) => ipcRenderer.invoke(HISTORY_IPC_CHANNELS.remove, request),
    removeVideo: (request: RemoveGeneratedVideoRequest) => ipcRenderer.invoke(HISTORY_IPC_CHANNELS.removeVideo, request),
    exportVideo: (request: ExportGeneratedVideoRequest) => ipcRenderer.invoke(HISTORY_IPC_CHANNELS.exportVideo, request),
    removeAudio: (request: RemoveGeneratedAudioRequest) => ipcRenderer.invoke(HISTORY_IPC_CHANNELS.removeAudio, request),
    exportAudio: (request: ExportGeneratedAudioRequest) => ipcRenderer.invoke(HISTORY_IPC_CHANNELS.exportAudio, request),
    exportBatch: (request: ExportHistoryBatchRequest) => ipcRenderer.invoke(HISTORY_IPC_CHANNELS.exportBatch, request),
  },
  library: {
    load: () => ipcRenderer.invoke(LIBRARY_IPC_CHANNELS.load),
    importImages: () => ipcRenderer.invoke(LIBRARY_IPC_CHANNELS.importImages),
    importVideos: () => ipcRenderer.invoke(LIBRARY_IPC_CHANNELS.importVideos),
    loadVideo: (request: LoadStoredVideoRequest) => ipcRenderer.invoke(LIBRARY_IPC_CHANNELS.loadVideo, request),
    importDroppedVideos: async (files, remoteUrls) => {
      if (files.length + remoteUrls.length < 1 || files.length + remoteUrls.length > MAX_VIDEO_IMPORT_COUNT) {
        return { ok: false, error: { code: 'INVALID_INPUT', message: '每次最多导入 5 个视频' } }
      }
      const paths: string[] = []
      const videos: Array<ImportVideosRequest['videos'][number]> = []
      let totalBytes = 0
      try {
        for (const file of files) {
          if (file.size === 0 || file.size > MAX_IMPORTED_VIDEO_BYTES) {
            return { ok: false, error: { code: 'INVALID_FILE', message: '视频不能为空，且单个不能超过 100 MB' } }
          }
          totalBytes += file.size
          if (totalBytes > MAX_VIDEO_IMPORT_TOTAL_BYTES) {
            return { ok: false, error: { code: 'INVALID_FILE', message: '本次视频总大小不能超过 200 MB' } }
          }
          const path = webUtils.getPathForFile(file)
          if (path) paths.push(path)
          else videos.push({ name: file.name || 'video.mp4', bytes: new Uint8Array(await file.arrayBuffer()) })
        }
        return ipcRenderer.invoke(LIBRARY_IPC_CHANNELS.importDroppedVideos, { paths, videos, remoteUrls } satisfies ImportVideosRequest)
      } catch {
        return { ok: false, error: { code: 'INVALID_FILE', message: '无法读取拖入的视频，请将文件保存到本地后重试' } }
      }
    },
    importDroppedImages: async (files: ReadonlyArray<File>) => {
      const paths = [...new Set(files.slice(0, 50).flatMap((file) => {
        try {
          const path = webUtils.getPathForFile(file)
          return path ? [path] : []
        } catch {
          return []
        }
      }))]
      if (paths.length === 0) {
        return { ok: false, error: { code: 'INVALID_FILE', message: '没有可导入的本地图片文件' } }
      }
      const request: ImportDroppedImagesRequest = { paths }
      return ipcRenderer.invoke(LIBRARY_IPC_CHANNELS.importDroppedImages, request)
    },
    importPastedImages: (request: ImportPastedImagesRequest) =>
      ipcRenderer.invoke(LIBRARY_IPC_CHANNELS.importPastedImages, request),
    remove: (request: RemoveLibraryImageRequest) => ipcRenderer.invoke(LIBRARY_IPC_CHANNELS.remove, request),
  },
  resources: {
    load: () => ipcRenderer.invoke(RESOURCE_IPC_CHANNELS.load),
    savePrompt: (request: SavePromptRequest) => ipcRenderer.invoke(RESOURCE_IPC_CHANNELS.savePrompt, request),
    removePrompt: (request: RemoveResourceRequest) => ipcRenderer.invoke(RESOURCE_IPC_CHANNELS.removePrompt, request),
    saveWorkflow: (request: SaveWorkflowRequest) => ipcRenderer.invoke(RESOURCE_IPC_CHANNELS.saveWorkflow, request),
    removeWorkflow: (request: RemoveResourceRequest) => ipcRenderer.invoke(RESOURCE_IPC_CHANNELS.removeWorkflow, request),
  },
  generation: {
    generateImage: (request: GenerateImageRequest) => ipcRenderer.invoke(GENERATION_IPC_CHANNELS.generateImage, request),
    analyzeImageLayers: (request: AnalyzeImageLayersRequest) =>
      ipcRenderer.invoke(GENERATION_IPC_CHANNELS.analyzeImageLayers, request),
    analyzeVideo: (request: AnalyzeVideoRequest) => ipcRenderer.invoke(GENERATION_IPC_CHANNELS.analyzeVideo, request),
    generateVideo: (request: GenerateVideoRequest) => ipcRenderer.invoke(GENERATION_IPC_CHANNELS.generateVideo, request),
    generateAudio: (request: GenerateAudioRequest) => ipcRenderer.invoke(GENERATION_IPC_CHANNELS.generateAudio, request),
    optimizePrompt: (request: OptimizePromptRequest) => ipcRenderer.invoke(GENERATION_IPC_CHANNELS.optimizePrompt, request),
    generateChatReply: (request: GenerateChatReplyRequest) => ipcRenderer.invoke(GENERATION_IPC_CHANNELS.generateChatReply, request),
    generateStoryboard: (request: GenerateStoryboardRequest) => ipcRenderer.invoke(GENERATION_IPC_CHANNELS.generateStoryboard, request),
    loadImage: (request: LoadGeneratedImageRequest) => ipcRenderer.invoke(GENERATION_IPC_CHANNELS.loadImage, request),
  },
  storage: {
    changeDirectory: () => ipcRenderer.invoke('storage:change-directory'),
    openDirectory: () => ipcRenderer.invoke('storage:open-directory'),
    stats: () => ipcRenderer.invoke('storage:stats'),
  },
  canvas: {
    loadAutosave: () => ipcRenderer.invoke('canvas:load-autosave'),
    saveAutosave: (document: CanvasDocument) => ipcRenderer.invoke('canvas:save-autosave', document),
    listRecent: () => ipcRenderer.invoke(CANVAS_IPC_CHANNELS.listRecent),
    loadRecent: (request: LoadRecentCanvasProjectRequest) => ipcRenderer.invoke(CANVAS_IPC_CHANNELS.loadRecent, request),
    deleteRecent: (request: DeleteRecentCanvasProjectRequest) => ipcRenderer.invoke(CANVAS_IPC_CHANNELS.deleteRecent, request),
    writeClipboardMarker: (request: WriteCanvasClipboardMarkerRequest) =>
      ipcRenderer.invoke(CANVAS_IPC_CHANNELS.writeClipboardMarker, request),
    openFile: () => ipcRenderer.invoke('canvas:open-file'),
    saveFile: (document: CanvasDocument) => ipcRenderer.invoke('canvas:save-file', document),
  },
}

contextBridge.exposeInMainWorld('desktop', desktopApi)
