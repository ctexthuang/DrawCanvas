# DrawCanvas UI 契约（阶段 3：核心闭环）

维护人：摇光。状态：**实现对齐 v20**（契约已冻结；§9.5 U2–U8、§9.6 U9/U10、§9.11 R1–R4 五项边界、§9.19 M2 最小模型配置入口、§9.21 G10/G13 定点修复、输入宿主两处缺口、§9.27 M2 八项收口、§9.29 两项新增定点与 §9.22 原子群移 UI 已接）。

定位：本文件只冻结 **UI 侧**的调用面、状态映射、焦点/IME 行为与核心闭环验收步骤。数据格式、错误码、任务生命周期、原子写、`inputRevision` 投影以 `core-contracts.md` 为准（阶段 3 条款见其 §14）；本文件不复述、不修改核心契约，冲突时以核心契约为准并把差异报给开阳。

v4 对齐 `core-contracts.md` §14 第三轮修订（1870 行）：v3 的 `session`/`byteLength`/`kind`/`configRevision` 基础不变，本轮补凭据操作的 `expectedConfigRevision` 与 `durability`/`cleanupPending`、任务登记的 `executionStarted`/`durabilityWarning`/`repairRequired` 与 `repair_task_registration`、D10 消费字段（完整文件 `FILE_SHA256` → 有界解析 → `catalogVersion`/`payloadSha256`/`sourceCommit`/`sourceSha256`；尺寸只认 `imageSizing.supportedSizes`）。仍未定：`import_media` 与建节点边界、依赖审查、文件归属（§9）。

## 1. 层边界

| 允许 | 禁止 |
| --- | --- |
| 调用用例、渲染返回值状态、把用户操作转成用例参数 | 直接读写 `{nativeRoot}` 下任何文件（`projects/`、`tasks/`、`media/`、`settings/`） |
| 持有应用层给的不透明句柄（`DocumentRevision`、`TaskId`、`configRevision`） | 自己拼 `inputRevision`、做 JCS、算 hash，或另做一套输入哈希 |
| 展示 `code`/`detail`/`context`/图规则 `reason` 对应文案 | 解析错误 `message` 或 `generationError` 文本判断状态 |
| 读 D10 生成目录的查询结果 | 手抄能力表；目录不可用就禁用生成 |
| 用文件对话框选路径，把路径交给用例 | 直接读文件内容、直接写媒体、直接发 HTTP |
| 消费 core 的 `runMode`/`mockReady`/`realReady` | 凭 `hasApiKey` 自己推断 `RealReady` |

理由：`core-contracts.md` §4.8 要求读入契约全集、保存不得静默改回；§10.2 第 8 条与 §14.4.1 要求结果写回前由 core 校验身份；`stage3-review.md` §3 明确“权威匹配与丢弃由 core 完成，UI 只订阅已提交快照”。

## 2. UI 需要的用例调用面

命令名与形状按 `core-contracts.md` §14.3/§14.4（U1–U17）；签名冻结后在此标注条款号。UI 不额外封装同名第二套 API。

| 用例 | UI 输入 | 成功结果 | UI 用途 |
| --- | --- | --- | --- |
| `create_document` | `name?`、可选 `documentId` | `{documentId, revision:0, document, session, diagnostics:[]}`；**不落盘** | 新建：`session.needsSave=true` |
| `open_document` | `documentId` | `{documentId, revision:0, document, session, diagnostics[]}` | 重开；含 §4.4 恢复迁移 |
| `import_document` | `sourcePath` | `{documentId, sourceDocumentId, revision:0, document, session, diagnostics[], importedMedia[]}` | 导入画布：源只读、写新受管副本、ID 碰撞不覆盖 |
| `import_media` | `sourcePath` | `{fileName, kind, byteLength, sha256}` | 只拿媒体元数据，**不建节点** |
| `apply_graph_operation` | `documentId`、`expectedRevision`、操作 | `{revision, affectedNodeIds, document, session}` | 编辑：`add_node`/`update_node`/`move_node`/`resize_node`/`delete_nodes`/`connect`/`disconnect`/`set_viewport` |
| `validate_connection` | `documentId`、`from`、`to` | `{ok:true}` 或 `{ok:false, reason}` | 拖线即时提示；命令仍是权威 |
| `save_document` | `documentId`、`expectedRevision` | `SaveOutcome`（`kind`：`saved`/`savedWithUnknownDurability`/`savedStale`/`failed`，各带 `session`） | 显式/自动保存、修复保存 |
| `get_document_state` | `documentId` | `{session}` | 轻量关闭检查；**不**用它重新载入正文 |
| `get_document_snapshot` | `documentId` | `{document, session}`（只读活动内存会话，不读写文件） | 图冲突、任务提交/修复/取消后的正文刷新 |
| `close_document` | `documentId`、`expectedRevision`、`discardChanges` | `{documentId, closed:true}`；有 `needsSave`/`saveWarning` 且未显式 `discardChanges` → `STORAGE_CONFLICT` 且保留会话；先取消该文档活动任务并确认登记，未确认 → `IO_ERROR` 保留会话 | 关闭会话（不负责关闭窗口）；只有用户选“放弃”才传 `true` |
| `get_model_config` | 无 | `{configRevision, catalog, runMode, providers, models, routes, mockReady, realReady}` | 模型面板与生成入口；不含 `secretRef`/密钥 |
| `get_model_catalog` | 无 | `{catalog, adapters:[{adapterId,fixedBaseUrl}], models:[{adapterId,remoteModelId,kind,displayName,description,badge,imageSizing}]}`（M2 加法只读用例，§9.19/核心 §14.4.3） | 空配置时选择协议适配器与内置模型模板；模板只来自已校验 D10，不建用户配置、不联网 |
| `set_model_config` | `expectedConfigRevision` + 非敏感 `providers/models/routes` 全量快照 | `{configRevision, changed, durability, providers, models, routes}` | 最小模型配置（唯一写路由的命令） |
| `set_provider_credential` | `expectedConfigRevision`、`providerId`、`secret` | `{providerId, hasApiKey:true, credentialState:"configured", durability, cleanupPending}` | 保存 Key（新代次，不覆盖旧项） |
| `clear_provider_credential` | `expectedConfigRevision`、`providerId` | `{providerId, hasApiKey:false, credentialState:"missing", durability, cleanupPending}` | 清除 Key（幂等） |
| `get_provider_status` | 无 | `{providers:[{providerId, enabled, hasApiKey, credentialState, cleanupPending}]}` | 服务商可用性 |
| `submit_image_task` | `documentId`、`nodeId`、`batchIndex`（0–3）、`prompt`、`modelKey?`、`size`、`referenceImageFileNames?` | `{taskId, attempt, inputRevision, state}` | 提交 mock 图片任务；重试也走它 |
| `cancel_task` | `taskId` | `{taskId, state}` | 取消 |
| `get_task` / `list_node_tasks` / `list_document_tasks` | `taskId` 或 `documentId+nodeId` 或 `documentId` | 任务快照（含 `executionMode`、`executionStarted`、`durabilityWarning`、`repairRequired`） | 状态映射 |
| `repair_task_registration` | `taskId` | `{taskId, state, executionStarted, durabilityWarning, repaired}`；已确认/运行/终态幂等 `repaired:false` | 修复“登记未确认”的排队任务 |

约束：

