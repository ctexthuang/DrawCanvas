# DrawCanvas 核心契约（迁移冻结版）

> **主版本兼容增量（2026-12-04）**：当前对齐 `main@f4f5dde`，见 [主版本对齐](main-parity.md)。v1 文档新增白名单类型 `video-reference`、可选 `videoAnalysisPrompt`（20,000 UTF-16 units，NodePatch 保留/设置/清除）、`video-reference → prompt` 图规则，以及文档 videoDuration 4–30、VideoResolution 480P/720P/768P/1080P/2K/4K。十三类创建/保存/重开及新字段 round-trip 已测。此增量针对文档与图兼容；下文旧 D12/各适配器运行参数范围尚未全部迁移，不据此声称视频调用已完成。

- 状态：阶段 1–2 已通过；阶段 3 语义契约已按 `stage3-review.md` §7 冻结（2026-11-28），首批代码进行中，业务与 GUI 尚未验收；其余条款继续有效
- 源码基线：`main` @ `19d17618d200ba80280f8650e935fc2a72c3f41e`（与本地 `React` 保留分支同一提交）
- 适用：Electron/React 旧实现与 Rust + Ely GPUI 新实现之间的兼容层
- 原则：**读取宽容、写回规范、边界拒绝、失败可见**
- 本文所有 JSON 均为合成样例，不含真实密钥、提示词或个人数据

## 1. 文档定位与优先级

本文件冻结四类契约：

1. **用户数据**：磁盘上的文件、字段、上限和迁移规则。丢失或写坏即为回归。
2. **行为契约**：画布图规则、错误语义、模型降级、任务状态。用户可观察到的结果必须一致或明确改进。
3. **安全边界**：密钥、远端 URL、体积、路径、日志。只允许收紧，不允许放宽。
4. **实现约束**：原子写、串行更新、单写者、迁移静默期。

出现冲突时按以下优先级裁决：

1. 用户明确指令；
2. 本文件冻结的数据与安全契约；
3. `docs/migration/feature-matrix.md` 中的功能范围；
4. 旧实现的历史行为（仅作参考，有缺陷的不继承）。

Rust 主线不得为了“架构更干净”而改变磁盘格式、错误码或降级语义；确需改变时必须先修订本文件并完成技术评审。

## 2. 全局不变量

| 编号 | 不变量 | 依据 |
| --- | --- | --- |
| I1 | 数据根目录只有一个写者进程；Electron 与 Rust 不同时写同一目录 | 当前无跨进程锁，见 `src/main/infrastructure/json-store.ts` 单进程队列 |
| I2 | 业务 JSON 更新串行，临时文件 + 同目录 rename 原子替换 | `json-store.ts:16-29,37-101` |
| I3 | 已保存的画布/历史/图片库/资源不得因读取失败被静默清空 | `readJsonFile` 仅 `ENOENT` 视为空，其余抛出 `json-store.ts:5-14` |
| I4 | API Key 明文只存在于主进程内存和请求头，不进入 renderer、磁盘、日志、错误消息 | `app-state.ts:419-439,1856-1861`；`src/preload/index.ts:62-165` |
| I5 | 显式指定模型的请求不自动切换模型；尺寸不静默降低 | `model-routing.ts:34-53`；`image-generation-service.ts:66-68` |
| I6 | 鉴权失败、参数拒绝不触发备用模型 | `model-routing.ts:26-56`，各 service 的 retryable 判定 |
| I7 | 所有远端媒体下载仅 HTTPS、仅公网地址、每跳重定向重校验、有体积上限 | `remote-media-url.ts:3-65`；`image-generation-client.ts:549-585` |
| I8 | 媒体文件名必须是 UUID v4 + 白名单扩展名，路径拼接不得接受用户任意文件名 | `app-state.ts:2256-2266`；`index.ts:1591-1607` |
| I9 | 删除媒体文件前必须确认历史、图片库、画布、工作流、项目文件中均无引用 | `app-state.ts:689-718,1102-1122,1303-1354` |
| I10 | 第 1 阶段不引入 SQLite、云服务或本地媒体 HTTP 服务 | 群目标约束 |

## 3. 数据根与文件布局

### 3.1 定位文件

Electron `userData` 下保留一个很小的定位文件，实际数据根由它指向：

```json
{
  "schemaVersion": 1,
  "storageDirectory": "/Users/example/Library/Application Support/Draw Canvas/Draw Canvas Data"
}
```

- 文件名：`draw-canvas-data-location.json`（`app-data-layout.ts:13,132-151`）
- 仅接受 `schemaVersion === 1` 且 `storageDirectory` 为非空字符串；否则视为未配置
- 数据根内有一个清单：`draw-canvas-data.json`，内容固定为 `{"schemaVersion":1,"application":"draw-canvas"}`（`app-data-layout.ts:11-12,25-33,123-129`）
- **Rust 读取旧定位文件仅用于发现和导入**，不能假设新 bundle id 的默认目录就是旧数据目录，也不能更新旧定位文件（plan §5.1 D9）

默认数据根（无定位文件时，`app-state.ts:1454-1467`）：

| 平台 | 首选 | 回退 |
| --- | --- | --- |
| macOS / Linux | `{userData}/Draw Canvas Data` | 无 |
| Windows | `{安装目录}/Draw Canvas Data` | `{userData}/Draw Canvas Data` |

### 3.2 原生根与数据切换（plan §5.1 D9）

- Rust 使用独立 `nativeRoot`；验证版和正式首次导入都不直接写旧 Electron 数据根。
- 旧 `draw-canvas-data-location.json` 只读用于发现：不修改、不覆盖、不指向新根。
- 正式切换流程：检测旧根 → 有界只读校验（大小、条目、版本）→ 复制到 `nativeRoot` 的 staging → 逐版本迁移/数量与内容校验 → 提交原生定位文件 → 切换成功。任一步失败保留旧根不变，删除 staging。
- 旧目录是 React 回退依据：Rust 的新增内容不会自动同步回旧目录；需要带回时使用兼容项目导出，不直接写旧根。
- **原型身份与目录（plan §5.1 D13）**：原型标识 `com.ctexthuang.drawcanvas.native-preview`，显示名 `DrawCanvas Native Preview`；默认数据根：macOS `~/Library/Application Support/DrawCanvas Native Preview`，Windows `%LOCALAPPDATA%/DrawCanvas Native Preview`，Linux `${XDG_DATA_HOME}/drawcanvas-native-preview`（仅接受绝对 XDG 路径，缺省 `~/.local/share/drawcanvas-native-preview`）。
- **阶段 2 实测必须显式设置** `DRAW_CANVAS_NATIVE_DATA_DIR` 为仓库内隔离目录 `.local-data/native-preview/`，不触碰用户旧数据。
- 原生 locator 只存放在自身目录；路径规范化后若与旧根相同或嵌套则拒绝。系统安全存储命名空间必须包含应用身份、数据根标识及 `providerId`。
- **受管路径锚定（B1 裁决）**：Unix 从 `/` 起逐组件 `openat(DIRECTORY|NOFOLLOW|CLOEXEC)` 打开或创建 `nativeRoot` 与受管子目录，保留根的父目录 anchor；每次受管读/写/发布/耐久确认前复核 root 与目标目录的 device+inode，初始化后绑定变化即拒绝，发布后才发现则按 `AfterReplace`/Unknown 上报，不能回称未写入。读使用 `NOFOLLOW|NONBLOCK` + 同一 FD 的 `fstat` 与有界读；原子写/不覆盖发布/删除/目录 fsync 全部相对目标目录 FD。外部导入源使用独立的只读 anchor，不保留任意绝对路径写入口或 `strip_prefix` 回退。非 Unix 在初始化任何受管 I/O 之前 fail-closed；本次只验证 macOS 原生路径，Windows/Linux 各自后端未实测前不标支持。该边界防链接重定向，不承诺抵抗同 UID/特权进程搬移已授权 inode。显式已知旧根可用 `NativeLayout::with_known_legacy_root` 或 `DRAW_CANVAS_LEGACY_DATA_DIR`（绝对路径）声明，`ensure`/`CoreApp` 在任何创建前统一拒绝相等、双向嵌套或别名重叠并报 `STORAGE_CONFLICT`，不读取 locator、不猜未知旧根。`write_atomic` 在发布前对锚定目录 `statat(NOFOLLOW)`，已存在目标为符号链接/FIFO/目录时明确失败并保留原目标与外部文件；mkdir `EEXIST` 后按 `DIRECTORY|NOFOLLOW` 重开，链接或非目录拒绝。
- 正式产品身份在交付阶段单独冻结；不能自动去掉 `preview` 后继续写旧目录。验证版不得抢占原版定位文件，也不得双写。
- 下文的目录清单描述导入源格式；`nativeRoot` 内部保持同构，便于验证与回退。

### 3.3 目录清单（schema 冻结）

```text
{root}/
  draw-canvas-data.json                       # layout manifest, v1
  settings/
    app-settings.json                         # preferences, v3
    model-config.json                         # providers/models/routes, v8
  projects/
    autosave.drawcanvas.json                  # 当前自动保存
    autosave-<sha256(documentId)>.drawcanvas  # 切画布时归档
    recent-projects.json                      # recent list, v1
    *.drawcanvas / *.json                     # 用户项目文件
  history/
    generation-history.json                   # 图片历史, ≤200
    video-generation-history.json             # 视频历史, ≤200
    audio-generation-history.json             # 语音历史, ≤200
  library/
    catalog.json                              # 图片库, ≤1000
    images/                                   # 历史与图片库共用
    videos/
    audios/
  resources/
    prompts.json                              # ≤1000
    workflows.json                            # ≤500
  database/                                   # 保留空目录，当前无数据库
  cache/                                      # 保留空目录，当前无缓存实现
```

`database/` 与 `cache/` 是预留目录，不代表已有数据库或缓存能力，Rust 首期不得把它们当作已存在的存储层。

Rust 的 `nativeRoot` 在上述同构布局之外增加 `tasks/`（`tasks/generation-tasks.json`，D2）。它不属于旧目录导入源，但必须进入备份；清缓存不得删除它，存储统计建议归入 `other`。

### 3.4 文件角色

| 文件 | 角色 | 写入方 | 上限 | 备注 |
| --- | --- | --- | --- | --- |
| `settings/app-settings.json` | 主题/强调色/收藏/数据目录 | 主进程 | 收藏 500 | `storageDirectory` 与定位文件冗余，写当前根 |
| `settings/model-config.json` | 服务商、密钥密文、模型、路由 | 主进程 | 50 provider / 1000 model / 每类路由 3 | 密钥只在此文件出现 |
| `projects/autosave.drawcanvas.json` | 当前画布 | 主进程 | 20 MB | 650ms 防抖后保存 |
| `projects/recent-projects.json` | 最近项目元数据 | 主进程 | 50 条 | 不含画布正文 |
| `history/*.json` | 生成历史元数据 | 主进程 | 每类 200 | 媒体文件在 `library/` |
| `library/catalog.json` | 图片库元数据 | 主进程 | 1000 | 与历史共用图片文件 |
| `resources/*.json` | 提示词/工作流 | 主进程 | 1000 / 500 | 工作流内嵌画布快照 |

## 4. 数据格式契约

约定：

- 时间为 ISO 8601 UTC 字符串，推荐 `YYYY-MM-DDTHH:mm:ss.sssZ`；读取时只要求长度 ≤100。
- ID 为 1–128 字符字符串；新增 ID 使用 UUID v4 或 `类型-uuid` 前缀格式。
- 读取器必须容忍缺失可选字段；写入器必须输出本节定义的字段集。
- **额外字段（plan §5.1 D3）**：对已支持的文档版本，Rust 必须保留有界、可序列化的额外字段（例如原始 JSON 树 + `serde(flatten)`），已知字段投影不得覆盖原字段。Rust 自己不主动新增持久化字段；额外字段只做透传，建议单文档 ≤64 KB、嵌套 ≤32 层，具体上限在实现评审中定。
- **画布文件的实际写回路径**：`saveAutosave` 直接把文档对象写入 JSON，未做字段白名单归一化（`app-state.ts:586-605`）；`isCanvasDocument` 只校验已知字段、不剥离额外字段（`canvas-document.ts:25-40`）。因此画布文档的额外字段会被 Electron 读写保留，Rust 透传与 React 回退一致。此前把“旧实现丢字段”套到画布是错误概括，特此更正。
- **模型配置的实际写回路径不同**：`normalizeConfiguredModels` 只保留已知字段并重建模型目录（`app-state.ts:2023-2059`），`model-config.json` 的额外字段会被丢弃。因此额外字段保留只适用于画布文档；模型配置/偏好仍按已知字段规范化。
- **未知版本/未知节点类型**：拒绝可写打开，原文件保持不变；本期不做未知格式浏览器。既有 12 类节点中暂未实现交互的类型不属于未知类型，必须保留全部既有字段。需要新增正式字段时必须升级 schema 并同步 React 分支。
- 数值：坐标为有限数，允许小数；节点宽高为有限数 1–10000（验证器未要求整数）；缩放 0.05–10（存储层），UI 交互范围 0.2–2.5。

### 4.1 `settings/app-settings.json`（schemaVersion 3）

```json
{
  "schemaVersion": 3,
  "theme": "light",
  "accentColor": "#7c5cff",
  "storageDirectory": "/tmp/drawcanvas-fixture/data",
  "favoriteImageIds": ["11111111-1111-4111-8111-111111111111"]
}
```

| 字段 | 类型 | 约束 | 规范化 |
| --- | --- | --- | --- |
| `schemaVersion` | number | 固定 3 | 低于 3 时迁移 |
| `theme` | string | `light` / `dark` / `system` | 非法值回退 `light` |
| `accentColor` | string | `#rrggbb` | 非法值回退 `#ff5f77` |
| `storageDirectory` | string | 绝对路径 | 写当前数据根 |
| `favoriteImageIds` | string[] | 去重、≤500、每项 ≤200 | 过滤旧 seed ID |

历史迁移（`app-state.ts:1578-1596`）：

- schema < 2 且强调色为 `#aaff00` 或 `#17181b` → 迁移为 `#ff5f77`
- v0 的 `selectedModelIds` / `providers` 字段只读不写，由模型配置迁移接管

### 4.2 `settings/model-config.json`（schemaVersion 8）

```json
{
  "schemaVersion": 8,
  "providers": [
    {
      "id": "fixture-provider",
      "name": "Fixture Provider",
      "adapterId": "openai-sub2api",
      "baseUrl": "https://api.example.test/v1",
      "enabled": true,
      "encryptedApiKey": "BASE64_TEST_ONLY_CIPHERTEXT",
      "connectionStatus": "untested",
      "lastTestedAt": "2026-01-01T00:00:00.000Z",
      "lastSyncedAt": "2026-01-01T00:00:01.000Z"
    }
  ],
  "models": [
    {
      "key": "fixture-provider:gpt-image-2",
      "providerId": "fixture-provider",
      "remoteModelId": "gpt-image-2",
      "displayName": "GPT Image 2",
      "kind": "image",
      "description": "fixture",
      "badge": "推荐",
      "supportsAutomaticImageSize": true,
      "imageSizeMappings": [
        { "value": "1024x1024", "aspectRatio": "1:1", "tier": "standard" }
      ],
      "enabled": true,
      "available": true,
      "source": "builtin"
    }
  ],
  "modelRoutes": {
    "image": { "modelKeys": ["fixture-provider:gpt-image-2"] }
  }
}
```

Provider 约束（`app-state.ts:1892-1914,1689-1706`）：

| 字段 | 约束 |
| --- | --- |
| `id` | 1–128；仅 `[A-Za-z0-9-]` 且首字符字母数字（IPC 层） |
| `name` | 1–100 |
| `adapterId` | `openai` / `openai-sub2api` / `apimart` / `volcengine` / `minimax` |
| `baseUrl` | ≤2000；HTTPS；仅 `openai-sub2api` 允许本机 HTTP；不得含用户名/密码/query/hash；`openai` 必须是 `https://api.openai.com/v1` |
| `enabled` | 布尔，默认 `false`（存储层严格 `=== true`） |
| `encryptedApiKey` | 可选，≤20000；base64 密文，禁止明文 |
| `connectionStatus` | `untested` / `connected` / `failed` |
| `lastTestedAt` / `lastSyncedAt` | 可选 ISO 字符串，≤100 |

Model 约束（`app-state.ts:2023-2059`）：

- `key` 必须等于 `${providerId}:${remoteModelId}`，全局唯一
- `providerId` 必须存在于 providers
- `kind` ∈ `image` / `video` / `chat` / `audio`
- `source` ∈ `builtin` / `discovered` / `manual`
- `enabled`、`available` 以严格 `true` 判定
- `imageSizeMappings[].value` 必须属于全局尺寸表（`models.ts:14-39`）
- 内置模型按 `providerId + remoteModelId` 回填 `supportsAutomaticImageSize`、`imageSizeMappings`、`badge`；手动/发现模型没有映射时，默认只支持 `1024x1024`

路由约束（`app-state.ts:2109-2125`）：

- 只保留 `image` / `video` / `chat` / `audio`
- 每类最多 3 个 key，去重
- 每个 key 必须存在，且模型 `kind` 与路由类别一致
- 不能把路由指向 disabled/unavailable 模型；运行时解析失败即报错

模型配置迁移阶梯（`app-state.ts:1598-1672,1863-1974,1995-2017,2156-2209`）：

| 旧版本 | 处理 |
| --- | --- |
| v0–v1 | providers 从 preferences 迁出；`openai-relay` 按 baseUrl 主机名归并为 `openai` 或 `openai-sub2api`；`selectedModelIds` 转为模型与路由 |
| v2–v5 | `enabledModelKeys` / `defaultModelKeys` / `availableModelIds` 转成 models + routes；旧模型 ID 重写（`doubao-seedream-5-0-pro`→`doubao-seedream-5-0-260128`，`doubao-seedream-4-5`→`doubao-seedream-4-5-251128`） |
| v6 | builtin 模型若 provider 从未同步则丢弃；同步过的转 `discovered` |
| v7 | `api.apimart.ai` 的 `openai-sub2api` provider 改为 `apimart` 适配器并重置连接状态 |
| v8 | 当前版本，原样规范化 |

**兼容决策 D1（待评审）**：Rust 首期只承诺无损读写 v8；v0–v7 是否由 Rust 直接迁移，还是要求用户先用 Electron 版打开一次升级到 v8，需要在架构方案中定稿。无论哪种，禁止“读不懂就当空数据重建”。

### 4.3 `projects/recent-projects.json`（schemaVersion 1）

```json
{
  "schemaVersion": 1,
  "projects": [
    {
      "id": "22222222-2222-4222-8222-222222222222",
      "name": "未命名画布",
      "updatedAt": "2026-01-01T00:00:00.000Z",
      "nodeCount": 3,
      "colors": ["#23c8ff"],
      "relativePath": "demo.drawcanvas"
    }
  ]
}
```

- `projects` ≤50，按 `updatedAt` 降序展示
- `relativePath` 必须解析在 `projects/` 内且不得 `..`（`app-state.ts:1356-1366`）
- `externalPath` 必须绝对路径，且扩展名 `.drawcanvas` / `.json`
- 存储层不写 `location` 字段；`location: 'autosave' | 'file'` 是运行时派生值（`desktop.ts:300-307`）
- 列表加载时会扫描 `projects/*.drawcanvas|json` 补发现未登记项目（`app-state.ts:1267-1285`）
- 指向不存在文件的记录在列表加载时被剔除；这是有意的清理，不算数据丢失

### 4.4 画布文档（`version: 1`）

```json
{
  "version": 1,
  "id": "33333333-3333-4333-8333-333333333333",
  "name": "契约样例画布",
  "nodes": [],
  "connections": [],
  "viewport": { "x": 0, "y": 0, "zoom": 1 },
  "updatedAt": "2026-01-01T00:00:00.000Z"
}
```

顶层约束（`canvas-document.ts:25-40`）：

| 字段 | 约束 |
| --- | --- |
| `version` | 固定 1 |
| `id` | 1–128 |
| `name` | ≤200，可为空；空名展示为“未命名画布” |
| `nodes` | ≤500 |
| `connections` | ≤1000 |
| `viewport` | `x/y` 有限且 ≤10,000,000；`zoom` 0.05–10 |
| `updatedAt` | 1–100 字符 |

节点通用约束（`canvas-document.ts:145-215`）：

| 字段 | 约束 |
| --- | --- |
| `id` | 1–128；**隐含唯一**（验证器未强制，但 UI 与连线按唯一处理） |
| `type` | 12 种之一：`prompt` `storyboard` `shot-list` `generator` `compositor` `image` `layer-split` `reference-folder` `note` `chat` `video` `audio` |
| `title` | ≤500，可为空 |
| `subtitle` | ≤20000 |
| `x` / `y` | 有限数，绝对值 ≤10,000,000 |
| `width` / `height` | 可选，有限数 1–10000 |
| `color` | 可选 `#rrggbb` |
| `modelKey` | 可选 ≤400 |
| `imageSize` | 可选，必须属于全局尺寸表 |
| `generationCount` | 可选 1–4 |
| `generationStatus` | 可选 `queued` / `generating` / `succeeded` / `failed` |
| `generationStartedAt` / `generationCompletedAt` | 可选 ≤100 |
| `generationError` | 可选 ≤1000 |
| `generationBatchId` | 可选 ≤128 |
| `generationBatchIndex` | 可选 0–499 整数 |
| `imageFileName` | 可选 ≤260；**验证器不校验 UUID 格式**，但媒体协议与读取逻辑会拒绝非法名 |
| `imageFileNames` | 可选 ≤50，每项 ≤260 |
| `imageLayerSourceFileName` / `Width` / `Height` | 可选，成组出现时 filename ≤260、宽高 1–100000 整数 |
| `imageLayers` | 可选 ≤32；`bounds` 必须在源图范围内，`kind` 枚举固定，`confidence` 0–1 |
| `imageLayerError` | 可选 ≤1000 |
| `collapsed` | 可选布尔 |
| `workflowStatus` | 可选 `idle` / `running` / `succeeded` / `failed` / `skipped` |
| `workflowError` | 可选 ≤1000 |
| `chatMessages` | 可选 ≤100，每条 `id/role/content/createdAt`，content ≤20000 |
| `storyboardShotCount` | 可选 2–12 整数 |
| `storyboardShots` | 可选 ≤12；`index` 1–12，duration 1–60 秒 |
| `videoFileName` | 可选 ≤260 |
| `videoPromptId` | 可选 ≤400 |
| `videoDuration` | 可选 4–15 整数 |
| `videoResolution` | 可选 `720P` / `768P` / `1080P` / `2K` |
| `videoRatio` | 可选 `16:9` / `9:16` / `1:1` / `adaptive` |
| `audioFileName` | 可选 ≤260 |
| `audioVoiceId` | 可选 ≤200 |
| `audioSpeed` | 可选 0.5–2 有限数 |
| `audioPitch` | 可选 -12–12 整数 |
| `audioEmotion` | 可选 ≤50 |

连线约束（`canvas-document.ts:296-301`）：

- 每项 `{ id, from, to }`，三者均为 1–128 字符串
- **验证器不检查节点存在性、类型、重复或环**；这些由 UI 创建时校验，加载时不强制清理
- Rust 读入时不得因为悬空/非法连线直接拒绝整份文档；可以保留并给出诊断，或按后续评审决定是否在写回时清理

恢复迁移（加载时执行，会改写文档，`canvas-document.ts:59-143`）：

1. 旧版 `storyboard` 节点若带 `storyboardShots`，拆成独立 `shot-list` 节点并补连线；受 500/1000 上限约束。
2. `generationStatus` 为 `queued` / `generating` 或 `workflowStatus` 为 `running` 的节点，标记为 `failed`，写入“应用关闭后…已中断”错误；`updatedAt` 更新。
3. 该迁移目前由 renderer 在打开画布时调用（`src/renderer/App.tsx:92,161,284,323,580`）。Rust 侧必须在加载路径提供等价迁移，否则旧画布会停留在“生成中”。

### 4.5 生成历史与图片库

图片历史项（`GeneratedArtwork`，`desktop.ts:354-365`）：

```json
{
  "id": "44444444-4444-4444-8444-444444444444",
  "title": "Fixture 生成结果",
  "prompt": "synthetic prompt",
  "model": "GPT Image 2",
  "modelKey": "fixture-provider:gpt-image-2",
  "size": "1024 × 1024",
  "createdAt": "2026-01-01T00:00:00.000Z",
  "palette": "linear-gradient(145deg, #000 0%, #fff 100%)",
  "tags": ["画布生成", "文生图"],
  "imageFileName": "44444444-4444-4444-8444-444444444444.png"
}
```

- 图片历史按新→旧排列，`record` 按 `id` 去重后截断 200（`app-state.ts:682-687`）
- 图片库同一结构，新增在前，截断 1000（`app-state.ts:1004-1036`）
- 图片历史与图片库共用 `library/images/`；同一个 `imageFileName` 可以同时出现在两处
- 导入图片库时 `prompt` 为空、`model` 为来源标签（本地导入/剪贴板导入/网络导入）、`size` 为“原始尺寸”
- `history.record` IPC 目前未被 renderer 使用，且只做字符串长度校验，不校验 `imageFileName` 与文件是否存在；Rust 可暂不实现，或实现为仅内部调用

视频项（`desktop.ts:440-452`）：`id/title/prompt/model/modelKey/duration/resolution/ratio/createdAt/videoFileName/referenceImageFileNames`，≤200。

语音项（`desktop.ts:467-480`）：`id/title/text/model/modelKey/voiceId/speed/pitch/emotion/durationMs/createdAt/audioFileName`，≤200。

### 4.6 资源

提示词（`desktop.ts:548-553`）：`id/title/category/body`，≤1000。

工作流（`desktop.ts:562-569`）：

```json
{
  "id": "55555555-5555-4555-8555-555555555555",
  "title": "Fixture 工作流",
  "description": "synthetic",
  "nodes": 3,
  "accent": "#ff5f77",
  "document": { "version": 1, "id": "workflow-doc", "name": "Fixture 工作流画布", "nodes": [], "connections": [], "viewport": { "x": 0, "y": 0, "zoom": 1 }, "updatedAt": "2026-01-01T00:00:00.000Z" }
}
```

- `nodes` 是冗余计数，写入时取 `document.nodes.length`
- 工作流保存当前在 React UI 被 `WORKFLOW_SAVING_ENABLED = false` 关闭；**存储格式仍必须保留**，Rust 首版是否开放保存由功能矩阵决定
- 旧 seed 内容按“完全相等”从库/资源中剔除（`app-state.ts:1438-1443`）；Rust 不得重新注入 seed

**WorkflowAsset 结构裁决（开阳指定由本契约定稿）**：

| 规则 | 内容 |
| --- | --- |
| 字段集 | 固定为 `id/title/description/nodes/accent/document?`，不新增字段；`nodes` 即使冗余也必须输出，React 类型依赖它 |
| `nodes` 语义 | 派生摘要，不是事实源；写入必须等于 `document.nodes.length`；读取时若与 document 不一致，以 document 为准显示，不立即改写，下次保存修复 |
| `document` 缺失 | 允许存在（历史/只读列表项）：可列出，但“加载到画布”必须失败并明确提示；不得当作空画布自动创建 |
| 损坏项 | 单条工作流校验失败只跳过该条并记录诊断，不得清空整个 workflows.json；原文件保持不变 |
| 写入 | `SaveWorkflowRequest.document` 必填；`id` 缺省表示新建；按 id 去重、最新在前、上限 500 |
| 兼容 | 保持现有 JSON 结构；React 分支可读同一文件。阶段 4 启用保存前不改结构 |

Rust 读取 `workflows.json` 时必须逐条校验：`id` 非空、`title`/`description` 为字符串、`accent` 为 `#rrggbb`、`document` 若存在则通过画布校验；失败项保留在原始文件中但不进入可操作列表，避免一条坏数据导致整个资源页不可用。

### 4.7 媒体文件

| 类型 | 文件名 | 格式 | 上限 | 目录 |
| --- | --- | --- | --- | --- |
| 图片 | `{uuid-v4}.png` / `.jpg` / `.webp` | PNG/JPEG/WEBP 魔数校验 | 25 MB | `library/images/` |
| 视频 | `{uuid-v4}.mp4` / `.webm` | ftyp / EBML 魔数校验 | 300 MB | `library/videos/` |
| 语音 | `{uuid-v4}.mp3` / `.wav` | MP3/WAV | 50 MB | `library/audios/` |

- 生成结果先写媒体文件、再写历史；历史写入失败时删除刚写的媒体，避免孤儿文件（`app-state.ts:840-859,926-936,962-972`）
- 参考图最多 16 张、总大小 45 MB（`app-state.ts:69-76,877-902`）
- 媒体读取接口 `generation:load-image` 返回 data URL，单张 ≤25 MB
- 媒体协议路径只接受 UUID + 白名单扩展名；其余返回 404（`index.ts:1591-1607`）
- 媒体文件缺失不是致命错误：`loadImage` 返回 `NOT_FOUND`，协议返回 404，UI 显示占位

### 4.8 契约范围与 UI 暴露子集

**原则：UI 可以只暴露契约的子集，但读入必须接受契约全集，保存不得把超出现有 UI 控件的值静默改回。**

| 字段 | 契约范围 | 现有 UI 暴露 | 读入/写回规则 |
| --- | --- | --- | --- |
| 节点 `width` | 1–10000 | 220–720 | 读入按文档值渲染；用户未拖动不改写；保存保留原值 |
| 节点 `height` | 1–10000 | 按类型下限，上限 640 | 同上 |
| `viewport.zoom` | 0.05–10 | 滚轮 0.2–2.5 | 读入接受 0.05–10；显示时可按 UI 范围呈现；用户未缩放不改写原值 |
| `videoDuration` | 4–15 整数 | 5 / 6 / 10 | 读入保留任意 4–15；编辑控件只给现有档位 |
| `videoResolution` | `720P/768P/1080P/2K` | 768P/1080P/2K | 读入保留 `720P`；用户未改分辨率不改写 |
| `audioPitch` | -12–12 整数 | -6–6 | 读入保留 -12/12；编辑控件只给 -6–6 |
| `generationCount` | 1–4 | 1–4 | 一致 |

