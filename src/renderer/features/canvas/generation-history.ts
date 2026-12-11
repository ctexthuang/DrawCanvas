import type { CanvasDocument } from '../../../shared/contracts/desktop'

export type LiveGenerationTask = Readonly<{
  documentId: string
  nodeId: string
  startedAt: string
  status: 'queued' | 'generating'
}>

export function reconcileGenerationHistory(
  restored: CanvasDocument,
  current: CanvasDocument,
  tasks: ReadonlyArray<LiveGenerationTask>,
): CanvasDocument {
  return {
    ...restored,
    nodes: restored.nodes.map((restoredNode) => {
      const node = restoredNode.workflowStatus === 'running'
        ? { ...restoredNode, workflowStatus: 'failed' as const, workflowError: '画布已撤销或重做，工作流已停止' }
        : restoredNode
      if ((node.type !== 'image' && node.type !== 'video') ||
          (node.generationStatus !== 'queued' && node.generationStatus !== 'generating')) return node
      const task = tasks.find((candidate) => candidate.documentId === restored.id && candidate.nodeId === node.id && candidate.startedAt === node.generationStartedAt)
      if (task) return { ...node, generationStatus: task.status, generationCompletedAt: undefined, generationError: undefined }
      const latest = current.nodes.find((candidate) => current.id === restored.id && candidate.id === node.id &&
        candidate.generationStartedAt === node.generationStartedAt &&
        (candidate.generationStatus === 'succeeded' || candidate.generationStatus === 'failed'))
      if (latest) return {
        ...node, generationStatus: latest.generationStatus, generationCompletedAt: latest.generationCompletedAt,
        generationError: latest.generationError, imageFileName: latest.imageFileName, videoFileName: latest.videoFileName,
        modelKey: latest.modelKey, videoResolution: latest.videoResolution, videoRatio: latest.videoRatio,
      }
      return {
        ...node, generationStatus: 'failed' as const, generationCompletedAt: new Date().toISOString(),
        generationError: '原任务已结束或已移除，请确认服务商记录后手动重试；恢复节点不会自动提交',
      }
    }),
  }
}