1. 每个图操作都带 `expectedRevision`；不一致 → `STORAGE_CONFLICT` + `context.revision{expected,current}`。UI 用 `get_document_snapshot` 重新载入正文后提示“文档已变化”，不重放旧操作；`get_document_state` 只做轻量关闭检查。
2. 拖动/缩放期间只更新 UI 预览，**抬起时提交一次**；应用层仍可有临时交互状态。
3. **导入图片到节点固定两步**：`import_media` 返回 `{fileName, kind, byteLength, sha256}`，随后一次 `apply_graph_operation(add_node)` 建 `image` 节点；第二步失败不得显示节点成功（不是待定组合用例）。
4. 连线提示按 `validate_connection` 的 `reason` 枚举（`SELF`/`NODE_MISSING`/`TYPE_NOT_ALLOWED`/`IMAGE_NOT_READY`/`LAYER_SPLIT_HAS_SOURCE`/`DUPLICATE_EDGE`/`CYCLE`/`NODE_LIMIT`/`CONNECTION_LIMIT`/`NODE_ID_DUPLICATE`/`UNKNOWN_NODE_TYPE`）选文案，不解析 `message`。
5. **`models.select` 映射**：先 `get_model_config` → 改 `routes[modality]` → 以当前 `configRevision` 调 `set_model_config` 全量快照；不新增 `select_model`。`STORAGE_CONFLICT` + `context.config_revision` → 重新拉取后让用户重选，不盲重试。
6. **重试与修复**：不新增 `task.retry`；终态任务重新调 `submit_image_task`（新 `attempt`/新 `taskId`）。活动任务重复提交：身份全同 → 幂等返回原任务；任一身份不同 → `Err(STORAGE_CONFLICT)` + `context.kind='task_input_changed'`，UI 提示“输入已改变，请先取消当前任务”，给取消入口，不复用旧任务。`repairRequired=true` 的排队任务：UI 的“修复登记”调 `repair_task_registration`，“取消”调 `cancel_task`，不得把 `queued` 当运行中。
7. UI 只把用户语义（提示词、尺寸、参考图文件名）交给 core；快照与 `inputRevision` 由 core 在请求准备层生成，UI 不参与。
8. **提交/修复/取消后刷新权威状态**：每次 `submit_image_task`、`repair_task_registration`、`cancel_task`（含登记 `IO_ERROR`）之后，都重新 `list_document_tasks` + `get_document_snapshot`；submit 的精简返回不假装含全部 repair 字段，UI 不用提示词或错误文本重建任务/节点。
9. `set_model_config` 的“完整快照”是**完整可编辑请求投影**：先去掉 `hasApiKey`/`credentialState`/`available`/`source` 等派生字段再提交（保留未显示磁盘字段的 upsert 语义）。凭据写入后重新 `get_model_config` 取最新 `configRevision`，不沿用旧修订。

## 3. 状态映射

### 3.1 文档会话

`session` 投影：`{documentId, revision, lastConfirmedRevision, lastReplacedRevision, needsSave, saveWarning}`（§14.3.1）。UI 用它驱动脏标记与关闭判定，不自行由修订号差推断。

| UI 状态 | 进入条件 | 界面 | 允许操作 |
| --- | --- | --- | --- |
| `Empty` | 无活动会话 | 空态：新建 / 导入 | 新建、导入 |
| `Loading` | 打开/导入进行中 | “打开中…”；入口禁用 | 不重复提交 |
| `Ready` | 有会话 | 画布 + 工具栏 + 状态栏 | 编辑、保存、生成 |
| `OpenFailed` | 打开/导入失败 | 面板：`code` + 建议 | 重试；不覆盖原文件 |
| `RecoveryNotice` | `diagnostics` 非空 | 状态栏“已恢复 N 项”；`session.needsSave` 同时为真时显示未保存 | 继续编辑 |

新建为内存会话：`revision=0`、`lastConfirmedRevision=null`、`needsSave=true`、磁盘无文件；首次显式/自动保存才创建 `projects/<documentId>.drawcanvas`。**不声称新建时已落盘。**

导入：`documentId` 为新受管身份、`sourceDocumentId` 保留来源；源文件不改；`importedMedia[]` 与诊断（如 `MEDIA_MISSING`）按契约显示，不静默替换引用。

### 3.2 保存、`SaveWarning` 与关闭

按 `SaveOutcome.kind` 分支（不是 Rust 枚举形状），并同步 `session`。

| `kind` | UI 状态 | 文案要点 | `session` |
| --- | --- | --- | --- |
| `saved` + `durability:"synced"` | `Saved` | “已保存” | `needsSave=false`、`saveWarning=false` |
| `saved` + `durability:"bestEffort"` | 按告警 | “已保存，耐久性未确认”；关键文件不应出现，出现即报缺陷 | `needsSave=false`、`saveWarning=true` |
| `savedWithUnknownDurability` | **`SaveWarning`** | “已写入，耐久性未确认”+“修复保存”按钮；目标已是当前修订，禁止回滚或谎称未保存 | `needsSave=false`、`saveWarning=true` |
| `savedStale` | `Dirty` + **`SaveWarning`** | “已写入旧修订（保存时 ${savedRevision}、当前 ${currentRevision}），请再次保存”；保留 durability/error | `needsSave=true`、`saveWarning=true` |
| `failed` + `targetReplaced:false` | `Failed` | “保存失败 · 未保存”（`IO_ERROR`/`STORAGE_WRITE_FAILED`）+ 重试 | `needsSave=true`、`saveWarning=false` |
| `failed` + `targetReplaced:true` | `Failed` + **`SaveWarning`** | “已写入但确认失败，请再次保存”；不谎称未保存 | `needsSave=true`、`saveWarning=true` |
| `Err(STORAGE_CONFLICT)` + `context.revision` | 冲突 | “文档已变化，已重新载入”；不写文件、不盲重放 | 不变 |

保存 ticket 全进程唯一（标准库全局计数），分配耗尽时拒绝、不饱和复用；调度器持有活动保存身份，因此不实现 `Clone`（U-R6-a）。

`SaveWarning` 非阻塞但常驻；只有下一次**同一当前修订**的保存返回 `saved`+`synced`（修复保存：重写同一字节并 fsync 文件+目录）才清除。**已有告警的会话，后续 `BeforeReplace` 失败不得清掉先前告警**；“保存表里的 `false`”只适用于此前没有未确认替换的情况。关闭时保留告警内容。

保存调度（core 不拥有定时器，由 UI 负责）：

1. 防抖 **1200 ms**（可控时钟测试，不依赖真实 sleep）。
2. 持续编辑最大等待 **5000 ms**：距上次成功保存超过该值且有 `needsSave` 时强制保存一次。
3. 保存中再变更：本次返回后**必须再保存一次**；`savedStale` 保持 `needsSave=true`。
4. 关闭前 flush 一次。
5. 未保存标记只由当前修订的落盘结果清除；禁止“请求发出即清脏”。

**关闭判定**：`session.needsSave=false && session.saveWarning=false` 才可直接关闭。“保存并关闭”必须等当前修订返回 `saved`+`synced`，并用 `get_document_state` 复核 `revision` 期间未变；否则保留窗口给“保存并关闭 / 放弃 / 取消”，失败、旧修订、`savedWithUnknownDurability`、`savedStale`、`failed{targetReplaced:true}` 都不得静默关闭。

**关闭阶段（两段，不能只用一个布尔值）**：