实现要求：

1. 超范围但仍在契约内的值，UI 必须能显示（只读或显示原值），不得拒绝打开、不得自动归一化后保存。
2. 超出契约范围的值才拒绝（画布：`INVALID_FILE`；请求参数：`INVALID_INPUT`），且不覆盖原文件。
3. 禁止为了“控件方便”而缩小磁盘契约；需要缩小必须升级 schema 并给出迁移。

## 5. 画布行为契约

### 5.1 节点类型与默认尺寸

| 类型 | 默认宽 | 默认高 | 说明 |
| --- | --- | --- | --- |
| `prompt` | 272 | 199 | 提示词 |
| `storyboard` | 360 | 500 | 分镜提示词 |
| `shot-list` | 380 | 500 | 分镜结果 |
| `generator` | 272 | 282 | 图像生成 |
| `compositor` | 292 | 370 | 图片合成 |
| `image` | 292 | 293 | 图片结果/参考图 |
| `layer-split` | 430 | 580 | 图层拆分 |
| `reference-folder` | 328 | 372 | 参考图文件夹（折叠高 98） |
| `note` | 272 | 162 | 便签 |
| `chat` | 272 | 400 | AI 对话 |
| `video` | 310 | 438 | 视频 |
| `audio` | 310 | 370 | 语音 |

来源：`canvas-graph.ts:27-55`。默认尺寸是布局与端口坐标的一部分，Rust UI 应保持一致或明确记录差异。

### 5.2 连接白名单

来源：`canvas-graph.ts:57-74`。

| from \ to | 允许 |
| --- | --- |
| `prompt` | generator, compositor, image, chat, video, audio, storyboard |
| `storyboard` | shot-list |
| `shot-list` | generator, video, audio |
| `generator` | image |
| `compositor` | image |
| `image` | generator, compositor, layer-split, reference-folder, video |
| `layer-split` | image |
| `reference-folder` | generator, compositor, video |
| `note` | 无 |
| `chat` | prompt, generator, audio, storyboard |
| `video` | image |
| `audio` | 无 |

创建连线时额外规则（`canvas-graph.ts:107-129`）：

1. 不允许自连；
2. 两端节点必须存在；
3. 类型必须在白名单；
4. `image` 未完成（无 `imageFileName`）不能作为参考图连接，但连到 `layer-split` 例外；
5. `layer-split` 只能有一个入边；
6. 不允许重复边；
7. 不允许有向环（DFS 检测）。

失败时必须返回可读原因，文案示例：`节点不能连接到自身`、`图片生成或导入完成后才能作为参考图连接`、`一个图层拆分节点只能连接一张源图片`、`连接会形成循环`。

### 5.3 图操作不变量

- 删除节点同时删除关联连线（`canvas-graph.ts:142-147`）
- 复制节点生成新 ID（`{type}-{uuid}`），不复制 `generationBatchId/Index`；选中集合内的连线重建（`canvas-graph.ts:149-186`）
- 参考图文件夹至少 2 张不同图片、最多 50 张；只允许图片节点；组成后替换原图片节点与相关入边，保留对 generator/compositor/video 的出边（`canvas-graph.ts:188-253`）
- 工作流按拓扑序执行；上游失败则下游标 `skipped`；重试只针对 `failed/skipped`（`InfiniteCanvas.tsx:1930-1990`）
- 自动整理/撤销/框选等属于 UI 行为，不进入磁盘契约；但任何文档变更都必须走同一 `updatedAt` 更新
- 阶段 3 的图操作、保存与重开用例见 §14.3；图规则失败统一 `INVALID_INPUT`，UI 需要具体原因时调用 `validate_connection`。

## 6. 错误契约

### 6.1 信封

所有主进程接口统一返回（`desktop.ts:40-47`）：

```ts
type DesktopResult<T> =
  | { ok: true; value: T }
  | {
      ok: false
      error: {
        code: DesktopErrorCode
        message: string
        detail?: DesktopErrorDetail   // 可选；旧实现不提供
        context?: DesktopErrorContext // 阶段 3 新增；可选、可忽略
      }
    }

type DesktopErrorDetail =
  | 'MODEL_NOT_CONFIGURED'
  | 'PROVIDER_NOT_CONFIGURED'
  | 'KEY_DECRYPT_FAILED'
  | 'UNSUPPORTED_IMAGE_SIZE'
  | 'RESPONSE_TOO_LARGE'
  | 'STORAGE_WRITE_FAILED'

// 阶段 3 新增的结构化冲突上下文；只用于协调，不是新的错误码。
type DesktopErrorContext =
  | { kind: 'revision'; expected: number; current: number }
  | { kind: 'config_revision'; expected: number; current: number }
  | {
      kind: 'task_input_changed'
      taskId: string
      attempt: number
      state: 'queued' | 'running'
      activeInputRevision: string
      requestedInputRevision: string
    }
  | {
      kind: 'media_limit'
      modality: 'image' | 'video'
      modelKey: string
      limit: number
      actual: number
    }
```

- 业务失败不抛异常到 renderer；用户取消对话框也返回 `ok:false`，`code:'CANCELLED'`
- `message` 是可直接展示的中文文案；Rust 可用英文内部错误，但 IPC/UI 边界必须映射为中文
- **稳定契约是 `code`（及可选的 `detail`），不是 `message`**；测试断言码，不断言完整文案
- `detail` 只用于同一 `code` 下 UI 需要区分操作的场景；未提供时必须能只按 `code` 降级展示
- `detail` 已由 plan §5.1 D11 批准：仅用于原生用例在同一 `code` 下细分；首批枚举固定为上方 6 项；未知或缺省 `detail` 必须按 `code` 降级；禁止把远端任意错误文本当 `detail`；React 保留分支与旧磁盘格式不改，Rust UI 不得依赖它做唯一判断
- `context` 是阶段 3 为修订/配置/任务协调新增的**可选附加字段**，不替代 `code`/`detail`；未知 `kind` 必须忽略并按 `code`/`detail` 降级。UI 不得因为缺少 `context` 就无法展示错误；只有需要“当前修订/当前任务”时才读取它。`STORAGE_CONFLICT` 的 `context` 不写入磁盘，也不进入 `message`
- `context` 只包含修订号、任务身份与上限数字，不含提示词、密钥、绝对路径或远端原文；不能把它当第二套错误码

### 6.2 错误码表（25 个，冻结）

| code | 触发场景 | 重试语义（由操作决定） |
| --- | --- | --- |
| `CANCELLED` | 用户取消对话框 | 不可重试，UI 静默 |
| `INVALID_INPUT` | 参数缺失/越界/格式错误 | 修正后重试 |
| `INVALID_FILE` | 项目/图片格式无效、超大 | 换文件 |
| `NOT_FOUND` | 历史/视频/语音/图片/最近项目不存在 | 刷新列表 |
| `IO_ERROR` | 读写/迁移/导出/剪贴板失败 | 视情况重试 |
| `STORAGE_CONFLICT` | 迁移目标已含数据；文档/配置修订号过期；同节点任务已有运行中且输入已变化 | 刷新到当前修订/任务后重试；冲突必须不写目标；不得静默吞掉不同内容 |
| `UNAUTHORIZED` | IPC 发送方未通过校验 | 不可重试 |
| `ENCRYPTION_UNAVAILABLE` | 系统安全存储不可用 | 不可重试，提示用户 |
| `PROVIDER_ERROR` | 通用服务商配置/请求错误 | 视情况 |
| `PROVIDER_NETWORK` | 无法建立连接 | 可重试/可降级 |
| `PROVIDER_DNS` | 域名解析失败 | 可重试/可降级 |
| `PROVIDER_CONNECTION_REFUSED` | 拒绝连接 | 可重试/可降级 |
| `PROVIDER_CONNECTION_CLOSED` | 对端提前断开 | 可重试/可降级 |
| `PROVIDER_TLS` | 证书/TLS 失败 | 按 7.3 分模态：仅图片默认路由可跳过候选；视频/语音/文本/视觉不降级；任何情况下不放宽证书校验 |
| `PROVIDER_TIMEOUT` | 本地超时 | 可重试/可降级 |
| `PROVIDER_AUTHENTICATION` | 401/403 | **不降级** |
| `PROVIDER_RATE_LIMIT` | 429/额度 | 可重试/可降级 |
| `PROVIDER_REMOTE` | 上游 4xx/5xx/业务拒绝 | 5xx 可降级，4xx 不降级 |
| `PROVIDER_INVALID_RESPONSE` | JSON/结果格式不符 | 可重试/可降级 |
| `UPDATE_NETWORK` | 更新检查网络失败 | 可重试 |
| `UPDATE_TIMEOUT` | 更新检查超时 | 可重试 |
| `UPDATE_RATE_LIMIT` | GitHub 限流 | 稍后重试 |
| `UPDATE_REMOTE` | GitHub 异常响应 | 重试 |
| `UPDATE_INVALID_RESPONSE` | Release 数据非法 | 不可重试 |
| `UNSUPPORTED_PROVIDER` | 适配器不支持该模态 | 换模型/服务商 |

来源：`desktop.ts:13-39`。内部 service 错误码到 desktop 码的映射见 `index.ts:152-208`。

### 6.3 错误处理规则

1. 不允许 `catch {}` 后返回成功；当前存在的少数静默路径（如自动保存 `void`）属于已知缺口，Rust 必须补齐“失败可见”。
2. 远端错误消息必须清洗：去 `\r\n\t`、trim、截断（图片 500、连接测试 300、语音 500）。
3. 错误消息不得包含 API Key、Authorization、完整请求体、本地绝对路径中的用户名（路径可保留到数据根级别）。
4. 同一失败在 UI 上必须可区分：配置缺失、鉴权失败、尺寸不支持、超时、断网、上游拒绝；禁止 UI 解析 `message` 文本分支，必须用 `code` 与可选 `detail`。
5. 生成任务失败必须落盘为节点 `generationStatus:'failed'` + `generationError`（≤1000），供重试与重启恢复。
6. 旧实现的映射差异单独标注，Rust 可以按 6.4 采用更精确的 `detail`，但不得把 `code` 改成旧值之外的未定义值。

### 6.4 UI 场景 → code/detail 映射（R3）

| UI 场景 | code | detail | UI 处理 |
| --- | --- | --- | --- |
| 没有默认模型、模型未启用或不可用 | `PROVIDER_ERROR` | `MODEL_NOT_CONFIGURED` | 引导到模型设置；不重试 |
| 服务商停用、未保存 Key | `PROVIDER_ERROR` | `PROVIDER_NOT_CONFIGURED` | 引导到服务商设置；不重试 |
| 已保存 Key 无法解密 | `PROVIDER_ERROR` | `KEY_DECRYPT_FAILED` | 提示重新保存 Key；不尝试其他凭据变体 |
| 系统安全存储不可用（新增/更新 Key） | `ENCRYPTION_UNAVAILABLE` | — | 禁用保存，说明原因 |
| 显式模型不支持所选尺寸 | `INVALID_INPUT` | `UNSUPPORTED_IMAGE_SIZE` | 高亮尺寸控件，要求重选；不降尺寸、不换模型 |
| 默认路由所有候选都不支持该尺寸 | `INVALID_INPUT` | `UNSUPPORTED_IMAGE_SIZE` | 提示当前尺寸无可用模型 |
| 远端 HTTP 响应体超限 | `PROVIDER_INVALID_RESPONSE` | `RESPONSE_TOO_LARGE` | 提示服务商返回异常，可重试 |
| 项目/画布文件超过 20 MB | `INVALID_FILE` | — | 提示文件过大，不覆盖原文件 |
| 自动保存或项目保存失败 | `IO_ERROR` | `STORAGE_WRITE_FAILED` | 显示“未保存/保存失败”，可重试；只有当前文档修订号的落盘确认才清除未保存标记 |
| 迁移目标已有数据 | `STORAGE_CONFLICT` | — | 要求换目录，原目录不变 |
| 用户取消文件对话框 | `CANCELLED` | — | 静默，不报错 toast |
| 媒体文件或历史记录不存在 | `NOT_FOUND` | — | 刷新列表或显示占位 |
| TLS 证书校验失败 | `PROVIDER_TLS` | — | 仅图片默认路由可继续尝试下一候选；其他模态停止；任何情况下不放宽证书校验 |
| 适配器不支持该模态 | `UNSUPPORTED_PROVIDER` | — | 换模型/服务商 |
| 更新检查网络/超时/限流/非法响应 | `UPDATE_*` | — | 分别提示，详情页可重试 |

旧实现差异：尺寸不支持当前映射为 `PROVIDER_ERROR`（`index.ts:168-172`），自动保存失败当前是 `IO_ERROR` 且无 `detail`。Rust 目标按本表执行；React 分支保持不变，不做回改。

## 7. 模型适配与降级契约

### 7.1 标识

- `adapterId`：`openai` / `openai-sub2api` / `apimart` / `volcengine` / `minimax`
- 模型 key：`{providerId}:{remoteModelId}`（`models.ts:91-93`）
- Provider `id` 由创建时生成 UUID；内置 provider 的旧 ID（如 `openai-sub2api`）在迁移中保留
- 模型目录是代码常量（`models.ts:264-469`），没有远程目录文件；Rust 必须从同一份数据源生成，避免双维护漂移

### 7.2 能力矩阵

| 适配器 | 图片 | 视频 | 语音 | 对话/提示词/分镜 | 视觉分析 |
| --- | --- | --- | --- | --- | --- |
| `openai` | ✓ | ✗ | ✗ | ✓ | ✓ |
| `openai-sub2api` | ✓ | ✗ | ✗ | ✓ | ✓ |
| `apimart` | ✓ | ✓ | ✓ | ✓ | ✓ |
| `volcengine` | ✓ | ✓ | ✗ | ✓ | ✓ |
| `minimax` | ✓ | ✓ | ✓ | ✓ | ✓ |

来源：`image-generation-service.ts:69-106`、`video-generation-service.ts:41-73`、`audio-generation-service.ts:40-55`、`text-generation-service.ts:168-179`、`image-layer-analysis-service.ts:236-247`。

### 7.3 解析与降级算法

```text
keys = requestedModelKey ? [requestedModelKey] : modelRoutes[kind].modelKeys
if keys is empty -> MODEL_NOT_CONFIGURED
for each key:
  model = find(key)
  require model.kind == kind, model.enabled, model.available
  provider = find(model.providerId)
  require provider.enabled
  credential = resolveNativeCredential(provider.id)   // Rust 目标：原生命名空间按 secretRef 取
  if credential missing -> PROVIDER_ERROR + detail PROVIDER_NOT_CONFIGURED（不降级）
  if credential decrypt fails -> PROVIDER_ERROR + detail KEY_DECRYPT_FAILED（不降级）
  try:
    return run(model, provider, credential)
  catch e:
    if requestedModelKey: throw e               // 显式模型绝不切换
    if is_last(key): throw e
    if !retryable(kind, e): throw e             // 鉴权/参数错误不降级
    continue
```

**旧密文路径与 Rust 目标路径必须分开写**：

- 旧实现对照（只用于理解 React 行为）：从 `provider.encryptedApiKey` 用 Electron `safeStorage` 解密（`app-state.ts:419-439`）。
- Rust 目标：**不把旧 `encryptedApiKey` 作为默认凭据**，按 `secretRef` 从原生命名空间取凭据；旧字段原样保留供 React 回退。若阶段 2 互操作验证证明可解密，只能作为显式迁移开关，失败时保留旧字段并提示重新配置。
- 两条路径不得混用：不允许“先试旧密文、失败再用原生凭据”，否则会产生无法解释的鉴权失败和重试。

来源：`model-routing.ts:26-56,62-99`。

降级判定（按服务）：

| 模态 | 可降级错误 |
| --- | --- |
| 图片 | NETWORK / DNS / CONNECTION_REFUSED / CONNECTION_CLOSED / TLS / TIMEOUT / RATE_LIMIT / REMOTE(5xx 或未知) / 尺寸不支持 |
| 视频 | NETWORK / TIMEOUT / RATE_LIMIT / REMOTE(5xx 或未知) |
| 语音 | 同视频 |
| 文本 | NETWORK / TIMEOUT / RATE_LIMIT / REMOTE(5xx 或未知) |
| 视觉 | 同文本，另加 INVALID_RESPONSE 与 REMOTE 400/404/415/422（模型不支持图片输入时换模型） |

TLS 只有图片默认路由的候选跳过项，不代表放宽证书校验；视频、语音、文本、视觉遇到 TLS 失败直接停止。`REMOTE` 的状态判定：`httpStatus === undefined || <400 || >=500` 视为可降级（`model-routing.ts:58-60`）；401/403 走鉴权错误，永不降级。

尺寸契约（`image-generation-service.ts:66-68`、`models.ts:496-554`）：

- 显式模型不支持请求尺寸 → `INVALID_INPUT` + detail `UNSUPPORTED_IMAGE_SIZE`，**不自动降分辨率、不换模型**（旧实现为 `PROVIDER_ERROR`，Rust 目标按 6.4 精确化）
- 默认路由下，当前候选不支持尺寸 → 跳过该候选继续；所有候选都不支持 → `INVALID_INPUT` + detail `UNSUPPORTED_IMAGE_SIZE`
- `auto` 仅 GPT Image 2 / 2.5 支持
- 未知模型只支持 `1024x1024`

### 7.4 协议端点与超时

| 适配器 | 图片 | 视频 | 语音 | 文本/视觉 |
| --- | --- | --- | --- | --- |
| `openai` | `POST {base}/images/generations`；有参考图 `POST /images/edits`（multipart） | ✗ | ✗ | `POST /responses`，失败再 `POST /chat/completions` |
| `openai-sub2api` | 同上；候选顺序 `{base}/v1/...` → `{base}/...` | ✗ | ✗ | 同上，先 `/v1` 再直连；Responses 失败回退 Chat |
| `apimart` | `POST {base}/images/generations` → `GET {base}/tasks/{id}?language=zh` 轮询 | `POST /videos/generations` → 同一任务接口 | `POST /audio/speech`（WAV） | `POST /api/v1/chat/completions` → 兼容 `/v1/chat/completions` |
| `volcengine` | `POST {base}/images/generations`（JSON，`image[]`） | `POST /contents/generations/tasks` → `GET /contents/generations/tasks/{id}` | ✗ | `POST {base}/chat/completions` |
| `minimax` | `POST {base去 /v1}/v1/image_generation` | H3：`POST /v2/video_generation` → `GET /v2/query/video_generation/{id}`；旧版：`POST /v1/video_generation` → `GET /v1/query/video_generation?task_id=` → `GET /v1/files/retrieve?file_id=` | `POST {base}/v1/t2a_v2` | `POST {base}/chat/completions` |

来源：`openai-compatible-endpoints.ts`、`apimart/endpoints.ts`、`image-generation-client.ts:53-320`、`video-generation-client.ts:52-228`、`audio-generation-client.ts:51-176`、`prompt-optimization-client.ts:150-211`。

超时与体积上限：

| 项 | 值 | 依据 |
| --- | --- | --- |
| 图片请求 | 180 s | `image-generation-client.ts:10` |
| 图片响应体 | 40 MB | 同上 `:12` |
| 单张图片 | 25 MB | 同上 `:13` |
| 参考图 | 16 张 / 45 MB | `app-state.ts:69-70` |
| 文本请求 | 120 s；响应 2 MB | `prompt-optimization-client.ts:8-11` |
| 视频任务 | 20 min；轮询 10 s（火山/MiniMax）、5 s（APIMart） | `video-generation-client.ts:13-14`、`src/main/infrastructure/apimart/client.ts:9-10` |
| 视频响应体 | 2 MB JSON / 300 MB 文件 | `video-generation-client.ts:10-11` |
| 语音请求 | 180 s；响应 100 MB；文件 50 MB | `audio-generation-client.ts:8-10` |
| APIMart 语音文本 | ≤4096 字符 | `audio-generation-client.ts:54-60` |
| 连接测试 | 15 s；响应 2 MB；模型最多 500 | `provider-client.ts:9-12` |
| 媒体下载 | 重定向 ≤4 跳 | `image-generation-client.ts:14` |

### 7.5 协议细节（必须保留）

- OpenAI 图片：GPT Image 系不发送 `response_format`；sub2api 的非 GPT Image 模型发送 `b64_json`（`image-generation-client.ts:440-443`）
- 参考图在 OpenAI 走 multipart `image[]`；在火山/MiniMax 走 JSON/data URL
- MiniMax 图片：`aspect_ratio` + `subject_reference`（≤9）
- APIMart 图片：按比例映射 `size` + `resolution`（1K/2K/4K）
- 视频选项按模型归一化：H3 只接受 768P/2K；Hailuo 6/10 秒，10 秒固定 768P；参考图上限 H3=9、Hailuo=1、其他=12（`video-generation-service.ts:41-50,116-145`）
- MiniMax 语音：hex 音频、`output_format:'hex'`、32 kHz/128 kbps/mp3/单声道；base_resp 非 0 视为失败
- 分镜：模型必须返回恰好 N 个 JSON 镜头；解析失败为 `PROVIDER_INVALID_RESPONSE`
- 视觉分析：坐标基于分析图，需按 source/analysis 比例缩放并 clamp 到源图边界

## 8. 密钥与隐私边界

### 8.1 存储与访问

- 旧实现：`encryptedApiKey` 是 OS 安全存储密文的 base64，不是明文；磁盘上不得出现原始 key
- 旧实现加密：`safeStorage.encryptStringAsync` → base64（`app-state.ts:1856-1861`）
- 旧实现解密：`safeStorage.decryptStringAsync`；旧 v0 密文回退同步 `decryptString`；`shouldReEncrypt` 时写回新密文（`app-state.ts:419-439`）
- 安全存储不可用时新增 key 抛 `ProviderSecretUnavailableError` → `ENCRYPTION_UNAVAILABLE`
- 对外 ProviderConfig 只有 `hasApiKey: boolean`；renderer/preload 永远拿不到密文或明文（`app-state.ts:1689-1706`）
- 密钥只在发起 AI 请求前于主进程内解密，随请求头 `Authorization: Bearer …` 使用；不得缓存到日志、错误对象或页面状态

### 8.2 迁移红线（plan §5.1 D5）

- 不承诺 Electron `safeStorage` 与 Rust 侧实现可互相解密；必须用合成密文单独验证（见验收 A7）
- **旧字段不动**：原有 `model-config.json` 的 `encryptedApiKey` 原样保留；Rust 的新凭据写入操作系统安全存储的原生应用命名空间，原生配置只保存非敏感引用（如 `secretRef`），不得把 Rust 新密文覆盖进旧字段。
- 验证失败时：UI 标记“需要重新配置 API Key”，提供重新输入入口；不得自动导出、解密后打印或改写为明文。
- 不得为了“兼容”把 `encryptedApiKey` 改成明文或空字符串。
- 删除 provider 时删除对应密文；清除 key 时删除密文字段并重置连接状态。原生命名空间中的新凭据按同一生命周期清理。
- 回退语义：旧密文未被覆盖时，React 分支仍可用原 Key；Rust 中新配置的 Key 在回退 React 后需要重新配置，必须在产品文案中说明。
- **旧密文的运行时语义**：导入旧配置后，Rust 读到 `encryptedApiKey` 只把它当作“React 回退副本”，不得当作可用凭据。`hasApiKey` 必须区分“共享配置里有密文”和“原生命名空间有可用凭据”；后者为 false 时 UI 显示“需要重新配置”，调用前直接返回 `PROVIDER_NOT_CONFIGURED`，不得用旧密文尝试解密（会白等一次失败）。
- 同一 provider 在旧字段与原生命名空间各有一份 Key 时，Rust 必须只使用自己命名空间中的有效凭据；旧字段只作为“回退兼容副本”，不得自动迁移或回写。

### 8.3 日志脱敏

第 1 阶段旧实现**没有任何日志**（`src/main` 中无 logging 调用）。Rust 首期必须新增结构化日志，但至少满足：

- 禁止记录：`Authorization`、`apiKey`、`encryptedApiKey`、完整请求/响应体、系统剪贴板内容
- 提示词/文本可记录长度或哈希，默认不记录正文
- 本地路径允许记录到数据根级别；用户主目录用户名建议脱敏
- 日志文件放在 `userData/logs/` 或平台等价位置，不写入数据根，避免被“存储统计”计入用户数据

## 9. 原子写与并发契约

### 9.1 JSON 写入

现实现（`json-store.ts:16-29`）：

1. `mkdir -p` 目标目录；
2. 同目录创建 `.${uuid}.tmp`；
3. 写入 `JSON.stringify(value, null, 2) + "\n"`，mode `0600`；
4. `rename(temp, target)`；
5. 异常时删除临时文件并抛出。

约束：

- 临时文件必须与目标同目录、同文件系统，保证 rename 原子性
- 不允许多个写者同时写同一文件；`JsonFileStore` 用每文件 Promise 队列串行化（`json-store.ts:37-101`）
- 现有实现**没有 fsync**；掉电/系统崩溃可能丢失最近一次写入。阶段 3 裁决：文档显式保存（含自动保存的落盘）、模型配置、任务表、布局清单/定位与新增受管媒体采用 `DURABLE`（文件 fsync + 目录 fsync）；`LEGACY_COMPATIBLE` 不再作为这些关键文件的默认。没有目录 fsync 的平台不得返回 `Synced`，必须返回耐久性未知结果或后续实现提供等效保证（见 §14.3.1、§14.3.4）
- 读取只把 `ENOENT` 当作空；JSON 损坏会抛出 → IPC `IO_ERROR`。Rust 不得自动重置为空文件；建议保留原文件并提示用户，是否备份/恢复由后续任务决定
- **提交状态（开阳阶段 2 评审裁决）**：`AtomicWriteError::BeforeReplace` 表示尚未替换目标，旧内容保持；`AfterReplace` 表示 rename 已发布新内容，后续目录同步失败，耐久性未知。上层必须保留 `target_replaced()` 信息，不能将后一种情况描述为“目标未变”，也不能不核对修订号便回滚或重复执行跨文件业务。公共错误码仍为 `IO_ERROR`，不扩展画布 schema；保存用例需依据提交状态显示准确结果。不支持目录同步的平台不得声称已达到相同掉电耐久性保障。保存状态机、修订号与四类结果见 §14.3.4。

### 9.2 进程内并发

- `AppState` 初始化是一次性 Promise barrier；所有存储操作先等待初始化
- 数据目录迁移期间，所有业务操作等待迁移完成（`withStorageOperation` / `waitForIdleOperations`）
- 不同文件之间没有跨文件事务；初始化时的写入顺序有意保证“先模型配置、后偏好”，避免迁移丢 key（`app-state.ts:1423-1429`）
- 单进程假设是当前设计前提；Rust 必须通过单实例锁或数据根锁保证 I1，禁止双开写同一目录

### 9.3 数据目录迁移

（`app-data-layout.ts:153-215`、`app-state.ts:1469-1517`）

1. 解析源/目标真实路径；相同则无操作；
2. 源与目标互为父子目录 → `INVALID_TARGET`；
3. 目标已存在任一受管条目（manifest/7 个目录）→ `TARGET_CONFLICT`；
4. 在目标下建 staging 目录，逐项复制并校验字节数与文件数；
5. 在 staging 里补齐布局；
6. 再次检查目标冲突，然后把各条目 rename 到目标；
7. 成功后删除 staging 和源目录受管条目；失败则回滚已 rename 的条目并删除 staging；
8. 切换内存路径、重置 store 缓存、写定位文件；失败恢复旧路径并清理目标。

注意：迁移会保留目标根目录本身（可能是用户自建目录），只清理受管条目。

### 9.4 存储统计

（`app-data-layout.ts:231-254,294-307`）

- 按 `projects/history/library/resources/settings/database/cache` 分类，其余归 `other`
- 符号链接不跟随：按 1 个文件、自身 size 计入
- 缺失目录计 0；统计失败不抛出
- Rust 统计结果要与旧值可比，避免设置页数字跳变

## 10. 任务生命周期契约

### 10.1 现状（Electron 基线）

- 任务由 renderer 拥有；主进程只做单次请求/响应，不持有任务表
- 图片队列最多 4 并发（`InfiniteCanvas.tsx:238`）；节点状态 `queued → generating → succeeded|failed`
- 单次图片生成最多 50 张（提示词 × 每词 1–4 张展开后）
- 失败写 `generationError`（≤1000）并提示；任务与节点/文档绑定，切画布或删节点后结果丢弃
- 视频/语音节点也使用 `queued/generating/succeeded/failed`，但请求阻塞最长 20 分钟/180 秒
- 工作流状态 `idle/running/succeeded/failed/skipped`，按拓扑序执行，支持“重试失败/跳过节点”
- **没有取消**；关闭应用后不会恢复远端任务
- 重启加载时把中断的 `queued/generating` 与 `workflowStatus:'running'` 标为失败（见 4.4）

### 10.2 目标契约（后续阶段实现，接口先冻结）

任务记录最小字段：

```json
{
  "taskId": "66666666-6666-4666-8666-666666666666",
  "kind": "video",
  "documentId": "33333333-3333-4333-8333-333333333333",
  "nodeId": "video-task-fixture",
  "batchIndex": 0,
  "state": "queued",
  "attempt": 1,
  "inputRevision": "input-v1:sha256:0000000000000000000000000000000000000000000000000000000000000000",
  "deadlineAt": "2026-01-01T00:20:00.000Z",
  "providerId": "fixture-provider",
  "adapterId": "volcengine",
  "modelKey": "fixture-provider:doubao-seedance-2-0-260128",
  "remoteModelId": "doubao-seedance-2-0-260128",
  "executionMode": "mock",
  "routeCandidateIndex": 0,
  "executionStarted": false,
  "providerTaskId": null,
  "pollKind": "volcengine-task",
  "durabilityWarning": false,
  "errorCode": null,
  "errorDetail": null,
  "errorMessage": null,
  "createdAt": "2026-01-01T00:00:00.000Z",
  "updatedAt": "2026-01-01T00:00:00.000Z"
}
```

