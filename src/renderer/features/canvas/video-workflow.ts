import type { CanvasDocument, CanvasNodeData } from '../../../shared/contracts/desktop'
import { MAX_VIDEO_GENERATION_DURATION, type VideoGenerationOptions } from '../../../shared/domain/models'

export type ConnectedVideoPrompt = Readonly<{
  id: string
  sourceNodeId: string
  label: string
  prompt: string
  duration?: number
  durationSource?: 'source-video' | 'storyboard-shot'
}>

export function findVideoPromptOptions(document: CanvasDocument, source: CanvasNodeData): ReadonlyArray<ConnectedVideoPrompt> {
  if (source.type !== 'video') return []
  const incoming = new Set(document.connections.filter((connection) => connection.to === source.id).map((connection) => connection.from))
  return document.nodes.flatMap((node): ReadonlyArray<ConnectedVideoPrompt> => {
    if (!incoming.has(node.id)) return []
    if (node.type === 'prompt') {
      const prompt = node.subtitle?.trim()
      return prompt ? [{ id: node.id, sourceNodeId: node.id, label: node.title, prompt, duration: node.sourceVideoDuration, durationSource: 'source-video' }] : []
    }
    if (node.type !== 'shot-list') return []
    return (node.storyboardShots ?? []).flatMap((shot) => shot.prompt.trim() ? [{
      id: `${node.id}:${shot.id}`, sourceNodeId: node.id,
      label: `${node.title} · 第 ${shot.index} 镜 · ${shot.title || '未命名'}`,
      prompt: shot.prompt.trim(), duration: shot.durationSeconds, durationSource: 'storyboard-shot',
    }] : [])
  })
}

export function findVideoDialogue(document: CanvasDocument, source: CanvasNodeData): string {
  const incoming = new Set(document.connections.filter((connection) => connection.to === source.id).map((connection) => connection.from))
  return document.nodes.filter((node) => node.type === 'dialogue' && incoming.has(node.id))
    .map((node) => node.subtitle?.trim() ?? '').filter(Boolean).join('\n\n')
}

export function composeVideoPrompt(prompt: string, dialogue: string): string {
  return dialogue ? `${prompt}\n\n【台词】\n请按以下原文安排对应角色的对白，不改写台词：\n${dialogue}` : prompt
}

export function resolveVideoDuration(
  node: CanvasNodeData, prompt: ConnectedVideoPrompt | undefined, options: VideoGenerationOptions | undefined,
): Readonly<{ duration: number; targetDuration: number; sourceDuration?: number; adjusted: boolean }> {
  const sourceDuration = prompt?.duration ?? node.sourceVideoDuration
  const requested = node.videoDuration ?? sourceDuration ?? 5
  const targetDuration = Math.max(1, Math.min(MAX_VIDEO_GENERATION_DURATION, requested))
  if (!options) return { duration: targetDuration, targetDuration, sourceDuration, adjusted: targetDuration !== requested }
  const duration = options.durations.reduce((nearest, candidate) => {
    const difference = Math.abs(candidate - targetDuration) - Math.abs(nearest - targetDuration)
    return difference < 0 || (difference === 0 && candidate > nearest) ? candidate : nearest
  }, options.durations[0] ?? 5)
  return { duration, targetDuration, sourceDuration, adjusted: Math.abs(duration - requested) > 0.01 }
}