1. `waiting`：保存/视口 flush 进行中断。窗口仍可编辑；**新草稿或输入法组合（含 preedit 更新）立即取消关闭意图并保留窗口**，旧保存回调不得复活它；画布新操作同样取消。
2. `finalizing`：`close_document` 已被适配器受理。进入前同步取消进行中的拖动、把文本 `TextInput` 置为 disabled，并冻结画布/图/导入/保存等全部可变命令（mouse-move 与图片导入入口同样有冻结门），保证受理后不再产生草稿或组合；`Closed` 必须携带匹配的 `requestId` 与会话代次才清会话/关窗。失败恢复原编辑器（重新启用输入、保留草稿与同一会话），不是只把布尔值撤回假称撤回已排队 Close；`Failed(关闭)` 只有匹配当前 `finalizingRequest` 才解冻，其他关闭失败只报错、不改状态也不丢 OS 关闭意图。显式“放弃并关闭”共用同一终结阶段：二次确认后可丢弃**普通未提交草稿**，但组合输入一律拒绝；草稿缓冲保留到匹配 `Closed`，失败时随编辑一起恢复。

只有 `waiting` 阶段可被用户动作取消；`finalizing` 只能由核心结果（`Closed` 或失败）结束。

**凭据与配置写入**：`set_model_config`、`set_provider_credential`、`clear_provider_credential` 都带 `expectedConfigRevision`，共用同一条配置写串行边界；`STORAGE_CONFLICT`+`context.config_revision` → 重新 `get_model_config` 后让用户再操作，不盲重试。凭据结果里的 `durability:"unknown"` 或 `cleanupPending=true` → 非阻塞告警“凭据已更新，旧凭据待清理/耐久性未确认”，不丢新引用，也不显示成完全成功；`BeforeReplace` 失败时旧配置不变，UI 保持原状态。阶段 3 只接合成 store：真实模式 store 不可用或适配器未实现时如实返回 `ENCRYPTION_UNAVAILABLE`/`PROVIDER_NOT_CONFIGURED`，UI 不得显示“已保存 Key”或退回明文。

### 3.3 任务（按 `documentId + nodeId + batchIndex` join）

| 任务层状态 | 节点可见 | 文案要点 | 可操作 |
| --- | --- | --- | --- |
| `queued` | 排队 | “排队中” | 取消 |
| `queued` + `repairRequired=true` | 登记未确认 | “登记未确认（未开始执行）”；**不显示为运行中** | 修复登记 / 取消 |
| `running` | 生成中 | “生成中 · Ns” | 取消 |
| `succeeded` | 成功 | 缩略图/可查看 | 重新生成（新 `attempt`） |
| `failed` | 失败 | `<code 对应文案>` + ≤1000 错误 | 重试（重调 `submit_image_task`） |
| `cancelled` | 已取消（join 任务表） | “已取消”；任务表缺失降级为失败 | 重试 |
| `interrupted` | 已中断 | “应用关闭后生成任务已中断，请重新生成” | 重试 |

- 快照里的 `executionMode`（`mock`/`real`）显示为“模拟/真实”标识，不把 mock 结果说成真实生成。
- `durabilityWarning=true`（任务表 `AfterReplace`）→ 节点/任务项显示“任务状态耐久性未确认”；`repairRequired=true`（`queued` + 告警 + `executionStarted=false`）时显示“登记未确认（未开始执行）”，给“修复登记”（`repair_task_registration`）与“取消”两个入口，**不当已确认成功、不显示为运行中**。修复成功后才开始执行；**修复再次 `AfterReplace` 时保持未确认覆盖状态、不启动**，查询仍可修复/取消；已确认/运行/终态修复返回 `repaired:false`，UI 不重复启动。重启后 `queued/running` 按 `interrupted` 处理，不凭落盘标志自动重发。
- 批次：`generationCount=4` 是 4 个 `batchIndex`，各自进度/结果；图片并发上限 4，超出显示排队。
- 迟到回写：UI 只订阅已提交快照；身份不匹配的结果什么都不做（不闪成功、不清进度）。R4 由 core 做。
- 阶段 3 成功顺序 媒体 → 节点，**不写历史**；历史区显示“未接入（阶段 4）”。

### 3.4 运行模式：只消费 core 的就绪状态

| UI 模式 | core 条件 | 界面 | 可提交任务 |
| --- | --- | --- | --- |
| `MockReady` | `runMode="mock"` + `mockReady=true` + `catalog.valid=true` | 状态栏/面板“模拟生成”；`hasApiKey=false` 照实显示 | 是（mock，不走网络） |
| `RealReady` | `runMode="real"` + `realReady=true` | 真实模式入口 | 阶段 3 `realReady` 恒 false，不应出现 |
| `CatalogInvalid` | `catalog.valid=false` | 生成禁用 + 目录错误（`PROVIDER_ERROR`+`MODEL_NOT_CONFIGURED`，不显示路径/原文） | 否 |
| `ModelNotConfigured` | 路由空 / 模型未启用 / 清单缺失 | 禁用 + `MODEL_NOT_CONFIGURED` + 去设置 | 否 |
| `CredentialIssue` | `credentialState="decrypt_failed"` | 禁用 + `KEY_DECRYPT_FAILED`：提示重新保存 | 否 |
| `EncryptionUnavailable` | `credentialState="unavailable"` | 保存 Key 禁用 + `ENCRYPTION_UNAVAILABLE` + 原因 | 否 |

红线：**不得凭 `hasApiKey` 判 `RealReady`**——`hasApiKey` 只表示 `secretRef` 存在，可解密与否看 `credentialState`，可否生成看 core 的 `mockReady`/`realReady`。`MockReady ≠ RealReady`；真实模式网络/鉴权失败**绝不回退 mock**。

尺寸：显式模型不支持该尺寸 → `INVALID_INPUT`+`UNSUPPORTED_IMAGE_SIZE`，UI 只提示并高亮控件；`uiNormalizations` 只能作为**提交前建议**，用户未确认前不得改动有效请求（例：显式 `720x1280` 被拒时，不能偷偷换成建议的 `2160x3840`）。

### 3.5 错误呈现

`AppError` = `{code, detail?, context?, message}`；`code`/`detail` 是稳定契约，`context` 可选。

1. 一律按 `code`（+`detail`）分支；缺 `detail` 退化成 `code` 文案，不允许空白提示。
2. 只有需要“当前修订/当前任务/上限”时读 `context.kind`：`revision`、`config_revision`、`task_input_changed`、`media_limit`；**未知 `kind` 必须忽略**，按 `code`/`detail` 降级。
3. 图规则用 `reason` 枚举，不用 `message`。
4. `CANCELLED`（用户取消文件对话框）静默；取消任务必须进入“已取消”。
5. 阶段 3 的 NETWORK/DNS 来自 mock 故障分类，文案写“模拟网络错误”，不宣传成真实协议验证。

### 3.6 编辑器适配器：命令 → 事件映射（已接）

`editor::core_backend::CoreBackend` 在 GPUI 后台执行器上持有**唯一** `CoreApp`，命令按提交顺序串行执行；UI 线程不直接调用 core，也不直接读写数据根。命令带上当前会话的 `documentId`/`revision`，结果作为带 `requestId` 的事件回到 UI。