状态机：

```text
queued -> running -> succeeded
   |         |  \-> failed
   |         \----> cancelled
   \--------------> cancelled
running --(重启/崩溃)--> interrupted --(有 providerTaskId)--> running(恢复轮询)
                                     \--(无 providerTaskId)--> failed
```

**兼容红线**：`cancelled` 是任务层状态，**不写入画布文档的 `generationStatus`**。当前 `version=1` 只允许 `queued/generating/succeeded/failed`（`canvas-document.ts:161`），写入 `cancelled` 会让 React 分支的 `isCanvasDocument` 拒绝整份文档，直接破坏保留分支回退。取消后的持久化表达见 D7。

**任务状态 → 节点可见状态映射（R2）**：

| 任务表状态 | 画布节点 `generationStatus` | 节点 `generationError` | UI 可见状态 |
| --- | --- | --- | --- |
| `queued` | `queued` | — | 排队 |
| `running` | `generating` | — | 生成中 + 已用秒数 |
| `succeeded` | `succeeded` | — | 成功 / 可播放 |
| `failed` | `failed` | 具体错误（≤1000） | 失败 + 文案 + 重试 |
| `cancelled` | `failed` | 固定文案“已取消” | 通过任务表 join 显示“已取消”；任务表缺失时降级为失败 |
| `interrupted` | `failed` | “应用关闭后生成任务已中断，请重新生成” | 通过任务表 join 显示“已中断”，否则失败 |

UI 判定“已取消/已中断”**不得解析 `generationError` 文本**，必须用 `documentId + nodeId` 关联任务表；任务表清理后只显示失败。工作流取消同理：`workflowStatus` 不扩 `cancelled`，写 `failed` + `workflowError:'已取消'`，由任务表保留取消事实。

要求：

1. 任务 ID 幂等：同一 `documentId + nodeId + batchIndex` 不允许并发创建两个活动任务；只有**有效输入快照相同**（含 `inputRevision` 与路由身份）时，重复提交才返回现有任务。输入已改变时不得静默返回旧任务，返回 `STORAGE_CONFLICT` 并带结构化 `task_input_changed` 上下文；调用方须先取消再重试。每个新 `attempt` 分配新 `taskId`。同一节点上的多图身份必须按 `batchIndex` 区分，用户请求 4 张图不是重复提交；原React一图一结果节点的接法中，可以每节点固定 `batchIndex=0`，由不同 `nodeId` 区分四个独立任务。`batchIndex` 不是重试次数，终态后重试原键由核心分配新 `attempt/taskId`；此为既有复合键语义澄清，不改API或存储格式。
2. 取消只承诺“停止本地执行/等待 + 阻止迟到回写”：上游接口不支持撤销时，不承诺远端停止或不再计费。若请求已发送但未取得 `providerTaskId`，重启后记录“提交结果不确定”，不得自动重发 POST；人工重试前必须让调用方知道可能已提交。
3. 重启恢复：只有具备 `providerTaskId` 的视频任务可恢复轮询；图片/文本/语音无远端任务 ID 时标记 `interrupted` 并允许重试。恢复只查询原任务，不重新创建任务。
4. 成功写入顺序：媒体文件 → 历史 → 节点状态；历史失败删除媒体并标记失败。
5. **持久化位置（plan §5.1 D2）**：`{nativeRoot}/tasks/generation-tasks.json`，带自身 `schemaVersion`；**不能放 `cache/`**，清缓存不得破坏恢复能力。提交前登记任务，取得远端 ID 立即原子持久化；取消/完成是持久状态，不能用“统一标失败”替代恢复验收。
6. 任务并发：图片 4、视频/语音各自独立上限；工作流整体串行，避免同一节点重复执行。
7. 任务状态是 UI 可见契约；失败必须能定位到错误码。
8. **结果身份校验（R4）**：任何任务结果写回前，必须在同一串行边界内校验 `taskId` 存在且仍为 `running`、`documentId` 与 `nodeId` 仍存在、`attempt` 等于任务当前代次、`inputRevision` 等于**任务记录中当前候选**的摘要（不是重新读取节点表单得到的摘要）、`batchIndex` 匹配、`routeCandidateIndex`/`remoteModelId`/`executionMode` 与任务记录一致，且任务未被取消或替代。任一不匹配 → 丢弃结果：不写节点、不写历史、不更新任务；只可清理独占未发布的临时媒体，已发布最终媒体保留（阶段 4 引用保护 GC）。取消后到达的响应按同一规则丢弃。校验与回写不得拆成两个临界区。
9. **恢复字段**：任务表至少保留 `providerId`、`adapterId`、`modelKey`、`remoteModelId`、`executionMode`、`routeCandidateIndex`、`providerTaskId` 与轮询类型，保证重启后能只读查询远端状态并拒绝旧候选回写；不得持久化提示词正文或明文密钥。
10. **任务表契约**：`tasks/generation-tasks.json` 使用独立 `schemaVersion`，原子写；最高 attempt 保留、安全修剪、容量拒绝与发布确认协议见 §14.4.1，必须覆盖“重启后仍能显示已取消/已中断”的验收。任务表损坏时不得影响画布打开；记录诊断并返回 `INVALID_FILE`，不静默清空或按“无任务表”丢失恢复事实。
11. **输入摘要（plan §5.1 D12）**：`inputRevision` 格式固定为 `input-v1:sha256:<64 位小写十六进制>`。对经校验并补齐默认值的请求输入快照，按 RFC 8785 JCS 规范化为 UTF-8 后计算 SHA-256；对象键规范化，数组保持业务顺序，参考图不能转成集合或排序。快照包含模态、有效提示词、模型/服务商适配标识、尺寸/时长/比例/音色等实际请求参数及有序媒体标识；不含密钥、文案、节点位置和运行状态。禁止用普通 `JSON.stringify` 冒充 JCS；各模态投影与固定测试向量必须在阶段 3 编码前评审。节点输入改变后再次提交必须使用新 `attempt` 与新 `inputRevision`，旧结果不得覆盖。**稳定去重、逐模型参考上限和适配器参数归一化属于请求准备层；投影层不得再排序、去重或截断。媒体字节只读取一次，校验、`contentSha256` 与适配器输入必须来自同一份不可变准备结果。** 投影、JCS 规则与固定向量见 §14.1–§14.2；任务用例见 §14.4.1。

## 11. 合成样例与验收

### 11.1 合成 fixture 清单（不读真实数据）

| Fixture | 覆盖 |
| --- | --- |
| `prefs-v3.json` | 主题/强调色/收藏/存储目录 |
| `model-config-v8.json` | 2 provider、5 适配器、模型映射、3 候选路由、`BASE64_TEST_ONLY_CIPHERTEXT` 占位密文 |
| `recent-v1.json` | 托管项目 + 外部项目 + 失效项目 |
| `canvas-min.json` | 空画布 |
| `canvas-12-types.json` | 12 种节点各 1，合法连线 |
| `canvas-boundary.json` | 500 节点 / 1000 连线 |
| `canvas-invalid-*.json` | 501 节点、1001 连线、未知类型、非有限坐标、悬空连线、重复 ID |
| `history-library.json` | 同一图片同时被历史与图片库引用 |
| `resources.json` | 提示词 + 工作流快照 |
| `media/` | 1×1 PNG、最小 MP4/WAV 占位（不依赖真实生成） |

### 11.2 验收项

| 编号 | 验收 | 命令/证据 |
| --- | --- | --- |
| A1 | v8/v3/v1 读取后写回，已知字段逐一相等；无字段丢失或类型变化 | Rust 单元测试 + 解析后 JSON 对比 |
| A2 | 画布 12 类型、500/1000 边界可读写；非法文档在边界被拒绝且原文件不被覆盖 | fixture 测试 |
| A3 | 中断生成恢复：`queued/generating/running` → `failed`，错误文案存在 | fixture 测试 |
| A4 | 原子写：模拟写入中断只留 `.tmp`，目标文件保持旧内容 | 故障注入测试 |
| A5 | 引用保护：删除历史/图片库不删仍被画布/工作流引用的文件 | fixture 测试 |
| A6a | 显式模型不切换：请求带 `modelKey` 时，尺寸不支持/超时/5xx 都直接返回，不试下一候选、不降分辨率 | mock HTTP 测试 |
| A6b | 默认路由跳过：仅按 7.3 对该模态列出的可重试错误（图片含 DNS/拒连/断连/TLS/尺寸不支持）切下一候选；401/403、参数拒绝立即停止；全部失败返回最后错误 | mock HTTP 测试 |
| A7a | 旧密文路径：Rust 不默认解密旧 `encryptedApiKey`；无原生凭据 → `PROVIDER_ERROR` + `PROVIDER_NOT_CONFIGURED`，原生凭据解密失败 → `PROVIDER_ERROR` + `KEY_DECRYPT_FAILED`；旧字段保留，React 分支可继续解密 | 临时目录 + 合成密文 |
| A7b | 原生凭据路径：凭据写原生命名空间、配置只存 `secretRef`；重启后可用；不回写旧字段、不落明文 | 临时目录 + 合成凭据 |
| A7c | 密钥不经 IPC/renderer；日志无 key/Authorization；明文不落盘 | 日志与序列化检查 |
| A8 | URL 安全：http、内网 IP、重定向到内网、超体积响应全部拒绝 | mock HTTP 测试 |
| A9 | 任务取消/重启恢复：取消不进画布枚举；有 `providerTaskId` 只 GET 恢复；无 ID 不自动重发 POST | mock 慢响应 + 重启测试 |
| A10 | 数据目录切换：旧定位文件不被修改、staging 失败源目录不变、nativeRoot 提交后才切换 | 临时目录测试 |
| A11 | 画布额外字段 round-trip：支持版本内未知字段经 Rust 读入→保存仍存在；模型配置按已知字段规范化 | fixture 测试 |
| A12 | UI 子集：900×900 节点、zoom 0.1、720P 视频、pitch -10 读入后可保存，不被改写为 UI 范围 | fixture 测试 |
| A13 | 错误码+detail：6.4 表逐行命中；无 detail 时仅按 code 也能展示 | mock 测试 |
| A14 | 任务身份：`attempt/inputRevision/batchIndex/documentId/nodeId/routeCandidateIndex/executionMode` 任一不匹配的结果不写节点、不写历史；`inputRevision` 命中 D12 的 JCS 固定测试向量（§14.2） | 单元测试 |
| A15 | 任务表：位于 `{nativeRoot}/tasks/`、清缓存后仍可恢复、损坏不影响画布打开 | 临时目录 + 故障注入 |

### 11.3 测试纪律

- 全部使用临时目录和 mock HTTP，不调用真实付费接口，不读取真实密钥
- 不复制真实 `~/Library/Application Support/Draw Canvas`；如需样本，用合成 fixture 重建
- 断言错误码，不把中文文案写死为契约
- 迁移测试必须验证“失败后原目录仍可用”

## 12. 兼容矩阵与开放决策

### 12.1 兼容矩阵

| 维度 | Electron 旧实现 | Rust 目标 | 结论 |
| --- | --- | --- | --- |
| 数据根定位 | `draw-canvas-data-location.json` | 旧定位只读发现 + 独立 `nativeRoot`（D9） | 读取兼容，不写旧定位 |
| JSON schema | prefs 3 / model 8 / recent 1 / canvas 1 | 同 | 首期冻结 |
| 媒体文件命名 | UUID v4 + 白名单扩展名 | 同 | 必须兼容 |
| 原子写 | 临时文件 + rename，无 fsync | 关键文件 `DURABLE`（文件+目录 fsync）；`AfterReplace` 显式报告耐久性未知 | 行为增强；阶段 3 裁决 |
| 任务归属 | renderer 内存 | `{nativeRoot}/tasks/generation-tasks.json`（D2） | 架构变化，接口先冻结 |
| 密钥 | Electron safeStorage 旧字段 | 旧字段不动 + 原生安全存储新凭据（D5） | 不承诺直接解密 |
| 媒体播放 | 自定义协议流式 | 待验证 | 不引入本地 HTTP（除非评审） |
| 自动更新 | 仅检查 + 打开页面 | 待定 | 首期不做下载安装 |

### 12.2 已裁决事项（plan §5.1，2026-11-26 同步）

| 编号 | 裁决 | 对本契约的影响 |
| --- | --- | --- |
| D1 旧版本 | 核心纵切先支持 prefs v3 / model v8 / recent v1 / canvas v1；阶段 4 补齐现有源码支持的旧版本迁移，逐版本合成样例验证；不把“先用 Electron 升级一次”作为未说明前提 | 修订原 D1：不再“只做 v8”，但 v0–v7 在阶段 4 前不承诺 |
| D2 任务持久化 | `{nativeRoot}/tasks/generation-tasks.json`，独立 `schemaVersion`，不放 `cache/`；提交前登记，远端 ID 立即原子持久化；取消/完成为持久状态 | 10.2 已按此修订；A15 验收 |
| D3 字段与节点 | 既有 12 类中暂未实现交互的类型保留全部字段；支持版本内保留有界额外字段（如 `serde(flatten)`）；未知版本或未知节点类型拒绝可写打开 | 第 4 节已修订；画布额外字段保留、模型配置仍规范化 |
| D4 JSON 输出 | 不要求字节级一致；以解析后语义与媒体引用一致验收 | 11.2 A1 按语义比较 |
| D5 密钥回退 | 旧 `encryptedApiKey` 原样保留；新凭据写 OS 安全存储原生命名空间，原生配置只存非敏感引用；不覆盖旧字段、不退回明文 | 8.2 已按此修订；A7a–A7c 验收 |
| D6 媒体 | 先验证原生播放与 seek，再选择实现；不自动采用 HTTP 服务或嵌入式 WebView | 12.1 与 D6 保持开放 |
| D7 取消表达 | 任务层统一拼写 `cancelled`；旧画布四态不扩展，取消/不可恢复中断映射 `failed` + 既有错误字段；UI 由任务表显示细分状态 | 10.2 映射表、D7 已同步 |
| D8 保存错误 | 沿用 `IO_ERROR` 等既有公共码；保存上下文与状态机区分未保存/保存中/失败/成功，只有当前文档修订号的落盘确认才清除未保存标记 | 6.4 表已同步 |
| D9 数据切换 | 验证版与正式首次导入使用独立 `nativeRoot`；旧定位文件只读发现、不更新；流程为检测→只读校验→staging 复制→版本迁移/校验→提交原生定位；失败源目录不变；原目录是 React 回退依据，新内容不回写 | 3.2 已按此修订；A10 验收 |
| D10 模型目录 | 阶段 3 前从受版本控制的 `models.ts` 生成带来源提交/版本的目录产物供 Rust 使用并加一致性检查；禁止两份手抄能力表 | 7.1 保持“单一来源” |
| D11 错误细分 | 批准可选 `detail`，首批 6 项固定；`code` 用既有码；未知/缺省 detail 按 code 降级；禁止远端文本当 detail；React 与旧磁盘格式不改 | 6.1/6.4 已按此修订；A13 验收 |
| D12 输入修订号 | `input-v1:sha256:<64 位小写十六进制>`；RFC 8785 JCS 规范化后 SHA-256；快照含模态/有效提示词/模型与适配标识/实际参数/有序媒体标识，不含密钥、文案、节点位置和运行状态；禁止普通 `JSON.stringify` | 10.2 第 11 条已按此修订；A14 验收 |
| D13 原型身份与目录 | 原型标识 `com.ctexthuang.drawcanvas.native-preview`、显示名 `DrawCanvas Native Preview`；平台默认根见 3.2；阶段 2 用 `DRAW_CANVAS_NATIVE_DATA_DIR=.local-data/native-preview/`；locator 仅自身目录，与旧根相同/嵌套拒绝；安全存储命名空间含应用身份、数据根标识、providerId | 3.2 已按此修订；A10/A15 验收 |

### 12.3 仍待定事项

D11–D13 已裁决；阶段 3 第一、二轮评审裁决已并入 §14。D10 三项、最小 JCS 依赖集合和 model v8 + `_native` 形状已审定；仍待收口的是生成器/`--check` 实际产物、UI 字段对齐与共享 Rust 类型/文件归属。未冻结前不写业务代码。§14 的 D12 投影/JCS 固定向量与用例是编码前门禁，不是新的契约问题。

## 13. 交叉审查记录

审查对象：`docs/migration/feature-matrix.md`（摇光，v2.2，382 行）与 `docs/migration/plan.md`（开阳，含 §5.1 D1–D13 裁决，174 行）。审查人：天玑。只读审查，未修改他人文件。

### 13.1 对 `feature-matrix.md` 的审查

**结论（v2/v2.2 复核通过）**：K1–K4 已全部处理，G-A–G-I 已覆盖或明确委派给契约/验收；矩阵不再有阻塞项。页面、12 节点、连接规则、交互和失败路径可作为阶段 3–5 的验收底稿。开阳列出的三项中，`WorkflowAsset` 结构已由本契约 4.6 定稿；剩余设计稿与媒体方案评审属阶段 2/UI 范围，不在本契约内。

#### 13.1.1 对矩阵 §10.1 十项审查项的逐条结论（v2）

| # | 审查项 | 结论 |
| --- | --- | --- |
| 1 | 画布字段与节点 UI 字段一一对应 | 基本通过。矩阵 §4 未提 `generationBatchId/Index`、`videoPromptId`、`collapsed`、`imageLayerSource*`，这些是契约字段，建议补进 UI 状态矩阵；无多余必填 |
| 2 | `generationStatus` 状态机与中断恢复 | **已达成一致**：不扩画布四态；任务层 `cancelled/interrupted` 通过任务表映射，契约 10.2 已补表 |
| 3 | `workflowStatus` 五态与 skipped 条件 | 通过。与 `InfiniteCanvas.tsx:1930-1990` 一致 |
| 4 | 图片/视频/语音字段名 | 通过。注意区分 `referenceImageFileNames`（视频历史）与节点的 `imageFileNames`（参考图文件夹），不要混用 |
| 5 | 错误分类覆盖 §9 E 的 12 类 | **已解决（K4）**：矩阵 §9 E 已重写为 20 类 `code/detail` 场景表，与契约 6.4 逐行一致；含密钥、存储冲突、取消、NOT_FOUND、UPDATE_*、网络五细分 |
| 6 | 自动保存失败独立错误码 | **已达成一致**：沿用 `IO_ERROR` + 保存状态机（D8），不新增公共码；契约 6.4 已加 `STORAGE_WRITE_FAILED` detail |
| 7 | 取消与远端恢复的状态/持久化字段 | **已达成一致**：任务表 `{nativeRoot}/tasks/generation-tasks.json`，字段与恢复规则见 10.2（D2） |
| 8 | 媒体播放替代路径 | 通过方向。矩阵已把“P1 视频/语音依赖媒体验证”写死，但缺阶段 2 的可判定证据门槛（G-H） |
| 9 | 取消后迟到结果的代次/文档身份校验 | **已收进契约（R4）**：10.2 第 8 条增加 `attempt/inputRevision/batchIndex/documentId/nodeId` 全匹配与丢弃规则 |
| 10 | 错误分类与 plan §5.3 九类一一对应 | 通过。映射为：取消 `CANCELLED`；校验 `INVALID_INPUT/INVALID_FILE`；存储 `IO_ERROR/STORAGE_CONFLICT`；密钥 `ENCRYPTION_UNAVAILABLE`；网络 `PROVIDER_NETWORK/DNS/CONNECTION_*`；鉴权 `PROVIDER_AUTHENTICATION`；限流 `PROVIDER_RATE_LIMIT`；远端拒绝 `PROVIDER_REMOTE`；超时 `PROVIDER_TIMEOUT` |

#### 13.1.2 R1–R4 落地结果

| 编号 | 摇光意见 | 落地 |
| --- | --- | --- |
| R1 | 契约范围宽于 UI 时，读入不拒绝 | 已补 §4.8：UI 可暴露子集，读入按契约；A12 验收 900×900 / zoom 0.1 / 720P / pitch -10 |
| R2 | 节点级状态映射，不扩枚举 | 已补 10.2 映射表；`cancelled` 只进任务表，画布写 `failed` + 固定文案；UI 通过任务表 join 显示“已取消” |
| R3 | 未配置模型、尺寸不支持、响应过大缺映射 | 已补 6.1 可选 `detail` 与 6.4 表；新增 `MODEL_NOT_CONFIGURED/PROVIDER_NOT_CONFIGURED/UNSUPPORTED_IMAGE_SIZE/RESPONSE_TOO_LARGE/STORAGE_WRITE_FAILED` |
| R4 | 结果身份不匹配必须丢弃 | 已补 10.2 第 8 条：不写节点、不写历史、删除已下载临时媒体 |

#### 13.1.3 K1–K4 复核结果（v2）

| 编号 | 矩阵处理 | 复核 |
| --- | --- | --- |
| K1 | §6 与 §9 C19 按 D7 重写，统一 `cancelled`，画布四态不变，节点写 `failed` + `generationError:'已取消'`，UI 关联任务表 | 通过：与契约 10.2 映射表一致，不解析文案 |
| K2 | A1 改合成 `canvas-9n7e.json`，A2 用 `canvas-boundary.json`，全文声明样例合成 | 通过：不再引用真实 autosave |
| K3 | A3 拆成 0.05/10 可读入、0.049/10.01 `INVALID_FILE`、交互范围只约束用户操作 | 通过：与 `canvas-document.ts:303-311` 和契约 4.8 一致 |
| K4 | §9 E 改为 20 类 `code/detail` 表 | 通过：覆盖 25 码中的 UI 可见场景；与契约 6.4 无冲突 |

开阳本轮点名的三项也已落表：P0 最小模型配置入口（矩阵 §8 P0-6，出口改为“新建 → 配最小模型 → 生成 → 重开恢复”）、媒体删除引用保护（§9 A6，最后一个引用消失才删）、语义缩放只隐藏部分细节（§3 与 §9 C2，正文/输入不隐藏）。

#### 13.1.4 覆盖缺口处理状态

| 编号 | 状态 | 落点 |
| --- | --- | --- |
| G-A 模型/偏好/资源 round-trip 与密钥边界 | 部分委派 | 矩阵 A8 覆盖密钥边界；完整 round-trip 由契约 A1/A7/A11 负责 |
| G-B 原子写、引用保护、目录切换 | 已覆盖 | 矩阵 A6/A9 + 系统设置验收；契约 A4/A5/A10 |
| G-C 远端 URL 与媒体名校验 | 委派契约 | 契约 A8；矩阵不重复网络层断言 |
| G-D 模型降级语义 | 委派契约 | 契约 A6；矩阵只保留 UI 文案 |
| G-E 未来版本与损坏文件 | 已覆盖 | 矩阵 A7 + 契约 A2/A11 |
| G-F 更新检查与存储冲突 | 已覆盖 | 矩阵 E + 契约 A10 |
| G-G 任务取消与远端恢复 | 已覆盖 | 矩阵 C19/P3 + 契约 A9/A14/A15 |
| G-H 媒体平台证据 | 已覆盖 | 矩阵 §9 F 阶段 2 门槛 |
| G-I 日志脱敏 | 已覆盖 | 矩阵 G9 阶段 2 最小诊断 + 契约 8.3 |

### 13.2 对 `plan.md` 的审查（数据回退、密钥边界、任务恢复）

**一致项**：`React` 分支锚定原提交且不改历史；验证版用独立目录、不双写；旧密文不修改、不导出明文；未拿到远端任务 ID 不盲目重提；错误按码不解析文案；首期不引入 DB/云/本地 HTTP；媒体方案先验证再迁移；模型目录单一来源；平台以实测为准。阶段划分与功能矩阵对应。

**§5.1 裁决已解决此前五点**：

| 此前意见 | 裁决 |
| --- | --- |
| 回退矩阵缺失 | D1 明确阶段 1–3 只做现有 schema，阶段 4 补旧版本迁移；D9 明确原目录是 React 回退依据 |
| 重填 Key 会破坏回退 | D5 明确旧字段原样保留、新凭据进原生命名空间、不覆盖旧字段 |
| 任务恢复缺字段 | D2 + 任务记录最小字段，新增 `batchIndex` 与输入摘要要求 |
| 切换流程未定义 | D9 给出检测→只读校验→staging→校验→提交原生定位的完整流程 |
| 未知字段/未知节点策略 | D3 明确：12 类中暂未实现交互的节点保留字段；支持版本保留额外字段；未知版本/未知节点拒绝可写打开 |

本轮退回的 D11–D13 已同步：6.1/6.4 可选 `detail`、3.2 原型身份与隔离目录、10.2 第 11 条 `input-v1:sha256` + RFC 8785 JCS；验收 A6 拆成显式模型/默认路由，A7 拆成旧密文/原生凭据。

**仍需在实现中盯住的 6 点**：

1. **D3 双层模型**：画布走“原始 JSON 树 + 已知字段投影”，已知字段不得覆盖原字段。已纠正此前“旧实现都丢未知字段”的错误概括：画布 `saveAutosave` 直接写对象、不做字段白名单（`app-state.ts:586-605`），额外字段会被保留；只有模型配置归一化会丢字段（`app-state.ts:2023-2059`）。额外字段上限（建议 64 KB/32 层）需在实现评审定稿。
2. **D5 旧密钥的运行时语义**：Rust 读到旧 `encryptedApiKey` 时不能把它当作可用凭据。Provider 必须显示“需要重新配置”，直到原生安全存储中有该 provider 的 `secretRef`；旧字段只供 React 回退。否则 UI 会误报“已保存 Key”，一调用就失败。
3. **D2 任务目录**：`{nativeRoot}/tasks/generation-tasks.json` 是新增目录，不属于旧布局的七个受管目录；要明确它是否计入存储统计（建议 `other`）、是否进入备份、损坏时如何隔离。清缓存不得删除它。
4. **D9 导入完整性**：切换流程要覆盖 `history/library/projects/resources/settings` 与媒体文件；`tasks/` 不从旧目录导入。原生新增历史/媒体不会自动回写旧目录；“兼容项目导出”需要定义导出哪些内容，否则回退后看不到新作品。
5. **D10 目录产物**：阶段 3 前生成带来源提交与版本的 `model-catalog.json`，加入 TS 与 Rust 一致性检查；不能等到 P2 模型页再补。
6. **最小 tracing 提前**：plan 已把“错误码/阶段/任务标识/耗时”的最小脱敏诊断放到阶段 2，与契约 8.3 一致；完整日志体系仍留阶段 5。

### 13.3 需要三方裁决的事项

| 编号 | 事项 | 状态 | 建议 |
| --- | --- | --- | --- |
| J1 | 取消状态是否持久化到画布 | 已裁决（D7） | 不写画布枚举，任务层 `cancelled`，UI 由任务表显示 |
| J2 | 旧密钥互操作失败后的写入策略 | 已裁决（D5） | 旧字段不动，新凭据进原生命名空间 |
| J3 | 任务表位置与字段 | 已裁决（D2） | `{nativeRoot}/tasks/generation-tasks.json` |
| J4 | Rust 是否直接迁移 v0–v7 | 已裁决（D1） | 阶段 1–3 只做现有 schema，阶段 4 补旧版本 |
| J5 | 验收样例是否全部合成 | 已修正（矩阵 v2） | A1 改 `canvas-9n7e.json`，A2 用 `canvas-boundary.json`，全文声明合成 |
| J6 | 未知字段/未知节点策略 | 已裁决（D3） | 支持版本保留额外字段；未知版本/节点拒绝可写打开 |
| J7 | 自动保存失败是否新增错误码 | 已裁决（D8） | 不新增，`IO_ERROR` + 保存状态机 + 可选 detail |
| J8 | 错误信封是否增加可选 `detail` | 已裁决（D11） | 批准可选 detail；6.1/6.4 已同步，A13 验收 |
| J9 | `inputRevision` 表示 | 已裁决（D12） | `input-v1:sha256:<64 hex>` + RFC 8785 JCS；10.2 第 11 条已同步，A14 验收 |
| J10 | `nativeRoot` 默认路径/应用身份 | 已裁决（D13） | 原型身份与平台根见 3.2；阶段 2 用隔离目录环境变量 |
| J11 | `WorkflowAsset` 结构 | 已由本契约定稿（4.6） | 保留 `nodes` 派生字段与可选 `document`，不改 JSON 结构 |

### 13.4 本文件据此修订（2026-11-26）

- 按 plan §5.1 同步 D1–D10 裁决：任务表改到 `{nativeRoot}/tasks/`、密钥旧字段不动 + 原生命名空间、数据切换走独立 `nativeRoot`、取消只进任务层、自动保存沿用 `IO_ERROR`。
- 第 4 节纠正“旧实现都丢未知字段”的错误概括：画布保留额外字段，模型配置归一化会丢。
- 第 3.2 节新增原生根与切换流程；第 8.2 节新增旧 Key 运行时语义；第 10.2 节新增任务表、取消边界、`inputRevision` 与结果丢弃规则。
- 新增 6.4「UI 场景 → code/detail」并回应摇光 R1–R4：4.8 范围子集、10.2 状态映射、6.1/6.4 detail、10.2 结果身份校验。
- 4.6 新增 `WorkflowAsset` 结构裁决（`nodes` 派生、`document` 可选、损坏项隔离）。
- 交叉审查收口（矩阵 v2）：K1–K4 复核通过；G-A–G-I 已覆盖或委派；J8–J10 已由 D11–D13 裁决，无契约级开放问题。
- 按 plan §5.1 D11–D13 同步：可选 `detail`、`input-v1:sha256` + JCS 输入摘要、原生 preview 身份与隔离数据目录。
- 定点修正验收矛盾：A6 拆为显式模型不切换 / 默认路由跳过兼容候选；A7 拆为旧密文路径 / 原生凭据路径；6.2 与 7.3 的 TLS 降级按模态统一。
- 2026-11-27 按 `stage3-review.md` 第一轮裁决修订 §14：新增 `import_document` 与内存新建；补最小模型配置/运行模式；保存关键文件改 `DURABLE` 并区分 `AfterReplace`；参考图去重下移准备层、JCS 原样保留有效数组；重复任务输入变化返回 `STORAGE_CONFLICT`；补错误 `context`、任务路由身份与媒体同字节边界；新增 V2d/V4b 固定向量。仍为评审稿，未编码、未改依赖。


