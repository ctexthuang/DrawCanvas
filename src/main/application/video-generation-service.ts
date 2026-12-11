import type {
  GeneratedVideoResult,
  GenerateVideoRequest,
} from '../../shared/contracts/desktop'
import {
  generateApiMartVideo,
  generateMiniMaxVideo,
  generateVolcengineVideo,
  VideoGenerationRequestError,
} from '../infrastructure/video-generation-client'
import type { AppState } from './app-state'
import { modelCapabilityKey, videoGenerationOptionsForModel } from '../../shared/domain/models'
import { isRetryableRemoteStatus, ModelRoutingError, runWithModelRoute } from './model-routing'

export type VideoGenerationServiceErrorCode =
  | 'MODEL_NOT_CONFIGURED'
  | 'PROVIDER_NOT_CONFIGURED'
  | 'UNSUPPORTED_PROVIDER'
  | 'PROVIDER_REQUEST'

export class VideoGenerationServiceError extends Error {
  constructor(
    readonly code: VideoGenerationServiceErrorCode,
    message: string,
  ) {
    super(message)
    this.name = 'VideoGenerationServiceError'
  }
}

class UnsupportedVideoOptionsError extends VideoGenerationServiceError {}

export class VideoGenerationService {
  constructor(private readonly appState: AppState) {}

  async generate(request: GenerateVideoRequest): Promise<GeneratedVideoResult> {
    try {
      return await runWithModelRoute(
        this.appState,
        'video',
        request.modelKey,
        isRetryableVideoError,
        async ({ apiKey, model, provider }) => {
          if (provider.adapterId !== 'minimax' && provider.adapterId !== 'volcengine' && provider.adapterId !== 'apimart') {
            throw new VideoGenerationServiceError('UNSUPPORTED_PROVIDER', '该 API 服务的视频生成协议尚未接入')
          }
          const referenceFileNames = [...new Set(request.referenceImageFileNames ?? [])]
          const options = videoGenerationOptionsForModel(modelCapabilityKey(model.key, model.capabilityModelId), provider.adapterId, request.duration)
          const maximumReferences = Math.min(12, options.maximumReferences)
          if (referenceFileNames.length > maximumReferences) {
            throw new UnsupportedVideoOptionsError('PROVIDER_REQUEST', `${model.displayName} 最多支持 ${maximumReferences} 张参考图`)
          }
          if (!options.durations.includes(request.duration)) {
            throw new UnsupportedVideoOptionsError('PROVIDER_REQUEST', `${model.displayName} 不支持 ${request.duration} 秒，不会自动缩短或延长视频`)
          }
          if (provider.adapterId === 'minimax' && (model.capabilityModelId ?? model.remoteModelId).startsWith('MiniMax-Hailuo-') && !options.resolutions.includes(request.resolution)) {
            throw new UnsupportedVideoOptionsError('PROVIDER_REQUEST', `${model.displayName} 在 ${request.duration} 秒下不支持 ${request.resolution}，不会自动降低清晰度`)
          }
          if (provider.adapterId === 'volcengine') {
            if (!options.resolutions.includes(request.resolution)) {
              throw new UnsupportedVideoOptionsError('PROVIDER_REQUEST', `${model.displayName} 不支持所选时长或清晰度，请在视频节点重新选择`)
            }
            if ((model.capabilityModelId ?? model.remoteModelId).includes('-i2v-') && referenceFileNames.length === 0) {
              throw new VideoGenerationServiceError('PROVIDER_REQUEST', '该历史图生视频模型需要连接一张首帧参考图')
            }
          } else if (request.resolution === '480P' || request.resolution === '4K' || request.duration > 15) {
            throw new UnsupportedVideoOptionsError('PROVIDER_REQUEST', `${model.displayName} 尚未支持所选时长或清晰度，不会自动降低规格`)
          }
          const referenceImages = await this.appState.loadStoredImages(referenceFileNames)
          const normalizedRequest = normalizeVideoOptions(model.remoteModelId, request)
          const generated = provider.adapterId === 'minimax'
            ? await generateMiniMaxVideo({
                ...normalizedRequest,
                baseUrl: provider.baseUrl,
                apiKey,
                model: model.remoteModelId,
                referenceImages,
              })
            : provider.adapterId === 'apimart'
              ? await generateApiMartVideo({
                  ...normalizedRequest,
                  baseUrl: provider.baseUrl,
                  apiKey,
                  model: model.remoteModelId,
                  referenceImages,
                })
              : await generateVolcengineVideo({
                ...normalizedRequest,
                baseUrl: provider.baseUrl,
                apiKey,
                model: model.remoteModelId,
                capabilityModelId: model.capabilityModelId,
                referenceImages,
              })
          const video = await this.appState.saveGeneratedVideo({
            ...generated,
            prompt: request.prompt,
            modelKey: model.key,
            modelName: model.displayName,
            duration: normalizedRequest.duration,
            resolution: normalizedRequest.resolution,
            ratio: normalizedRequest.ratio,
            referenceImageFileNames: referenceFileNames,
          })
          return { video }
        },
      )
    } catch (error) {
      if (error instanceof ModelRoutingError) {
        throw new VideoGenerationServiceError(error.code, error.message)
      }
      if (error instanceof VideoGenerationRequestError) {
        throw new VideoGenerationServiceError('PROVIDER_REQUEST', error.message)
      }
      if (error instanceof Error && error.message.startsWith('Stored image reference')) {
        throw new VideoGenerationServiceError(
          'PROVIDER_REQUEST',
          error.message.includes('too large')
            ? '参考图总大小超过 45 MB，请减少图片数量或压缩图片'
            : '有参考图已被移动或删除，请重新导入后再生成',
        )
      }
      throw error
    }
  }
}

function isRetryableVideoError(error: unknown): boolean {
  if (error instanceof UnsupportedVideoOptionsError) return true
  return error instanceof VideoGenerationRequestError && error.canFallback && (
    error.code === 'NETWORK' ||
    error.code === 'TIMEOUT' ||
    error.code === 'RATE_LIMIT' ||
    (error.code === 'REMOTE' && isRetryableRemoteStatus(error.httpStatus))
  )
}

function normalizeVideoOptions(
  remoteModelId: string,
  request: GenerateVideoRequest,
): Pick<GenerateVideoRequest, 'prompt' | 'duration' | 'resolution' | 'ratio'> {
  if (remoteModelId === 'MiniMax-H3') {
    return {
      prompt: request.prompt,
      duration: request.duration,
      resolution: request.resolution === '2K' ? '2K' : '768P',
      ratio: request.ratio,
    }
  }
  return {
    prompt: request.prompt,
    duration: request.duration,
    resolution: request.resolution,
    ratio: request.ratio,
  }
}