| 命令 | core 调用 | 成功事件 / UI 处理 |
| --- | --- | --- |
| 新建 | `create_document`（`documentId:null`，core 分配） | `opened`：场景重投影、`session` 同步、`lastDocumentId` 记录 |
| 导入 | `import_document(sourcePath)` | `opened`：同新建；诊断留给下一批面板 |
| 打开/重开最近 | `open_document(documentId)` | `opened`：画布视口恢复到文档视口 |
| 移动 / 缩放 / 更新几何 / 连线 / 删除 | `apply_graph_operation`（`move_node`/`resize_node`/`update_node`/`connect`/`delete_nodes`） | `graphApplied.changed`：适配器比较调用前后 core `revision` 得出，`set_viewport`/`disconnect` 即使 `affectedNodeIds` 为空也计为变更；view 仅据 `changed` 置脏/`mark_edit` |
| 多选群移 | `apply_graph_operation(move_nodes)`：按下时冻结选中集合与各自原位，统一世界 delta 只改 x/y，一次提交；取消/进入 Finalizing/冲突/失败整组保旧位 | `graphApplied`：一次操作 revision 只 +1，`affectedNodeIds` 按 moves 顺序；全 no-op 不涨修订；不用循环 `move_node` |
| 编辑提示词/便签 | `apply_graph_operation(update_node{subtitle})` | 同图操作；失焦/⌘Enter 提交一次，IME 组合中不提交 |
| 视口 | `apply_graph_operation(set_viewport)`：pan 手势结束立即提交一次；滚轮/连续缩放按 300 ms 合并提交；连续手势超过 5000 ms 未确认年龄到点时直接提交一次携带当前视口的 `Save` 检查点 | `graphApplied`：仅真实变化加修订并 `mark_edit`；检查点 `saved` 确认后清除未确认年龄，随后仍走 1200/5000 ms 自动保存 |
| 保存 | 需要时先 `set_viewport`，再 `save_document(expectedRevision)` | `saved`：按四类结果分支（§3.2） |
| 读受管图片 | `read_image_media(fileName)` | `imageLoaded`：字节交给 GPUI `Image`，节点绘制；失败保留占位并显示 `code` |
| 导入图片到节点 | `import_media` → `apply_graph_operation(add_node)`（节点 id 留空，由 core 分配） | `graphApplied`；第二步失败只报失败，不显示节点成功 |
| 添加最小节点 | `apply_graph_operation(add_node)`（提示词/便签/生成器；节点 id 留空由 core 分配） | `graphApplied`：选中新节点；生成器在无真实模型配置时 `modelKey/imageSize` 保持未配置 |
| 断开连线 | `apply_graph_operation(disconnect)` | `graphApplied`：只删边、保留两端节点；优先于节点删除 |
| 关闭 | `close_document(documentId, expectedRevision, discardChanges)` | `closed`：清空场景与会话，保留 `lastDocumentId` 供重开 |
| 读取模型配置 | `get_model_config` | `modelConfigLoaded`：面板取权威 `configRevision/providers/models/routes/readiness` |
| 读取模型目录 | `get_model_catalog` | `modelCatalogLoaded`：协议适配器与模板选择；`catalog.valid=false` 时禁写配置 |
| 保存模型配置 | `set_model_config(expectedConfigRevision, providers, models, routes)` | `modelConfigSaved`：采用返回修订与列表后**重新 `get_model_config`** 取 readiness；冲突重读保草稿、不重放 |
| 失败 | 任一 `DesktopResult::Err` | `failed`：显示 `code` + `message`，不显示假成功 |

保存身份绑定：每次保存先 `begin_save(now)` 取 ticket，把适配器返回的 `requestId`、ticket 与**提交时的视口代次**一起记录；`saved` 结果先只读核对 `requestId`，**匹配才 take 槽位**——迟到或外请求的结果不动当前槽、不动调度器、不清计数，只提示“已忽略”。`savedWithUnknownDurability` → `note_save_unknown`；`savedStale` → `note_save_stale`（保留未保存年龄并立即跟进）；`failed` → `note_save_failed`（等显式重试或新编辑，不自动重试）。关闭只有在 flush 保存返回 `saved`+`synced` 且 `needsSave=false && saveWarning=false` 后才提交 `close_document`。

在途计数按命令登记（`requestId` + 会话代次 + 目标文档）：事件先按自身身份释放**它自己的**计数，再判断是否属于当前会话；旧会话响应不会递减新会话计数，未知/身份不符的事件什么都不改。陈旧命令的失败事件携带它被受理时的旧代次与目标文档，不改标成当前会话身份（`STALE_SESSION`）。

会话代次（`sessionEpoch`）随命令与事件传递：`create/import/open` 成功与 `close` 成功各 +1。worker 对代次过期的命令返回 `STALE_SESSION`（不执行），view 丢弃代次不符的事件；**同一 `documentId` 关闭后重开也拒绝旧代次**。`opened` 还必须匹配当前 `openingRequest`，不能只按文档 id 放过；`closed` 必须匹配已受理的关闭 `requestId`。

视口：pan 手势结束**立即**提交一次 `set_viewport`；滚轮/连续缩放按 300 ms 合并提交。真实变化进入 core 内存修订、`session.needsSave=true`，再由既定 1200/5000 ms 自动保存落盘；不允许只在手动保存或关闭时补写。持续滚轮/缩放可能始终没有 300 ms 静默窗口，因此另以“首个未确认视口编辑”的年龄做 5000 ms 上限：年龄到点且无在途命令/保存时，直接提交一次携带当前视口的 `Save` 检查点（worker 仅在差异时补 `set_viewport`）；该年龄不随每个 wheel 重置，检查点提交后重置基准、确认成功后清除，避免 flush 后再等满另一个 5 秒。保存失败后不自动重试；仅当发生**真正新的本地视口改变**（数值确实变化，不是 clamp 处 no-op、blink、旧 flush 响应或单纯计时）时重新武装失败门与时间线，并继续遵守首未确认编辑的 5000 ms 上限；旧 `set_viewport` 结果本身不得清除失败门。保存命令仍携带当前视口作为兜底，worker 仅在差异时补一次 `set_viewport`。读入的 `zoom 0.05–10` 不被 UI 范围改写。

视口代次：每次本地 pan/zoom 触碰递增一个代次；`set_viewport` 提交时绑定 `requestId` + 代次，只有“最新提交且此后无新触碰”的结果才更新基准快照；保存结果只在提交代次仍等于当前代次时更新 `persistedViewport` 并清除触碰标记（未触碰轴仍保留原 f64）。旧 `Saved`/`Unknown`/`GraphApplied` 不得清掉较新触碰，也不能把保存目标回退到更早的视口；`viewportDirty` 只表示“尚未提交”，不代表没有更新的在途修改。

关闭次序：`CloseGate{requested, inFlight, needsSave, saveWarning, viewportDirty, draftDirty, composing}` 全部满足才提交 `close_document`；受理后进入 §3.2 的 `finalizing` 阶段（冻结输入与可变命令），失败恢复编辑。关闭等待期间出现新草稿/IME 组合会取消旧关闭意图并保留窗口；显式取消（画布新操作）同样清 intent，旧保存回调不得复活关闭。OS 红按钮/系统关闭与工具栏共用 Ely `guard_close` 和同一检查；只在 core 返回 `closed` 后才移除窗口。保存返回 `saved` 时若仍有在途编辑/视口命令（`inFlight>0`）或本地视口未合并（`viewportDirty`），**不关窗**；等这些事件到达后按新的 `needsSave` 再保存一次，确认后才关。`failed`/`savedStale`/`savedWithUnknownDurability` 不自动关；告警下提供“放弃并关闭”（两次点击确认，第二次才传 `discardChanges=true`）。

默认节点尺寸：文档没有 `width`/`height` 时按原版逐类型基线（`canvas-graph.ts` `defaultWidths/defaultHeights`，如 prompt 272×199、note 272×162、image 292×293）绘制，不回写文档字段；有值时只读显示。

