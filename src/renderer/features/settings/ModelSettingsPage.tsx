import {
  AudioLines,
  Bot,
  Check,
  Database,
  Eye,
  EyeOff,
  ExternalLink,
  Image as ImageIcon,
  KeyRound,
  LoaderCircle,
  MessageSquareText,
  Pencil,
  Plug,
  Plus,
  RefreshCw,
  Route,
  Save,
  Trash2,
  Video,
} from 'lucide-react'
import { useEffect, useMemo, useState } from 'react'
import type {
  AddProviderModelRequest,
  AppSettings,
  CreateProviderRequest,
  ProviderConfig,
  ProviderConnectionTestResult,
  OpenArkConsoleRequest,
  UpdateProviderModelRequest,
  UpdateProviderRequest,
} from '../../../shared/contracts/desktop'
import type {
  ConfiguredProviderModel,
  ModelKind,
  ModelRoutes,
  ProviderAdapterId,
} from '../../../shared/domain/models'
import { ARK_MODEL_PRESETS, ARK_OFFICIAL_BASE_URL } from '../../../shared/domain/ark-models'
import { createProviderModelKey } from '../../../shared/domain/models'

type SettingsSection = 'defaults' | 'providers' | 'catalog'
type ArkModelKind = Exclude<ModelKind, 'audio'>

type ModelSettingsPageProps = Readonly<{
  settings: Pick<AppSettings, 'models' | 'modelRoutes' | 'providers'>
  onAddModel: (request: AddProviderModelRequest) => Promise<boolean>
  onClearProviderApiKey: (id: string) => Promise<boolean>
  onCreateProvider: (request: CreateProviderRequest) => Promise<string | null>
  onOpenArkConsole: (page: OpenArkConsoleRequest['page']) => void
  onDiscoverProviderModels: (id: string) => Promise<boolean>
  onModelRoutesChange: (routes: ModelRoutes) => void
  onRemoveModel: (key: string) => Promise<boolean>
  onRemoveProvider: (id: string) => Promise<boolean>
  onSetModelEnabled: (key: string, enabled: boolean) => Promise<boolean>
  onSetProviderEnabled: (id: string, enabled: boolean) => Promise<boolean>
  onTestProvider: (id: string, modelKey?: string) => Promise<ProviderConnectionTestResult | null>
  onUpdateModel: (request: UpdateProviderModelRequest) => Promise<boolean>
  onUpdateProvider: (request: UpdateProviderRequest) => Promise<boolean>
}>

const modelKinds: ReadonlyArray<ModelKind> = ['chat', 'image', 'video', 'audio']
const routeSlotLabels = ['主选模型', '第二选择', '第三选择'] as const
const adapterLabels: Readonly<Record<ProviderAdapterId, string>> = {
  volcengine: '火山方舟官方',
  openai: 'OpenAI 官方',
  minimax: 'MiniMax 官方',
  apimart: 'API Mart',
  'openai-sub2api': '自定义 OpenAI 兼容服务',
}
const kindMeta: Readonly<Record<ModelKind, { label: string; icon: typeof Bot }>> = {
  chat: { label: '对话', icon: MessageSquareText },
  image: { label: '图片', icon: ImageIcon },
  video: { label: '视频', icon: Video },
  audio: { label: '音频', icon: AudioLines },
}