## 14. 阶段 3 冻结项：D12 投影、用例、存储与依赖（修订稿 2）

状态：**语义契约已冻结（2026-11-28，`stage3-review.md` §7）**。首批代码（API/DTO、受限 JSON、JCS、D10 消费）已开始，业务/GUI 尚未验收；D10 目录生成与消费边界见 `model-catalog-contract.md`；本文件定义阶段 3 的消费、用例和存储语义。

### 14.1 D12 输入投影 `input-v1`

#### 14.1.1 三层边界与构建顺序

D12 分成三层，禁止把准备层的工作塞进投影层：

1. **请求准备层**：解析模型/路由候选，校验 kind/enabled/available/provider/凭据/尺寸；按适配器和模型做参数归一化；按业务顺序稳定去重参考媒体；按模型上限和总字节上限**拒绝**（不截断）；把每个媒体文件**只读一次**到不可变字节缓冲，校验魔数/扩展名/大小并计算 `contentSha256`；产出 `EffectiveRequest`。
2. **投影层**：只从 `EffectiveRequest` 取字段，物化缺省值，按 §14.1.2 构造快照；不再排序、去重、截断、trim、归一化或改写任何参数；数组顺序与重复项原样保留。
3. **发送层**：适配器收到的字节/参数必须就是 `EffectiveRequest`/`PreparedMedia` 里的同一份，不得在求摘要后重新读文件、重新归一化或重新排序。

构建规则：

- 快照由 core 从**已校验的请求 + 已解析的模型路由 + 已准备完成的媒体**构建；UI 不能传入快照、摘要或哈希。
- 快照就是**实际发往适配器的请求**；不含路由候选/策略、节点位置、UI 状态、任务或历史状态、时间戳、密钥。
- 先解析路由：显式 `modelKey` 不自动切换（A6a）；默认路由解析出唯一的 `providerId / adapterId / modelKey / remoteModelId` 后才建快照。两个默认路由解析到同一模型的请求应得到同一哈希；策略变化不进入快照。
- 缺省值必须**物化**：`media` 缺省为 `[]`，模型标识为解析后的值；快照中不允许 `null`、可选键或“缺省省略”。新增/改名字段必须同时升 `inputVersion` 与哈希前缀，不能静默改变 `input-v1` 的字节。
- 未知字段拒绝（`deny_unknown_fields`）；快照 schema 是封闭集合。
- 提示词取**准备层交给适配器的字符串**，不做 trim、NFC/NFD、转义或大小写规范化；只做“trim 后非空”校验。长度按模态见 §14.1.3。同一文本的 NFC/NFD 差异必须产生不同哈希。
  - 旧 Electron IPC 在入口对提示词做 `trim()`；本契约冻结为**不在准备层 trim**，发送与快照都保留原文。此差异只影响首尾空白，UI 测试必须记录；若未来决定兼容旧行为，trim 必须属于准备层并同步改变发送串与快照，投影层仍不得 trim。
- 语音请求的 `text` 是实际输入，按 `prompt` 投影；D12 的“不含文案”指不参与请求的展示/生成文本（节点标题、便签、聊天记录、历史文案），不是语音文本本身。
- 本期投影只覆盖 image/video/audio 三类生成请求；chat/storyboard/optimize 等文本请求不建任务表，也不使用 `inputRevision`。
- 参考媒体按适配器实际收到的**有效数组**投影：准备层可以稳定去重、按模型上限**拒绝**（不截断）；投影层不得再做这些操作。每个文件必须可读、通过魔数/扩展名校验，`contentSha256` 由 core 读取字节计算，UI 不能提供。
- v1 只支持本地图片参考；远端 URL、视频/音频参考、图层/蒙版等新类型一律 `INVALID_INPUT`，直到 `input-v2` 评审。
- **阶段 3 实现状态**：image 投影与 mock 图片适配器是本期实现；video/audio 投影在本期只冻结契约与固定向量，**不提供任务提交**，也不声称真实适配器已接通。真实 image/video/audio 适配器、真实网络与鉴权留阶段 4/5。

#### 14.1.2 形状

```json
{
  "inputVersion": 1,
  "modality": "image",
  "prompt": "一只在月光下打盹的橘猫",
  "providerId": "fixture-provider",
  "adapterId": "openai",
  "modelKey": "fixture-provider:gpt-image-2",
  "remoteModelId": "gpt-image-2",
  "parameters": { "size": "1024x1024" },
  "media": []
}
```

| 键 | 类型/约束 | 来源 |
| --- | --- | --- |
| `inputVersion` | 固定整数 `1` | 本契约 |
| `modality` | `image` / `video` / `audio` | 节点类型与请求 |
| `prompt` | 非空、原文、长度上限见 §14.1.3 | 实际请求（语音为 `text`） |
| `providerId` | 1–128，来自模型配置 | 路由解析结果；实际配置 provider 实例 ID |
| `adapterId` | 适配器种类，1–64 | 路由解析结果 |
| `modelKey` | 1–400 | 路由解析结果；必须是 `${providerId}:${remoteModelId}`，不能沿用目录模板 key |
| `remoteModelId` | 1–200 | 路由解析结果；远端 ID 原文 |
| `parameters` | 按模态/适配器的封闭对象，见 §14.1.3 | 请求 + 适配器默认/归一化值 |
| `media` | 有序有效数组，可为空，见 §14.1.4 | 已准备完成的参考图 |

#### 14.1.3 参数投影、逐模型归一化与长度

`parameters` 必须是**实际发送**的参数；不能把 UI 的建议值、目录展示字段或旧 helper 的归一化值放进快照。

| 模态 | `parameters` 键（全部必填） | 实际归一化/来源 | 阶段 3 |
| --- | --- | --- | --- |
| image | `size` | 取解析后模型支持的尺寸；显式请求不支持时失败，不静默改尺寸；记录实际发送的值（含 `auto`） | 实现（mock 图片适配器） |
| video | `duration` / `ratio` / `resolution` | 按模型归一化，见下表；`ratio` 原样 | 契约预留，不提交任务 |
| audio（MiniMax） | `voiceId` / `speed` / `pitch` / `emotion` | `voiceId` 用 MiniMax 映射归一化后的实际发送值；`emotion` 空串表示**不发送该可选字段**的物化哨兵；`speed`/`pitch` 原样且有限 | 契约预留，不提交任务 |
| audio（APIMart） | `voiceId` / `speed` | `voiceId` 用 APIMart 映射归一化后的实际发送值；APIMart 不发送 `pitch`/`emotion`，因此快照不包含它们；请求若带非默认 `pitch`/`emotion` 必须 `INVALID_INPUT`，不能静默丢弃 | 契约预留，不提交任务 |

视频逐模型归一化（来源 `video-generation-service.ts:116-145`）：

| 模型 | `duration` | `resolution` | `ratio` |
| --- | --- | --- | --- |
| `MiniMax-H3` | 原样（4–15） | 请求 `2K` → `2K`，否则 `768P` | 原样 |
| `MiniMax-Hailuo*` | ≤6 → `6`，否则 `10` | 10 秒 → `768P`；6 秒且请求 `1080P`/`2K` → `1080P`，否则 `768P` | 原样 |
| 其他视频模型 | 原样（4–15） | 原样 | 原样 |

- **不投影** `generationCount`：旧实现把数量展开成多个单图请求，`batchIndex` 是任务身份而不是输入；把数量放进快照会让“同一请求”因批量策略不同而变哈希。
- 不投影 `modelKey` 的“是否为显式选择”标志；只记录解析后的请求身份。
- 不投影目录的 `catalogVersion`、显示名、badge、描述或源提交；这些是审查/显示元信息，改文案不应改变请求摘要。
- 数值必须是普通 JSON 数字且有限；`speed` 这类小数由 JCS 的数字序列化负责，禁止先转成字符串再补位数。
- 长度：image/video `prompt` ≤20,000 字符；audio 按适配器：MiniMax `<10,000`，APIMart `≤4,096`。长度检查在路由解析后、快照构建前完成；超限 `INVALID_INPUT`，不创建任务。
- 显式模型不支持尺寸 → `INVALID_INPUT` + `UNSUPPORTED_IMAGE_SIZE`，不换模型、不降尺寸；默认路由下当前候选不支持 → 跳过该候选继续，全部不支持才失败。`auto` 仅目录声明支持的模型可用。

#### 14.1.4 媒体项、准备与上限

```json
{ "kind": "image", "fileName": "11111111-1111-4111-8111-111111111111.png", "contentSha256": "<64 位小写十六进制>" }
```

- `fileName` 必须是受管媒体目录中的 UUID v4 + 白名单扩展名（§4.7）；`contentSha256` 是实际字节的 SHA-256。
- **准备层**按业务顺序稳定去重（保留首次出现），再按模型上限和总字节上限拒绝；投影层的 `media` 是这一有效数组，顺序即适配器收到的顺序，**顺序变化必须改变哈希**；重复项在有效数组中若存在必须原样保留，投影层不得再去重。
- 上限按模态/模型分别执行，不能用统一的 ≤12/16 掩盖差异：

| 模态/模型 | 参考图上限 | 总字节上限 | 超限行为 |
| --- | --- | --- | --- |
| image（所有适配器） | 去重后 ≤16 | 45 MB | `INVALID_INPUT`，不截断 |
| video（`MiniMax-H3`） | 去重后 ≤9 | 45 MB | `INVALID_INPUT`，不截断 |
| video（`MiniMax-Hailuo*`） | 去重后 ≤1 | 45 MB | `INVALID_INPUT`，不截断 |
| video（其他模型） | 去重后 ≤12 | 45 MB | `INVALID_INPUT`，不截断 |
| audio | 0 | — | 任何参考媒体 `INVALID_INPUT` |

- 旧实现视频参考超限时静默 `slice(0, max)`；Rust 目标改为**显式拒绝**，避免摘要与实际发送不一致。错误 `INVALID_INPUT` 带 `context.kind='media_limit'`（模态、modelKey、limit、actual），不写任务表。UI 在提交前按模型上限提示。
- **同一份不可变字节**：准备时读取每个文件一次到不可变缓冲，校验、`contentSha256` 和适配器输入都来自该缓冲；禁止“先算摘要、发送时再读文件”。任务若跨进程延后执行，必须重新读取并先核对摘要与任务快照一致，不一致 → `INVALID_FILE`，不发请求。
- 文件缺失/不可读/魔数不符：在创建任务前返回 `INVALID_FILE`，不写任务表；不允许用“空摘要”或“跳过”降级。
- 同一文件名但内容被替换（外部篡改）会因 `contentSha256` 变化而得到新哈希，旧结果不得复用；若任务已登记旧摘要，不得静默用新字节发送。

### 14.2 JCS 规范化与固定向量

#### 14.2.1 规则