适配器构造失败（数据根不可用或 `CoreApp::new` 失败）时退回 `UnavailableBackend`，状态栏明确显示“核心未就绪：<原因>”，所有动作报告“未执行”，不渲染假文档。

### 3.7 最小模型配置（M2，接 §9.19、§9.27）

**内部命令/事件 scope（app 内部，不改 core DTO）**：配置读取/写入（`get_model_config`、`get_model_catalog`、`set_model_config`）归属独立的 `ModelConfig` scope，不进入文档 flow 的在途计数/ticket/关闭代次。每条请求绑定 `requestId + 配置根 owner + panelGeneration`：owner 在接入/更换 core 根时递增，panelGeneration 在新建面板实例时递增；结果按 `requestId` 匹配，只有 owner 与 generation 都匹配才应用，否则丢弃且不动当前面板。失效结果必须让等待方结束 loading/saving 或明确重取，不允许永久转圈；配置写仍共享 `Finalizing` 门，冻结后不得直接提交。worker 对配置命令不做文档会话代次拒绝（配置不依赖文档存在），文档命令的代次/目标过滤保持不变。


入口：编辑器工具栏“模型…”打开右侧面板；打开时并行读取 `get_model_config`（权威配置/修订/readiness）与 `get_model_catalog`（只读模板）。面板只做新增/编辑/启停与路由，不是完整设置页。

- **数据来源**：协议适配器与模板只来自 `get_model_catalog`；已配置项、凭据状态、`available`、readiness 只来自 `get_model_config`/`get_provider_status`，UI 不重算、不手抄 D10。`fixedBaseUrl` 非空时地址只读预填；为空才允许用户输入合法地址。
- **空配置新增**：`providerId` 用户填（1–128，字母/数字/连字符，首字符字母数字），`adapterId` 来自目录，名称/地址可编辑；模型 `modelKey = 实际providerId + ":" + remoteModelId`，模板身份不进入配置；`imageSizing` 只作建议，`supportedSizes` 才是支持集合。
- **写入**：每次保存只提交“实际改动/新增”的非敏感 upsert 行（与最近权威快照逐字段比较；未改的旧 manual/discovered 行省略保留，不整包重提），带最近权威 `configRevision`；成功用返回修订/列表，随后重取 U13。用户若改了不支持重提的旧行，core 拒绝时显式报错并保稿，不静默略掉该修改。
- **输入/保存在途**：读取或保存在途时，所有 widget、表单确定和面板主保存共用同一门（frozen/组合中/在途），已开输入同步禁用，失败/完成后按门恢复且草稿不变；面板主保存在存在未应用表单或组合输入时明确拒绝，先要求确定或取消。
- **面板关闭**：普通“关闭”只隐藏，保留同一面板/表单实体与草稿；显式“放弃修改”才清草稿（并清表单）。OS 与工具栏关闭都先核模型草稿、未应用输入、组合、在途写与耐久告警：有则保窗并显示面板，由用户保存或显式放弃；两次“放弃并关闭”不自动授权丢模型草稿。
- **耐久告警**：跨隐藏/重开保持；U13 读取与普通放弃草稿都不清；只有对应或更新修订的 `Synced` 保存结果才清事实与修订。用户的“已知晓”只记录当前修订已被知晓、仅用于放行显式带告警关闭，**不清 Unknown 事实、可见告警或修订**；出现更新修订的 `Unknown` 必须重新知晓；旧 `Synced` 结果不得清新 `Unknown`。
- **读失败**：U13/目录读取失败保显示与草稿但锁写，直到同一 owner 的对应读取成功；不能因 `loading=false` 恢复旧修订的写权限。
- **候选资格**：按当前草稿 provider.adapter/kind 与目录模板重验；既有 `available=true` 只在 provider 协议未变时沿用，协议变更后回落到模板确认；依赖失效的路由显式移除并提示，不自动换模型。编辑模型保留原 `enabled`，只有新增默认启用。
- **模板入口**：新增模型时按当前服务商 adapter 与所选 kind 渲染 `get_model_catalog` 的模板选择，点击后写入远端 ID/显示名并由实际 providerId 派生 key；零模板协议明确提示“无内置模板，可手填”，仍可选协议，不手抄表。
- **停用即清路由**：停用服务商/模型在同一次请求把其路由候选移除；路由每类最多三选、按点击顺序、只接受启用且可用的候选；不指望 core 放行非法路由。
- **冲突/未知**：`STORAGE_CONFLICT` → 重新读取、保留草稿、提示“已在别处修改”，不自动重放；`durability:unknown` → 常驻告警、不显示“已保存”；`catalog.valid=false` → 禁写并保留既有项。
- **本批边界**：凭据只读展示（`missing/configured/decrypt_failed/unavailable/cleanupPending`），无真实 Key 保存/清除入口；无删除，只有停用；测试连接、模型发现、真实 Keychain 留后续批次；生成入口由权威 `mockReady/realReady` 控制，未就绪时明确禁用并说明原因。

## 4. 焦点、键盘与 IME

1. 文本输入用 Ely `TextInput`；组合中（`marked` 非空）Enter/Escape/Tab 交给 IME，不触发提交生成、关闭面板或切焦点。
2. 焦点环可见；Tab 顺序：工具栏 → 画布容器 → 属性/输入面板 → 回工具栏；顺序以实测记录。
3. 中文验收必须组合下划线 → 空格上屏；Unicode 注入/粘贴不算证据。
4. 画布节点/图片/坐标轴/状态栏无 AX 节点（阶段 2 已知缺口）：阶段 3 **不声称**节点级可访问性通过，列阶段 5 回归。
5. 焦点丢失不丢未提交输入：内容留在节点草稿，直到提交或撤销。
6. Ely `TextInput` 的 preedit 只改 `edits`/`marked` 并 `notify`，**不发 `Changed`**。UI 订阅实体通知，用 `edits` 计数变化过滤光标闪烁；只要确认发生过编辑（计数变化或 `marked` 状态变化），立即取消尚未终结的关闭意图，**即使随后撤销或取消组合回到原文也不恢复**；不依赖 `Changed` 事件或瞬时 composing 布尔。
7. 所有 `TextInput` 一律经 Ely `Input` 外框渲染（行内提示词/便签编辑器、M2 服务商表单、模型表单），由 `Input` 提供主题边框/背景与 `fg` 前景色；`TextInput` 实体、订阅、`edits` 计数、组合保护与关闭冻结逻辑不变，除渲染外壳外没有别的改动。
8. `Editor` 渲染根套 Ely `FocusScope::new(&self.focus).root()`，窗口焦点仍在 `Editor::new` 里交给同一 handle；`FocusScope` 不创建、不替换任何 `TextInput` 焦点，只提供根作用域供 Tab/焦点交接。

## 5. 画布交互参数