export function ModelSettingsPage({
  settings,
  onAddModel,
  onClearProviderApiKey,
  onCreateProvider,
  onOpenArkConsole,
  onDiscoverProviderModels,
  onModelRoutesChange,
  onRemoveModel,
  onRemoveProvider,
  onSetModelEnabled,
  onSetProviderEnabled,
  onTestProvider,
  onUpdateModel,
  onUpdateProvider,
}: ModelSettingsPageProps) {
  const [section, setSection] = useState<SettingsSection>('defaults')
  const [activeProviderId, setActiveProviderId] = useState(settings.providers[0]?.id ?? '')
  const [creatingProvider, setCreatingProvider] = useState(false)

  useEffect(() => {
    if (!creatingProvider && !settings.providers.some((provider) => provider.id === activeProviderId)) {
      setActiveProviderId(settings.providers[0]?.id ?? '')
    }
  }, [activeProviderId, creatingProvider, settings.providers])

  const activeProvider = settings.providers.find((provider) => provider.id === activeProviderId)

  return (
    <div className="settings-layout model-settings-layout">
      <aside className="settings-sidebar model-settings-sidebar">
        <div className="settings-sidebar-heading"><h1>模型设置</h1><p>默认路由、API 服务与模型目录</p></div>
        <nav className="model-settings-nav" aria-label="模型设置分类">
          <button className={section === 'defaults' ? 'is-active' : ''} onClick={() => setSection('defaults')} type="button"><Route size={16}/><span><strong>默认模型</strong><small>主选与安全回退</small></span></button>
          <button className={section === 'providers' ? 'is-active' : ''} onClick={() => setSection('providers')} type="button"><Plug size={16}/><span><strong>API 服务</strong><small>地址、凭证与连接</small></span></button>
          <button className={section === 'catalog' ? 'is-active' : ''} onClick={() => setSection('catalog')} type="button"><Database size={16}/><span><strong>模型目录</strong><small>发现、添加与分类</small></span></button>
        </nav>
        <div className="settings-help"><KeyRound size={17}/><div><strong>密钥保存在本机</strong><p>API Key 通过系统安全存储加密；界面和 IPC 都不会回传明文。</p></div></div>
      </aside>

      <main className="settings-content model-settings-content">
        {section === 'defaults' && <DefaultRoutesView models={settings.models} onChange={onModelRoutesChange} providers={settings.providers} routes={settings.modelRoutes}/>}
        {section === 'providers' && (
          <ProviderSettingsView
            key={creatingProvider ? 'new-provider' : activeProvider?.id ?? 'no-provider'}
            activeProvider={creatingProvider ? undefined : activeProvider}
            activeProviderId={activeProviderId}
            creating={creatingProvider}
            onClearApiKey={onClearProviderApiKey}
            onCreate={onCreateProvider}
            onAddModel={onAddModel}
            onUpdateModel={onUpdateModel}
            onOpenArkConsole={onOpenArkConsole}
            models={settings.models}
            onUseModel={(kind, key) => onModelRoutesChange({
              ...settings.modelRoutes,
              [kind]: { modelKeys: [key, ...(settings.modelRoutes[kind]?.modelKeys ?? []).filter((value) => value !== key)].slice(0, 3) },
            })}
            onDiscover={onDiscoverProviderModels}
            onRemove={onRemoveProvider}
            onSelect={(id) => { setCreatingProvider(false); setActiveProviderId(id) }}
            onSetCreating={setCreatingProvider}
            onSetEnabled={onSetProviderEnabled}
            onTest={onTestProvider}
            onUpdate={onUpdateProvider}
            providers={settings.providers}
          />
        )}
        {section === 'catalog' && <ModelCatalogView models={settings.models} onAdd={onAddModel} onRemove={onRemoveModel} onSetEnabled={onSetModelEnabled} onUpdate={onUpdateModel} providers={settings.providers}/>}
      </main>
    </div>
  )
}

function DefaultRoutesView({ models, onChange, providers, routes }: Readonly<{
  models: ReadonlyArray<ConfiguredProviderModel>
  onChange: (routes: ModelRoutes) => void
  providers: ReadonlyArray<ProviderConfig>
  routes: ModelRoutes
}>) {
  const providerById = useMemo(() => new Map(providers.map((provider) => [provider.id, provider])), [providers])

  function setRouteSlot(kind: ModelKind, index: number, modelKey: string): void {
    const current = [...(routes[kind]?.modelKeys ?? [])]
    if (modelKey) current[index] = modelKey
    else current.splice(index, 1)
    const modelKeys = [...new Set(current.filter(Boolean))].slice(0, 3)
    const next: Partial<Record<ModelKind, { modelKeys: ReadonlyArray<string> }>> = { ...routes }
    if (modelKeys.length) next[kind] = { modelKeys }
    else delete next[kind]
    onChange(next)
  }

  return (
    <div className="model-settings-view">
      <header className="model-settings-header"><div><h2>默认模型</h2><p>节点选择“跟随默认”时按顺序调用；网络、超时、限流或服务端错误才会尝试下一项。</p></div></header>
      <div className="default-route-grid">
        {modelKinds.map((kind) => {
          const meta = kindMeta[kind]
          const Icon = meta.icon
          const options = models.filter((model) => model.kind === kind)
          const selected = routes[kind]?.modelKeys ?? []
          return <section className="default-route-section" key={kind}>
            <div className="default-route-title"><span><Icon size={17}/></span><div><h3>{meta.label}模型</h3><p>{selected.length ? `已配置 ${selected.length} 级路由` : '尚未设置默认模型'}</p></div></div>
            <div className="default-route-slots">
              {routeSlotLabels.map((label, index) => <label key={label}>
                <span>{label}</span>
                <select disabled={options.length === 0 || (index > 0 && !selected[index - 1])} onChange={(event) => setRouteSlot(kind, index, event.target.value)} value={selected[index] ?? ''}>
                  <option value="">未设置</option>
                  {options.map((model) => {
                    const provider = providerById.get(model.providerId)
                    const isUsable = model.enabled && model.available && provider?.enabled === true
                    const isUsedElsewhere = selected.some((key, slot) => key === model.key && slot !== index)
                    return <option disabled={!isUsable || isUsedElsewhere} key={model.key} value={model.key}>{model.displayName} · {provider?.name ?? model.providerId}{isUsable ? '' : '（不可用）'}</option>
                  })}
                </select>
              </label>)}
            </div>
          </section>
        })}
      </div>
    </div>
  )
}