- 使用评审通过的 RFC 8785 实现（§14.5）对**已经通过受限解析器**的值做规范化；禁止手写 `JSON.stringify` 等价物替代数字/字符串规则。
- **只接受私有构造的有效快照**：生产入口只接受 `ValidatedEffectiveRequest`/`ValidatedInputSnapshot`，字段校验必须发生在 `to_value`/`json!` 之前；浮点先 `is_finite`，业务整数先做有界校验（语义整数不超过安全整数范围），非法值在构造 JSON 前就失败。不得公开通用 `Serialize`/`Value → inputRevision` 入口，避免 NaN/Infinity 先变 `null` 或大整数先丢精度后再检查。
- `serde_json` 必须启用 `float_roundtrip`；RFC 自检数值与业务参数范围分开测试，不把应用安全整数限制说成 RFC 禁止所有大 double。大整数策略只约束请求快照，不擅自扩大为旧文档额外字段的拒绝政策。
- 递归按 UTF-16 code unit 升序排序对象键；数组保持顺序；字符串按 ECMAScript 规则转义（控制字符、`"`、`\`；非 ASCII 原样；不做 Unicode 归一化）；数字按 ECMAScript 序列化（`-0`→`0`，拒绝 NaN/Infinity）；无空白、UTF-8、无 BOM；拒绝重复键。
- **重复键必须在进入 `serde_json::Value` 之前拒绝**：`serde_json::Value`、`serde(flatten)` 或普通 map 反序列化会静默覆盖重复键，不能用于 D12 或文档解析。实现必须使用会检测重复键的受限解析器（自定义 visitor 或等价方式）；解析失败即 `INVALID_INPUT`/`INVALID_FILE`，不建任务、不写目标。
- **非法 UTF-8 / 孤立代理项**：文件字节不是合法 UTF-8 → `INVALID_FILE`；JSON 字符串中未配对的 `\ud800` 等孤立代理项 → 拒绝；不得替换为 `�` 或静默丢弃。
- 数字边界：只接受有限 JSON 数；`1e400`/`NaN`/`Infinity` 拒绝；`-0` 规范化为 `0`；小数按 ECMAScript 序列化；ECMAScript 可表示范围内的边界整数按 JCS 输出。
- 边界：嵌套深度 ≤64、规范化后 ≤1 MiB；超限视为 `INVALID_INPUT`，不创建任务。
- 失败闭合：任何规范化/序列化/解析错误都必须让提交失败，**不得**退回普通 JSON 序列化、不得对非规范字节求哈希、不得先建任务后补摘要。
- 摘要：`input-v1:sha256:<64 位小写十六进制>`，对规范化 UTF-8 字节计算 SHA-256；实现变更不得改变既有向量的结果。
- **JCS 不负责去重/排序/截断媒体**：它只按输入数组原样规范化；稳定去重和模型上限属于准备层。有效数组中的重复项必须保留（V2d）。

#### 14.2.2 规范化器自检向量（V0）

RFC 8785 §3.2.2 的输入（解析后）与期望规范化串：

```json
{
  "numbers": [333333333.33333329, 1E30, 4.50, 2e-3, 0.000000000000000000000000001],
  "string": "\u20ac$\u000F\u000aA'\u0042\u0022\u005c\\\"\/",
  "literals": [null, true, false]
}
```

期望规范化串（与 RFC 文本逐字节一致）：

```text
{"literals":[null,true,false],"numbers":[333333333.3333333,1e+30,4.5,0.002,1e-27],"string":"€$\u000f\nA'B\"\\\\\"/"}
```

期望 SHA-256（对上面规范化 UTF-8 字节）：

```text
2d5e01a318d0f0879ab568c4be289c8b1f64ef8921a53c6277d5e069978baacb
```

另加 RFC 8785 §3.2.3 的键排序用例：键 `\r`、`1`、`\u0080`、`\u00f6`、`\u20ac`、`\ud83d\ude00`、`\ufb33` 的期望输出顺序必须是
`\r` → `1` → `\u0080` → `\u00f6` → `\u20ac` → `\ud83d\ude00` → `\ufb33`（对应值依次为 Carriage Return、One、Control、Latin Small Letter O With Diaeresis、Euro Sign、Emoji: Grinning Face、Hebrew Letter Dalet With Dagesh）。该用例证明实现按 UTF-16 而不是 UTF-8/码点排序。

#### 14.2.3 投影固定向量（V1–V5、V2d、V4b）

每个向量都要求：规范化串逐字节相等、SHA-256 相等、`inputRevision` 相等。输入以“解析后的快照”表示；向量里的 provider/model/adapter 是合成 fixture，不对应真实可用模型。

**V1 最小图片请求**

```json
{"inputVersion":1,"modality":"image","prompt":"一只在月光下打盹的橘猫","providerId":"fixture-provider","adapterId":"openai","modelKey":"fixture-provider:gpt-image-2","remoteModelId":"gpt-image-2","parameters":{"size":"1024x1024"},"media":[]}
```

```text
canonical: {"adapterId":"openai","inputVersion":1,"media":[],"modality":"image","modelKey":"fixture-provider:gpt-image-2","parameters":{"size":"1024x1024"},"prompt":"一只在月光下打盹的橘猫","providerId":"fixture-provider","remoteModelId":"gpt-image-2"}
sha256: ee90be454b57e104a4b9df7d441ccdabb50149efabd4c0b808cfa1fd3c7454cb
inputRevision: input-v1:sha256:ee90be454b57e104a4b9df7d441ccdabb50149efabd4c0b808cfa1fd3c7454cb
```

**V2 有序参考图（两张）**

```json
{"inputVersion":1,"modality":"image","prompt":"把两张参考图合成一张海报","providerId":"fixture-provider","adapterId":"volcengine","modelKey":"fixture-provider:seedream-4-0","remoteModelId":"doubao-seedream-4-0","parameters":{"size":"2048x2048"},"media":[{"kind":"image","fileName":"11111111-1111-4111-8111-111111111111.png","contentSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},{"kind":"image","fileName":"22222222-2222-4222-8222-222222222222.png","contentSha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}]}
```

```text
canonical: {"adapterId":"volcengine","inputVersion":1,"media":[{"contentSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","fileName":"11111111-1111-4111-8111-111111111111.png","kind":"image"},{"contentSha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","fileName":"22222222-2222-4222-8222-222222222222.png","kind":"image"}],"modality":"image","modelKey":"fixture-provider:seedream-4-0","parameters":{"size":"2048x2048"},"prompt":"把两张参考图合成一张海报","providerId":"fixture-provider","remoteModelId":"doubao-seedream-4-0"}
sha256: 0724d5211c7fc56292e79401a1db38b253fb073ac71547063151aef2b0906f48
inputRevision: input-v1:sha256:0724d5211c7fc56292e79401a1db38b253fb073ac71547063151aef2b0906f48
```

**V2r 参考图顺序反转（证明顺序参与摘要）**

```text
canonical: {"adapterId":"volcengine","inputVersion":1,"media":[{"contentSha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","fileName":"22222222-2222-4222-8222-222222222222.png","kind":"image"},{"contentSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","fileName":"11111111-1111-4111-8111-111111111111.png","kind":"image"}],"modality":"image","modelKey":"fixture-provider:seedream-4-0","parameters":{"size":"2048x2048"},"prompt":"把两张参考图合成一张海报","providerId":"fixture-provider","remoteModelId":"doubao-seedream-4-0"}
sha256: 8c53c39476bd0381bbd379f10c36b08f018b0952d91b6ea371ba8bfeafe83be2
inputRevision: input-v1:sha256:8c53c39476bd0381bbd379f10c36b08f018b0952d91b6ea371ba8bfeafe83be2
```

**V2d 重复参考图（证明 JCS 不自行去重）**

输入媒体数组为 `[A, A, B]`；准备层会先得到 `[A, B]`（即 V2），但投影层收到已准备的有效数组时不得再去重。V2d **不是合法 image 有效请求**，只用于证明 JCS 边界；下面直接规范化 `[A,A,B]`，证明重复项参与字节与哈希：

```text
canonical: {"adapterId":"volcengine","inputVersion":1,"media":[{"contentSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","fileName":"11111111-1111-4111-8111-111111111111.png","kind":"image"},{"contentSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","fileName":"11111111-1111-4111-8111-111111111111.png","kind":"image"},{"contentSha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","fileName":"22222222-2222-4222-8222-222222222222.png","kind":"image"}],"modality":"image","modelKey":"fixture-provider:seedream-4-0","parameters":{"size":"2048x2048"},"prompt":"把两张参考图合成一张海报","providerId":"fixture-provider","remoteModelId":"doubao-seedream-4-0"}
sha256: 30fe9f2d8a383d92d37494c3ef3357fb0468152403a1a1423542415c981edbdd
inputRevision: input-v1:sha256:30fe9f2d8a383d92d37494c3ef3357fb0468152403a1a1423542415c981edbdd
```

**V3 视频请求（归一化后的实际参数）**

```json
{"inputVersion":1,"modality":"video","prompt":"海浪拍打礁石的慢镜头","providerId":"fixture-provider","adapterId":"volcengine","modelKey":"fixture-provider:doubao-seedance-2-0-260128","remoteModelId":"doubao-seedance-2-0-260128","parameters":{"duration":5,"ratio":"16:9","resolution":"768P"},"media":[]}
```

```text
canonical: {"adapterId":"volcengine","inputVersion":1,"media":[],"modality":"video","modelKey":"fixture-provider:doubao-seedance-2-0-260128","parameters":{"duration":5,"ratio":"16:9","resolution":"768P"},"prompt":"海浪拍打礁石的慢镜头","providerId":"fixture-provider","remoteModelId":"doubao-seedance-2-0-260128"}
sha256: fb97fe4fd9f44295a907e3405bd702cba537a8a27acb873df1e12f4e192f1a79
inputRevision: input-v1:sha256:fb97fe4fd9f44295a907e3405bd702cba537a8a27acb873df1e12f4e192f1a79
```

**V4 语音请求（MiniMax 形状）**

```json
{"inputVersion":1,"modality":"audio","prompt":"欢迎回来，今天也一起画点什么吧。","providerId":"fixture-provider","adapterId":"minimax","modelKey":"fixture-provider:speech-2.6","remoteModelId":"speech-2.6","parameters":{"emotion":"","pitch":-10,"speed":0.75,"voiceId":"female-shaonv"},"media":[]}
```

```text
canonical: {"adapterId":"minimax","inputVersion":1,"media":[],"modality":"audio","modelKey":"fixture-provider:speech-2.6","parameters":{"emotion":"","pitch":-10,"speed":0.75,"voiceId":"female-shaonv"},"prompt":"欢迎回来，今天也一起画点什么吧。","providerId":"fixture-provider","remoteModelId":"speech-2.6"}
sha256: d86067c56f86c71220980774943a9967fb6a5ab4260d79832116a8d8b56fe9b9
inputRevision: input-v1:sha256:d86067c56f86c71220980774943a9967fb6a5ab4260d79832116a8d8b56fe9b9
```

**V4b 语音请求（APIMart 形状，只发送 voiceId/speed）**

```json
{"inputVersion":1,"modality":"audio","prompt":"欢迎回来，今天也一起画点什么吧。","providerId":"fixture-provider","adapterId":"apimart","modelKey":"fixture-provider:speech-01","remoteModelId":"speech-01","parameters":{"speed":0.75,"voiceId":"nova"},"media":[]}
```

```text
canonical: {"adapterId":"apimart","inputVersion":1,"media":[],"modality":"audio","modelKey":"fixture-provider:speech-01","parameters":{"speed":0.75,"voiceId":"nova"},"prompt":"欢迎回来，今天也一起画点什么吧。","providerId":"fixture-provider","remoteModelId":"speech-01"}
sha256: 16f029c4f93d3c9433df16c2fbb5618b87bc66f03c6b9ac0c76b4a2751809788
inputRevision: input-v1:sha256:16f029c4f93d3c9433df16c2fbb5618b87bc66f03c6b9ac0c76b4a2751809788
```

**V5 Unicode / 转义 / 表情**

```json
{"inputVersion":1,"modality":"image","prompt":"引号\" 反斜杠\\ 换行\n 制表\t 控制\u0001 表情😀 组合é","providerId":"fixture-provider","adapterId":"openai","modelKey":"fixture-provider:gpt-image-2","remoteModelId":"gpt-image-2","parameters":{"size":"auto"},"media":[]}
```

```text
canonical: {"adapterId":"openai","inputVersion":1,"media":[],"modality":"image","modelKey":"fixture-provider:gpt-image-2","parameters":{"size":"auto"},"prompt":"引号\" 反斜杠\\ 换行\n 制表\t 控制\u0001 表情😀 组合é","providerId":"fixture-provider","remoteModelId":"gpt-image-2"}
sha256: 460a006571b816c9318117bc44424370ba22c9c61e031439413acc66770e7557
inputRevision: input-v1:sha256:460a006571b816c9318117bc44424370ba22c9c61e031439413acc66770e7557
```

#### 14.2.4 必须覆盖的测试

1. V0–V5、V2d、V4b 逐字节、逐哈希相等；V2、V2r、V2d 两两哈希不同；V2d 的重复项在规范化串中原样出现。
2. 把 V1 输入快照的对象键顺序打乱后重新规范化，哈希不变；把媒体数组反转（V2r）哈希改变。
3. 缺省 `media` 与显式 `[]` 得到同一快照与哈希；缺省 `referenceImageFileNames` 与空数组同样。
4. 准备层 `[A,A,B]` → 有效 `[A,B]`（V2），再投影得到 V2 哈希；直接把 `[A,A,B]` 交给 JCS 得到 V2d 哈希且不去重。
5. 逐模型上限：image 17 张、video H3 10 张、Hailuo 2 张、其他 13 张都在建任务前失败；错误带 `media_limit` 上下文；不截断。
6. NFC/NFD（`é` vs `e` + U+0301）必须得到不同哈希；不得静默归一化。
7. `speed` 1.0 规范化为 `1`、0.75 规范化为 `0.75`；`-0` 规范化为 `0`；NaN/Infinity、`1e400` 被拒绝；ECMAScript 边界整数按固定期望输出。
8. 深度 65、规范化后 >1 MiB、重复键、非法 UTF-8/孤立代理项全部失败且不创建任务。
9. 同一媒体准备后外部替换文件：当前进程适配器仍收到准备时的字节；跨进程重试若摘要不符则 `INVALID_FILE`，不发请求。
10. 规范化实现必须通过 V0 与 §3.2.3 排序用例；测试不得只断言 `inputRevision` 前缀而忽略字节。生产实现不得调用生成脚本或共享其代码。

V2/V2r/V2d 的 `fixture-provider:seedream-4-0`/`doubao-seedream-4-0` 是**规范化器原始 fixture**，不满足生产 `${providerId}:${remoteModelId}` 身份约束；不得为通过向量放宽业务校验。生产 `ValidatedEffectiveRequest` 另用合法配置构造并测试。

向量生成/复核脚本见 `docs/migration/spikes/jcs_vectors.cjs`（独立 Node 实现，只用于生成与交叉复核，不是构建依赖）。该脚本是有限输入 oracle，不是生产 JCS 实现或完整 RFC 符合性证明；Rust 测试必须硬编码上述期望字节与哈希，不能调用该脚本。

### 14.3 文档、图与保存用例

#### 14.3.1 共同约定

- 所有用例返回 `Result<Outcome, AppError>`（§6.1）；稳定契约是 `code`（和可选 `detail`/`context`），`message` 仅展示；禁止把内部错误文本当分支依据。
- `DocumentRevision`：不透明 `u64`。打开/新建时为 `0`；**每次语义变更 +1**，保存本身不改变它；保存确认必须引用当前修订号。内容变更包括节点/连线/视口/名称等持久字段变化；无变化的操作是 no-op（返回当前修订号，不置脏）。跨边界只允许 ≤2^53−1；达到上限的语义变更返回 `STORAGE_CONFLICT` + `context.revision`，不写文件、不回绕。
- **新建是内存文档**：`revision=0`、`lastConfirmedRevision=None`、`needsSave=true`；首次显式/自动保存才创建受管文件，不得声称新建时已落盘。
- 文档路径：阶段 3 受管文档为 `{nativeRoot}/projects/<documentId>.drawcanvas`（`documentId` 为 UUID v4）；旧 `autosave.drawcanvas.json`、用户任意路径打开/另存在阶段 4 接入。路径必须解析在受管目录内，拒绝 `..`/符号链接逃逸。
- 文档上限 20 MB；超过 → `INVALID_FILE`，不覆盖原文件。
- 解析器限制：嵌套深度 ≤64、拒绝重复键、数字必须有限、字符串长度按字段约束；超限 → `INVALID_FILE`。重复键检测必须在进入 `Value` 前完成。
- JSON 输出：UTF-8、两空格缩进、尾换行；已知字段规范化，未知字段经受控 `flatten` 保留（D3）；比较按解析后语义（D4）。未知字段仍计入 20 MB 上限。
- 原子写：同目录临时文件 + rename；`DURABLE` = 临时文件 fsync + rename + 目录 fsync。**文档显式保存/自动保存、模型配置、任务表、布局清单/定位、新增受管媒体使用 `DURABLE`**；`LEGACY_COMPATIBLE` 只允许缓存等非关键文件，不得作为上述关键文件的默认。平台不支持目录 fsync 时不得返回 `Synced`，必须返回耐久性未知结果或后续提供等效保证。
- 单进程单写者；同一文档的保存串行化；不同文件不承诺跨文件事务。任务与文档的提交边界见 §14.4.1。
- **文档会话投影**（`create/open/import/apply/save/get_document_state` 返回或可查询）：

```json
{
  "documentId": "33333333-3333-4333-8333-333333333333",
  "revision": 2,
  "lastConfirmedRevision": 1,
  "lastReplacedRevision": null,
  "needsSave": true,
  "saveWarning": false
}
```

  - `lastConfirmedRevision`：最后一次“当前内容 + 文件 fsync + 目录 fsync”确认的修订；新建为 `null`；打开/导入的 `Synced` 成功为 `0`，导入 `AfterReplace` 见 U3。
  - `lastReplacedRevision`：最后一次 rename 已发布、但耐久性未确认的修订；只用于诊断，不能冒充确认。
  - `needsSave` 由状态机显式维护，不由修订号差自动推断；`saveWarning` 表示存在耐久性未知、`SavedStale` 或 `Failed{targetReplaced:true}` 告警。
  - 打开既有文档的 clean 基线只表示**读取了现存快照**，不声称本次打开执行过 fsync；恢复迁移修改内容时 `needsSave=true`。导入/保存产生的 `AfterReplace` 告警只由该修订后续完整 `Synced` 保存清除；同一会话内的重开/刷新/读取状态不得把它当 clean 抹掉。
- **保存调度边界**：core 不拥有定时器。调用方按 UI 契约防抖 1200 ms、持续编辑最大等待 5000 ms、150 ms 仅延迟进行态显示、防重复立即生效；关闭前 flush 一次。core 只保证串行化和结果语义；同一文档并发保存调用返回 `STORAGE_CONFLICT`（不写文件）。

#### 14.3.2 用例

| 编号 | 用例 | 输入 | 成功结果 | 失败码 |
| --- | --- | --- | --- | --- |
| U1 | `create_document` | `name?`、可选 `documentId`（UUID v4） | `{documentId, revision:0, document, session, diagnostics:[]}`；**不落盘** | `INVALID_INPUT`（名称/ID 非法）、`STORAGE_CONFLICT`（ID 已被活动会话或受管文件占用） |
| U2 | `open_document` | `documentId` | `{documentId, revision:0, document, session, diagnostics[]}`；只读校验与恢复迁移，不改源文件 | `NOT_FOUND`、`INVALID_FILE`、`STORAGE_CONFLICT`（同一 ID 已有活动会话）、`IO_ERROR` |
| U3 | `import_document` | `sourcePath`（对话框选择） | `{documentId, sourceDocumentId, revision:0, document, session, diagnostics[], importedMedia[]}`；只读源、写新受管副本 | `CANCELLED`、`INVALID_FILE`、`IO_ERROR`（媒体发布/耐久确认失败带 `detail=STORAGE_WRITE_FAILED`）、`STORAGE_CONFLICT`（仅当目标身份无法安全分配且未写入） |
| U4 | `import_media` | 源路径（对话框选择） | `{fileName, kind, byteLength, sha256}`；复制到 §4.7 目录、UUID v4 名、0600、`DURABLE` | `CANCELLED`、`INVALID_FILE`（魔数/扩展名/超限）、`IO_ERROR` |
| U5 | `apply_graph_operation` | `documentId`、`expectedRevision`、操作 | `{revision, affectedNodeIds, document, session}`；成功才更新 `updatedAt` | `INVALID_INPUT`（图规则/上限）、`STORAGE_CONFLICT`（修订号过期，带 `context.revision`）、`NOT_FOUND` |
| U6 | `validate_connection` | `documentId`、`from`、`to` | `{ok:true}` 或 `{ok:false, reason}`（只读查询） | `NOT_FOUND`、`INVALID_INPUT`（ID 非法） |
| U7 | `save_document` | `documentId`、`expectedRevision` | `SaveOutcome`（§14.3.4）；原子保存当前修订号 | `STORAGE_CONFLICT`（带 `context.revision`）、`NOT_FOUND`、`INVALID_FILE`（序列化超限/校验失败；不写文件）、`IO_ERROR`（仅在无法形成 `Failed` 结果时） |
| U8 | `get_document_state` | `documentId` | `{session}`；用于冲突协调与关闭判定 | `NOT_FOUND`、`IO_ERROR` |
| U9 | `read_image_media` | `{fileName}` | `{fileName, format, byteLength, sha256, bytes}`；只读受管 `library/images/`，有界读取并校验魔数 | `INVALID_FILE`（名字/逃逸/超 25 MB/魔数不符）、`NOT_FOUND`、`IO_ERROR` |
| S1 | `get_document_snapshot` | `documentId` | `{document, session}`；只读活动内存会话，不读写文件 | `NOT_FOUND` |
| S2 | `close_document` | `documentId`、`expectedRevision`、`discardChanges` | `{documentId, closed:true}`；关闭前取消失败/未确认则保留会话 | `STORAGE_CONFLICT`（修订不符或未放弃脏/告警）、`NOT_FOUND`、`IO_ERROR` |

#### 14.3.3 U1–U8、S1–S2 细则

**U1 新建**

- 未带 `documentId` 时 core 生成 UUID v4；带 ID 时必须合法 UUID v4。
- 若该 ID 已有活动会话或 `projects/<id>.drawcanvas` 已存在 → `STORAGE_CONFLICT`，明确调用者应 `open_document`；不得读取旧文件冒充新建、不得覆盖。
- 初始文档：`version:1`、`id`、`name`（默认“未命名画布”）、`nodes:[]`、`connections:[]`、`viewport:{x:0,y:0,zoom:1}`、`updatedAt=now`。
- 新建后磁盘无文件；测试必须断言目标路径不存在。

**U2 打开**

- 只读 `projects/<documentId>.drawcanvas`，验证文件大小 ≤20 MB、版本 1、12 类节点白名单、顶层/节点/连线/视口约束、重复键/非有限数/深度超限拒绝。
- 文件内 `id` 必须等于请求的 `documentId`；不一致 → `INVALID_FILE`，不静默改写。
- 恢复迁移按 §4.4：拆分旧 `storyboard`、把中断的 `queued/generating/running` 标为 `failed`；迁移只改内存，且标记 `session.needsSave=true`，诊断列出 `STORYBOARD_SPLIT`/`INTERRUPTED_TASK_MARKED_FAILED`。
- 未知版本/白名单外节点类型 → `INVALID_FILE`，原文件不变（D3），不自动重建。
- 媒体引用缺失只产生诊断 `MEDIA_MISSING`，不修改引用；打开本身成功。
- 同一 `documentId` 已有活动会话 → `STORAGE_CONFLICT`；调用方应使用现有会话或先关闭。

**U3 导入画布**

- `sourcePath` 必须是 `.drawcanvas`/`.json` 普通文件；源目录只读。读取一次到内存，按 U2 相同的有界解析/恢复规则处理当前 `version=1`；保留 12 类节点全部字段、未知字段、连线、视口和媒体引用。
- 媒体包布局（阶段 3 限定为获授权的完整合成 fixture 集）：

```text
<sourceBundle>/project.drawcanvas
<sourceBundle>/library/images/<fileName>
<sourceBundle>/library/videos/<fileName>
<sourceBundle>/library/audios/<fileName>
```

  只在这些位置查找；源根必须 canonicalize，媒体路径不得通过符号链接逃出源根；找不到 → 诊断 `MEDIA_MISSING`，保留原引用，不静默替换。
- 找到的媒体：读取一次到不可变字节，校验扩展名/魔数/大小，计算 SHA-256；复制到 `{nativeRoot}/library/{images|videos|audios}/`，`DURABLE`、0600、原子写。
  - 源文件名是合法受管名且目标不存在 → 保留原名；目标已存在且大小+SHA-256 相同 → 复用（诊断 `MEDIA_REUSED`）；目标已存在但内容不同，或源名不是合法受管名 → 分配新 UUID v4 + 原扩展名（诊断 `MEDIA_RENAMED`），并改写节点引用。
  - 改写字段：`imageFileName`、`imageFileNames[]`、`imageLayerSourceFileName`、`videoFileName`、`audioFileName`；保序、保留重复项。
  - 找到但无效（魔数/扩展名/超限/符号链接逃逸）→ `INVALID_FILE`，中止导入，不写目标文档；本次已发布的媒体保留，不做“失败清理”。
- 文档身份：导入**总是分配新的 UUID v4 documentId**，即使源 `id` 合法且未碰撞也不复用；返回 `sourceDocumentId` 保留源值，诊断 `DOCUMENT_ID_REASSIGNED`（源值同样写入诊断）。绝不覆盖已有文件。
- 因导入总是改写 `id`，`updatedAt` 设为导入时间；媒体引用改写或恢复迁移同样使用导入时间。
- 写入 `projects/<newDocumentId>.drawcanvas`（`DURABLE`）。`Synced` 成功：`session.lastConfirmedRevision=0`、`lastReplacedRevision=null`、`needsSave=false`、`saveWarning=false`。`AfterReplace`：目标内容已写入但耐久性未确认，`lastConfirmedRevision=null`、`lastReplacedRevision=0`、`needsSave=false`、`saveWarning=true`，导入结果必须带耐久性告警，不能当普通成功。缺失媒体只带诊断，不把导入说成失败，也不静默补图。目标文档写入在 rename 前失败时，本次已发布的媒体一律保留；源目录不变。
- **媒体耐久性（B3 裁决）**：任一新增媒体发布返回 `AfterReplace`（目标已可见、目录同步失败）→ 整个导入 fail-fast：返回 `IO_ERROR` + `detail=STORAGE_WRITE_FAILED`，不写导入文档、不建会话；已发布媒体保留，不回滚。后续复用同名同内容文件前必须先确认该文件及其父目录耐久性（文件 fsync + 父目录 fsync）；仅“文件存在且内容相同”不能证明先前发布已 `Synced`，确认失败同样返回 `IO_ERROR` + `detail=STORAGE_WRITE_FAILED`，不得当普通成功。目录 fsync 不可用的平台返回“未确认”，不伪装成功。
- **失败保留（B2 裁决）**：目标文档在 `BeforeReplace`/`AlreadyExists`/序列化阶段失败时，本次导入已发布的媒体一律保留；即使该路径由本次创建，也可能已被并发导入复用，失败路径不得主动删除。只清理本次独占且尚未发布的临时文件（由原子写内部完成）。孤儿媒体与引用保护回收留阶段4接回，不引入全量 GC 或全局 I/O 锁。
- 源文件 mtime/字节不变；测试在导入前后比较 SHA-256。

**U4 导入媒体**

- 图片 ≤25 MB、视频 ≤300 MB、语音 ≤50 MB；扩展名与魔数双重校验；文件名 UUID v4 + 白名单扩展名；不允许覆盖；重复导入生成新文件（阶段 3 不做内容去重）。
- 读取一次到不可变字节，校验、写文件、`sha256` 返回都来自同一份字节；`DURABLE`、0600、原子写。
- 只返回元数据，不创建节点；建 image 节点由 U5 的 `add_node` 完成，阶段 3 两步之间失败允许留下未引用媒体（引用保护阶段 4 接入），UI 不得显示成节点已创建。

**U5 图操作**

- 操作集合：`add_node`、`update_node`、`move_node`、`move_nodes`、`resize_node`、`delete_nodes`、`connect`、`disconnect`、`set_viewport`。
- 每个操作都带 `expectedRevision`；与当前不一致 → `STORAGE_CONFLICT` + `context.revision{expected,current}`，不写文档。返回的 `session` 是操作后的会话投影。
- `add_node`：类型必须在 12 类白名单；缺省 ID 生成 `{type}-{uuid}`；重复 ID → `INVALID_INPUT`；节点/连线上限 500/1000；新增/变更的 `imageFileName`、`imageFileNames[]`、`imageLayerSourceFileName`、`videoFileName`、`audioFileName` 必须指向存在的合法受管媒体，否则 `INVALID_FILE`；未变更的既有引用即使缺失也保留（D3/A11）。
- `update_node`：只允许契约字段；未知额外字段必须保留；不允许借更新删除 `id/type`；越界值按 §4.8 处理（契约内保留，契约外拒绝）。`title/subtitle/modelKey/imageSize/generationCount/...` 的校验按 §4.4。
- `move_node`：只改 `x/y`；与旧值相同的移动是 no-op。
- `move_nodes`（§9.22 加法，JSON `kind:"move_nodes"`）：`moves: NodeMove[]`，`NodeMove = {nodeId, x, y}`（camelCase、`deny_unknown_fields`）；复用 `ApplyGraphOperationRequest`/`expectedRevision`/返回/错误码，不新增 RPC、不改文档 `version`。数量 1–500；重复 `nodeId`、缺失节点、非有限坐标、未知字段任一失败 → `INVALID_INPUT`，文档、`updatedAt`、修订、dirty 完全不变。全量校验通过后一次发布：只改 `x/y`，其余节点/尺寸/optional/extra/连线不动；只返回实际移动的节点 ID，按 `moves` 顺序且无重复。全部目标与原值相同 → no-op（不改 `updatedAt`、不涨修订、`affectedNodeIds:[]`）；否则一次操作修订只 +1，修订上限 `checked_next` 失败全拒。
- `resize_node`：只改 `width/height`，至少给一个；有限数 1–10000；与旧值相同是 no-op；不改变 `x/y`。
- `delete_nodes`：批量 `nodeIds`；去重后删除存在的节点及关联连线；不存在的 ID 是 no-op；上限 500；不删除媒体/历史文件（引用保护在阶段 4）。
- `connect`：按 §5.2 白名单与 7 条额外规则；重复边/自连/环/图片未完成/图层拆分多入边全部拒绝。
- `disconnect`：不存在边是 no-op，不报错。
- `set_viewport`：`x/y` 有限且 ≤10,000,000，`zoom` 0.05–10；越界拒绝；相同值是 no-op。
- 成功才更新 `updatedAt`（一次操作一个时间戳），修订 +1；no-op 返回当前修订与 `affectedNodeIds:[]`，不置脏。

**U6 连线校验**

`validate_connection` 返回机器可读原因（只用于 UI 即时提示，不替代命令校验）：
`SELF`、`NODE_MISSING`、`TYPE_NOT_ALLOWED`、`IMAGE_NOT_READY`、`LAYER_SPLIT_HAS_SOURCE`、`DUPLICATE_EDGE`、`CYCLE`、`NODE_LIMIT`、`CONNECTION_LIMIT`、`NODE_ID_DUPLICATE`、`UNKNOWN_NODE_TYPE`。

命令失败统一 `INVALID_INPUT`，不新增错误码；UI 不得解析 `message` 分支，要提示具体规则时先调用 `validate_connection`（或本地预校验），命令仍是权威。

**U7 保存**

- `expectedRevision` 与当前不一致 → `STORAGE_CONFLICT` + `context.revision`，不写文件。
- 保存内容为当前修订的完整文档；序列化后 >20 MB 或校验失败 → `INVALID_FILE`，不写文件。
- 新建后首次保存：目标文件必须仍不存在；若被外部创建 → `STORAGE_CONFLICT`，不覆盖。`Synced` 成功写 `projects/<id>.drawcanvas`，`lastConfirmedRevision=0`、`needsSave=false`；`AfterReplace` 按 §14.3.4 保留告警。
- 保存串行化；同一文档并发保存返回 `STORAGE_CONFLICT`，不并发写。
- 结果语义见 §14.3.4；`Saved` 只在“当前修订、完整确认”时清除脏标记。
- 自动保存与显式保存走同一命令；core 不改变修订号，重复保存同一修订是幂等 no-op（除非需要修复耐久性告警，见 §14.3.4）。

**U8 查询会话**

- 返回 `session`；不返回文档正文、提示词或路径。
- 用于：修订冲突后刷新、关闭前判定、`SaveWarning` 展示。
- 若 `documentId` 不在活动会话 → `NOT_FOUND`。

**U9 读取图片媒体**

- 只接受 `library/images/<uuid-v4>.<png|jpg|webp>` 的受管文件名；拒绝包含分隔符、`..`、非法 UUID/variant 或非图片扩展名的名字，不接受调用方传入任意本地路径。
- 每次调用只读目标文件一次到有界缓冲（图片上限 25 MB）；用同一份字节校验魔数/扩展名、计算 SHA-256 并返回，不先算摘要后重新读文件。
- 返回 `{fileName, format, byteLength, sha256, bytes}`，`format` 为 `png`/`jpeg`/`webp`；`bytes` 是 GPUI 直接展示的编码字节，不落日志。缺失/不可读/超限/魔数不符返回 `INVALID_FILE`/`IO_ERROR`，不返回任意本地路径。
- 该入口只读受管图片，不创建节点、不改变修订、不扩展 D12 摘要的受管媒体范围；图片导入仍是 `import_media` + `add_node` 两步。

**S1 查询正文快照**

- 返回 `{document, session}`；只读活动内存会话，**不读写文件**，不重新解析磁盘。
- 图操作冲突后、任务提交/修复/取消后的 UI 内容刷新使用它；`NOT_FOUND` 表示无活动会话，不能把“只查 session”说成已重新载入正文。
- 返回的 `document` 是当前内存快照；调用方不得修改后直接写回，写入必须走图命令/保存。

**S2 关闭会话**

- 在会话串行边界内校验 `expectedRevision`；不一致 → `STORAGE_CONFLICT` + `context.revision`。
- `needsSave=true` 或 `saveWarning=true` 且 `discardChanges=false` → `STORAGE_CONFLICT`，不移除会话，UI 显示“保存并关闭/放弃/取消”。
- 关闭前取消该文档的活动任务并确认本地取消登记；取消未确认 → `IO_ERROR`，保留会话；已完成的取消不回滚。取消后的迟到结果找不到活动会话时丢弃。
- 成功移除会话，之后才允许重新 `open_document`；本命令不关闭 GPUI 窗口。UI 只在用户显式选择“放弃”时传 `discardChanges=true`。

#### 14.3.4 保存状态机与结果

状态沿用四态，另加显式 `saveWarning`：

| 状态 | 进入 | 离开 |
| --- | --- | --- |
| `clean` | 打开/导入/保存确认 | 任一语义变更 → `dirty` |
| `dirty` | 变更/新建 | 保存开始 → `saving`；确认 → `clean` |
| `saving` | 保存调用 | 成功且修订号仍为当前 → `clean`；成功但已变更 → `dirty`；失败 → `failed` |
| `failed` | 保存失败 | 再次保存 → `saving`；用户放弃/重开 → `clean`（以磁盘为准） |

保存结果（JSON 形状）：

```json
{"kind":"saved","revision":3,"durability":"synced","session":{}}
{"kind":"savedWithUnknownDurability","revision":3,"error":{"code":"IO_ERROR","detail":"STORAGE_WRITE_FAILED","message":"…"},"session":{}}
{"kind":"savedStale","savedRevision":2,"currentRevision":3,"durability":"synced","warning":null,"session":{}}
{"kind":"failed","attemptedRevision":3,"error":{"code":"IO_ERROR","detail":"STORAGE_WRITE_FAILED","message":"…"},"targetReplaced":false,"lastReplacedRevision":null,"session":{}}
```

| 结果 | 条件 | `lastConfirmedRevision` | `lastReplacedRevision` | `needsSave` | `saveWarning` |
| --- | --- | --- | --- | --- | --- |
| `Saved { durability: Synced }` | 当前修订，文件+目录同步确认 | = revision | 不变 | false | false |
| `Saved { durability: BestEffort }` | 仅非关键文件；阶段 3 关键文件不应出现 | 不变 | = revision | false | true |
| `SavedWithUnknownDurability` | rename 已发布、目录 fsync 失败（`AfterReplace`） | 不变 | = revision | false | true |
| `SavedStale` | 写入完成（含 `AfterReplace`）后当前修订已变化 | 若 Synced = savedRevision | 若 Unknown = savedRevision | true | true |
| `Failed { targetReplaced:false }` | rename 前失败，旧文件未变 | 不变 | 不变 | true | false |
| `Failed { targetReplaced:true }` | rename 后失败/确认失败，目标可能已变 | 不变 | = attemptedRevision（仅诊断） | true | true |
| `STORAGE_CONFLICT`（Err） | 写入前修订不一致 | 不变 | 不变 | 不变 | 不变 |

- `Saved` 的 `durability: BestEffort` 只保留给非关键文件；阶段 3 文档/配置/任务表/媒体应只出现 `Synced`。若关键文件出现 `BestEffort`，按实现缺陷处理，UI 仍显示 `SaveWarning` 并报开阳。
- **`AfterReplace` 是“目标已替换、目录同步失败”**，不是“旧内容未变”。不得回滚、不得盲目重放跨文件业务、不得声称尚未写入；必须保留 `IO_ERROR`/`STORAGE_WRITE_FAILED` 与修订信息。
- `SavedWithUnknownDurability` 清除脏标记但保留 `SaveWarning`；关闭时保留告警。下一次对**同一当前修订**的保存执行“修复保存”（重写同一字节并 fsync 文件+目录）：成功 → `Saved{Synced}` 并清告警；失败 → 继续告警。
- `SavedStale` 保留真实写入结果与同步告警；即使 `Synced` 也保留 `Dirty`，UI 提示再次保存。不能因修订变旧丢掉 durability/error 信息。
- `needsSave` 只在当前修订的落盘结果（`Saved` 或 `SavedWithUnknownDurability`）后清除；`saveWarning` 只在当前修订 `Saved{Synced}` 后清除。禁止“保存请求发出即清脏”。
- `saveWarning` 一旦为 true，后续 `BeforeReplace` 失败不得清除；`Failed{targetReplaced:false}` 的 `saveWarning=false` 仅适用于此前无未确认替换。只有当前修订 `Synced` 清除。测试覆盖 `AfterReplace → 新编辑 → BeforeReplace 失败` 仍保留告警。
- `Failed` 是保存用例的**成功侧结果**（`Ok(Failed)`），不是 `Err`；只有无法形成结果（会话不存在、序列化前参数错误、并发保存）才返回 `Err`。UI 按 `kind` 分支，不解析 `message`。
- **关闭判定**（core 只提供状态，不关闭窗口）：`needsSave=false && saveWarning=false` 才可直接关闭；“保存并关闭”必须等当前修订返回 `Saved{Synced}` 且此后修订未再变化；失败、旧修订确认、`SavedWithUnknownDurability`、`SavedStale` 都保留窗口并给“保存并关闭/放弃/取消”，不得静默关掉。
- 同一文档保存串行化；并发保存调用返回 `STORAGE_CONFLICT`，不排队重写，防止重复落盘。

### 14.4 任务与最小模型配置

#### 14.4.1 图片任务（本地 mock）

| 编号 | 用例 | 输入 | 成功结果 | 失败码 |
| --- | --- | --- | --- | --- |
| U9 | `submit_image_task` | `documentId`、`nodeId`、`batchIndex`（0–3）、`prompt`、`modelKey?`、`size`、`referenceImageFileNames?` | `{taskId, attempt, inputRevision, state}`；任务先持久再执行 | `INVALID_INPUT`、`INVALID_FILE`、`NOT_FOUND`、`STORAGE_CONFLICT`（输入已变化/并发）、`PROVIDER_ERROR`+detail、`IO_ERROR` |
| U10 | `cancel_task` | `taskId` | `{taskId, state}`；排队/运行/待确认 → `cancelled`；终态幂等返回当前状态 | `NOT_FOUND`、`IO_ERROR` |
| U11 | `get_task` / `list_node_tasks` / `list_document_tasks` | `taskId` 或 `documentId+nodeId` 或 `documentId` | 任务快照（不含提示词正文/密钥）；按 `batchIndex` 升序、`attempt` 降序 | `NOT_FOUND`、`INVALID_FILE`（任务表损坏）、`IO_ERROR` |
| U12 | `repair_task_registration` | `taskId` | `{taskId, state, executionStarted, durabilityWarning, repaired}`；修复 `queued` 且登记未确认的任务，确认后启动执行；已确认/运行/终态幂等返回 `repaired:false` | `NOT_FOUND`、`IO_ERROR` |

- 任务身份：`taskId`（每个 attempt 新 UUID v4）、`documentId`、`nodeId`、`batchIndex`、`attempt`（单调，首次 1）、`inputRevision`、`providerId`、`adapterId`、`modelKey`、`remoteModelId`、`executionMode`（`mock`/`real`）、`routeCandidateIndex`。
- 任务快照（U11 返回；不含提示词正文/密钥/绝对路径）：

```json
{
  "taskId": "66666666-6666-4666-8666-666666666666",
  "documentId": "33333333-3333-4333-8333-333333333333",
  "nodeId": "image-task-fixture",
  "batchIndex": 0,
  "attempt": 1,
  "inputRevision": "input-v1:sha256:ee90be454b57e104a4b9df7d441ccdabb50149efabd4c0b808cfa1fd3c7454cb",
  "state": "running",
  "providerId": "fixture-provider",
  "adapterId": "openai",
  "modelKey": "fixture-provider:gpt-image-2",
  "remoteModelId": "gpt-image-2",
  "executionMode": "mock",
  "routeCandidateIndex": 0,
  "executionStarted": true,
  "durabilityWarning": false,
  "repairRequired": false,
  "errorCode": null,
  "errorDetail": null,
  "createdAt": "2026-01-01T00:00:00.000Z",
  "updatedAt": "2026-01-01T00:00:05.000Z"
}
```

- `repairRequired` 是快照派生字段：`state=='queued' && durabilityWarning && !executionStarted`；为 true 时 UI 显示“登记未确认”，提供修复/取消，不得显示为运行中。`repair_task_registration` 只对该状态有效；确认成功后清 `durabilityWarning`、置 `executionStarted=true` 并启动；确认失败保持原状态，不执行。
- `repair_task_registration`：仅对 `repairRequired=true` 的 `queued` 记录执行；用 `DURABLE` 重写同一条记录（`durabilityWarning=false`、`executionStarted=true`），确认后启动执行；写入失败保持原状态、不执行。已确认/运行/终态幂等返回 `repaired:false`，不重复启动、不新建任务。**修复再次 `AfterReplace`**：同一进程保持 `durabilityWarning=true`、`executionStarted=false`，不启动；查询仍显示 `repairRequired=true`，可再次修复或取消。修复成功后只授予一次执行许可，仍由推进创建同一个一次性执行槽；同一记录只能修复/取消，不能重建第二任务。测试必须覆盖“首次 AfterReplace → 修复再次 AfterReplace → 再修复成功只执行一次”。`cancel_task` 对 `repairRequired=true` 同样有效：写 `cancelled`，不执行；若取消写入 `AfterReplace`，保留告警并让查询可修复/重试，不把任务当已确认取消。**未确认修复的磁盘暂态**：修复候选 rename 后若未获确认，磁盘可能短暂留下 `queued + durabilityWarning=true + executionStarted=true`；首次任务用例/重启迁移必须先按未确认或中断处理，禁止把它当作可调度 queued，也禁止自动执行。
- 任务表：`{nativeRoot}/tasks/generation-tasks.json`，独立 `schemaVersion:1`、`DURABLE` 原子写；最多 5000 条、≤20 MiB、深度 ≤64；未知/重复键、非法 UTF-8/孤立代理项、未知字段、越界字段/ID/计数/状态组合一律 `INVALID_FILE`。内部记录另存 `deadlineAt`（准入 +180000ms）与 `recordVersion`（每次持久变更递增），不进入 U11 公开快照；不存提示词正文、密钥、绝对路径或远端原文。损坏/未知 schema → 任务查询 `INVALID_FILE`，不得影响画布打开，不得自动清空重置。
- **保留与修剪**：每个 `documentId+nodeId+batchIndex` 键保留最高 `attempt` 代表记录。只修剪“已有同键更高代次代表且耐久性已确认（`durabilityWarning=false`）的旧终态”；活动、`Unknown`（warning=true）、待取消/待终态确认记录一律保留。没有安全可剪记录时容量不足返回 `IO_ERROR`，不执行新任务；5000 个不同键各有代表时拒绝新键，不通过忘掉旧键让 attempt 回退。该限制如实保留，后续若需更长历史规模再评审有界水位/保留策略。
- **attempt**：从保留的最高代次 `checked_add`，首次 1；达到安全整数上限（2^53-1）明确 `STORAGE_CONFLICT`，不回绕、不复用 taskId。终态后新提交分配新 UUIDv4/新 attempt；活动任务相同有效输入与实际模型身份幂等，不同输入 `STORAGE_CONFLICT` + `task_input_changed`，须先取消再提交。
- **发布确认协议**：任务表每次业务提交都构造完整候选（携带其他任务的 Unknown 行），内部结果只允许 `NotPublished / PublishedUnknown / Confirmed`，不能把任一 IO 失败统一回滚。首次登记与终态/取消/中断候选以 `durabilityWarning=true` 保守写入；`queued→running` 的调度状态不属于终态事实，可在已确认 queued 后以 `warning=false` 发布，崩溃窗口按重启迁移中断处理；`Synced` 才确认业务事实，`AfterReplace` 只能确认当前精确候选的 file+dir（读回逐字节一致后再 fsync），或重写仍 warning=true 的同一候选；未确认前不得发布 `warning=false`。业务确认与告警标记维护是两次独立写：只有拿到已确认事实后才可把 `durabilityWarning` 改为 false；标记维护 Before/After 失败不否定已确认业务终态、不回滚节点、不把任务改回 running，磁盘旧 true 在重启后保守重确认可接受。确认绑定完整业务记录（含 `inputRevision`、实际模型路由与时间戳）及精确候选，先核逐字节/全字段身份再确认；同一 `taskId/attempt/版本/状态` 但业务负载不同不得确认。一次 Synced 只确认该候选声明且全字段仍匹配的记录，不得清空全表。未确认候选重写前必须读回当前表并逐字节等于该候选，旧候选不得覆盖后来写入的完整新表；不满足返回 `STORAGE_CONFLICT`。业务发布候选（完整表，不止 `claims` 行）写前同样必须核最新磁盘表：已存在的未声明记录必须逐字段不变，不能被漏掉、改状态/告警或清 warning；只允许按既定规则修剪“已有同键更高 attempt 代表且已确认”的旧终态，未声明的新增行仍受既有 attempt/容量规则约束。标记维护候选必须从当前磁盘最新表出发：除已确认事实行的 `durabilityWarning true→false`、内部版本 +1 与允许的 `updatedAt` 外，候选与磁盘表逐记录全字段一致；未由确认事实覆盖的记录（如另一任务的未确认 B）不得被标记凭据顺带清告警，否则拒绝。终态 Unknown/启动中断的确认维护由首次装载或 advance 触发，每次最多一次确认尝试，失败按注入单调时间 1s 起指数退避至 30s；维护只确认记录，不调用适配器，不把 `queued repairRequired` 带入自动执行。
- **资源准入**：每 CoreApp 引擎最多 4 个 running（含已产出未提交结果），最多 16 个驻留请求槽（准备中/queued/running/pending/待 repair），全引擎媒体工作缓冲 256 MiB。读媒体前预留一槽 + 70 MiB（45 MiB 有效 + 25 MiB 读取/`Arc` 暂存），准备完成后缩减为实际持有字节；PNG 结果分配前再计入预算。共享同一 `Arc` 的 clone 只记一次，新增独立读取/分配必须计入。槽/字节不足在读取前返回 `STORAGE_CONFLICT`（无 revision/`task_input_changed` 上下文，固定文案“任务队列容量已满，请稍后重试”），不创建任务；不读取后截断，不在执行时重读文件绕过预算。5000 记录上限不等于内存请求上限。
- **提交幂等**（同一 `documentId+nodeId+batchIndex`）：
  1. 先完成请求准备（§14.1.1）、快照和 `inputRevision`。
  2. 在任务表串行临界区内查找该键的活动任务（`queued/running`）。
  3. 若存在且 `inputRevision`、`providerId`、`adapterId`、`modelKey`、`remoteModelId`、`executionMode` 全部相同 → 幂等返回现有 `{taskId, attempt, state, inputRevision}`，不新建、不重复执行。
  4. 若存在但任一身份不同 → `Err(STORAGE_CONFLICT)`，`context.kind='task_input_changed'` 带 `taskId/attempt/state/activeInputRevision/requestedInputRevision`；不写任务表、不复用旧任务。调用方必须先取消再提交。
  5. 无活动任务 → 分配新 `taskId`/`attempt`，写入 `queued`（`DURABLE`）后才开始执行。任务表写入未确认（含 `AfterReplace`）→ `IO_ERROR`，不执行；不得先发请求后补登记。
  6. 终态后再次提交 → 新 `attempt`/新 `taskId`；不得复用旧任务成功结果。
  7. **登记 `AfterReplace`**：`queued` 写入 rename 已发布但目录 fsync 失败时，任务已可见但未获耐久确认，**禁止执行**。记录保留 `durabilityWarning=true`、`executionStarted=false`；查询结果必须能区分“待确认/未执行”，不能把 `state=queued` 当成正在运行。调用方通过 `repair_task_registration` 重写同一条 `queued` 记录并确认，或 `cancel_task` 取消；重复提交相同输入只能返回该任务并带 `repairRequired=true`，不得返回永不运行且无法恢复的 `queued`，也不得另建第二任务。`BeforeReplace` 失败则任务不存在，直接 `IO_ERROR`。
- **UI 命令映射**：UI 的 `task.retry` 不新增核心命令，重新调用 `submit_image_task`（终态任务 → 新 `attempt`/新 `taskId`；活动任务 → 按上面的幂等/冲突规则处理）；`repairRequired=true` 的“修复”调用 `repair_task_registration`，“取消”调用 `cancel_task`。UI 的“任务订阅”只重新查询 `get_task`/`list_node_tasks`/`list_document_tasks`，不维护第二份任务状态。
- 每次 `submit`/`repair`/`cancel`（包括登记 `IO_ERROR`）后，UI 必须查询 `list_document_tasks` 和 `get_document_snapshot` 读取权威任务/正文状态；`submit` 的精简返回不假装包含全部 `repairRequired` 字段，UI 不得根据提示词/错误文本重建任务或节点。
- **候选路由登记**：默认路由若将来切换候选，必须在发送每个候选前，在同一任务临界区内把该候选的 `routeCandidateIndex`/`inputRevision`/`remoteModelId` 原子登记到任务记录；候选变化后，旧候选结果因身份不匹配被丢弃。阶段 3 只验证固定 mock 路由，不实现真实候选协议，但字段与校验不能省。
- **取消与结果提交互斥**：`cancel_task` 与结果提交使用同一 per-task 锁和任务表串行边界。
  - 取消先到：任务 `cancelled`（`DURABLE`）；结果提交随后看到非 `running`，丢弃结果，只可清理独占未发布临时媒体，不写节点/历史，已发布最终媒体保留。
  - 提交先到：任务 `succeeded`；`cancel_task` 看到终态，幂等返回 `succeeded`，不把节点改成取消。
  - 禁止“先校验通过、释放锁、再被取消、再写节点”。
  - 取消首次 `BeforeReplace`：保持原 task、执行槽、pending 与资源不变，返回 `IO_ERROR`，不先永久删除 pending；首次 `AfterReplace`：立即建立 `cancelled + Unknown` 执行栅栏，隔离/丢弃 pending，迟到结果不得写节点或任务；重试取消只确认同一记录，不重新执行。
  - close 检查集合包括当前文档 `queued/running/repairRequired` 及所有尚未业务确认的取消记录/取消执行槽，不能只查非终态；已确认取消不因标记维护失败变回活动。
- **结果提交顺序**：媒体文件 → 节点状态 → 任务终态。媒体先在锁外写到临时/最终文件（原子），提交锁内复核 R4（§10.2 第 8 条），写节点（文档会话锁，锁顺序任务→文档），再写任务终态。**首终态 Before 且仍持同一 D 时**才回滚进入临界区前的完整文档/会话元数据；首写已发布或 D 释放后不再回滚，维护失败不得吃掉新图编辑。任务终态 `AfterReplace`：保留已发布内容但标 `durabilityWarning`，不得当已确认成功，加载时对账重写终态。**已发布最终媒体保留**：媒体 `write_new` After 为 `IO_ERROR`+`STORAGE_WRITE_FAILED`，不绑定节点/不报成功，保留完整孤儿供阶段 4 引用保护 GC 处理；R4 拒绝/首终态 Before 后只可清理独占未发布 temp 或内存缓冲，最终名发布后不得按未发布临时文件删除，不新增任意路径删除旁路。阶段 3 不承诺任务表与画布文件的跨文件事务；成功顺序固定，崩溃窗口留阶段 4 对账。
- **重启**：首次任务用例可惰性把磁盘 `queued/running` 迁移为 `interrupted` 并 `DURABLE` 写；迁移失败保 `interrupted+warning`，不自动重发；只维护本进程捕获的重启遗留集合，后续查询不得把本进程新建任务再判作遗留。阶段 3 mock 无 `providerTaskId`，不自动重发，UI 可重试；远端视频恢复属阶段 5。节点侧按 §4.4 把中断的 `queued/generating` 标为 `failed`。坏表不自动清空；首次装载完成与待确认恢复记录分开。
- **取消语义**：只承诺停止本地执行/等待并阻止迟到回写；不承诺远端停止或不计费（§10.2）。节点 `generationStatus` 只出现 `queued/generating/succeeded/failed`，取消写 `failed` + 固定文案“已取消”；`cancelled` 只留在任务表（D7）。
- 阶段 3 成功顺序：媒体文件 → 节点状态；**不写历史**（历史在阶段 4 接入，接入时必须遵守“媒体 → 历史 → 节点”及失败回滚）。阶段 3 mock 不调用网络，不产生 `providerTaskId`。
- 任务订阅/快照：UI 在每次变更后重新查询 `get_task`/`list_node_tasks`/`list_document_tasks`；core 可在任务表 `DURABLE` 写入后发通知，但通知不是第二份状态存储。UI 用 `documentId+nodeId+batchIndex` join，不解析 `generationError` 文本。
- mock 场景（由组合根/测试依赖显式注入；产品代码/IPC/UI 不暴露）：

| 场景 | 注入行为 | 结果 |
| --- | --- | --- |
| `success` | 延迟后写合成 PNG，更新节点 | 任务/节点 `succeeded`，媒体引用有效 |
| `auth_failure` | 返回 401/403 | `PROVIDER_AUTHENTICATION`；节点失败；不换模型、不重试 |
| `invalid_parameter` | 本地校验失败；或上游 4xx | 本地 `INVALID_INPUT`；上游 `PROVIDER_REMOTE`；不降级 |
| `timeout` | 超过本地 deadline | `PROVIDER_TIMEOUT`；节点失败 |
| `cancel` | 运行中取消，随后 mock 仍返回成功 | 任务 `cancelled`、节点 `failed`“已取消”；迟到结果按 R4 丢弃 |
| `storage_failure` | 媒体或任务表写入失败 | `IO_ERROR`+`STORAGE_WRITE_FAILED`；节点失败；不留下半成品媒体/历史 |
| `registration_after_replace` | `queued` 写入 rename 后目录 fsync 失败 | 任务可见但 `durabilityWarning=true`、`executionStarted=false`、`repairRequired=true`；不执行；可修复/取消 |
| `network` | 模拟无法建立连接 | `PROVIDER_NETWORK`；节点失败；不自动重试 |
| `dns` | 模拟域名解析失败 | `PROVIDER_DNS`；节点失败；不自动重试 |

  - 六类主结果（成功、鉴权失败、参数拒绝、超时、取消、存储失败）加 `network`/`dns` 模拟分类；模拟错误**不等于**真实 DNS/TLS/协议网络验证，后续仍须本地 mock HTTP 做真实协议测试。
  - 错误场景由 fixture/测试适配器和可控时钟/存储故障边界确定性注入，不改产品源码；UI U8–U15/U19/U22 依赖该注入。

**M3-T1 内部层实现状态（2026-11-29）**

- 新增私有 `task_store`/`task_resources` 模块（`lib.rs` 私有 mod，无公开 API）：严格任务表解析/有界校验/编码、最高 attempt 保留与安全修剪、容量拒绝、三类发布结果、精确候选确认与告警标记维护、1s–30s 确认退避，以及 4 running/16 槽/256 MiB 资源账本。U9–U12、执行/`advance_tasks`、取消/close 集成、mock 注入与重启迁移由后续 M3-T2 实现；T1 层本身不置 `mockReady`。
- 反例测试覆盖：连续 After + 重启不假确认、精确候选字节不符不确认、首 Synced 后标记维护失败不回滚、跨任务 Unknown 经其他任务写入不丢、旧未知候选重写不得擦掉后写入的完整新表、业务发布不得夹带未声明 B 的未确认 false 或漏掉后续 B、A 的标记凭据不得顺带清未确认 B 的告警、确认必须绑定完整业务负载（同身份/版本但不同 `inputRevision` 拒绝且从最新完整表重发可保 B）、修剪后 attempt 仍增/容量不足保留 Unknown、损坏表 `INVALID_FILE` 不重置。
- 记录替换冻结业务身份（`documentId/nodeId/batchIndex/attempt/inputRevision/路由身份/createdAt/deadlineAt`），只允许状态、`executionStarted`、告警/错误、`updatedAt` 与内部版本按 +1 前进；阶段 3 无候选切换协议，后续需显式路由变更事务。
- 保存/发布仍为单进程单写者边界；不宣称跨进程 CAS，不承诺冲突后原地恢复。

**M3-T2 任务用例实现状态（2026-11-29，mock）**

- 实际新增公开面：`CoreApp::new_with_mock_tasks`、`submit_image_task`、`cancel_task`、`get_task`、`list_node_tasks`、`list_document_tasks`、`repair_task_registration`、`advance_tasks`，以及 `api::MockTaskBackend::success_after(Duration)`。公开 DTO 形状、`CoreAppConfig` 与 `CoreApp::new` 不变；故障 mock 构造仅 crate 私有/测试，无 UI/IPC/环境变量场景开关。
- 引擎为显式驱动：core 不建线程/不 sleep/不引入异步运行时；`advance_tasks` 每次最多 4 个任务、每个最多一个 phase（queued→running、running→produces pending、pending→commit、queued 超时、终态确认维护）。mock 成功写硬编码 1×1 PNG；失败场景映射 `PROVIDER_AUTHENTICATION`/`PROVIDER_REMOTE`/`PROVIDER_TIMEOUT`/`PROVIDER_NETWORK`/`PROVIDER_DNS`/`IO_ERROR`，不经网络。
- U9 先做 70 MiB/槽位准入，再走唯一准备工厂；登记为 `queued + warning=true`，Synced 后精确事实 marker 清 warning，再允许推进；After 保 `queued + warning + !executionStarted`，不执行，U12 修复或 U10 取消。U10 首次 Before 保 pending/资源，首次 After 立即取消栅栏并释放，重试只确认同一记录；U12 保原 taskId/attempt/deadline，成功后只授予一次执行许可。`close_document` 在最终移除会话前取消当前文档活动/未确认取消任务；任一取消未确认则保留会话并返回 `IO_ERROR`。
- 首载把磁盘 `queued/running` 迁移为 `interrupted + warning` 并更新节点失败文案，不自动重发；迁移失败的旧候选保留 warning，不静默清表。任务表与画布仍非跨文件事务，媒体最终发布后不 unlink；阶段 3 不写历史，不调用真实 provider/Keychain。
- 本批测试覆盖：mock 成功/鉴权失败/超时/取消/媒体写入失败/参数冲突、取消 Before 保 pending、取消 After 栅栏与重试、登记 After→修复 After→再修复→只执行一次、终态 After 由后续 advance 精确确认、重启迁移与新 attempt、close 取消/Before 保会话、U11 排序/幂等与 `task_input_changed`；资源账本上限与 T1 确认协议保持。**T2 core 已按 task-engine-contract §15 接收**；本地mock HTTP测试范围见下一项最新接收，仍待阶段3出口的真实窗口任务UI与完整app生成/关闭接线；`realReady`恒false。
- 本地 mock HTTP（2026-11-30 主会话§9.51接收）：H1测试专用transport的启动前lease/完成截止仲裁/取消Retired清退/有界回执/实际capacity/Commit持T先drop后释账保持。H2原严格消息/多参考/计数/完整长度与有界server短IO已由开阳实际24场景分别通过；慢写真实timeout2次、完整单请求20,008,951字节无重发，慢读真实timeout1次，资源归零。**按[HTTP卡§11](<mock-http-contract.md>)及[主会话固定fixture](<../../.local-data/stage3-h2-r4-b1a-i-lead-r1/mock_http_fixture_retained.rs>)aefe2d40接收测试专用范围**。§9.51作者a6b3d7cc原工装仍漏同步；§9.52作者r6 e511501e已正确同步并经[主会话新复跑](<../../.local-data/stage3-b1a-i-fix-lead-r1/report.md>)24/24收口，真实write超时4/read1、单请求20,008,951字节无重发。执行副本仅保根/固定同SHA PNG，不改r6断言/前置；未执行原run.sh，不重改已过client/server。无真实provider/TLS/Keychain/公网DNS或墙钟180秒实测，不因此通过阶段3。

**M3-P 请求准备实现状态（2026-11-29）**

- core 新增私有 `task_prepare` 模块与唯一准备工厂；生产入口 `CoreApp::prepare_image_task` 仅 crate 内可见，U9–U12 公共 DTO、`CoreAppConfig`、`CoreApp::new` 均不变。任务登记/执行/repair/cancel/close、mock 注入与 `advance_tasks` 已由 M3-T2 实现并接收；准备层本身仍只读，不写任务表/节点/媒体，也不因此置 `mockReady=true`。
- 工厂校验：目标文档会话与 `image` 节点；实际配置路由（provider/model 启用、kind=image、`effective_available`、D10 `supportedSizes`）；显式 `modelKey` 不换模型/不降尺寸，默认按 route 原序跳过尺寸不支持候选，并区分“无合格模型”（`MODEL_NOT_CONFIGURED`）与“全候选尺寸不支持”（`UNSUPPORTED_IMAGE_SIZE`）；prompt 只做 trim 非空与 ≤20,000 字符检查，发送/摘要保留原文；`batchIndex` 0–3；参考图稳定去重后 ≤16 张、单图 25 MiB、总量 45 MiB，超限拒绝不截断；每个文件只读一次，同一不可变 `Arc` 缓冲用于魔数校验、摘要与发送。生产准备桥在共享 `config_gate` 的短临界区内加载模型配置，释放后才读文档/媒体；`RunMode::Real` 或未注入 mock 返回 `UNSUPPORTED_PROVIDER`，准备层不读取真实密钥。
- `PreparedImageTask`/`PreparedMedia`/`ValidatedEffectiveRequest` 字段私有；`PreparedImageTask` 只能由工厂产出，跨模块只读访问；`PreparedMedia::from_validated` 对同一 `Arc` 重新执行文件名扩展名、图片魔数与大小校验（`probe_bytes`），不信任调用方先前的 probe；`contentSha256` 也由同一 `Arc` 字节计算。`ValidatedEffectiveRequest::new` 逐项核对快照媒体（kind/fileName/contentSha256/顺序），兄弟模块不能凭可写字段拼出伪 digest 或不相符快照。D12 固定向量与 JCS 规则不变。
- 准备失败不写任务表/节点/媒体；准备成功也不代表登记时文档会话/节点仍有效，状态机受理前仍须在 `task → document` 顺序重新核身份与 `closing`。

#### 14.4.2 最小模型配置与凭据

**D10 目录消费边界**

- **生成产物已落地**（2026-11-27 生成端验收，51 模型/24 尺寸/五类适配器；Rust 消费器已实现并接收，见 M3-P 状态）。运行时只读编译期嵌入的 `crates/drawcanvas-core/data/model-catalog.json`；摘要常量见 `crates/drawcanvas-core/data/model-catalog.expected.rs`，语义向量见 `crates/drawcanvas-core/tests/fixtures/model-catalog-semantics.json`。启动校验顺序固定：
  1. 对完整嵌入字节计算 SHA-256，先与 `MODEL_CATALOG_FILE_SHA256` 比较；不一致立即拒绝，**不解析**。
  2. 通过后做有界解析（`schemaVersion=1`、深度/体积/重复键限制），核对 `catalogVersion == MODEL_CATALOG_VERSION`、`payloadSha256 == MODEL_CATALOG_PAYLOAD_SHA256`、`provenance.sourceCommit == MODEL_CATALOG_SOURCE_COMMIT`、`provenance.sourceSha256 == MODEL_CATALOG_SOURCE_SHA256`，并要求 `schemaVersion == MODEL_CATALOG_SCHEMA_VERSION`。
  3. `provenance.sourcePath` 必须是 `src/shared/domain/models.ts`；`sourceBlobOid`/`generatorSha256` 是审查常量，可核对但不替代完整文件摘要。
  4. 语义向量只用于测试：先核对 `MODEL_CATALOG_SEMANTICS_SHA256` 再消费；不得作为运行时模型表或用户默认配置。
  任一校验不一致 → 生成禁用，错误 `PROVIDER_ERROR` + `MODEL_NOT_CONFIGURED`；不清空用户配置、不回退手抄表。
- **实际字段以生成产物为准**（不另造别名）：
  - 顶层：`schemaVersion`、`catalogVersion`、`payloadSha256`、`provenance{sourcePath,sourceCommit,sourceBlobOid,sourceSha256,projectionVersion,generatorPath,generatorSha256,toolchain{node,typescript,vite}}`、`data`。
  - `data`：`modelKinds`、`adapterIds`、`imageGenerationAspectRatios`、`imageGenerationResolutionTiers`、`providers`、`imageGenerationSizes`、`defaultModelKeys`、`models`、`unknownImageSizing`。
  - `data.models[]`：`key`（目录模板 key）、`providerId`（模板 provider ID）、`remoteModelId`、`displayName`、`kind`、`description`、可选 `badge`；仅 image 模型带 `imageSizeMappings` 与 `imageSizing{options,defaultSize,supportedSizes,uiNormalizations}`（`supportsAutomaticImageSize` 可选）。非 image 模型不得被当作图片能力。
  - `data.providers[]`：`catalogProviderId`、`adapterId`、`kindsWithBuiltinModels`、`builtinModelKeys`。
  - `data.defaultModelKeys` 只有 `image`/`chat`，是模板默认，不是用户路由；`data.unknownImageSizing` 是未知模型回退，形状同 `imageSizing`。
  - 语义向量 fixture 顶层：`schemaVersion`、`catalogVersion`、`sourceSha256`、`imageSizingCases`、`lookupCases`、`remoteLookupCases`、`providerModelKeyCases`、`configuredModelCases`、`inferKindCases`、`isImageGenerationSizeCases`、`missingRouteCases`、`primaryModelKeyCases`；`imageSizingCases` 含 `adapterId`、`modelKey`、`options`、`defaultSize`、`supportedSizes`、`uiNormalizations`、`missingNormalizedSize`。

本机已核对（2026-11-27，消费端仍需用同样顺序复核）：

| 项 | 实际值 |
| --- | --- |
| `MODEL_CATALOG_SCHEMA_VERSION` | `1` |
| `MODEL_CATALOG_FILE_SHA256` | `65b0944dca2c3e65bc716339437b34c434740ebc1f0535843c230774277cac61` |
| `MODEL_CATALOG_VERSION` | `catalog-v1:sha256:550bae9209e6676e124ac32b367f74188cb9e1e22eb64311d4655b3422ebb742` |
| `MODEL_CATALOG_PAYLOAD_SHA256` / JSON `payloadSha256` | `550bae9209e6676e124ac32b367f74188cb9e1e22eb64311d4655b3422ebb742` |
| `MODEL_CATALOG_SOURCE_COMMIT` | `19d17618d200ba80280f8650e935fc2a72c3f41e` |
| `MODEL_CATALOG_SOURCE_BLOB_OID` | `9dee814846a3984a7cc176f9474d5d1d972f9d84` |
| `MODEL_CATALOG_SOURCE_SHA256` | `728b925c611b3d56354b2f02f8ceafa505e54853a85e90a33218adacd1b62304` |
| `MODEL_CATALOG_GENERATOR_SHA256` | `20514bcbb2570688f4f63a8fec8a66d791599d3a227c320c0f35bdf98b30938f` |
| `MODEL_CATALOG_SEMANTICS_SHA256` | `d6edd20e5df8cb40086eb9981f9fdb68e1f8b961d0ea56bbfae2b2a79e69ef37` |

- D10 三项已审定（2026-11-27）：受控 TS 求值、目录 JSON + 仅摘要的 Rust 常量 + 语义向量、保留五种适配器；不生成全协议能力表。目录的 `adapterIds` 保留 `openai`/`openai-sub2api`/`apimart`/`volcengine`/`minimax`；APIMart 即使 `builtinModelKeys` 为空也必须保留，不能把“零内置模型”解释为“不支持该模态”。`kindsWithBuiltinModels` 只表示目录中有该类模板，真实操作分派/能力由适配器与 mock 协议测试判断；不得据模型数量推断图片/视频/语音能力。生成端与离线 `--check` 已验收；Rust 消费器仍待实现，不能算整链完成。
- 目录是内置模板与图片尺寸信息，**不是用户 provider/路由配置**。运行时身份：
  - `providerId`：实际配置 provider 实例 ID（UUID 或保留旧 ID），不是目录模板 provider ID。
  - `adapterId`：该实例的适配器类别。
  - `remoteModelId`：实际远端 ID，原样保留。
  - `modelKey`：必须等于 `${providerId}:${remoteModelId}`；不能沿用模板 key，也不能手造第二套。
- 目录查询按 `(adapterId, remoteModelId)` 找模板能力；`catalogVersion`/显示名/badge/描述不进入 D12。
- **尺寸支持只读 `imageSizing.supportedSizes`**（测试对照 `imageSizingCases.supportedSizes`）；`imageSizeMappings` 是能力/映射元数据，`options` 是 UI 选项，`defaultSize` 是默认值而不是支持证明，`uiNormalizations`/`missingNormalizedSize` 只是 UI 建议/缺失回退。显式不支持 → `INVALID_INPUT` + `UNSUPPORTED_IMAGE_SIZE`，不换模型、不降尺寸；默认路由跳过不兼容候选。**禁止用 `uiNormalizations` 放行或把 `720x1280` 偷改成 `2160x3840`**。
- **消费测试**：篡改嵌入 JSON 任一字节 → `FILE_SHA256` 不符，解析前拒绝；来源/版本/payload 任一不符 → `PROVIDER_ERROR`+`MODEL_NOT_CONFIGURED`，不清配置；逐模型对照 `imageSizingCases.supportedSizes`；对 `gpt-image-2` 显式请求 `720x1280` 必须 `INVALID_INPUT`+`UNSUPPORTED_IMAGE_SIZE`，即使 `uiNormalizations` 给出 `2160x3840` 也不得采用；`options`/`defaultSize` 不得替代 `supportedSizes`；未知 key 才用 `unknownImageSizing`。
- 阶段 3 新增/可见模型只保证目录可解析的 `source:'builtin'`；读入的 discovered/manual 模型必须保留、不删除，是否可生成按 adapter/kind/catalog 实际能力校验；真实供应商目录发现留阶段 4/5。

**本地模型配置（沿用 Electron model v8）**

- 文件：`{nativeRoot}/settings/model-config.json`，磁盘顶层继续是 Electron model v8：`schemaVersion:8`、`providers[].id/name`、`models[].key`、`modelRoutes.<kind>.modelKeys`；保留 `encryptedApiKey`、`connectionStatus`、`lastTestedAt`、`lastSyncedAt`、`description`、`badge`、`imageSizeMappings`、`source` 等既有字段。旧密文不解密、不当可用凭据、不覆盖为新密文（D5）。
- 原生元数据放同一文件的独立 `_native` 对象；它不是 model v8 的顶层版本：

```json
{
  "schemaVersion": 1,
  "configRevision": 1,
  "secretRefs": {},
  "pendingSecretCleanup": []
}
```

  - `secretRefs` 按实际 `providerId` 关联，只存非敏感引用；`pendingSecretCleanup` 保存待清理的旧代次引用（不暴露 UI）。`_native` 不出现在 UI DTO、日志、错误或任务表。
  - 合法 v8 但无 `_native` → `configRevision=0`、无可用原生凭据；先无损/有界读入再使用。
  - 文件缺失 → 空 v8 + `configRevision=0`；首次 `set_model_config` 创建。文件损坏/未知顶层 `schemaVersion` → `INVALID_FILE`，不自动重置。
- UI DTO 与磁盘映射：`providerId ↔ providers[].id`、`displayName ↔ providers[].name`、`modelKey ↔ models[].key`、`routes[modality] ↔ modelRoutes[modality].modelKeys`。存储层不得把 DTO 直接当 v8 写盘，也不得因 DTO 只显示 builtin 就删除读入的 discovered/manual 或未显示字段；v8 已知字段按 §4.8 保留/规范化，未实现交互的条目照常保留，是否可生成按实际 adapter/kind/catalog 校验。
- 示例（fixture 用合法保留域名；mock 适配器不联网）：

```json
{
  "schemaVersion": 8,
  "providers": [
    {
      "id": "fixture-provider",
      "name": "Fixture Provider",
      "adapterId": "openai-sub2api",
      "baseUrl": "https://fixture.invalid/v1",
      "enabled": true,
      "connectionStatus": "untested"
    }
  ],
  "models": [
    {
      "key": "fixture-provider:gpt-image-2",
      "providerId": "fixture-provider",
      "remoteModelId": "gpt-image-2",
      "displayName": "GPT Image 2",
      "kind": "image",
      "description": "fixture",
      "enabled": true,
      "available": true,
      "source": "builtin"
    }
  ],
  "modelRoutes": {
    "image": {"modelKeys": ["fixture-provider:gpt-image-2"]},
    "video": {"modelKeys": []},
    "chat": {"modelKeys": []},
    "audio": {"modelKeys": []}
  },
  "_native": {
    "schemaVersion": 1,
    "configRevision": 1,
    "secretRefs": {},
    "pendingSecretCleanup": []
  }
}
```

- 约束沿用 §4.2，不另立范围：provider `id` 1–128、`[A-Za-z0-9-]` 且首字符字母数字；`name` 1–100；`baseUrl` ≤2000、HTTPS、仅 `openai-sub2api` 允许本机 HTTP、不得含 userinfo/query/hash、`openai` 固定 `https://api.openai.com/v1`；每类路由最多 3 个候选、去重、kind 匹配、不得指向 disabled/unavailable。mock 的合法 fixture 用保留测试域名（如 `https://fixture.invalid/v1`），不把空/非法地址写进可移植 v8。
- `configRevision` 与文档修订一样有界：≤ 2^53−1；达到上限返回 `STORAGE_CONFLICT` + `context.config_revision`，不回绕、不写文件。
- 本裁决不移动既有 `prefs v3`/`recent v1`/`canvas v1` 承诺；model v8 只做无损读写，v0–v7 仍留阶段 4。

