export const GENERATION_IPC_CHANNELS = {
  generateImage: 'generation:generate-image',
  analyzeImageLayers: 'generation:analyze-image-layers',
  analyzeVideo: 'generation:analyze-video',
  generateVideo: 'generation:generate-video',
  generateAudio: 'generation:generate-audio',
  optimizePrompt: 'generation:optimize-prompt',
  generateChatReply: 'generation:generate-chat-reply',
  generateStoryboard: 'generation:generate-storyboard',
  loadImage: 'generation:load-image',
} as const

export const HISTORY_IPC_CHANNELS = {
  load: 'history:load',
  loadVideos: 'history:load-videos',
  loadAudios: 'history:load-audios',
  record: 'history:record',
  remove: 'history:remove',
  removeVideo: 'history:remove-video',
  exportVideo: 'history:export-video',
  removeAudio: 'history:remove-audio',
  exportAudio: 'history:export-audio',
  exportBatch: 'history:export-batch',
} as const

export const CANVAS_IPC_CHANNELS = {
  listRecent: 'canvas:list-recent',
  loadRecent: 'canvas:load-recent',
  deleteRecent: 'canvas:delete-recent',
  writeClipboardMarker: 'canvas:write-clipboard-marker',
} as const

export const LIBRARY_IPC_CHANNELS = {
  load: 'library:load',
  importImages: 'library:import-images',
  importVideos: 'library:import-videos',
  importDroppedVideos: 'library:import-dropped-videos',
  loadVideo: 'library:load-video',
  importDroppedImages: 'library:import-dropped-images',
  importPastedImages: 'library:import-pasted-images',
  remove: 'library:remove',
} as const

export const RESOURCE_IPC_CHANNELS = {
  load: 'resources:load',
  savePrompt: 'resources:save-prompt',
  removePrompt: 'resources:remove-prompt',
  saveWorkflow: 'resources:save-workflow',
  removeWorkflow: 'resources:remove-workflow',
} as const

export const UPDATE_IPC_CHANNELS = {
  check: 'updates:check',
  openLatestRelease: 'updates:open-latest-release',
} as const

export const MODEL_IPC_CHANNELS = {
  openArkConsole: 'models:open-ark-console',
  createProvider: 'models:create-provider',
  updateProvider: 'models:update-provider',
  removeProvider: 'models:remove-provider',
  testProvider: 'models:test-provider',
  discoverProviderModels: 'models:discover-provider-models',
  clearApiKey: 'models:clear-api-key',
  setProviderEnabled: 'models:set-provider-enabled',
  addModel: 'models:add-model',
  updateModel: 'models:update-model',
  removeModel: 'models:remove-model',
  setModelEnabled: 'models:set-model-enabled',
} as const