function ProviderSettingsView({ activeProvider, activeProviderId, creating, models, onAddModel, onUpdateModel, onOpenArkConsole, onUseModel, onClearApiKey, onCreate, onDiscover, onRemove, onSelect, onSetCreating, onSetEnabled, onTest, onUpdate, providers }: Readonly<{
  activeProvider?: ProviderConfig
  activeProviderId: string
  creating: boolean
  onClearApiKey: (id: string) => Promise<boolean>
  onCreate: (request: CreateProviderRequest) => Promise<string | null>
  models: ReadonlyArray<ConfiguredProviderModel>
  onAddModel: (request: AddProviderModelRequest) => Promise<boolean>
  onUpdateModel: (request: UpdateProviderModelRequest) => Promise<boolean>
  onOpenArkConsole: (page: OpenArkConsoleRequest['page']) => void
  onUseModel: (kind: ArkModelKind, key: string) => void
  onDiscover: (id: string) => Promise<boolean>
  onRemove: (id: string) => Promise<boolean>
  onSelect: (id: string) => void
  onSetCreating: (value: boolean) => void
  onSetEnabled: (id: string, enabled: boolean) => Promise<boolean>
  onTest: (id: string, modelKey?: string) => Promise<ProviderConnectionTestResult | null>
  onUpdate: (request: UpdateProviderRequest) => Promise<boolean>
  providers: ReadonlyArray<ProviderConfig>
}>) {
  const existingArkModel = activeProvider?.adapterId === 'volcengine'
    ? models.find((model) => model.providerId === activeProvider.id && model.kind !== 'audio' && model.enabled && model.available)
    : undefined
  const initialKind = existingArkModel?.kind === 'image' || existingArkModel?.kind === 'video' ? existingArkModel.kind : 'chat'
  const existingArkPreset = ARK_MODEL_PRESETS.find((model) => model.kind === initialKind && model.remoteModelId === existingArkModel?.remoteModelId)
  const [name, setName] = useState('')
  const [adapterId, setAdapterId] = useState<ProviderAdapterId>('volcengine')
  const [baseUrl, setBaseUrl] = useState('')
  const [apiKey, setApiKey] = useState('')
  const [showKey, setShowKey] = useState(false)
  const [busy, setBusy] = useState<string | null>(null)
  const [testResult, setTestResult] = useState<ProviderConnectionTestResult | null>(null)
  const [arkKind, setArkKind] = useState<ArkModelKind>(initialKind)
  const [arkModelId, setArkModelId] = useState<string>(existingArkPreset?.remoteModelId ?? (existingArkModel ? 'custom' : ARK_MODEL_PRESETS[0].remoteModelId))
  const [customArkId, setCustomArkId] = useState(existingArkModel && !existingArkPreset ? existingArkModel.remoteModelId : '')
  const [customArkName, setCustomArkName] = useState(existingArkModel && !existingArkPreset ? existingArkModel.displayName : '')
  const [customArkBasis, setCustomArkBasis] = useState(existingArkModel?.capabilityModelId ?? '')

  useEffect(() => {
    setName(activeProvider?.name ?? '火山方舟')
    setAdapterId(activeProvider?.adapterId ?? 'volcengine')
    setBaseUrl(activeProvider?.baseUrl ?? ARK_OFFICIAL_BASE_URL)
    setApiKey('')
    setShowKey(false)
    setTestResult(null)
  }, [activeProvider?.id, activeProvider?.name, activeProvider?.adapterId, activeProvider?.baseUrl, activeProvider?.hasApiKey, creating])

  const normalizedBaseUrl = baseUrl.trim().replace(/\/+$/, '')
  const baseUrlError = getBaseUrlError(normalizedBaseUrl, adapterId)
  const isDirty = creating || Boolean(activeProvider && (name.trim() !== activeProvider.name || adapterId !== activeProvider.adapterId || normalizedBaseUrl !== activeProvider.baseUrl || apiKey.trim()))
  const arkPresets = ARK_MODEL_PRESETS.filter((model) => model.kind === arkKind)
  const arkPreset = arkPresets.find((model) => model.remoteModelId === arkModelId)
  const selectedArkId = arkModelId === 'custom' ? customArkId.trim() : arkPreset?.remoteModelId ?? ''
  const selectedArkName = arkPreset?.displayName ?? customArkName.trim()
  const addedArkModel = activeProvider && models.find((model) => model.key === createProviderModelKey(activeProvider.id, selectedArkId))
  const capabilityChanged = arkModelId === 'custom' && addedArkModel && (addedArkModel.capabilityModelId ?? '') !== customArkBasis
  const testArkModel = addedArkModel?.kind === 'chat' && addedArkModel.enabled && addedArkModel.available ? addedArkModel : undefined

  function selectArkKind(kind: ArkModelKind): void {
    const existing = models.find((model) => model.providerId === activeProvider?.id && model.kind === kind && model.enabled && model.available)
    const preset = ARK_MODEL_PRESETS.find((model) => model.kind === kind && model.remoteModelId === existing?.remoteModelId)
    setArkKind(kind)
    setArkModelId(existing ? preset?.remoteModelId ?? 'custom' : ARK_MODEL_PRESETS.find((model) => model.kind === kind)?.remoteModelId ?? '')
    setCustomArkId(existing && !preset ? existing.remoteModelId : '')
    setCustomArkName(existing && !preset ? existing.displayName : '')
    setCustomArkBasis(existing?.capabilityModelId ?? '')
    setTestResult(null)
  }

  async function addArkModel(): Promise<void> {
    if (!activeProvider || !selectedArkId || !selectedArkName || isDirty || (arkModelId === 'custom' && arkKind !== 'chat' && !customArkBasis)) return
    setBusy('add-model')
    try {
      await onAddModel({ providerId: activeProvider.id, remoteModelId: selectedArkId, displayName: selectedArkName, kind: arkKind, ...(arkModelId === 'custom' && customArkBasis ? { capabilityModelId: customArkBasis } : {}) })
    } finally { setBusy(null) }
  }

  async function updateArkCapability(): Promise<void> {
    if (!addedArkModel || !capabilityChanged || isDirty) return
    setBusy('update-capability')
    try {
      await onUpdateModel({ key: addedArkModel.key, displayName: addedArkModel.displayName, kind: addedArkModel.kind, capabilityModelId: customArkBasis || null })
    } finally { setBusy(null) }
  }

  async function save(): Promise<void> {
    if (!name.trim() || baseUrlError) return
    setBusy('save')
    const request = { name: name.trim(), adapterId, baseUrl: normalizedBaseUrl, ...(apiKey.trim() ? { apiKey: apiKey.trim() } : {}) }
    try {
      let saved = false
      if (creating) {
        const id = await onCreate(request)
        saved = Boolean(id)
        if (id) onSelect(id)
      } else if (activeProvider) saved = await onUpdate({ id: activeProvider.id, ...request })
      if (saved) { setApiKey(''); setShowKey(false); setTestResult(null); onSetCreating(false) }
    } finally { setBusy(null) }
  }

  async function runProviderAction(action: 'test' | 'discover'): Promise<void> {
    if (!activeProvider) return
    setBusy(action)
    try {
      if (action === 'test') setTestResult(await onTest(activeProvider.id, adapterId === 'volcengine' ? testArkModel?.key : undefined))
      else await onDiscover(activeProvider.id)
    } finally { setBusy(null) }
  }

  return (
    <div className="model-settings-view">
      <header className="model-settings-header"><div><h2>API 服务</h2><p>官方模型服务与自定义服务</p></div><button className="primary-button compact" onClick={() => onSetCreating(true)} type="button"><Plus size={15}/>新增服务</button></header>
      <div className="provider-workspace">
        <div className="provider-directory">
          {providers.map((provider) => <button className={provider.id === activeProviderId && !creating ? 'is-active' : ''} key={provider.id} onClick={() => onSelect(provider.id)} type="button"><span className="provider-mark">{provider.name.slice(0, 1).toUpperCase()}</span><span><strong>{provider.name}</strong><small>{adapterLabels[provider.adapterId]} · {provider.modelCount} 个模型</small></span><i className={provider.connectionStatus === 'connected' ? 'is-connected' : provider.connectionStatus === 'failed' ? 'is-failed' : ''}/></button>)}
          {providers.length === 0 && <div className="model-empty"><Plug size={22}/><strong>还没有 API 服务</strong></div>}
        </div>
        <section className="provider-editor">
          <div className="panel-title"><div><h3>{creating ? '新增 API 服务' : activeProvider?.name ?? '选择 API 服务'}</h3><p>{creating ? '服务与凭证' : activeProvider ? `${adapterLabels[activeProvider.adapterId]} · ${activeProvider.enabled ? '已启用' : '已停用'}` : '尚未选择服务'}</p></div>{activeProvider && <button aria-checked={activeProvider.enabled} className={activeProvider.enabled ? 'provider-toggle standalone is-enabled' : 'provider-toggle standalone'} disabled={Boolean(busy)} onClick={() => void onSetEnabled(activeProvider.id, !activeProvider.enabled)} role="switch" type="button"><span/></button>}</div>
          {(creating || activeProvider) && <>
            <div className="provider-form-grid">
              <label><span>服务名称</span><input disabled={Boolean(busy)} maxLength={100} onChange={(event) => setName(event.target.value)} placeholder="例如：火山方舟" value={name}/></label>
              <label><span>模型服务</span><select disabled={Boolean(busy)} onChange={(event) => {
                const next = event.target.value as ProviderAdapterId
                const presetName = adapterId === 'volcengine' ? '火山方舟' : adapterLabels[adapterId]
                if (!name.trim() || name === presetName) setName(next === 'volcengine' ? '火山方舟' : adapterLabels[next])
                setAdapterId(next)
                setBaseUrl(defaultBaseUrlForAdapter(next) ?? '')
              }} value={adapterId}>{Object.entries(adapterLabels).map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select></label>
              {adapterId === 'volcengine' ? <details className="span-two ark-advanced"><summary>高级设置</summary><label><span>接口地址</span><input aria-invalid={Boolean(baseUrlError)} disabled={Boolean(busy)} onChange={(event) => setBaseUrl(event.target.value)} value={baseUrl}/></label>{baseUrlError && <small className="field-error">{baseUrlError}</small>}</details>
                : <label className="span-two"><span>Base URL</span><input aria-invalid={Boolean(baseUrlError)} disabled={Boolean(busy) || adapterId === 'openai'} onChange={(event) => setBaseUrl(event.target.value)} placeholder="https://api.example.com/v1" value={baseUrl}/>{baseUrlError && <small className="field-error">{baseUrlError}</small>}</label>}
              <label className="span-two"><span>{adapterId === 'volcengine' ? '火山方舟 API Key' : 'API Key'}</span><div className="password-field"><input autoComplete="off" disabled={Boolean(busy)} onChange={(event) => setApiKey(event.target.value)} placeholder={activeProvider?.hasApiKey ? '已安全保存，输入新密钥可覆盖' : adapterId === 'volcengine' ? '填写火山方舟控制台的 API Key' : 'sk-...'} type={showKey ? 'text' : 'password'} value={apiKey}/><button aria-label={showKey ? '隐藏 API Key' : '显示 API Key'} onClick={() => setShowKey(!showKey)} type="button">{showKey ? <EyeOff size={16}/> : <Eye size={16}/>}</button></div></label>
            </div>
            {adapterId === 'volcengine' && <div className="ark-console-actions"><button className="secondary-button compact" onClick={() => onOpenArkConsole('api-key')} type="button"><KeyRound size={14}/>获取 API Key<ExternalLink size={12}/></button><button className="secondary-button compact" onClick={() => onOpenArkConsole('models')} type="button"><ExternalLink size={14}/>开通模型</button></div>}
            {adapterId === 'volcengine' && activeProvider && <div className="ark-model-picker">
              <div aria-label="火山方舟模型类型" className="ark-model-tabs" role="tablist">{(['chat', 'image', 'video'] as const).map((kind) => { const Icon = kindMeta[kind].icon; return <button aria-selected={arkKind === kind} disabled={Boolean(busy) || isDirty} key={kind} onClick={() => selectArkKind(kind)} role="tab" type="button"><Icon size={14}/>{kind === 'chat' ? '对话 Seed' : kind === 'image' ? '图片 Seedream' : '视频 Seedance'}</button> })}</div>
              <label><span>火山方舟{kindMeta[arkKind].label}模型</span><select aria-label="火山方舟模型" disabled={Boolean(busy) || isDirty} onChange={(event) => { setArkModelId(event.target.value); setTestResult(null) }} value={arkModelId}><optgroup label="当前型号">{arkPresets.filter((model) => !model.badge).map((model) => <option value={model.remoteModelId} key={model.remoteModelId}>{model.displayName}</option>)}</optgroup><optgroup label="历史型号">{arkPresets.filter((model) => model.badge).map((model) => <option value={model.remoteModelId} key={model.remoteModelId}>{model.displayName} · {model.badge}</option>)}</optgroup><option value="custom">自定义模型 / 接入点 ID</option></select></label>
              {arkPreset?.badge && <div className="ark-model-lifecycle" role="status">{arkPreset.badge}{arkPreset.replacementModelId && ` · 建议型号：${arkPreset.replacementModelId}`}</div>}
              {arkModelId === 'custom' && <><input aria-label="火山方舟模型 ID" disabled={Boolean(busy) || isDirty} maxLength={200} onChange={(event) => { setCustomArkId(event.target.value); setTestResult(null) }} placeholder="doubao-… 或 ep-…" value={customArkId}/><input aria-label="火山方舟模型名称" disabled={Boolean(busy) || isDirty} maxLength={200} onChange={(event) => setCustomArkName(event.target.value)} placeholder="模型名称" value={customArkName}/></>}
              {arkModelId === 'custom' && <label><span>接口兼容型号</span><select aria-label="接口兼容型号" disabled={Boolean(busy) || isDirty} onChange={(event) => setCustomArkBasis(event.target.value)} value={customArkBasis}><option value="">未指定</option>{arkPresets.map((model) => <option key={model.remoteModelId} value={model.remoteModelId}>{model.displayName}{model.badge ? ` · ${model.badge}` : ''}</option>)}</select></label>}
              <div className="ark-model-actions"><button className="secondary-button compact" disabled={Boolean(busy) || isDirty || !selectedArkId || !selectedArkName || Boolean(addedArkModel) || (arkModelId === 'custom' && arkKind !== 'chat' && !customArkBasis)} onClick={() => void addArkModel()} type="button"><Plus size={14}/>{addedArkModel ? '已添加' : '添加模型'}</button>{capabilityChanged && <button className="secondary-button compact" disabled={Boolean(busy) || isDirty} onClick={() => void updateArkCapability()} type="button"><Save size={14}/>更新兼容型号</button>}<button className="secondary-button compact" disabled={Boolean(busy) || isDirty || !activeProvider.enabled || !addedArkModel?.enabled || !addedArkModel.available || addedArkModel.kind !== arkKind} onClick={() => { if (addedArkModel) onUseModel(arkKind, addedArkModel.key) }} type="button"><Route size={14}/>设为默认{kindMeta[arkKind].label}模型</button></div>
            </div>}
            {testResult && <div className={`connection-result ${testResult.connected ? 'is-success' : 'is-error'}`} role="status"><span>{testResult.connected ? testResult.message : testResult.error.message}</span>{testResult.latencyMs !== undefined && <small>{testResult.latencyMs} ms</small>}</div>}
            <div className="provider-config-actions">
              {activeProvider && <button className="text-danger-button" disabled={Boolean(busy)} onClick={async () => { if (!window.confirm(`确定删除“${activeProvider.name}”及其全部模型吗？`)) return; setBusy('remove'); await onRemove(activeProvider.id); setBusy(null) }} type="button"><Trash2 size={14}/>删除服务</button>}
              {activeProvider?.hasApiKey && <button className="secondary-button compact" disabled={Boolean(busy)} onClick={() => void onClearApiKey(activeProvider.id)} type="button"><KeyRound size={14}/>清除密钥</button>}
              {activeProvider && (adapterId !== 'volcengine' || arkKind === 'chat') && <button className="secondary-button compact" title={adapterId === 'volcengine' ? `向 ${testArkModel?.displayName ?? 'Seed 模型'} 发送简短消息，可能产生少量费用` : '测试连接'} disabled={Boolean(busy) || isDirty || !activeProvider.hasApiKey || (adapterId === 'volcengine' && !testArkModel)} onClick={() => void runProviderAction('test')} type="button">{busy === 'test' ? <LoaderCircle className="spin" size={14}/> : <Plug size={14}/>} {adapterId === 'volcengine' ? '测试对话' : '测试连接'}</button>}
              {activeProvider && adapterId !== 'volcengine' && <button className="secondary-button compact" disabled={Boolean(busy) || isDirty || !activeProvider.hasApiKey} onClick={() => void runProviderAction('discover')} type="button">{busy === 'discover' ? <LoaderCircle className="spin" size={14}/> : <RefreshCw size={14}/>}获取模型</button>}
              <button className="primary-button compact" disabled={Boolean(busy) || !name.trim() || Boolean(baseUrlError) || !isDirty} onClick={() => void save()} type="button"><Save size={15}/>{busy === 'save' ? '保存中...' : '保存'}</button>
            </div>
          </>}
        </section>
      </div>
    </div>
  )
}

function ModelCatalogView({ models, onAdd, onRemove, onSetEnabled, onUpdate, providers }: Readonly<{
  models: ReadonlyArray<ConfiguredProviderModel>
  onAdd: (request: AddProviderModelRequest) => Promise<boolean>
  onRemove: (key: string) => Promise<boolean>
  onSetEnabled: (key: string, enabled: boolean) => Promise<boolean>
  onUpdate: (request: UpdateProviderModelRequest) => Promise<boolean>
  providers: ReadonlyArray<ProviderConfig>
}>) {
  const [kind, setKind] = useState<ModelKind>('chat')
  const [providerId, setProviderId] = useState('all')
  const [editingKey, setEditingKey] = useState<string | null>(null)
  const [adding, setAdding] = useState(false)
  const [remoteModelId, setRemoteModelId] = useState('')
  const [displayName, setDisplayName] = useState('')
  const [editKind, setEditKind] = useState<ModelKind>('chat')
  const [busyKey, setBusyKey] = useState<string | null>(null)
  const visibleModels = models.filter((model) => model.kind === kind && (providerId === 'all' || model.providerId === providerId))
  const editingModel = models.find((model) => model.key === editingKey)

  useEffect(() => {
    if (!editingModel) return
    setDisplayName(editingModel.displayName)
    setEditKind(editingModel.kind)
  }, [editingModel])

  async function saveManualModel(): Promise<void> {
    const targetProviderId = providerId === 'all' ? providers[0]?.id : providerId
    if (!targetProviderId || !remoteModelId.trim() || !displayName.trim()) return
    setBusyKey('add')
    const saved = await onAdd({ providerId: targetProviderId, remoteModelId: remoteModelId.trim(), displayName: displayName.trim(), kind: editKind })
    setBusyKey(null)
    if (saved) { setAdding(false); setRemoteModelId(''); setDisplayName('') }
  }

  return (
    <div className="model-settings-view">
      <header className="model-settings-header"><div><h2>模型目录</h2><p>API 服务成功获取模型后才会写入目录；也可以补充服务端未返回的模型 ID。</p></div><button className="primary-button compact" disabled={providers.length === 0} onClick={() => { setAdding(true); setEditingKey(null); setEditKind(kind); setDisplayName('') }} type="button"><Plus size={15}/>添加模型</button></header>
      <div className="model-catalog-toolbar">
        <div className="model-type-tabs">{modelKinds.map((entry) => { const Icon = kindMeta[entry].icon; return <button className={entry === kind ? 'is-active' : ''} key={entry} onClick={() => setKind(entry)} type="button"><Icon size={15}/>{kindMeta[entry].label}</button> })}</div>
        <select aria-label="筛选 API 服务" onChange={(event) => setProviderId(event.target.value)} value={providerId}><option value="all">全部 API 服务</option>{providers.map((provider) => <option key={provider.id} value={provider.id}>{provider.name}</option>)}</select>
      </div>
      {(adding || editingModel) && <section className="model-editor-strip">
        <div><strong>{adding ? '添加手动模型' : '修改模型'}</strong><small>{adding ? '模型 ID 会与 API 服务组成唯一键' : editingModel?.remoteModelId}</small></div>
        {adding && <select aria-label="API 服务" onChange={(event) => setProviderId(event.target.value)} value={providerId === 'all' ? providers[0]?.id ?? '' : providerId}>{providers.map((provider) => <option key={provider.id} value={provider.id}>{provider.name}</option>)}</select>}
        {adding && <input maxLength={200} onChange={(event) => setRemoteModelId(event.target.value)} placeholder="远端模型 ID" value={remoteModelId}/>}
        <input maxLength={200} onChange={(event) => setDisplayName(event.target.value)} placeholder="显示名称" value={displayName}/>
        <select aria-label="模型类型" onChange={(event) => setEditKind(event.target.value as ModelKind)} value={editKind}>{modelKinds.map((entry) => <option key={entry} value={entry}>{kindMeta[entry].label}</option>)}</select>
        <button className="secondary-button compact" onClick={() => { setAdding(false); setEditingKey(null) }} type="button">取消</button>
        <button className="primary-button compact" disabled={Boolean(busyKey) || !displayName.trim() || (adding && !remoteModelId.trim())} onClick={async () => { if (adding) return saveManualModel(); if (!editingModel) return; setBusyKey(editingModel.key); await onUpdate({ key: editingModel.key, displayName: displayName.trim(), kind: editKind }); setBusyKey(null); setEditingKey(null) }} type="button"><Save size={14}/>保存</button>
      </section>}
      <div className="model-catalog-list">
        {visibleModels.map((model) => {
          const provider = providers.find((item) => item.id === model.providerId)
          return <div className={`${model.enabled ? 'model-catalog-row is-enabled' : 'model-catalog-row'}${model.available ? '' : ' is-unavailable'}`} key={model.key}>
            <span className="model-icon"><Bot size={18}/></span>
            <span className="model-copy"><span><strong>{model.displayName}</strong>{model.badge && <em>{model.badge}</em>}{!model.available && <em>当前未发现</em>}</span><small>{model.remoteModelId}</small></span>
            <span className="model-source">{provider?.name ?? model.providerId}<small>{model.source === 'manual' ? '手动' : model.source === 'discovered' ? '已获取' : '内置映射'}</small></span>
            <button aria-label={`编辑 ${model.displayName}`} className="icon-button" onClick={() => { setAdding(false); setEditingKey(model.key) }} title="编辑模型" type="button"><Pencil size={14}/></button>
            <button aria-label={`删除 ${model.displayName}`} className="icon-button danger" disabled={busyKey === model.key} onClick={async () => { if (!window.confirm(`确定删除模型“${model.displayName}”吗？`)) return; setBusyKey(model.key); await onRemove(model.key); setBusyKey(null) }} title="删除模型" type="button"><Trash2 size={14}/></button>
            <button aria-checked={model.enabled} aria-label={`${model.enabled ? '停用' : '启用'} ${model.displayName}`} className={model.enabled ? 'provider-toggle standalone is-enabled' : 'provider-toggle standalone'} disabled={busyKey === model.key} onClick={async () => { setBusyKey(model.key); await onSetEnabled(model.key, !model.enabled); setBusyKey(null) }} role="switch" type="button"><span/>{model.enabled && <Check className="visually-hidden" size={1}/>}</button>
          </div>
        })}
        {visibleModels.length === 0 && <div className="model-empty"><Database size={22}/><strong>模型目录为空</strong></div>}
      </div>
    </div>
  )
}

function getBaseUrlError(value: string, adapterId: ProviderAdapterId): string | null {
  if (!value) return '请输入接口地址'
  try {
    const url = new URL(value)
    if (url.username || url.password || url.search || url.hash) return '地址不能包含账号、查询参数或片段'
    if (adapterId === 'openai' && value !== 'https://api.openai.com/v1') return 'OpenAI 官方地址不可修改'
    const isLoopback = url.protocol === 'http:' && ['localhost', '127.0.0.1', '[::1]'].includes(url.hostname)
    return url.protocol === 'https:' || (adapterId === 'openai-sub2api' && isLoopback)
      ? null
      : '仅支持 HTTPS；本机 OpenAI 中转可使用 HTTP'
  } catch {
    return '接口地址格式无效'
  }
}

function defaultBaseUrlForAdapter(adapterId: ProviderAdapterId): string | null {
  switch (adapterId) {
    case 'openai': return 'https://api.openai.com/v1'
    case 'apimart': return 'https://api.apimart.ai/v1'
    case 'volcengine': return ARK_OFFICIAL_BASE_URL
    case 'minimax': return 'https://api.minimaxi.com/v1'
    case 'openai-sub2api': return null
  }
}