| 项 | 值 | 依据 |
| --- | --- | --- |
| 缩放范围（UI 操作） | 0.2–2.5 | §4.8；读入接受 0.05–10，未缩放不改写 |
| 缩放锚点 | 指针下世界点不动 | 阶段 2 P6 |
| 平移 | 空白画布拖动 / 中键 | P5/P7 |
| 世界坐标 | `(canvas_local - pan) / zoom`，从画布左上角起算 | P5 |
| 节点尺寸 | 未触碰的 `width/height` 不改写；契约内超 UI 范围值只读显示；单轴拖拽不钳制另一轴 | §4.8、U-R2 |
| 缩放手柄映射 | 北/西（含 `NW/NE/SW/N/W`）改 `x/y`+宽高 → 一次 `update_node` 几何 patch；东/南只改宽高 → `resize_node`；零位移或未达阈值不提交 | `stage3-review` §8.2 |
| 变换后受检 | 变换结果在写预览/状态前校验：非有限、坐标超 1e7、尺寸不在 1–10000 的候选一律不写，保持原状态且不产生意图；读入 `zoom 0.05–10` 不强行改成 UI 的 0.2–2.5 | U-R5-a |
| 视口提交 | pan 结束一次 `set_viewport`；滚轮/连续缩放 300 ms 合并后提交；进入 core 修订并驱动自动保存；保存命令携带当前视口作兜底；读入超 UI 范围值不被改回 | §14.3.3、§9.3 |
| 节点默认尺寸 | 逐类型基线（`canvas-graph.ts` `defaultWidths/defaultHeights`）：prompt 272×199、generator 272×282、image 292×293、note 272×162、storyboard 360×500、reference-folder 328×372（折叠 98）等；未存 `width/height` 时只读显示，不回写 | `canvas-graph.ts:27-55` |
| 单轴缩放 | 东/南只写触碰轴 `Option`，未触碰轴保持 `None`/原 f64；北/西几何 patch 也只写实际变化字段 | §9.5 U7 |
| 添加节点 | 位置取画布中心世界坐标并 `round`；标题 `标签 N`、颜色/默认文字沿原版 `createNodeData`；生成器无真实配置时 `modelKey/imageSize` 不填、不宣称可生成 | `InfiniteCanvas.tsx:1026,3564` |
| 连线选择/断开 | 真实线段 hit-test 选中边；删除优先删边（`deleteSelectionOrConnection`），不存在时再删节点 | `InfiniteCanvas.tsx:1100` |
| 多选群移 | 按下时固定选中集合与每个节点原位，统一世界坐标 delta（zoom≠1 同样成立）；拖拽预览与最终 `move_nodes` 使用同一集合；短按/取消/关闭冻结/冲突/失败不产生或整组丢弃该次移动；按下手柄仍只缩放被按节点 | §9.22 |
| 阶段 3 不做 | 复制节点、参考图文件夹、撤销栈 | 列阶段 4 |

## 6. 反馈与文案规范

1. **命令受理与防重复立即生效**：按钮按下即进入 `Loading/Disabled`，不等 150 ms；150 ms 只用于延迟显示耗时进行态。
2. 每个按钮有可见反馈；重复点击不产生第二个任务/对话框/第二次保存。
3. 失败文案：`<做什么>失败：<原因>` + 下一步（重试/去设置/重新选择/换尺寸）。
4. 空状态分开写：无画布、无模型、无任务、历史未接入不共用“暂无数据”。
5. 禁止静默失败（除用户取消文件对话框）：自动保存失败、任务结果丢弃、目录一致性失败、媒体缺失、`SaveWarning`、任务 `durabilityWarning`。

## 7. 核心闭环验收（真实操作 + 合成数据）

前置：隔离 `{nativeRoot}`、合成 fixtures（核心 §11.1）、mock 适配器显式注入、可控时钟。不读真实用户数据、不调用付费接口。每步记截图/状态栏/日志，缺证据不勾通过。

| 编号 | 操作 | 通过判据 | 失败也要记 |
| --- | --- | --- | --- |
| U1 | 新建画布 | `session` 为 `revision=0`/`lastConfirmedRevision=null`/`needsSave=true`，标题“未保存”，**磁盘无文件** | 新建即声称已保存 |
| U2 | 导入合成画布（12 类节点/连线/视口） | `importedMedia[]` 与诊断正确；`zoom=8`、`videoDuration=15` 原样保留；源文件内容与 mtime 不变；`documentId≠sourceDocumentId` | 打开即归一化、改写源文件 |
| U3 | 导入合成图片并成节点 | 先返回 `{fileName, kind, byteLength, sha256}`，再出现 image 节点；`imageFileName` 生效 | 只落媒体没节点、悬空引用 |
| U4 | 拖动/缩放/删除节点 | 坐标与锚点符合 §5；删除连带删边；只在抬起时提交一次 | 位置漂移、边残留、每 move 落盘 |
| U5 | 建连线（合法 + 非法：自连/白名单外/图片未完成/单入边/重复/成环） | 合法成功；非法显示 `reason` 文案且不建边 | 静默失败、建出非法边 |
| U6 | 最小模型配置 | `get_model_config` 显示 `runMode/mockReady`；改 `routes.image` 后 `set_model_config` 使 `configRevision+1`、`changed=true`；写回后 `encryptedApiKey`/discovered/manual/未显示字段仍保留；界面标“模拟生成” | 标成 RealReady、增量 patch、丢未显示字段 |
| U7 | 未配置直接生成 | 禁用 + `MODEL_NOT_CONFIGURED`，无请求 | 发了请求 |
| U8 | 提交 mock 图片（1 张 + 4 张批次） | 排队→生成中(秒)→成功；4 张按 `batchIndex` 各自显示；`executionMode=mock` 可见 | 进度不动、批次合并 |
| U9 | 运行中重复提交（输入未变） | 幂等返回原 `{taskId, attempt}`，UI 不叠第二个任务 | 建出两个任务 |
| U10 | 运行中改输入再提交 | `STORAGE_CONFLICT` + `context.task_input_changed`；提示“先取消”，不再复用旧任务 | 悄悄返回旧任务 |
| U11 | 鉴权失败（mock `auth_failure`） | 节点失败 + 重试；不换模型、不重试、不回退 mock | 静默、自动重试 |
| U12 | 参数拒绝（`invalid_parameter` / 显式 `720x1280`） | 本地 `INVALID_INPUT` 高亮控件；`uiNormalizations` 建议不被偷偷采用；上游 4xx 显示 `PROVIDER_REMOTE` | 悄悄改尺寸/参数 |
| U13 | 超时（`timeout`） | `PROVIDER_TIMEOUT` + 重试；不自动重试 | 卡在生成中 |
| U14 | 取消运行中任务 | “正在取消…”→“已取消”（join 任务表）；节点 `generationStatus=failed`，文档可被原版校验接受 | 写入 `cancelled`、承诺远端停止 |
| U15 | 迟到回写（取消/改输入后注入旧 `attempt` 结果） | 节点、任务表、UI 均不变；不闪成功 | 任一被写 |
| U16 | 保存：显式 + 自动（可控时钟） | 1200 ms 防抖、5000 ms 强制一次；`needsSave` 只在当前修订确认后清 | 标记误清、丢变更 |
| U17 | `SaveWarning`：`savedWithUnknownDurability` / `savedStale` / `failed{targetReplaced:true}` | 三种都独立可见，不被显示成普通“已保存”；`savedStale` 同时保留 `needsSave=true`；修复保存成功后告警清除 | 掉进 Saved、只写日志 |
| U18 | 关闭条件 | `needsSave=false && saveWarning=false` 才直接关；否则保留窗口给三选项；`get_document_state` 复核修订 | 直接关掉丢数据 |
| U19 | 存储失败（受控适配器注入 `storage_failure`） | `IO_ERROR`+`STORAGE_WRITE_FAILED`；节点失败；无半成品媒体/历史 | 静默、留半成品 |
| U20 | 关闭后重开 | 节点/连线/视口/媒体引用/生成状态完整恢复；中断任务迁移为失败 | 回到“生成中”、丢字段 |
| U21 | 中文输入 | 组合下划线 + 空格上屏；组合中 Enter/Tab 不误触发 | 组合被吞 |
| U22 | 模拟网络错误（mock `network`/`dns`） | 失败文案 + 重试；明示“模拟” | 宣传成真实网络已验 |
| U23 | 任务表 `AfterReplace`（`durabilityWarning=true`） | 任务项显示“耐久性未确认”，可刷新/取消/重试；不当已确认成功 | 当成功、静默 |
| U24 | 凭据代次：`set_provider_credential` / `clear_provider_credential`（带 `expectedConfigRevision`） | 正常提交后 `configRevision+1`、`credentialState` 正确；旧代次不被覆盖后删除；`AfterReplace` 或清理失败时显示 `durability`/`cleanupPending` 告警且新引用不丢；`STORAGE_CONFLICT`+`context.config_revision` 时重新拉取后重选，不盲重试 | 覆盖旧项再删除、丢 `cleanupPending`、把告警显示成完全成功 |
| U25 | 任务登记修复（mock `registration_after_replace`） | 快照 `executionStarted=false`/`durabilityWarning=true`/`repairRequired=true`，界面“登记未确认（未开始执行）”；“修复登记”成功后开始执行，或“取消”后 `cancelled`；重复提交同输入返回该任务并带 `repairRequired=true`，不另建任务、不返回卡死的 `queued` | 把 `queued` 显示成运行中、修复后重复启动、另建第二任务 |

