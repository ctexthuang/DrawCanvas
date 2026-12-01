export const ARK_OFFICIAL_BASE_URL = 'https://ark.cn-beijing.volces.com/api/v3'

export const ARK_CONSOLE_URLS = {
  'api-key': 'https://ark.volcengine.com/region:cn-beijing/apiKey',
  models: 'https://ark.volcengine.com/region:cn-beijing/openManagement',
} as const

export const ARK_CHAT_MODEL_PRESETS = [
  { remoteModelId: 'doubao-seed-2-1-lite-260915', displayName: '豆包 Seed 2.1 Lite', description: '火山方舟官方多模态对话模型，适合日常对话与画面分析' },
  { remoteModelId: 'doubao-seed-2-1-pro-260915', displayName: '豆包 Seed 2.1 Pro', description: '火山方舟官方多模态对话模型，适合复杂推理与精细分析' },
  { remoteModelId: 'doubao-seed-2-1-turbo-260628', displayName: '豆包 Seed 2.1 Turbo', description: '火山方舟官方多模态对话模型' },
  { remoteModelId: 'doubao-seed-2-0-lite-260428', displayName: '豆包 Seed 2.0 Lite (LTS)', description: '火山方舟官方长期支持版本，支持对话与多模态理解' },
  { remoteModelId: 'doubao-seed-2-0-mini-260428', displayName: '豆包 Seed 2.0 Mini (LTS)', description: '火山方舟官方长期支持的轻量多模态对话模型' },
] as const

export const ARK_IMAGE_MODEL_PRESETS = [
  { remoteModelId: 'doubao-seedream-5-5-261028', displayName: 'Seedream 5.5', description: '火山方舟官方图片生成与参考图编辑模型' },
  { remoteModelId: 'doubao-seedream-5-0-pro-260628', displayName: 'Seedream 5.0 Pro', description: '火山方舟官方图片生成与参考图编辑模型' },
  { remoteModelId: 'doubao-seedream-5-0-flash-260915', displayName: 'Seedream 5.0 Flash', description: '火山方舟官方快速图片生成模型' },
  { remoteModelId: 'doubao-seedream-4-0-260415', displayName: 'Seedream 4.0', description: '火山方舟官方图片生成与参考图编辑模型' },
  { remoteModelId: 'doubao-seedream-4-0-20260415', displayName: 'Seedream 4.0 (20260415)', description: 'Seedream 4.0 官方兼容的完整日期别名' },
] as const

export const ARK_VIDEO_MODEL_PRESETS = [
  { remoteModelId: 'doubao-seedance-2-5-260628', displayName: 'Seedance 2.5', description: '火山方舟官方视频生成模型', maximumDuration: 30, resolutions: ['480P', '720P', '1080P', '4K'], maximumReferences: 12 },
  { remoteModelId: 'doubao-seedance-2-5-flash-261115', displayName: 'Seedance 2.5 Flash', description: '火山方舟官方快速视频生成模型', maximumDuration: 30, resolutions: ['480P', '720P'], maximumReferences: 10 },
  { remoteModelId: 'doubao-seedance-2-0-260128', displayName: 'Seedance 2.0', description: '火山方舟官方视频生成模型', maximumDuration: 15, resolutions: ['480P', '720P', '1080P', '4K'], maximumReferences: 9 },
  { remoteModelId: 'doubao-seedance-2-0-fast-260128', displayName: 'Seedance 2.0 Fast', description: '火山方舟官方快速视频生成模型', maximumDuration: 15, resolutions: ['480P', '720P'], maximumReferences: 9 },
  { remoteModelId: 'doubao-seedance-2-0-mini-260615', displayName: 'Seedance 2.0 Mini', description: '火山方舟官方轻量视频生成模型', maximumDuration: 15, resolutions: ['480P', '720P'], maximumReferences: 9 },
] as const