| 编号 | 用例 | 输入 | 成功结果 | 失败码 |
| --- | --- | --- | --- | --- |
| U13 | `get_model_config` | 无 | `{configRevision, catalog, runMode, providers, models, routes, mockReady, realReady}`；不含 `secretRef`/`encryptedApiKey`/密钥 | `INVALID_FILE`（配置损坏）、`IO_ERROR` |
| U14 | `set_model_config` | `expectedConfigRevision` + 非敏感可见 `providers/models/routes` DTO | `{configRevision, changed, durability, providers, models, routes}` | `INVALID_INPUT`、`STORAGE_CONFLICT`+`context.config_revision`、`PROVIDER_ERROR`+`MODEL_NOT_CONFIGURED`（目录无效）、`IO_ERROR` |
| U15 | `set_provider_credential` | `expectedConfigRevision`、`providerId`、`secret` | `{providerId, hasApiKey:true, credentialState:"configured", durability, cleanupPending}`；只写合成 store（阶段 3；真实 OS store 暂缓） | `INVALID_INPUT`、`STORAGE_CONFLICT`、`ENCRYPTION_UNAVAILABLE`、`IO_ERROR` |
| U16 | `clear_provider_credential` | `expectedConfigRevision`、`providerId` | `{providerId, hasApiKey:false, credentialState:"missing", durability, cleanupPending}`；重复调用幂等 | `STORAGE_CONFLICT`、`ENCRYPTION_UNAVAILABLE`、`IO_ERROR`、`NOT_FOUND` |
| U17 | `get_provider_status` | 无 | `{providers:[{providerId, enabled, hasApiKey, credentialState, cleanupPending}]}`；不含密钥/引用 | `INVALID_FILE`、`IO_ERROR` |

**`get_model_config` 形状**

```json
{
  "configRevision": 1,
  "catalog": {
    "valid": true,
    "catalogVersion": "catalog-v1:sha256:<64 位小写十六进制>",
    "sourceCommit": "<40 位 Git 提交>",
    "sourceSha256": "<64 位小写十六进制>",
    "error": null
  },
  "runMode": "mock",
  "providers": [
    {"providerId":"fixture-provider","adapterId":"openai-sub2api","displayName":"Fixture Provider","baseUrl":"https://fixture.invalid/v1","enabled":true,"hasApiKey":false,"credentialState":"missing","cleanupPending":false}
  ],
  "models": [
    {"modelKey":"fixture-provider:gpt-image-2","providerId":"fixture-provider","remoteModelId":"gpt-image-2","kind":"image","displayName":"GPT Image 2","source":"builtin","enabled":true,"available":true}
  ],
  "routes": {"image":["fixture-provider:gpt-image-2"],"video":[],"chat":[],"audio":[]},
  "mockReady": true,
  "realReady": false
}
```