只读数据根不一定能在所有平台可靠制造写入失败：U19 用受控存储适配器做确定性验收；真实 OS 权限失败另记环境与实际结果。

## 8. UI 不做的事（红线）

1. 不自己生成/校验 `inputRevision`，不做 JCS，不缓存旧 `attempt` 结果。
2. 不直接读写数据根、不直接发 HTTP、不直接解媒体、不碰密钥。
3. 不内置服务商/模型能力表；目录不可用就禁用生成，不回退手抄。
4. 不用 UI 控件范围改写磁盘契约值（§4.8），不把 `uiNormalizations` 当提交参数。
5. 不把 `cancelled` 写进画布文档，不扩 `workflowStatus`（§10.2 兼容红线）。
6. 不凭 `hasApiKey` 判 `RealReady`；`MockReady` 不标成 `RealReady`；真实模式失败不回退 mock。
7. 不把未联调页面记成完成；无证据不勾通过。

## 9. 待冻结项（依赖三方）

| 项 | 依赖 | 阻塞点 |
| --- | --- | --- |
| 模型配置容器 | 天玑（已定 v8 主体 + `_native{schemaVersion:1}`，待最终签字） | UI 只消费 `configRevision` 与可见 DTO，不读 `schemaVersion`/`_native`；`set_model_config` 只 upsert 可见条目并保留未显示字段 |
| D10 消费字段 | 天玑（已按产物写进契约） | 启动校验顺序与 `supportedSizes` 判定已定；UI 只读 `catalog.valid`/`catalog.error` 与尺寸支持结果 |
| 首批 API/DTO 发布（`CoreApp` 唯一入口与 U1–U17 类型） | 天玑 | 类型发布并由开阳读码确认后才接实际业务；UI 不手造第二份 core DTO |
| mock 九类结果（含 `registration_after_replace`）与可控时钟/存储注入 | 天玑 + 开阳 | U8–U15/U19/U22/U23/U25 依赖确定性注入；依赖已接入（673 包），仍待注入实现 |
| 文件归属与模块边界 | 开阳 | 冻结前不并行写实现 |

## 10. 变更记录