export type ArkModelPreset = Readonly<{
  remoteModelId: string
  displayName: string
  description: string
  kind: 'chat' | 'image' | 'video'
  badge?: '已下线' | '即将下线'
  replacementModelId?: string
}>

export const ARK_LEGACY_MODEL_PRESETS: ReadonlyArray<ArkModelPreset> = [
  { remoteModelId: 'doubao-seed-2-0-pro-260215', displayName: '豆包 Seed 2.0 Pro (260215)', kind: 'chat', description: '历史版本，官方计划于 2027-01-22 下线', badge: '即将下线', replacementModelId: 'doubao-seed-2-1-pro-260915' },
  ...[
    ['doubao-seed-2-0-lite-260215', '豆包 Seed 2.0 Lite (260215)'],
    ['doubao-seed-2-0-mini-260215', '豆包 Seed 2.0 Mini (260215)'],
    ['doubao-seed-1-8-251228', '豆包 Seed 1.8'],
    ['doubao-seed-1-6-251015', '豆包 Seed 1.6 (251015)'],
    ['doubao-seed-1-6-250615', '豆包 Seed 1.6 (250615)'],
    ['doubao-seed-1-6-vision-250815', '豆包 Seed 1.6 Vision'],
    ['doubao-seed-1-6-flash-250828', '豆包 Seed 1.6 Flash'],
  ].map(([remoteModelId, displayName]): ArkModelPreset => ({ remoteModelId, displayName, kind: 'chat', description: '历史模型，官方已下线；保留原始 ID 兼容旧配置', badge: '已下线', replacementModelId: 'doubao-seed-2-0-lite-260428' })),
  ...[
    ['doubao-seedream-5-0-260128', 'Seedream 5.0 (260128)'],
    ['doubao-seedream-5-0-lite-260128', 'Seedream 5.0 Lite (260128)'],
    ['doubao-seedream-4-5-251128', 'Seedream 4.5'],
    ['doubao-seedream-4-0-250828', 'Seedream 4.0 (250828)'],
    ['doubao-seedream-3-0-t2i-250415', 'Seedream 3.0 T2I'],
  ].map(([remoteModelId, displayName]): ArkModelPreset => ({ remoteModelId, displayName, kind: 'image', description: '历史模型，官方已下线；保留原始 ID 兼容旧配置', badge: '已下线', replacementModelId: 'doubao-seedream-5-0-pro-260628' })),
  ...[
    ['doubao-seedance-1-5-pro-251215', 'Seedance 1.5 Pro'],
    ['doubao-seedance-1-0-pro-250528', 'Seedance 1.0 Pro'],
    ['doubao-seedance-1-0-pro-fast-251015', 'Seedance 1.0 Pro Fast'],
    ['doubao-seedance-1-0-lite-i2v-250428', 'Seedance 1.0 Lite I2V'],
    ['doubao-seedance-1-0-lite-t2v-250428', 'Seedance 1.0 Lite T2V'],
  ].map(([remoteModelId, displayName]): ArkModelPreset => ({ remoteModelId, displayName, kind: 'video', description: '历史模型，官方已下线；保留原始 ID 兼容旧配置', badge: '已下线', replacementModelId: 'doubao-seedance-2-0-mini-260615' })),
]

export const ARK_MODEL_PRESETS: ReadonlyArray<ArkModelPreset> = [
  ...ARK_CHAT_MODEL_PRESETS.map((model) => ({ ...model, kind: 'chat' as const })),
  ...ARK_IMAGE_MODEL_PRESETS.map((model) => ({ ...model, kind: 'image' as const })),
  ...ARK_VIDEO_MODEL_PRESETS.map((model) => ({ ...model, kind: 'video' as const })),
  ...ARK_LEGACY_MODEL_PRESETS,
]

export function arkImageReferenceLimit(remoteModelId: string): number {
  return /^doubao-seedream-(5-5|5-0-(pro|flash))-/.test(remoteModelId) ? 10 : 12
}