- `catalog.valid=false` 时 `catalog.error` 返回固定的 `PROVIDER_ERROR`+`MODEL_NOT_CONFIGURED`（不含路径/原文），`providers/models` 可返回配置但 `available:false`，`mockReady/realReady` 均为 false；生成入口禁用。
- **有效可用性（保守）**：`available = D10 目录确认 (adapterId, remoteModelId, kind)` 且磁盘条目的 `available` 不为 `false`。读取不删除、不重置既有 `available:false` 条目；U14 派生字段仍不可写。`set_model_config` 不得把 route 指向有效 `available:false` 的模型，既有旧文件可保留该引用但 readiness=false。provider/model 启用状态分别校验，route 还要求 provider 存在且启用。
- **配置字节上限**：`settings/model-config.json` 超过 20 MiB 属内容约束，返回 `INVALID_FILE` 且原字节不改；权限/设备等真实 I/O 失败仍返回 `IO_ERROR`。不扩大上限、不新增 detail。
- `runMode` 由组合根显式注入（`mock`/`real`），不是用户设置。`MockReady`：`runMode=mock` + mock 适配器已注入 + 目录有效 + 至少一条启用模型/路由；`hasApiKey` 仍为 false。`RealReady`：`runMode=real` + 目录有效 + 路由/模型/provider 启用 + 原生凭据可解析 + 该模态真实适配器已实现；阶段 3 真实适配器未实现，`realReady` 恒为 false。**UI 只消费 `mockReady/realReady`；`hasApiKey=true` 本身不等于 `RealReady`。真实模式网络/鉴权失败绝不回退 mock；阶段 3 真实适配器未实现时提交返回 `UNSUPPORTED_PROVIDER`，不得转 mock。**
- `credentialState`：`missing|configured|decrypt_failed|unavailable`；`hasApiKey` 只表示原生 `secretRef` 存在，不表示可解密或可跨进程恢复。逐项匹配：`NotFound`/`InvalidRef`→`missing`（需要重新配置，resolver 映射 `PROVIDER_NOT_CONFIGURED`）；`Unavailable`→`unavailable`（`ENCRYPTION_UNAVAILABLE`）；真正 `DecryptFailed` 或空 secret→`decrypt_failed`（`KEY_DECRYPT_FAILED`）。`hasApiKey` 可为 true 而 state 为 `missing`，磁盘引用不自动清掉。`cleanupPending` 表示 `_native.pendingSecretCleanup` 非空，UI 只显示“待清理旧凭据”，不显示引用。
- `assertModelReady`（提交任务前）：目录有效、路由有候选、provider/model 启用、kind 匹配；`runMode=real` 还要求原生凭据可解析，失败分别 `MODEL_NOT_CONFIGURED`/`PROVIDER_NOT_CONFIGURED`/`KEY_DECRYPT_FAILED`。`runMode=mock` 跳过凭据检查，但也不伪造 `hasApiKey`。

**`set_model_config` 请求形状**

```json
{
  "expectedConfigRevision": 0,
  "providers": [
    {"providerId":"fixture-provider","adapterId":"openai-sub2api","displayName":"Fixture Provider","baseUrl":"https://fixture.invalid/v1","enabled":true}
  ],
  "models": [
    {"modelKey":"fixture-provider:gpt-image-2","providerId":"fixture-provider","remoteModelId":"gpt-image-2","kind":"image","displayName":"GPT Image 2","enabled":true}
  ],
  "routes": {"image":["fixture-provider:gpt-image-2"],"video":[],"chat":[],"audio":[]}
}
```

- **UI `models.select` 映射**：不新增第二套 `select_model` 命令。UI 先 `get_model_config`，修改 `routes[modality]`，再以当前 `configRevision` 调用 `set_model_config` DTO；`set_model_config` 是唯一写路由的命令。凭据仍只走 U15/U16。
- 请求是**非敏感可编辑请求投影**，不是 `get_model_config` 的返回 DTO，也不是磁盘 v8 的直接替换：调用端先去掉 `hasApiKey/credentialState/available/source` 等派生字段，再按 `providers`/`models` 做 `providerId`/`modelKey` upsert；请求中未出现的既有 provider/model（尤其 discovered/manual 或当前 UI 未显示条目）**原样保留，不删除**。阶段 3 不提供删除 provider/model 的命令；省略不等于删除。凭据写入后必须重新 `get_model_config` 获取最新 `configRevision`，不能沿用旧修订。
- 可编辑字段：provider 的 `adapterId/name/baseUrl/enabled`；model 的 `displayName/enabled`。其余 v8 已知字段（`encryptedApiKey`、`connectionStatus`、`lastTestedAt`、`lastSyncedAt`、`description`、`badge`、`imageSizeMappings`、`source`、`available` 等）保留既有值；新 model 只允许目录可解析的 `source:'builtin'`，不接受请求方写 `source`。
- 校验：provider 数 ≤50、model 数 ≤1000、provider ID/名称/URL、路由上限与去重按 §4.2；`modelKey == providerId + ':' + remoteModelId`；provider 存在；kind 四类之一；目录 `(adapterId, remoteModelId)` 必须存在且 kind 一致；路由只能引用存在、启用、kind 匹配的模型，每类 ≤3。
- `_native.secretRefs` 按 providerId 保留；provider 的 `adapterId` 变更且已有原生凭据 → `INVALID_INPUT`，要求先清除；不得因 DTO 省略 provider 而删除其 `_native` 引用。
- 拒绝 `secretRef`、`hasApiKey`、`credentialState`、`available`、`source` 等派生/敏感字段（未知字段拒绝）。
- 全部校验通过后才写；`configRevision+1`，`DURABLE`；写入前 `expectedConfigRevision` 必须等于当前值，否则 `STORAGE_CONFLICT` + `context.config_revision`，不写文件。规范化后内容完全相同 → `changed:false`，不写文件、不增修订。
- `AfterReplace` → 成功侧 `durability:"unknown"` + 告警；不得当已确认。`configRevision` 是否生效按实际内容核对，不能盲重放。
- 不允许借 `set_model_config` 写密钥或旧 `encryptedApiKey`；凭据只走 U15/U16。

**凭据边界（阶段 3 只接合成 store）**

- 阶段 3 **不接真实 OS 钥匙串**：`security-framework`/`keyring` 不进入本轮锁文件；测试用合成 store 覆盖边界，真实模式在 store/adapter 不可用时如实返回 `ENCRYPTION_UNAVAILABLE`/`PROVIDER_NOT_CONFIGURED`，不得退回明文。真实 macOS store 在第一条真实服务商路径前实现并实测；Windows/Linux 各自环境属阶段 5。
- `set_provider_credential` 按**新代次**提交，禁止“覆盖旧项后删除”：
  1. 校验 provider 存在、secret 非空、`expectedConfigRevision` 匹配。
  2. 生成独立 generation UUID → 新 `secretRef`/新 store 项；**不覆盖旧项**。
  3. 在同一条配置写串行边界内，以 `DURABLE` 提交 `_native.secretRefs[providerId]=newRef`；若已有旧引用，把旧引用放入 `pendingSecretCleanup`，`configRevision+1`。
  4. `Synced` 确认后，才清理旧项；清理失败保留 `pendingSecretCleanup` 并返回持久性告警，不丢新引用。
  5. `BeforeReplace` 失败：只删除本次新建项；旧项、旧配置、`configRevision` 不变，返回 `IO_ERROR`。
  6. `AfterReplace`：新引用已可见，保留新旧两项并返回 `durability:"unknown"`/告警；待对账确认后再清旧项，**不得删除新项**。
- `clear_provider_credential`：先以 `DURABLE` 提交移除 `_native.secretRefs[providerId]`、把旧引用放入 `pendingSecretCleanup`；`Synced` 后删除精确旧项；删除失败保留待清理事实。`BeforeReplace` 失败配置不变；`AfterReplace` 返回告警。重复调用幂等；任何不确定提交都保留待清理事实，**不全盘枚举/清理系统钥匙串**。
- **pending-only 重试/对账**：在删除任何精确旧项之前，必须先确认当前“已去引用”配置的 file+dir 耐久（或重写同一记录得到 `Synced`）。确认失败/仍 `Unknown` 时保留旧项与 `pendingSecretCleanup` 并返回 `Unknown`，不得因“可见内容没变”报 `Synced`。主提交已确认、仅维护记账写失败的场景，结果按 `Unknown`+`cleanupPending` 报告，但不得谎称主提交未发生或旧项仍存在。
- 凭据操作与 `set_model_config` 共用同一 `configRevision`/配置写串行边界；两者并发必须由版本冲突或串行化阻止互相覆盖。
- 结果包含 `durability` 与 `cleanupPending`；不返回 `secretRef`/旧密文。日志、错误、任务表、快照均不得出现密钥、引用、`encryptedApiKey` 或 Authorization。
- 合成 store 测试必须覆盖：替换已有凭据、配置写 `BeforeReplace`/`AfterReplace`、清理旧项失败、`clear` 的提交/删除次序、并发 `set_model_config` 与凭据修改不互相覆盖。

#### 14.4.3 只读目录投影 `get_model_catalog`（M2 加法 API）

解决“空配置无法从目录选择 adapter/模板”的缺口；旧 U13–U17 结构不变，模板只来自已校验的 D10 产物，不手抄第二张表、不把模板当用户配置、不读用户文件、不联网。

```json
{
  "catalog": {"valid": true, "catalogVersion": "catalog-v1:sha256:…", "sourceCommit": "…", "sourceSha256": "…", "error": null},
  "adapters": [{"adapterId": "openai", "fixedBaseUrl": "https://api.openai.com/v1"}],
  "models": [
    {
      "adapterId": "openai",
      "remoteModelId": "gpt-image-2",
      "kind": "image",
      "displayName": "GPT Image 2",
      "description": "…",
      "badge": "推荐",
      "imageSizing": {
        "options": [{"value": "1024x1024", "label": "1:1"}],
        "defaultSize": "1024x1024",
        "supportedSizes": ["1024x1024"]
      }
    }
  ]
}
```

- 请求 `GetModelCatalogRequest = {}`（`deny_unknown_fields`）；返回 `ModelCatalogSnapshot { catalog: CatalogStatus, adapters: CatalogAdapterView[], models: CatalogModelTemplateView[], image_generation_sizes: String[] }`，camelCase；新只读字段序列化为`imageGenerationSizes`。2026-11-30 §9.52按[B1卡§6](<app-generation-b1-contract.md>)仅批准此结果加法，§9.53已由主会话统一413/四质量/原回归、固定core重编rlib和两版44全过后按[B1卡§7](<app-generation-b1-contract.md>)接收；不是新增任务方法/配置或落盘格式。有效时直接clone同一已验证ModelCatalog的全局image_generation_sizes原序，不能用模板supported_sizes并集替代（现23项，漏全局合法1152x2048；全局表24项）。该字段只说明文档全局尺寸合法性，不能当具体模型支持证明；U9资格不变。
- `adapters` 按 D10 `adapterIds` 原序提供，保留只有 0 内置模板的 APIMart；`fixedBaseUrl` 只暴露 core 地址策略强制固定的地址（本批仅 `openai`，与 `validate_base_url` 共用同一常量），其余为 `null`，由用户显式填写。
- `models` 仅由已校验 D10 生成产物按原序投影；通过模板 provider→adapter 映射，不暴露模板 `providerId`/`key`。`kind` 为四类 DTO 枚举；`imageSizing` 只在 image 模板出现，`options`/`defaultSize` 只是建议，`supportedSizes` 才是支持集合，不提供静默 normalization 入口。
- `catalog.valid=false` 时复用静态脱敏 `CatalogStatus.error`，`adapters/models/imageGenerationSizes` 均为空，不回退第二模型表、不清既有配置；该查询不创建 `settings/model-config.json`。新字段须测精确全局原序/1152x2048和invalid空集合；不得从options/default/模板并集或app解析JSON生成。
- 新增实际模型仍要求 `modelKey = 实际 providerId + ":" + remoteModelId`，模板身份不进用户配置。

### 14.5 依赖比较与建议

| 用途 | 候选 | 版本/许可/供应链状态 | 评价 | 建议 |
| --- | --- | --- | --- | --- |
| JSON 解析/序列化 | `serde`（derive）+ `serde_json` | `1.0.229` / `1.0.154`；MIT OR Apache-2.0；已在 `Cargo.lock`；**`serde_json` 必须启用 `float_roundtrip`** | 事实标准；支持 `flatten` 保留未知字段；无 `float_roundtrip` 会让 RFC 数字样例偏移 | **已批准接入**，精确 pin；重复键检测仍需自定义受限解析器，不能只靠 `Value`/`flatten` |
| JCS 规范化 | `serde_json_canonicalizer` | `0.4.1`；MIT；新引入；依赖 `serde/serde_json/ryu-js`；`ryu-js` 锁定已审查的 `1.0.4` | 稳定版、API 窄；输入是 `Value`，不负责重复键检测，非法数会先变 `null` | **已批准接入**；必须配合 `ValidatedInputSnapshot` 前置校验，用 V0–V5/V2d/V4b 与 RFC 排序用例验收 |
| JCS 规范化 | `serde_jcs` | `0.4.0`；MIT OR Apache-2.0；未选 | 错误边界较强，但发布观察期短、传递依赖多 | 不接入本期；若主选不能证明前置边界，再回评审 |
| JCS 规范化 | 自写规范化器 | 无新依赖 | 浮点 ES6 序列化易错，需自维护 RFC 一致性 | 不作为阶段 3 首选 |
| SHA-256 | `sha2` | `0.10.9`；MIT OR Apache-2.0；已在锁文件（RustCrypto） | 与 `inputRevision`、媒体摘要同一实现 | **已批准接入**；不升 0.11，避免与锁文件分叉 |
| UUID v4 | `uuid` | `1.29.3`；MIT OR Apache-2.0；已在锁文件；`default-features=false`，仅 `std`+`v4` | 文档 ID、媒体名、taskId、凭据代次都需要 | **已批准接入**；不启用 `serde` 等多余特性 |
| macOS 钥匙串 | `security-framework` | `3.7.0` 曾评估；MIT OR Apache-2.0；**本轮不接入，不进入锁文件** | 真实 Keychain 需单独实现/实测 | 暂缓；阶段 3 只接合成 store，真实模式不可用时如实失败；真实 macOS store 在第一条真实服务商路径前实现，Windows/Linux 阶段 5 |
| 跨平台钥匙串 | `keyring` | 未接入 | 会带来 Linux Secret Service/D-Bus 依赖 | 阶段 5 再评审，不进入阶段 3 |
| 时间格式化 | 标准库 | 无依赖 | `updatedAt` 只需 UTC 毫秒 ISO-8601；手写 civil-date 转换并测试 | 采用；不引 `chrono`（已有未维护公告） |

新增依赖只允许以上已批准项：`serde_json_canonicalizer 0.4.1` + `ryu-js 1.0.4`（含 `serde_json` 的 `float_roundtrip`）是本阶段唯一新增供应链。**成员不改 `Cargo.toml`/`Cargo.lock`；根依赖由开阳的独立任务接入**。当前读回根清单与锁文件：`serde` derive、`serde_json` `float_roundtrip`、`uuid` `default-features=false`+`std/v4`、`serde_json_canonicalizer 0.4.1`、`ryu-js 1.0.4`、`sha2 0.10.9`，与批准集合一致；`security-framework`/`keyring` 未进入。最终仍需核实传递依赖并集、许可证/公告与重复版本，再跑 fmt/严格 Clippy/test/release；出现其他新包或升级要报告并逐项审查。

### 14.6 实施顺序、验收映射与待冻结项

实施顺序（评审通过后）：

1. 依赖接入 + 受限 JSON 解析器（重复键/UTF-8/深度/体积）+ JCS 规范化器 + V0–V5/V2d/V4b/RFC 排序测试（先红后绿）。
2. 文档模型、受限解析/序列化、图规则、`import_document`、`validate_connection`、`get_document_snapshot`、`close_document`（纯内存会话边界）。
3. 存储：`create/open/import_document/save/import_media`、会话状态机、`DURABLE` 原子写与 20 MB/媒体上限。
4. 本地 mock 图片任务：任务表、提交/取消/超时/网络/DNS/存储失败/迟到回写；取消与提交互斥。
5. 最小模型配置：D10 目录消费（先 `FILE_SHA256`，再来源/版本，尺寸只认 `supportedSizes`）、`get/set_model_config`（v8 主体 + `_native`）、凭据边界（合成 store；真实 macOS store 暂缓）。
6. 摇光接 UI 后，按 §11 与阶段 3 目标做本机 GUI 闭环证据（新建/导入→编辑→mock→保存→重开），不调用真实付费 AI。

**文档批次代码状态（2026-11-28）**：`api` 的 DTO/命令形状、受限 JSON、D12 固定向量/JCS、D10 只读消费与语义差分已落；`CoreApp` 已接 U1–U9（含 `read_image_media`）与 S1/S2 的核心隔离实现，文档解析/迁移、图操作、首次保存不覆盖、stale/AfterReplace/BeforeReplace 与受管媒体导入均有回归。该状态只说明当时 core 隔离测试；M1/M3-P/T2 后续已实现并接收，工作区统一 Cargo、GPUI 接线与真实 GUI 闭环仍由开阳验收。

**阶段 3 实现状态矩阵**（防止把契约预留当已实现）：

| 能力 | 阶段 3 状态 |
| --- | --- |
| image D12 投影 + mock 图片任务 | core 已实现并接收（M3-P/T2）；本地 mock HTTP 与 app 任务 UI 未实现/未验收；固定向量 V1/V2/V2r/V2d/V5 |
| video/audio D12 投影 | 只冻结契约与 V3/V4/V4b；不提供任务提交，不声称适配器已接通 |
| D10 目录消费器 | Rust 消费器已实现完整摘要/来源/版本核对与尺寸语义；目录无效只禁生成 |
| `import_document` / 内存新建 | 核心隔离测试已实现；源只读、新身份、同名媒体复用/改名、嵌套 extra 保留 |
| `read_image_media` | 核心隔离测试已实现；只读受管图片、同一字节校验/摘要/返回 |
| 最小模型配置（mock 模式） | 已实现并接收（M1/M3-P）；真实供应商/真实 Key 不在本期 |
| 保存状态机 / `DURABLE` | 核心隔离测试已实现并接收（M1：首次不覆盖、stale、AfterReplace、告警修复）；真实 GUI 保存/重开仍待验 |
| 任务取消/存储失败/迟到回写 | core 已实现并接收（T2）；app 任务接线未实现 |
| S1 快照 / S2 关闭会话 | 核心已实现并接收（M1/T2；任务取消协调由 T2 接入） |
| 任务登记 `AfterReplace` 的修复/取消 | core 已实现并接收（T2；合成故障注入，不执行未确认任务） |
| 历史/图片库/工作流/用户任意路径 | 阶段 4 |
| 真实网络/鉴权/远端视频恢复/Windows/Linux 钥匙串 | 阶段 5 |

验收映射：A1/A2/A11（文档往返与额外字段）、A4（原子写）、A6a（显式模型不切换）、A7c（无明文/日志脱敏）、A13（错误码+detail）、A14（JCS 向量与任务身份）、A15（任务表）；新增阶段 3 证据必须覆盖成功、鉴权失败、参数拒绝、超时、取消、存储失败六类结果及 `network`/`dns` 模拟分类，并明确“无迟到回写”。

不在本轮范围：用户任意路径打开/另存、`autosave.drawcanvas.json` 兼容、历史/图片库、工作流、真实服务商/网络、媒体播放、Windows/Linux 钥匙串与构建。

待收口项：

1. **依赖接入状态**：`serde/serde_json(float_roundtrip)/sha2/uuid/canonicalizer+ryu-js` 已批准；根清单已由开阳独立任务接入，读回 features/版本与批准集合一致（`uuid` 未启默认特性、`serde_json` 有 `float_roundtrip`、`ryu-js 1.0.4`）。最终传递依赖并集与锁文件复核仍由开阳收口；成员不改 `Cargo.toml`/`Cargo.lock`。
2. **D10 产物与消费端**：生成器/`--check` 已验收（51 模型、24 尺寸、五类适配器），语义向量与摘要常量已落地；本文消费字段已按实际产物对齐。Rust 消费器仍待实现，启动顺序固定为“完整文件 SHA-256 → 有界解析 → 来源/版本/payload → 尺寸支持用 `supportedSizes`”；消费器通过前不能算整链完成。
3. **UI 对齐**：摇光按 §6.4 对齐 `byteLength`、`session`、`lastConfirmedRevision/lastReplacedRevision`、图操作、`get_document_state`/`list_document_tasks`、`set_model_config` DTO、凭据操作的 `expectedConfigRevision` 与 `mockReady/realReady`；核心字段名不再改。
4. **真实 Keychain 暂缓**：阶段 3 只接合成 store，真实模式不可用时如实失败；真实 macOS store 在第一条真实服务商路径前实现并实测，Windows/Linux 各自环境属阶段 5。本轮 API 审查不等于真实 Keychain 通过。
5. **共享 Rust 类型与文件归属**：`ValidatedInputSnapshot`/`ValidatedEffectiveRequest`、任务记录、v8 模型配置类型由开阳统一冻结后再编码；本文只定契约。

阶段 3 额外验收（与六类结果并列）：v8 模型配置读入→写回保留 `encryptedApiKey`/discovered/manual/未显示字段；无 `_native` 时 `configRevision=0`；`set_model_config` 不删除未显示条目；凭据替换按新代次并在 `BeforeReplace`/`AfterReplace` 下保持旧项或新项；任务登记 `AfterReplace` 查询为 `repairRequired=true`、不执行、可修复或取消。所有模型配置证据使用合成 store/隔离根，不碰真实钥匙串。

## 15. 附录：源码索引

| 主题 | 位置 |
| --- | --- |
| IPC 通道 | `src/shared/contracts/ipc-channels.ts:1-65`；`src/main/index.ts:605-1540` |
| 错误码与信封 | `src/shared/contracts/desktop.ts:13-47` |
| 桌面 API 契约 | `src/shared/contracts/desktop.ts:588-664` |
| 预加载边界 | `src/preload/index.ts:62-165` |
| 窗口与安全 | `src/main/index.ts:1543-1574,1622` |
| 媒体协议 | `src/main/index.ts:130-138,1587-1611` |
| 数据布局 | `src/main/infrastructure/app-data-layout.ts:11-109,132-151` |
| JSON 原子写 | `src/main/infrastructure/json-store.ts:16-101` |
| 偏好与模型迁移 | `src/main/application/app-state.ts:1578-1672,1863-1974,2156-2209` |
| 初始化与默认目录 | `src/main/application/app-state.ts:1378-1467` |
| 画布持久化 | `src/main/application/app-state.ts:586-668,1198-1366` |
| 引用保护 | `src/main/application/app-state.ts:689-718,1102-1122,1303-1354` |
| 模型目录 | `src/shared/domain/models.ts:14-39,91-115,137-469` |
| 降级 | `src/main/application/model-routing.ts:26-99` |
| 图片协议 | `src/main/infrastructure/image-generation-client.ts:10-320,440-443,549-585` |
| 视频协议 | `src/main/infrastructure/video-generation-client.ts:10-228`；`video-generation-service.ts:41-50,116-145` |
| 语音协议 | `src/main/infrastructure/audio-generation-client.ts:8-176` |
| 文本/视觉 | `src/main/infrastructure/prompt-optimization-client.ts:72-211`；`image-layer-analysis-client.ts`；`image-layer-analysis-service.ts:124-166` |
| 画布规则 | `src/renderer/features/canvas/canvas-graph.ts:27-129` |
| 画布校验/恢复 | `src/shared/domain/canvas-document.ts:25-143` |
| 生成队列/工作流 | `src/renderer/features/canvas/InfiniteCanvas.tsx:238,1930-1990,2260-2310` |
| 自动保存 | `src/renderer/App.tsx:201-217` |
| 更新检查 | `src/main/application/update-check-service.ts`；`src/main/infrastructure/github-release-client.ts` |
| 打包发布 | `forge.config.cjs`；`.github/workflows/release.yml` |

## 16. 当前主版本对齐：最近项目与保存文件（2026-12-04）

本节记录用户要求继续完整复刻 `main@f4f5dde` 后新增的实际接口。前文早期“列表/外部导出不在本轮”的范围限制按历史保留；当前实现以本节与 [主版本对齐记录](main-parity.md) 为准。没有调整依赖或存储后端，也没有放开 UI 直接读写目录。

### 16.1 只读最近项目

`CoreApp::list_documents(ListDocumentsRequest { limit })` 接受 1–100，返回受管 `projects` 中 UUID-v4 `.drawcanvas` 的名称、更新时间及解析后的毫秒值、节点数、前三种节点颜色和实际文件字节的 `fileSha256`。当前按文档修改时间与受管访问索引的较新值倒序，同时间优先访问索引顺序、再按 id 排序；详见 §18。`readableCount` 是本次成功读取数量，先于返回数量截断；`unreadableCount` 是本次确认不可读数量；`complete=false` 表示目录/读取预算触顶，或最近索引不可读而外部来源数量未知，不能当完整项目总数。

目录最多访问 2,048 个条目，总读取预算 64 MiB，单文档沿用 20 MiB 有界校验；读取失败保守扣除该次上限。每个目录和文件继续通过锚定描述符与 NOFOLLOW 访问，返回前复核目录绑定。列表只作恢复投影，不创建会话、不落盘迁移、不覆盖坏文件。非 Unix 与不提供目录能力的注入存储继续明确失败。

app 将列表作为应用级请求，按独立 request id 接收，不参与文档修订或保存/关闭计数。刷新失败保留上次确认的数据，部分结果、坏文件与真空态分别展示。点击其他项目使用既有 Managed candidate prepare → 旧图保存/确认关闭 → adopt；当前活动 id 只恢复同一会话。

### 16.2 自动编号

core 的显式名称与默认文档接口保留。app worker 在无显式名称的新建请求中读取最近项目名称并合并当前未保存会话名，按主版本规则选 `未命名画布`、`未命名画布 2` 起首个未占用编号，2–10,000 均占用时使用毫秒时间后缀。当前扫描/返回范围有界，不声称在超过预算的全部磁盘项目中实现全局唯一约束；列表读取失败时明确拒绝本次新建，保留旧画布。

### 16.3 用户所选文件导出

`CoreApp::export_document(ExportDocumentRequest { documentId, expectedRevision, targetPath })` 校验活动会话与修订，序列化同一受控文档快照，并返回 `{ revision, durability }`。它与 `save_document` 是两个用例：导出不改变文档修订、`needsSave`、`saveWarning`、受管保存确认或媒体引用，也不把外部文件加入受管目录扫描。

只接受用户原生保存面板给出的绝对 `.drawcanvas` 路径。存储 adapter 从 `/` 逐级 NOFOLLOW 打开现有父目录，通过目录身份拒绝数据根及受管目录（含大小写别名），拒绝 `..`、链接与非普通目标；不创建任意父目录。写入同目录 0600 临时文件并同步，核对目录绑定后 rename 发布，再同步父目录并复核绑定。发布前失败保留旧目标；发布后失败返回 `Unknown`，不能声称未写入或已确认。进程内导出由独立串行门协调，非 Unix 无绝对路径回退。

UI 在打开保存面板前等待已接收编辑，提交原文本 Entity 的已上屏草稿与合并视口；组合输入先拒绝，等待中新编辑取消本次导出。回调复核文档 id/epoch 与冻结/草稿状态，旧会话命令也由 worker 再拒绝。取消不写文件。成功提示 2.4 秒，错误/Unknown 保留重试入口；导出提示不覆盖原自动保存告警。

格式与主版本 `canvas:save-file` 一致：漂亮打印 JSON 加末尾换行，媒体仍是受管文件名引用，**不是打包媒体的便携工程**。完整图历史及跨平台原生保存面板仍需继续实现/验收；最近排序见 §18，外部来源关联见 §19；原版删除菜单由下节接入。

## 17. 受管项目删除（2026-12-04）

`CoreApp::delete_document(DeleteDocumentRequest { documentId, expectedFileSha256, expectedExternalSha256, expectedRevision, confirmAbsence })` 返回 `{ documentId, sessionClosed, durability }`。UUID-v4 和 SHA-256 在 core 验证，`expectedRevision` 仅对活动会话必需；非活动会话传修订、活动会话不传或修订不匹配均拒绝。普通删除前重新有界读取并校验同 id 文档及文件 hash，不用恢复投影重写原文件来删除。

锁顺序现为任务表 `T → recent_gate → sessions → document`（外部条目扩展见 §19）。目标仍有 queued/running 或 durability-warning 任务时拒绝；活动文档有 dirty、saving 或 save-warning 时拒绝，失败保留原会话。整个读取/移除/会话退休阶段保持这些锁，任务提交不能穿插注册。`open_document` 持会话表锁完成读取、解析和插入，避免删除期间注册旧快照。`save_document` 持会话表锁取得文档锁并标记 saving，随后释放会话表执行 I/O；保存准入不能先持旧 Arc、等会话删除后再重新发布文件。保存完成路径不反向取得会话表锁。

`Storage::remove_document(file, expectedBytes)` 只允许 Projects 下 `.drawcanvas`。Unix adapter 使用锚定目录 FD/NOFOLLOW，核对普通文件、字节、device/inode、size/mtime 与目录绑定后 unlink，随后同步目录并复核绑定；非 Unix 与不支持的注入存储明确失败。该协议保证进程内单写者与目录/链接保护，不承诺消除外部进程在最后检查与 unlink 间替换最终文件名的窗口。不得将其扩展成 UI 任意路径删除或媒体 GC。

unlink 前失败返回错误并保留文件/会话；unlink 后同步或绑定确认失败返回 `Unknown`，仍移除活动会话，防止自动保存复活文件。文件已经缺席时只确认缺席及目录同步，不删除替代项。`confirmAbsence=true` 专用于 Unknown 重试：不允许活动会话，不再尝试 unlink，文件重新出现时保留它并要求重新读取/确认。媒体、历史、任务记录不随项目删除。

app 使用独立删除 request id 和源会话 epoch 接收结果，worker 仍检查 epoch、当前文档身份与候选占用。只有 core 返回 `sessionClosed` 才退休当前 UI/worker 会话；保留模型页面草稿。确认框显示前与回调后都检查页面/文档/修订/草稿等所有权；待确认及待删除阻止导航和窗口关闭。成功才移除缓存目标并刷新，晚到的旧列表不能复活卡片；Unknown 提供“确认删除状态”，责任未解决时拒绝删除其他项目。

