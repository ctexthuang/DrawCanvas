import { Film, LoaderCircle, ScanEye, Upload } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import type { AnalyzeVideoRequest, AnalyzedVideo, CanvasNodeData } from '../../../shared/contracts/desktop'
import type { CanvasVideoAnalysisOutcome, CanvasImageModelOption } from './InfiniteCanvas'
import { sampleVideoFrames } from './video-frames'
import { extractVideoAudio } from './video-audio'

type VideoReferenceNodeProps = Readonly<{
  node: CanvasNodeData
  chatModels: ReadonlyArray<CanvasImageModelOption>
  defaultChatModelKey: string
  onImport: () => void
  onLoad: (fileName: string) => Promise<Uint8Array>
  onAnalyze: (request: AnalyzeVideoRequest) => Promise<CanvasVideoAnalysisOutcome>
  onResult: (result: AnalyzedVideo, sourceFileName: string) => void
  onUpdate: (patch: Partial<CanvasNodeData>) => void
}>

export function VideoReferenceNode({ node, chatModels, defaultChatModelKey, onImport, onLoad, onAnalyze, onResult, onUpdate }: VideoReferenceNodeProps) {
  const [stage, setStage] = useState<'idle' | 'sampling' | 'analyzing'>('idle')
  const [playbackError, setPlaybackError] = useState(false)
  const operation = useRef<AbortController | null>(null)
  const updateRef = useRef(onUpdate)
  updateRef.current = onUpdate
  useEffect(() => {
    setPlaybackError(false)
    const interrupted = () => updateRef.current({
      generationStatus: 'failed', generationCompletedAt: new Date().toISOString(), generationError: '视频分析已中断，请重试',
    })
    return () => {
      if (operation.current) {
        operation.current.abort()
        operation.current = null
        interrupted()
      }
    }
  }, [node.videoFileName])
  useEffect(() => {
    if (stage === 'idle' && node.generationStatus === 'generating' && !operation.current) {
      updateRef.current({ generationStatus: 'failed', generationCompletedAt: new Date().toISOString(), generationError: '视频分析已中断，请重试' })
    }
  }, [stage, node.generationStatus])

  async function analyze(): Promise<void> {
    const fileName = node.videoFileName
    if (!fileName || operation.current || !(node.modelKey ?? defaultChatModelKey)) return
    const controller = new AbortController()
    operation.current = controller
    setStage('sampling')
    onUpdate({ generationStatus: 'generating', generationStartedAt: new Date().toISOString(), generationCompletedAt: undefined, generationError: undefined })
    try {
      const bytes = await onLoad(fileName)
      controller.signal.throwIfAborted()
      const sample = await sampleVideoFrames(bytes, controller.signal)
      let audio: Uint8Array | undefined
      let audioError: string | undefined
      if (node.videoExtractDialogue) {
        try { audio = await extractVideoAudio(bytes, sample.duration, controller.signal) }
        catch (error) { audioError = error instanceof Error ? error.message.slice(0, 1000) : '无法读取视频音轨，可手动填写台词' }
      }
      controller.signal.throwIfAborted()
      setStage('analyzing')
      const result = await onAnalyze({ ...sample, videoFileName: fileName, ...(node.modelKey ? { modelKey: node.modelKey } : {}),
        ...(node.videoExtractDialogue ? { extractDialogue: true,
          ...(node.videoDialogueModelKey ? { dialogueModelKey: node.videoDialogueModelKey } : {}),
          ...(audio ? { audio } : { audioError }) } : {}) })
      if (controller.signal.aborted) return
      if (!result.ok) throw new Error(result.error)
      onResult(result.value, fileName)
      onUpdate({ generationStatus: 'succeeded', generationCompletedAt: new Date().toISOString(), generationError: undefined })
    } catch (error) {
      if (controller.signal.aborted) return
      onUpdate({ generationStatus: 'failed', generationCompletedAt: new Date().toISOString(), generationError: (error instanceof Error ? error.message : '视频分析失败，请重试').slice(0, 1000) })
    } finally {
      if (operation.current === controller) {
        operation.current = null
        setStage('idle')
      }
    }
  }

  const selectedKey = node.modelKey ?? defaultChatModelKey
  const available = chatModels.some((model) => model.key === selectedKey)
  const busy = stage !== 'idle'
  return <div className="video-reference-body">
    <div className="video-reference-content">
    {node.videoFileName
      ? <div className="video-reference-preview">
          <video controls playsInline preload="metadata" onError={() => setPlaybackError(true)} onLoadedMetadata={(event) => {
            const duration = event.currentTarget.duration
            if (Number.isFinite(duration) && duration >= 0.01 && duration <= 3600 && node.sourceVideoDuration !== duration) onUpdate({ sourceVideoDuration: duration })
          }} src={`drawcanvas-media://video/${encodeURIComponent(node.videoFileName)}`}/>
        </div>
      : <button className="video-reference-empty" onClick={onImport} type="button"><Film size={28}/><span>导入视频素材</span><small>MP4 / MOV / WEBM</small></button>}
    {playbackError && <p className="video-reference-error" role="alert">无法播放该编码，请转换为 H.264 MP4 或 VP8/VP9 WEBM</p>}
    <label>视觉对话模型<select aria-label="视频分析模型" disabled={busy} onChange={(event) => onUpdate({ modelKey: event.target.value || undefined })} value={node.modelKey ?? ''}>
      <option value="">跟随默认 · {chatModels.find((model) => model.key === defaultChatModelKey)?.label ?? '未配置'}</option>
      {node.modelKey && !chatModels.some((model) => model.key === node.modelKey) && <option value={node.modelKey}>当前模型（不可用）</option>}
      {chatModels.map((model) => <option value={model.key} key={model.key}>{model.label}</option>)}
    </select></label>
    <label className="video-dialogue-toggle"><input checked={node.videoExtractDialogue ?? false} disabled={busy} onChange={(event) => onUpdate({ videoExtractDialogue: event.target.checked })} type="checkbox"/>摘录台词</label>
    {node.videoExtractDialogue && <label>台词提取模型<select aria-label="台词提取模型" disabled={busy} onChange={(event) => onUpdate({ videoDialogueModelKey: event.target.value || undefined })} value={node.videoDialogueModelKey ?? ''}>
      <option value="">跟随视觉对话模型 · {chatModels.find((model) => model.key === selectedKey)?.label ?? '未配置'}</option>
      {node.videoDialogueModelKey && !chatModels.some((model) => model.key === node.videoDialogueModelKey) && <option value={node.videoDialogueModelKey}>当前台词模型（不可用）</option>}
      {chatModels.map((model) => <option value={model.key} key={model.key}>{model.label}</option>)}
    </select></label>}
    {node.generationError && <p className="video-reference-error" role="alert">{node.generationError}</p>}
    {node.videoAnalysisPrompt && <details><summary>上次反推结果</summary><textarea className="video-reference-result" aria-label="上次反推提示词" readOnly value={node.videoAnalysisPrompt}/></details>}
    {node.videoDialogueError && <p className="video-reference-error" role="alert">台词：{node.videoDialogueError}</p>}
    {node.videoAnalysisDialogue !== undefined && <details><summary>上次台词摘录</summary><textarea className="video-reference-result" aria-label="上次台词摘录" readOnly value={node.videoAnalysisDialogue}/></details>}
    </div>
    <div className="video-reference-actions">
      <button className="icon-button" aria-label="更换视频" title="更换视频" disabled={busy} onClick={onImport} type="button"><Upload size={16}/></button>
      <button className="generate-button" title={node.videoExtractDialogue ? '分别将采样帧发送给视觉模型、音轨发送给台词模型，按两次请求计费；台词模型须支持音频输入' : '将采样帧发送至所选对话模型'} disabled={!node.videoFileName || !available || busy} onClick={() => void analyze()} type="button">
        {busy ? <LoaderCircle className="is-spinning" size={15}/> : <ScanEye size={15}/>}
        {stage === 'sampling' ? '读取视频中…' : stage === 'analyzing' ? '反推中…' : node.videoAnalysisPrompt ? '重新反推提示词' : '反推提示词'}
      </button>
    </div>
  </div>
}