- 2026-11-29（v20，§9.22 原子群移 UI）：Shift 多选后按下已选节点冻结选中集合与各自世界原位，统一世界 delta 预览并一次提交 `move_nodes`；取消/短按/进入 Finalizing/冲突/失败不产生或整组保旧位，不循环单节点；按下手柄仍只缩放被按节点；补 zoom≠1 同 delta、失败重试、全 no-op 与真实 worker→core 单 revision 回归。
- 2026-11-29（v19，§9.29 两项定点）：① G10-R：失败保存后只在真正新的本地视口改变时重武装失败门/时间线（clamp no-op、blink、旧 flush 响应、单纯计时都不算），连续新编辑仍受首未确认编辑 5000 ms 上限，无新编辑不自动重试；补真实存储失败→恢复→新编辑检查点→重开的链路。② Unknown 事实与知晓分离：“已知晓”只记录当前修订并放行显式关闭，不清 `durability_warning`/修订/可见告警，更新修订的 Unknown 需重新知晓。
- 2026-11-29（v18，§9.27 M2 八项收口）：配置请求改为 app 内独立 `ModelConfig` scope（requestId+owner+panelGeneration，不依赖文档代次，独立清算在途，写共享 Finalizing 门）；面板关闭改隐藏保稿、显式放弃才清；widget/确定/主保存共用在途/组合门，主保存拒绝未应用表单；读失败锁写直到对应成功重读；Unknown 告警跨隐藏/重开保持且只由对应/更新 Synced 或显式知晓清除；写入改按改动行的 upsert 投影，未改旧行省略保留；候选按当前协议重验、编辑保 enabled、失效路由显式移除；新增模型接入目录模板选择。
- 2026-11-29（v17，输入宿主两处缺口，分别记录）：① 行内文本编辑器与 M2 服务商/模型表单的 `TextInput` 改为经 Ely `Input` 外框渲染，恢复主题前景色与外框（此前直接画实体，深色主题下正文为黑）；实体、订阅、组合保护、关闭冻结与提交逻辑未动。② `Editor` 渲染根补 Ely `FocusScope`，沿用 `Editor::new` 已有的窗口焦点 handle，不替换 `TextInput` 焦点。两项都只是宿主/渲染壳变化，**不据此认定“吞字”根因已定位，也不冒充真实 IME/焦点已通过**；仍需真实窗口复验。
- 2026-11-29（v16，§9.21 G10/G13 定点）：视口新增“首个未确认编辑”年龄，连续滚轮/缩放在 5000 ms 到点时直接提交携带当前视口的 `Save` 检查点（不要求 300 ms 静默、不每个 wheel 重置、不在 flush 后再等满 5 秒），检查点提交重置年龄、`Saved` 确认后清除，`failed` 不自动重试；工具栏改为可换行、高度随行增长，默认与最小窗口内所有按钮（含“确认放弃并关闭”长标签）完整可达。
- 2026-11-29（v15，M2 最小模型配置）：接只读 `get_model_catalog`（协议适配器/内置模板/固定地址），空配置可新增服务商与模型并按实际 provider 拼 `modelKey`；四类默认路由每类最多三选、停用服务商/模型时同请求清路由；保存为整包非敏感投影+权威 revision，成功后重取 U13，冲突保草稿不重放，Unknown 常驻告警，目录无效禁写；凭据只读，本批无真实 Key 保存/删除/发现/测试连接，生成由权威 readiness 控制。
- 2026-11-29（v14，§9.11 五项剩余边界）：在途计数改为按 `requestId`+会话代次+目标文档登记，事件先按自身身份释放自己的计数再判会话归属，旧会话响应不再递减新会话计数，陈旧失败保留旧代次/目标身份；`Failed(关闭)` 只有匹配当前 `finalizingRequest` 才解冻；放弃路径允许丢弃普通草稿（按钮计入草稿脏态），组合输入仍拒绝、缓冲保留至 `Closed` 且失败恢复；进入 `finalizing` 时取消进行中的拖动，mouse-move 与图片导入入口加冻结门；文本只要确认发生编辑就取消等待中的关闭，撤销/取消组合回到原文也不恢复（blink 仍过滤）。
- 2026-11-28（v13，§9.11 R1–R4）：视口本地触碰/提交/响应改为代次绑定，旧 `Saved`/`Unknown`/`GraphApplied` 不清较新触碰、不回退保存目标（补 Confirmed、Unknown、两个 `set_viewport` 在途链）；关闭新增 `finalizing` 阶段，受理 `close_document` 前冻结文本输入与全部可变命令，`Closed` 匹配才算完成，失败恢复编辑与草稿，显式放弃共用该阶段；保存结果先只读核对 `requestId` 再 take，命令/事件携带会话代次（同 `documentId` 重开也拒旧代次，`opened` 必须匹配 `openingRequest`）；订阅 `TextInput` 实体通知并以 `edits` 计数过滤光标闪烁，preedit 更新与新的组合立即取消等待中的关闭意图。
- 2026-11-28（v12，§9.5 U2–U8 + §9.6 U9/U10）：关闭保护纳入未确认草稿/IME 组合（新草稿取消关闭、`guard_close` 覆盖 OS 关闭、core `closed` 后才移除窗口）；单文档生命周期在受理与执行两层防重复，对话框按 session 代次复核，事件按文档 id 过滤；文本提交仅在 core 成功后更新 `committed`，失败保留草稿，Save/Close 等待文本结果且不依赖 Blur；pan 只写触碰字段、未触碰 f64 精度保留；单轴缩放写 `Option`、默认尺寸改逐类型基线；core 初始化移到后台 Ready/Failed；新增提示词/便签/生成器真实入口与选边/断开入口（生成器无真实配置时保持未配置）。
- 2026-11-28（v11，B-U1）：`graphApplied` 不再用 `affectedNodeIds` 判断是否有变更，适配器按调用前后 core `revision` 产出 `changed`；view 仅在 `changed=true` 时 `mark_edit`，clean 文档的 viewport 变更因此进入自动保存，no-op 不重置未保存年龄。补真实链回归（clean→`set_viewport` revision+1/needsSave=true→1200/5000→真实 save 经 `save_outcome` 确认；同视口 no-op 不脏）；`SavedWithUnknownDurability` 单独断言只产生告警、绝不冒充 Confirmed。
- 2026-11-28（v10，U21/U3/视口收口）：提示词/便签文本经 Ely `TextInput` 编辑并提交 `update_node{subtitle}`（失焦/⌘Enter，IME 组合中不提交）；图片导入固定两步（`import_media` → `add_node`，节点 id 由 core 分配）并按 `read_image_media` 字节用 GPUI `Image` 显示，失败保留占位；视口按裁决改为 pan 结束一次提交、滚轮 300 ms 合并，进入 core 修订后驱动自动保存；关闭加 `CloseGate` 次序门（在途命令/未合并视口不得关），告警下两次点击“放弃并关闭”；保存结果同步 worker 的 `needs_save/save_warning`。启动日志不再打印“core adapter pending”。
- 2026-11-28（v9，接真实 `CoreApp`）：`CoreBackend` 后台串行执行 U1–U3/U5/U7/U8 的最小面（新建/导入/打开、图操作、保存、关闭）；补 §3.6 命令→事件映射、保存 requestId+ticket 绑定、视口随保存提交、272×180 默认节点尺寸；`UnavailableBackend` 只作为构造失败兜底。未接：文本编辑、两步图片导入展示、模型/任务/历史。
- 2026-11-27（v1 初稿）：层边界、调用面、状态映射、焦点/IME、画布参数、反馈规范、U1–U18、红线与遗留。
- 2026-11-27（v2，按 `stage3-review.md` 第一轮）：调用面改核心真实命令；内存新建 + 立即 Dirty；`SaveWarning`；关闭条件与 flush；`MockReady/RealReady`；防抖 1200 ms、持续编辑 5000 ms、防重复立即生效；结构化 `reason`；U1–U22。
- 2026-11-27（v3，对齐核心 §14 第二轮）：`session` 投影驱动脏标记/告警/关闭；`import_media` 用 `byteLength`；`import_document` 带 `sourceDocumentId`/`importedMedia[]`；保存按 `kind` 分支（含修复保存）；`get_document_state` 用于冲突与关闭复核；模型配置改 `expectedConfigRevision` + 全量非敏感快照，`models.select` 不再新增命令；就绪状态只消费 `runMode/mockReady/realReady/catalog.valid/credentialState`，禁止用 `hasApiKey` 判 `RealReady`；任务加 `executionMode`/`durabilityWarning` 与 `task_input_changed` 冲突文案；错误加可选 `context`（未知 `kind` 忽略）；验收补 U23 与显式 `720x1280` 拒绝用例。只改本文件。
- 2026-11-28（v8，GPUI 接线首批）：新增新文档窗口路径并设为默认入口（`--spike` 保留阶段 2 原型）；编辑动作统一经 `EditorBackend` 缝提交，core 适配器未接入时明确报“未执行”，不渲染假成功；场景快照 `Scene` 与命令映射 `EditorCommand` 只是视图投影，不构成第二套契约。待开阳在 app 清单加 `drawcanvas-core` 依赖后接真实 `CoreApp`。
- 2026-11-28（v7，U-R5-a/U-R6-a 收口）：补“变换后受检”规则（非有限/越界候选不写、无非法意图；节点尺寸 1–10000；读入 zoom 不强制 UI 范围）；保存 ticket 改为全进程唯一、耗尽拒绝，调度器移除 `Clone`。
- 2026-11-28（v6，返工 U-R1–U-R6）：补“缩放手柄→命令”映射与单轴不钳制规则；写明短 pan 不保留偏移、移动/缩放阈值一律按画布点（与 zoom 无关）、非法几何在入口拒绝且不产生意图、保存 `stale` 保留未保存年龄并立即跟随保存、完成回调按 ticket 身份拒绝迟到结果、挂载即 dirty 的会话补初始化未保存年龄。
- 2026-11-28（v5，冻结裁决 §7）：图命令定稿为 `resize_node`/`delete_nodes`（删 `remove_node`）；图片导入固定两步；新增 `get_document_snapshot`（正文刷新）与 `close_document`（关闭会话，`discardChanges` 仅“放弃”时传）；提交/修复/取消后统一刷新任务与正文；`set_model_config` 明确为可编辑请求投影并在凭据写入后重取 `configRevision`；补“修复再次 `AfterReplace` 不启动”“已有告警不被后续 `BeforeReplace` 失败清掉”两条断言；待冻结项去掉已定项。
- 2026-11-27（v4，对齐核心 §14 第三轮）：凭据 `set/clear_provider_credential` 加 `expectedConfigRevision`，结果加 `durability`/`cleanupPending`，并写清“新代次→DURABLE 引用→确认后清旧项”的 UI 表现（告警不丢新引用、`BeforeReplace` 失败保持原状）；任务快照加 `executionStarted`/`durabilityWarning`/`repairRequired`，新增 `repair_task_registration` 调用与“登记未确认（未开始执行）”状态；`repairRequired` 修复/取消入口写进约束与任务表；D10 消费顺序与尺寸只认 `supportedSizes` 写进头部与待冻结项；U6 补 v8 未显示字段保留断言，验收新增 U24（凭据代次）/U25（任务登记修复）。只改本文件。