隔离测试覆盖：删除非当前项目保其他会话与媒体/历史；修订/dirty/hash 冲突；删除前失败与删除后 Unknown；Unknown 重试保重新出现文件；保存准入并发；链接、变更字节、目录重绑定；活动生成任务；worker 旧 epoch、候选和当前会话退休。最终工作区 core271＋app174＝445 项、fmt、严格 Clippy、release 通过。GUI 的确认框/取消及剩余边界见 [主版本对齐记录](main-parity.md#最近项目菜单与删除)，不把 core 测试称为 GUI 最终删除确认通过。

## 18. 受管最近访问记录（2026-12-04）

主版本 `recordRecentProjectUnsafe(document, path, accessedAt)` 把访问/保存时刻与旧摘要时间取较新值，写入摘要 `updatedAt`；没有给画布增加 `accessedAt` 字段。原生 `record_document_access(RecordDocumentAccessRequest { documentId, reason })` 与文档保存分开，`reason` 为 `opened` 或 `saved`，返回 `{ documentId, durability }`。打开使用墙钟时间，保存使用当前文档的 `updatedAt`；旧访问更晚时不回退。它不修改画布正文、修订、dirty、save-warning 或保存确认。

数据写在已有受管 Projects 的 `recent-access.json`，schemaVersion=1，最多 50 条 `{ id, accessedAt, external? }`，路径扩展后上限 256 KiB、深度 8；拒绝重复键/id、未来版本、未知字段、无效 UUID-v4/时间与超限数据。该原生文件与 Electron 的 `recent-projects.json` 分开；外部来源扩展见 §19，不冒称已迁移旧索引。沿用锚定 FD、NOFOLLOW、0600 临时文件、原子发布与文件/目录同步，不新增依赖或存储后端。

进程内 `recent_gate → sessions → document`；访问记录持会话表直至发布，删除/关闭不能在同一次记录中途退休目标；列表持 recent_gate 获取一致的访问索引并作有界扫描，不创建会话或写记录。它们不在持 document 后请求任务锁；删除现按 `T → recent_gate → sessions → document` 串行读取/清除条目，不存在 recent_gate 后再取得 T 的反向路径。并发访问不会丢失另一文档记录。无活动会话的重试重新读取实际受管文件，文件已删除则 NotFound，不凭元数据生成项目。普通删除现在清除对应访问条目；发布失败按 §19 的 Unknown 责任重试。

发布前失败保旧索引，发布后失败返回 Unknown；相同时间的重试也重写并同步，不能仅凭字节相同返回 Synced。读到坏索引时列表保留可用文档及真实计数，附 `accessWarning` 并按文档时间降级排序；记录请求明确失败，原文件不覆盖。受管列表现按 `max(accessedAt, document.updatedAt)` 排序/显示；同一时刻优先最近记录顺序，其次按 id 稳定排序。显示时间允许 RFC3339 的无毫秒、多位小数秒与明确时区，仍验证日历值；不放宽任务超时/持久任务的严格解析器，也不假定无时区字符串的本地时区。

app 在收到实际 Opened、从 Home 恢复当前会话，以及成功导出后提交独立 metadata 命令；候选准备和释放不提交。worker 拒绝仍占用候选的目标；命令按显式 documentId 作用于数据根，不受当前画布 epoch 改变影响，结果按独立 request id/目标接收，根重新接入清除旧槽。没有第二份可写文档栈。失败/Unknown 按目标保留重试责任，成功才清对应提示并使旧列表失效；它不进入保存/关闭的修订计数。画布仅提供“返回文件页重试”，Home 提供独立重试或重新读取；不把最近索引失败展示成丢弃画布入口。

新增测试覆盖重启/原始字节与会话状态不变、时钟回退、保存时间不覆盖更晚访问、同时写入、50 条窗口与相同时间顺序、损坏/未来/超限/重复键、链接、前置失败/Unknown/重试、删除后不复活、时间偏移与严格任务解析分离，以及 worker 的候选/跨 epoch/失败投影。最终 core278＋app175＝453 项及质量门通过；原生排序/重启、错误与恢复重试证据和准确构建范围见 [当前对齐记录](main-parity.md#最近访问顺序与独立错误恢复)。

## 19. 外部最近来源与缺失副本恢复（2026-12-04）

本节扩展原生最近索引，不修改 Electron 的历史文件。旧 schemaVersion=1、仅含 id/accessedAt 的记录仍接受；每条可增加 `external: { path, sourceDocumentId }`。路径为用户文件面板选择的绝对 `.drawcanvas`/`.json`，上限 4096 字节，拒绝 NUL、父目录组件与未知字段。受管 id 必须为 UUID-v4；源文档 id 现按文档数据校验为非空、至多 128 字符，可为非 UUID，永不作为受管路径使用，具体增量见 §20。50 条完整记录预算为 256 KiB，深度仍为 8，坏/未来版本保持原文件不覆盖。路径仅存在于 core/worker 及受管元数据，卡片 DTO 只带 `location` 和外部条目确认摘要。

`RecordDocumentAccessRequest` 新增可省略 `externalSource: { path, sourceDocumentId }`。worker 在实际候选采用后保留导入时的源 id 与选择路径；成功导出才更新到所选导出路径与原生 id。准备/释放候选、导出失败/Unknown 不更改已确认来源。元数据提交前重新用只读 ImportSource 锚定路径、有界读取及解析并核对源 id，不接通 UI 文件系统访问，也不提供外部删除/任意路径写能力。worker 锁在文件 I/O 前释放；关联失败沿用独立结果与重试，不将已成功的导出说成失败。

`list_documents` 保持只读，合并受管文档与最多 50 个已登记来源，外部正文也计入同一 64 MiB 预算及单文件 20 MiB 上限。源可读且身份一致时 `location=file`，受管副本仍是正文权威；源不可读但副本完整时 `location=autosave`，副本不受影响。副本缺席而来源有效时仍提供同一原生 id 的卡片。预算不足不判断损坏；来源索引不可读时 `complete=false`，避免把未知外部项目数显示成完整零项。

`open_recent_document({ documentId })` 返回 `{ opened, externalSource? }`。优先原 `open_document` 的受管会话；仅在文件确实缺席时，用索引来源走既有正文/媒体导入，但以原生 id `write_new`，不分配另一个项目 id、不替换已有目标或原文件。源 id 变化、链接/非普通文件、无效来源及目标碰撞均拒绝。原文件 id 与目标原生 id 相同的导出恢复不再伪造 DocumentIdReassigned 诊断。恢复前取得 `T → recent_gate`，确认任务表恢复没有 queued/running 或 durability-warning；可靠标记中断后可恢复，任务恢复仍 Unknown 时拒绝。媒体导入前释放 T，保持 recent_gate 串行，且不在持 recent_gate 后重新获取 T。

删除仍只通过受管 Projects FD 移除 `.drawcanvas`。外部条目时新增 `expectedExternalSha256`，摘要覆盖 id/访问时刻/来源引用，确认后条目变化则拒绝。源原文件永不 unlink。移除受管副本后再清除对应元数据；这不是跨文件事务：元数据发布前/后失败统一返回 Unknown，已退休会话不复活。确认缺席重试接受原条目仍在或已完成清除的情形，不删除重新出现的受管副本，也不接受已变更的新外部条目。UI 对外部 Unknown 明示原文件保留，且禁止重新打开同一未确认删除的条目，避免恢复副本与删除确认交错。

索引不可读时列表保留有效受管卡片，但 `complete=false`：无法确定外部来源数量，不能显示完整总数。重试仅重新读取，不修复或覆盖坏/未来版本索引。

本批新增 8 项测试（core7、worker1）：导入和导出两类身份关系/缺席恢复、跨重启与共享预算、原文件/导出字节不变、引用更改拒绝、元数据删除 Before/After 的 Unknown 与重试、链接/源 id 变化、未确认任务恢复，以及候选只在采用后关联/导出后改源。完整结果 core285＋app176＝461 项、fmt、严格 Clippy、release 通过。实际原生 Open/Save、标签/警示/取消、移走副本后的重启恢复来自 `14f0ebb5…`；最终 `446a8cd4…` 验证坏索引的部分计数与恢复重读，完整路径未重复执行。原始日志与快照见 `.local-data/external-recents-20261204/report.md`、`verification.json`，边界详见对齐记录。

底层显式导入仍分配新原生 id；文件面板打开现由 §20 的独立用例处理身份复用。完整副本存在时不自动采纳外部修改，历史 Electron 索引也未迁移。这些仍是主版本完整等价的差距，不能由本批通过推定已完成。

## 20. 文件打开的源身份复用（2026-12-04）

main 的 `canvas:open-file` 保留源文档 id，`recordRecentProjectUnsafe` 按 id 更新唯一条目。原生文件面板改用 `open_project_file(ImportDocumentRequest { sourcePath })`；底层 `import_document` 继续用于显式创建独立副本。新用例返回 `{ opened, externalSource, alreadyOpen }`，路径只来自文件面板，经既有 ImportSource/NOFOLLOW、单文件 20 MiB 有界读取与文档解析。解析后的同一份正文用于身份解析和首次导入，不为第二次读取文件正文打开替换窗口。

身份解析使用 `T → recent_gate → sessions`，最近索引中的源 id 优先映射到已存在的原生 id；合法 UUID-v4 来源首次打开保留其 UUID，非 UUID 来源分配受管 UUID。已有受管文件或会话的同 UUID 也参与复用。索引中有多个匹配原生 id 时明确冲突，请用户从最近项目选择；不合并、删除或覆盖历史副本。坏/未来索引无法可靠解析旧映射时打开失败并保留当前画布，不能分配新 id 猜测；最近列表仍可显示有效卡片和独立索引重试。

最近条目增加兼容的可选 `originalDocumentId`，保留首次导入的源身份。已有旧 external 记录在下次记录访问时也会保留其不同于原生 id 的源身份；导出切换到包含原生 id 的新文件时不会抹去此关联。源 id 与 originalDocumentId 都是非空至多 128 字符的数据，只有原生 id 拼接受管文件名；索引预算、条数与深度上限不变，序列化超限仍拒绝发布。删除确认摘要包含整个条目，因此来源身份更新同样会使旧删除确认失效。

已有受管副本优先；正文损坏、链接或读取失败不会用源文件覆盖它。副本缺席才复用既有媒体导入和 `write_new`；恢复前确认没有 queued/running 或 durability-warning 任务，媒体导入前释放 T，且不在 recent_gate 后重新取得 T。原生 id、原文件和所有已存在副本保持保护。

worker 将候选分为拥有独立会话和借用当前会话两种。打开已在当前编辑的同 id 来源时，候选只借用会话；取消只移除候选句柄，绝不 close 当前文档。采用核对意图/来源 id/epoch 后返回 `CurrentDocumentReused`，不增加 epoch、不应用准备时的旧快照。UI 只回到画布并记访问，保留 TextInput Entity、草稿、预编辑、选择、视口和保存责任。打开其他已有项目仍准备独立会话、可靠关闭旧画布后采用。只有实际采用才转移新的来源关联。未确认删除时，文件面板打开被阻止，避免同 id 恢复与删除确认交错。

历史索引中已经丢失、被 50 条窗口淘汰，或在本扩展前导出后抹去的非原生源身份无法凭空还原；非 UUID 来源依赖已确认的映射，元数据未成功保存前跨重启的身份复用也不保证。已有多个副本不做自动迁移。外部文件新修改的覆盖/合并与旧 Electron 索引迁移仍待对齐。

新增 core4＋worker2：同 UUID 重复打开/跨路径/重启并保留自动保存、非 UUID 的旧 remap/导出后原身份/缺失副本恢复、多副本歧义与坏索引拒绝、坏受管副本不覆盖，以及当前 dirty 会话的借用/取消/采用/epoch 与其他画布的可靠切换。原任务恢复测试分别用两份独立引擎验证最近卡片和文件打开；不能把第二次可靠恢复后的成功误作未确认保护失败。最终 core289＋app178＝467 项和质量门通过；最终 release `8e2561ab…` 的实际重复打开/其他画布切换/重启证据见主版本对齐记录及 `.local-data/project-identity-20261204/report.md`。

## 21. 会话图历史与撤销／重做（2026-12-09）

main `InfiniteCanvas.tsx` 的 HISTORY_LIMIT=30，`canvas-graph.ts` 的 snapshotGraph/restoreGraph 只保存 nodes/connections，保留当前文档身份、名称和视口。本批在 core 会话增加同样 30 步的图历史，采用编码快照，撤销/重做两栈合计最多 64 MiB；超限只修剪最旧快照。历史不写入画布 JSON，关闭并重开 core 会话或重启后深度为 0。返回 Home 保留同一原生会话时仍保留历史，与主版本组件卸载后重建的生命周期有差异。

`DocumentSession` 新增默认 0 的 `undoDepth`/`redoDepth`，UI 直接投影。有效节点/连线编辑入栈并清 redo；无变化/失败操作不入栈，set_viewport 不入栈且不清 redo。`move_graph_history({ documentId, expectedRevision, redo })` 返回既有 ApplyGraphOperationOutcome；空栈为无变化，不增加修订。非空恢复只替换节点和连线，通过当前文档校验后更新当前时间、增加修订并置 needsSave，不回退 lastConfirmedRevision、lastReplacedRevision 或 saveWarning。复用现有可靠保存，撤销本身不表示已落盘。

历史恢复按 `T → document`，先完成任务表恢复，再核对修订；存在 queued/running 或 durability-warning 任务时拒绝。注册/状态/结果/中断写回统一清空两栈，形成可靠性边界，不能把旧快照中的“生成中”或旧结果复活。恢复节点通过原 node lifecycle 计数区分新实例，旧任务结果不得写入重建节点。不删除媒体、历史文件或任务记录，也不对整个生成流程做回滚。这是相对 main 的保守边界；多步生成批次的整体撤销粒度仍未对齐。

app 使用串行 worker 执行同一用例，保持当前会话 epoch。工具栏的撤销/重做按钮、Enter/Space、Cmd/Ctrl+Z、Shift+Cmd/Ctrl+Z 与 Cmd/Ctrl+Y 共用入口；文本输入拥有焦点时保留字段自己的快捷键。普通未提交文本的工具栏撤销先确认文本更新，再撤销该步；组合输入、未完成生成或文件操作不丢弃。等待文本确认期间的新编辑取消撤销意图；提交失败也清除意图，避免自动循环。恢复请求在途短暂禁用文本输入和新的图编辑，自己的结果返回后解除；成功时清选择/连线选择并同步权威快照。全局按键监听包在 FocusScope 外层，使根焦点与子控件的冒泡路径都能到达，且不修改 Ely/GPUI。

测试覆盖节点/边和额外字段恢复、修订单调、视口独立、节点实例令牌、noop/冲突不消费历史、新分支清 redo、Unknown 保存责任、任务状态边界、30 步/64 MiB 修剪、worker 文本身份/epoch 及保存重开。实际窗口范围、最终二进制与剩余验收见主版本对齐记录和 `.local-data/graph-history-20261209/report.md`。

最终 core294＋app179＝473 项、fmt、严格 Clippy、release 通过，二进制 SHA-256 为 `59f36e310f6fa3321d880dddc8189172b0bc3a99465b3243dff343a5204cdc90`。原生窗口复验工具栏和根快捷键、90% 视口独立、未提交中英文多行的撤销/重做，以及保存后中断重启的内容保留/历史清空。测试进程已终端中断并回收，正常 OS 关闭不在此证据范围。

## 22. 会话内节点剪贴板与原子粘贴（2026-12-09）

`copy_graph_selection({ documentId, expectedRevision, nodeIds })` 返回 `GraphSelection { marker, nodes, connections }`，复核当前修订、1–500 个存在且不重复的节点 id，按文档顺序复制完整节点和内部连线。marker 为 `drawcanvas:nodes:` 加随机 UUID，编码快照超过 20 MiB 拒绝。复制不修改文档、修订、dirty、保存告警或历史，包括已有 redo。

`GraphOperation::PasteNodes { selection, x, y }` 不读取系统剪贴板。先验证选择内容、容量和坐标，用 main 的十三类默认尺寸、自定义宽高及折叠文件夹 98px 高度计算包围盒，将中心移至目标世界坐标；`floor(value + 0.5)` 对齐 Math.round 的负半数语义。新节点按类型前缀加 UUID，新边重映射端点并生成 UUID，边 extra 按 main 不复制；节点内容、媒体名与 extra 保留，generationBatchId/generationBatchIndex 清空。候选整图通过文档、连接规则和新增媒体验证后，才走一次 apply/history/revision/lifecycle，保存与 Unknown 责任不变；失败没有部分节点、边或历史消费。

worker 只保留一份当前会话快照，UI 仅持标记和数量。Paste 命令复核标记，旧 epoch 沿用入口拒绝，真实关闭或打开清快照。UI 在粘贴事件及等待草稿确认后再次读取系统剪贴板，标记不符即废弃关联，离开画布页也清标记；外部正文不反序列化为图操作。系统写入后读取确认，失败不显示复制成功。Cmd/Ctrl+A/C/V、右键复制已接，文本字段保留自身动作。

原历史等待/冻结路径推广为单个图操作意图，供历史、复制和粘贴复用。普通草稿先确认，合成预编辑不强制提交，新编辑/提交失败取消等待，自己的返回才解除冻结。UI 活动/未确认任务保护与新增缺失媒体拒绝比 main 保守；它不导入媒体、生成任务或改变复制时的原节点。原节点后来编辑或删除，不影响快照。

新增 core3＋worker1，覆盖快照脱离原图、内部边、批次身份清除、extra/布局保留、一次历史/修订、复制不消费 redo、保存重开、错误原子性、容量/坐标/身份/缺失媒体拒绝、负半数/折叠尺寸及 worker 标记/epoch/关闭重置。最终 core297＋app180＝477 项、fmt、严格 Clippy、release 通过；二进制 `5531f8cb978eb2e0a989df56ed7288ed40ab27772ab8b005efcf3bbd84e88fc7` 的全选/复制/粘贴/撤销/文本隔离/右键/重启原生范围见本批报告。剪贴板图片/文件/URL、组成参考文件夹与完整视觉未完成。

## 23. 图片组合与参考文件夹投影（2026-12-09）

新增 `GraphOperation::GroupImages { nodeIds }`。校验 2–500 个存在且不重复的 image 节点、有效 imageFileName 和非 queued/generating 状态，文件名按文档顺序去重后必须为 2–50 张。按 main `groupImageSelection` 创建编号为已有文件夹数加一、颜色 #38bdf8、subtitle 为数量的 reference-folder；以所选图片实际/默认尺寸计算包围盒，按 Math.round 语义在其中心摆放默认 328×372 文件夹。

组合移除所选图片节点及所有接触这些节点的旧边；按原边顺序收集 generator/compositor/video 目标，去重后生成文件夹输出边。其他图数据不变，新文件夹不继承原图片 extra 或生成批次字段。媒体保留在原位置，候选图通过现有字段/连接/新增媒体引用检查才一次提交，修订、历史和生命周期计数沿已有原子 apply。失败不部分删节点/连线、不消费历史，撤销可恢复完整原节点和边；组合不提供媒体删除或任务回滚能力。

worker 增加 GroupImages 与 SetFolderCollapsed 命令，后者验证目标确为 reference-folder 再写受控 collapsed 字段。UI 组合使用已有单一图操作意图，沿用普通草稿确认、合成预编辑保护、新编辑取消、导航/生成/交错编辑保护；真正结果返回后选择新文件夹。活动或未确认任务时 UI 保守拒绝。NodeView/SceneNode 增加类型化 imageFiles/collapsed 投影，不从 extra 读取或造第二份可写图。

文件夹体渲染数量、编号缩略图和折叠/展开按钮，默认折叠尺寸 328×98；图片使用既有 ReadImage 能力且全局至多 16 个在途读取。折叠文件夹也读取媒体供下游预览。生成器 reference_images 读取直连图片，以及直连文件夹的存储列表和输入图片，按文档/列表顺序全局去重并取前 16，保留来源节点与文件夹输出边身份。resolve_prompt 不再把文件夹作为未支持业务文本来源；原 prompt 规则和 core 请求验证保持。

新增 core3＋app3：覆盖组合顺序/去重/居中/编号、三类目标与输入边移除、其他边保持、非法/不足/重复/缺失/生成中/超 50/缺失媒体拒绝及 50 边界，一次历史/修订/失败原子性、真实媒体保存重开，以及 worker epoch/折叠几何/undo/redo/会话重开、UI 资格与参考列表顺序/去重/16 上限。最终 core300＋app183＝483 项、fmt、严格 Clippy、release 通过。GUI 的组合创建/撤销来自 `26612cff…`，最终 `6a348f48…` 已验证冷启动折叠媒体、展开及其撤销/重做；完整范围见本批报告。添加/重排/移出文件夹图片、全部视觉/平台和真实生成仍未验收。


## 24. 参考文件夹排序与移出（2026-12-09）

基准仍为 `main@f4f5dde`，`InfiniteCanvas.tsx` 的 ReferenceFolderNode `moveImage`/`removeImage`（3532–3594）及缩略图操作栏。app 新增窄命令 `EditFolderImage { node, expected_files, index, action }`，action 为 Earlier/Later/Remove；复用既有 `GraphOperation::UpdateNode`，core API、媒体权限与文件删除能力没有扩展。

1. worker 先校验会话 epoch，读取权威文档并要求 ReferenceFolder，随后比对完整 `imageFileNames` 与预期列表；不同返回 `FOLDER_CHANGED`。非法节点/索引返回 `INVALID_INPUT`。失败不改变文档、修订、保存责任或历史。
2. Earlier/Later 交换当前项与相邻项。首项前移和末项后移为 core 既有空操作，不增加修订/历史。UI 禁用这两项，说明当前已在边界。
3. Remove 过滤所有等于当前位置文件名的项，与 main 的 `filter(item !== fileName)` 一致。允许空列表，保留 subtitle、extra、几何、连线和媒体字节；输入边仍贡献引用。允许移出缺失的既有媒体，不引入新引用。
4. 命令携带的是受管文件名快照，不能传路径访问/删除文件。既有媒体与字段校验仍由 core 执行；成功后投影 folder 列表及生成器稳定去重后的引用顺序。
5. 每次成功字段修改使用原生会话图历史，支持撤销/重做和保存重开。main 的普通 `updateNode` 不自行 `pushUndo`，不将原生逐编辑历史称为 main 全部粒度等价。列表过期检查优先于提交 core，防止旧索引针对新列表生效。
6. 展开三列缩略图的底部三按钮仅在对应缩略图 hover 或按钮焦点时可见，鼠标按下不启动节点拖动；启用项沿用现有 Tab/Enter/Space 按钮。UI 复用任务/导航/文件操作/输入法组合保护，普通未应用文本先确认，串行等待并冻结自身在途操作。

新增 app3 回归覆盖以上数据与 worker 边界、真正 core 历史与存储往返，最新 core300＋app186＝486 项通过。可见窗口的实际范围、release hash 与质量门见 [本批报告](../../.local-data/folder-editing-20261209/report.md)。移出按钮没有在 GUI 最终执行，实际移出由合成受控回归证明；不以测试替代点击证据。添加/导入/拖入图片、完整失败重试、50 张滚动、全键盘/缩放/平台矩阵和真实生成仍未验收。


## 25. 参考图批量添加与拖入（2026-12-10）

基准 `main@f4f5dde` 的 `importImagesIntoNode`（2066 起）、`placeImportedImagesAt`（2298 起）、ReferenceFolderNode 添加按钮及 CSS。新增 app 命令 `ImportFolderImages { node, expected_files, sources }`，复用现有 `CoreApp::import_media` 和 `GraphOperation::UpdateNode`；没有新媒体删除或任意读写能力。

1. UI 的“添加参考图”先经过原生图操作等待/普通文本确认，再开 `multiple=true` 文件面板。取消恢复画布；接收结果后核对文档身份/epoch，并重新检查当前文件夹列表。组合输入、导航、活动/未确认任务、在途图操作和拖动期间拒绝开始。
2. 每批 1–50 张，接受 png/jpg/jpeg/webp，扩展名不区分大小写。worker 在发布前核对会话 epoch、core 修订与 worker 修订相同、文件夹类型、完整预期列表和原始数量小于 50。过期列表返回 `FOLDER_CHANGED`，非法数量/目标返回 `INVALID_INPUT`，格式错误返回 `INVALID_FILE`；Core 继续锚定路径、拒绝链接并验证字节/文件大小。
3. Core 媒体导入接受本地 `.jpeg` 别名，使用 `.jpg` 合成/发布名称进行既有 JPEG 魔数和大小验证；受管 `validate_media_file_name` 不增加 `.jpeg`。源文件始终保留原字节。
4. 顺序为原存储列表在先、导入文件在后，按文件名稳定去重，最多 50 张，与 main 的 Set/截取语义相同。每次媒体导入仍产生独立 UUID，不按相同源路径或内容合并。选择超过剩余位置时仍导入整批，文件夹只保留前 50。
5. 全部导入完成后一次 UpdateNode，保留文件夹其他字段、extra、几何和连线，只增加一次修订/历史。任一导入或图操作失败不部分修改列表，支持重新选择重试。按既有 B2，已经发布的媒体在后续失败时保留；UI 说明保留事实，不声称主版本新文件回滚和图片库索引已实现。
6. 文件夹卡片接 `ExternalPaths`（展开/折叠均可），过滤支持扩展名、最多取前 50，之后复用相同请求/worker；可接受拖入时绘制高亮边框。非图片有说明，满额拒绝追加。此处不处理空白画布、其他类型节点、网络 URL 或剪贴板位图。
7. UI 添加按钮保持 main 的 30px 高、8px 字号、虚线边框、5px icon gap、底部位置；满额文案与无回调禁用一致。当前 GPUI PathPromptOptions 没有扩展名筛选，选择后由 worker 校验，这项平台差异保留。

新增 core1＋app3 回归，覆盖 JPEG 别名/魔数拒绝、批量顺序与稳定去重、字段/边/媒体字节、一次历史/保存关闭重开、50 上限与截断、非法输入/旧 epoch/过期列表/缺文件/错魔数、部分媒体失败保图与重试。最终 core301＋app189＝490、fmt、严格 Clippy、release 通过。

同一最终二进制 `05a151a4…` 的可见窗口通过取消、坏文件失败重试、多选导入、生成器预览、一步撤销/重做、50 张禁用和滚动、保存冷启动；主项目落盘与源字节核对正常。一次快捷键紧随点击的面板等待仍未定根因，后续按实际面板状态执行和取消后再打开成功，不称已修复；Finder drag 被工具 `noWindowsAvailable` 阻断，系统文件拖放未验收。GUI 删除/移出、真实生成、全键盘/IME/跨缩放主题和三平台不在本批证据。见 [报告](../../.local-data/folder-import-20261210/report.md)。

## 26. 图片节点多选导入（2026-12-10）

基准 `main@f4f5dde` 的 `InfiniteCanvas.tsx` 2066–2126 `importImagesIntoNode`。空图片节点显示 Upload 图标、“导入本地参考图”、格式/多选说明和“选择图片”按钮，复用文件夹的原生多选面板及图操作等待入口；系统面板确认按钮为“导入图片”。pending/failed 使用现有状态展示，不将其计为完整进度和错误 UI 对齐。

1. 新增 `ImportedImage { fileName, title }` 和 `GraphOperation::ImportImagesIntoNode { nodeId, images }`；仅接受已经导入的受管媒体元数据，不接受路径。core 验证 1–50 张、Image 目标、非 queued/generating、非空且至多 200 UTF-16 单位标题、受管图片名称和所有媒体存在，包括最终容量截断的项。
2. 第一张更新原节点的标题、subtitle“本地参考图”、imageFileName，并清除 generationStatus/generationError；保留原身份、几何、自定义宽高、颜色、extra、其余字段和全部原连线。后续图片以新 `image-UUID`、默认图片尺寸、颜色 `#23c8ff` 创建在相同 x、原 y＋序号×330，不新增连线。目标复用计入 500 节点上限，即最多接受 `min(批次数量, 501－现有节点数)`；满 500 时仍能填充原目标。
3. 候选整图验证后只产生一次修订和一步历史；真正无变化不消费历史。失败不部分更新原节点或新增部分节点，撤销/重做与保存重开走既有 core 生命周期。
4. app 窄命令 `ImportImageNode { node, expected_file, sources }` 在媒体发布前复核会话 epoch、权威修订、目标类型、预期图片名与生成状态。UI 面板返回后再次核对文档身份/epoch和目标；普通草稿先确认，合成输入/任务/导航/在途编辑继续保护。成功后选择原目标和新增图片。
5. 文件夹和图片节点共享 `import_local_images`，继续由 CoreApp 导入校验字节、大小和路径。标题取去扩展名后修剪的文件名，按完整 Unicode 字符限制 200 UTF-16 单位，空名回退“本地图片”。B2 保留后续失败前已发布的媒体，反馈保留事实；图保持不变。图片库索引、媒体回滚、剪贴板/URL、空白画布及图片节点系统拖入未新增。

新增 core4＋app3，最终 core305＋app192＝497。覆盖字段/边/extra 保留、摆放和 no-op、容量499/500、媒体和未知字段拒绝、一次修订/历史/保存重开，以及 worker 的预期目标/epoch/修订/生成状态、坏文件/部分媒体失败和 Unicode 标题边界。质量门和精确二进制/GUI 范围见 [本批报告](../../.local-data/image-node-import-20261210/report.md)。

多选导入、坏文件重试、整批撤销/重做、文件夹共享面板及保存来自 `a705be15…` 的可见窗口；本批另修复用户截图中的节点上边框、首页多层封面与底部背景圆角，并补图片自身的圆角绘制。当前 GPUI overflow mask 是矩形，不能依赖父圆角裁剪子背景或图片；不修改 GPUI/vendor。最终构建的视觉和冷启动范围单独记录，不冒称重跑全部导入路径。先前快速面板等待仍未定根因，后续一次相同快操作成功不作为已修复证明。
