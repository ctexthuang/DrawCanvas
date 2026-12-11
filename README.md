# Draw Canvas

基于 Electron、React、TypeScript 和 electron-vite 的本地 AI 创意画布。

## 本项目运行环境

项目使用 Volta 固定以下版本，不会修改系统或全局默认配置：

- Node.js `22.23.1`
- pnpm `11.7.0`
- Electron `43.3.0`

Electron 43 的最低 Node.js 要求是 `>=22.12.0`，当前 Volta 版本满足要求。

## 开发与构建

```bash
pnpm install
pnpm dev
```

类型检查与生产构建：

```bash
pnpm typecheck
pnpm build
pnpm preview
```

生成当前系统的安装包：

```bash
pnpm make
```

打包使用 Electron Forge，产物写入 `dist/`。本地命令只负责当前操作系统；正式的多平台产物由 GitHub Actions 分别在对应系统 runner 上构建。

## Tag 自动发布

推送 `v0.0.1` 形式的语义化 tag 后，`.github/workflows/release.yml` 会自动执行：

1. 在 `macos-15` Apple Silicon runner 构建 arm64 DMG/ZIP。
2. 在 `macos-15-intel` runner 构建 x64 DMG/ZIP。
3. 在 `windows-2022` runner 同时构建可选择安装目录和盘符的 x64 NSIS EXE，以及适合企业部署的 WiX MSI 安装程序。
4. 查找当前 tag 可达的上一个语义化 tag，收集该 tag 之后到当前 tag 的全部 commit。
5. 严格验证 macOS `.app` 的 ad-hoc 签名，并为全部安装包生成 `SHA256SUMS.txt`。
6. 创建或更新同名 GitHub Release，写入增量提交记录并上传全部安装包与校验文件。

macOS runner 会先从 Electron 官方 GitHub Release 下载已安装 npm 包对应的精确版本，并使用该包内的 SHA-256 校验表验证 ZIP，再通过 `DRAW_CANVAS_ELECTRON_ZIP_DIR` 交给 Forge。下载遇到 `618 (jwt:expired)`、临时服务器错误或网络超时时，最多尝试 3 次，每次重新请求带独立缓存参数的原始下载地址；不复用过期签名地址、不关闭 HTTPS 校验，也不改用第三方镜像。损坏或校验失败的文件不会进入打包流程。

下载回归测试：`node scripts/electron-download-regression.mjs`，使用模拟下载验证重试、校验失败、清理、Forge 配置及两个 macOS 架构的工作流接线，不会下载真实 Electron 文件。

首次发布示例：

```bash
git tag -a v0.0.1 -m "Draw Canvas v0.0.1"
git push origin v0.0.1
```

后续推送 `v0.0.2` 时，Release 会包含 `v0.0.1..v0.0.2` 的全部提交。tag 中的版本会在 runner 内同步到 `package.json`，因此安装包元数据、左下角版本号和系统设置版本号保持一致。

发布说明默认保留 commit 原文。若希望自动生成简体中文翻译，在仓库 `Settings → Secrets and variables → Actions` 中添加 Repository secret `OPENAI_API_KEY`；可选添加 Repository variable `OPENAI_RELEASE_NOTES_MODEL`，默认使用 `gpt-4o-mini`。翻译调用失败或没有配置密钥时不会中断打包和发布。

当前 macOS 安装包使用免费的 ad-hoc 签名，Action 会在发布前执行 `codesign --verify --deep --strict`；所有平台的发布文件都会写入 `SHA256SUMS.txt`。当前没有配置 Apple Developer ID、公证或 Windows 代码签名证书，因此下载后仍可能出现 Gatekeeper 或 SmartScreen 提示。

macOS 用户首次双击若被 Gatekeeper 拦截，可在尝试启动后的约一小时内进入“系统设置 → 隐私与安全性”，在“安全性”区域选择“仍要打开”。只应对从本仓库 Release 下载且 SHA-256 与 `SHA256SUMS.txt` 一致的文件执行此操作；默认不要求运行 `xattr`。

### Windows 兼容性

当前项目使用 Electron 43，只支持 Windows 10 及以上版本，无法生成兼容 Windows 7/8/8.1 的安全受支持安装包。Electron 官方说明 [Electron 22 是最后一个支持 Windows 7～8.1 的版本](https://www.electronjs.org/blog/windows-7-to-8-1-deprecation-notice)，且 Electron 22 已停止维护。若业务必须支持 Windows 7，应单独维护锁定 Electron 22 的 legacy 分支，不与当前主线安装包混发。

## 功能

- 文件首页：新建无限画布、打开本地项目、最近项目
- 生成历史：模型/时间筛选、搜索、详情、复制提示词、导出图片
- 图片库：收藏图片、资源库、搜索和预览
- 资源管理器：提示词复用、工作流载入画布
- 模型设置：服务商配置、API Key 安全存储、启用模型选择
- 系统设置：本地数据目录、存储统计、主题与强调色
- 无限画布：平移、缩放、节点拖动、节点创建、连线、图片生成演示、自动保存、项目导入导出

## Electron 分层

- `src/main`：窗口、IPC、文件系统、系统对话框和安全存储
- `src/preload`：通过 `contextBridge` 暴露固定的类型化桌面接口
- `src/renderer`：React UI 与画布交互，不直接访问 Node.js 或 Electron 模块
- `src/shared/contracts`：main、preload、renderer 共用的 IPC 数据契约

窗口默认启用 `contextIsolation` 和 `sandbox`，关闭 `nodeIntegration`，并限制新窗口、导航、权限请求和 IPC 调用来源。

## 本地数据存储

当前阶段不引入数据库依赖，主进程以“内存缓存 + 版本化 JSON 文件”作为唯一可信数据源。所有业务文件统一位于系统设置所显示的数据根目录：

- `settings/app-settings.json`：主题、强调色和收藏偏好
- `settings/model-config.json`：服务商、加密 API Key、连接状态、发现的模型、已启用模型和各类型默认模型
- `projects/`：画布自动保存和项目文件的默认保存位置
- `history/generation-history.json`：生成历史
- `library/catalog.json` 与 `library/images/`：图片库元数据和图片文件
- `resources/prompts.json` 与 `resources/workflows.json`：提示词和工作流
- `database/`、`cache/`：后续数据库与应用缓存的固定位置

默认目录按平台处理：macOS 和 Linux 使用 Electron `userData/Draw Canvas Data`；Windows 优先使用安装目录下的 `Draw Canvas Data`，无写权限时回退到 `userData/Draw Canvas Data`。Electron `userData` 中只额外保留一个很小的 `draw-canvas-data-location.json` 定位文件，用于下次启动找到用户选择的数据根目录；Chromium 自身的运行缓存仍由 Electron 管理。

更改数据目录由主进程执行：迁移期间暂停业务数据写入，复制到目标目录后校验文件数量和字节数，确认无误才更新定位文件并切换；目标目录含 Draw Canvas 数据时拒绝覆盖；失败时清理未提交副本并继续使用原目录。存储统计直接扫描真实目录，按项目、历史、图片库、资源、设置、数据库、缓存和其他分类，不使用占位容量。

所有 JSON 更新在主进程串行执行，并通过临时文件替换完成原子写入，避免并发请求相互覆盖。旧版散落在 Electron `userData` 根目录的文件会自动迁入统一目录；API Key 使用操作系统安全存储加密，renderer 和 preload 都不会接收已保存的明文密钥。

模型使用 `providerId:remoteModelId` 作为唯一键，例如 `openai-relay:gpt-image-2`。新建 API 服务不会自动填充模型目录；点击“获取模型”或手动添加后才显示模型，默认与备用模型由用户配置，升级不会替换已有选择。

OpenAI 与 OpenAI 兼容协议支持 `gpt-image-2.5-flare`、`gpt-image-2.5-sunburst` 及其 `-2026-09-08` 快照，同时保留 `gpt-image-2`、`gpt-image-1.5` 和 `gpt-image-1` 的映射。图像尺寸能力按实际协议适配器和完整上游模型 ID 匹配，支持自定义服务 ID；模型、密钥和路由仍按服务商隔离。GPT Image 请求使用原始模型 ID 调用文生图或参考图编辑接口，不发送旧模型专用的 `response_format`。2.5 型号提供自动、标准横竖图、2K 和 4K 预设；超过 `2560x1440` 的分辨率在官方接口中仍属于实验性支持，实际可用性取决于上游。

模型回归测试：`node scripts/model-regression.mjs`。测试使用隔离的临时数据目录与模拟 Electron 网络接口，不读取本机模型密钥，也不会产生上游调用费用。

图片默认路由会跳过不支持所选尺寸的候选模型，继续尝试后续选择，不会自动降低分辨率。节点固定选择模型时，尺寸不兼容会直接报错，不切换模型；鉴权失败和上游参数拒绝也不会触发自动切换。

异步媒体任务使用保守的自动切换规则：视频任务（火山方舟、MiniMax、API Mart）及 API Mart 图片任务只有在创建阶段被明确限流拒绝时才允许切换备用模型；本地校验出的规格或参考图数量不兼容也可跳过候选模型。提交超时或断网、已获得任务 ID 后的轮询失败、任务失败、结果下载失败均停止自动切换，避免重复提交付费任务。手动重试前应先确认服务商任务记录；程序不会自动取消或恢复远端任务。

## 火山方舟官方模型

在“模型设置 → API 服务 → 新增服务”选择“火山方舟官方”，填写火山方舟 API Key 后保存。官方地址已预填；“获取 API Key”和“开通模型”会打开固定的火山方舟控制台页面。同一个服务下按“对话 Seed / 图片 Seedream / 视频 Seedance”分类，主动添加模型后再按需设为对应类型的默认模型，原有默认及回退选择会保留。

当前型号覆盖 Seed 2.1 / 2.0 LTS、Seedream 5.5 / 5.0 Pro / Flash / 4.0、Seedance 2.5 / Flash / 2.0 / Fast / Mini。历史分类保留 Seed 1.6 / 1.8 / 旧版 2.0、Seedream 3.0 / 旧版 4.0 / 4.5 / 旧版 5.0 和 Seedance 1.x；不会悄悄替换远端 ID 或迁移默认配置。历史型号按官方公告标注“已下线”或“即将下线”，代码兼容并不代表官方服务仍可调用。自定义 ID 和 `ep-` 接入点可指定“接口兼容型号”，按所选版本使用尺寸、时长、清晰度与参考图规则；已添加的接入点可更新兼容型号，实际发送的仍是原始接入点 ID。

Seed 使用 `/api/v3/chat/completions`，Seedream 使用 `/api/v3/images/generations`，Seedance 使用 `/api/v3/contents/generations/tasks` 并轮询下载结果。Seedance 新版本发送结构化时长、比例和清晰度，多参考图标记为 `reference_image`，旧版单图使用 `first_frame`。节点按版本显示参数，Seedance 2.5 最高 30 秒，2.0 最高 15 秒；支持的型号提供 480P、720P、1080P、4K，不将 2K/4K 静默降为 1080P。当前画布最多提交 12 张视频参考图，2.0 最多 9 张，2.5 Flash 最多 10 张；超过上限会在提交前提示。此接入覆盖文本及图片参考生成，不包含视频编辑、参考音频、首尾帧模式、原生图层拆分和全部高级参数。部分 1080P / 4K 输出为 HEVC 10bit，内置播放兼容性取决于系统。

保存服务后，火山方舟与其他服务一样提供“获取模型”，使用已保存的 API Key 请求当前 Base URL 下的兼容 `/models` 列表接口。只有服务端实际返回的模型才写入目录；鉴权失败、地址不支持或返回格式无效时明确提示，并保留已有目录和默认路由。注意，官方 `ListFoundationModels` 管理接口与该兼容接口不同，官方文档要求 AK/SK；当前不会自动切换到管理接口，也不强制增加 AK/SK 配置。手动添加型号和接入点仍作为可选补充，不用固定预设冒充获取结果。“测试对话”只向选中的已添加对话模型发送简短消息，可能产生少量费用，不拿图片或视频模型测试对话。新增服务不填充模型目录，也不改动已有默认路由。

型号和参数于 2026-12-01 按[官方模型列表](https://docs.volcengine.com/docs/zh/ark/model-list.md)、[文本生成](https://docs.volcengine.com/docs/zh/ark/text-generation.md)、[图片生成 API](https://docs.volcengine.com/docs/zh/ark/image-generation-api.md)、[创建视频任务](https://docs.volcengine.com/docs/zh/ark/create-video-generation-task-api.md)、[模型列表鉴权](https://docs.volcengine.com/docs/zh/ark/list-foundation-models-api.md)及[下线公告](https://docs.volcengine.com/docs/zh/ark/model-deprecation-notice.md)核对。

回归：`node scripts/seed-regression.mjs` 检查对话；`node scripts/ark-media-regression.mjs` 检查新旧型号、图片、视频任务及接入点映射；构建后运行 `node scripts/electron-seed-regression.mjs` 验证真实预加载、IPC、配置界面、节点参数及保存重载。界面测试复用已安装的 Playwright，可通过 `PLAYWRIGHT_MODULE` 指定路径。测试使用隔离目录、假密钥和模拟网络，不读取本机密钥或调用付费模型。

## 视频素材与提示词反推

将 MP4、M4V、MOV、WEBM 文件或公开 HTTPS 视频直链拖入画布，会保存到数据目录的 `library/videos/` 并创建可播放的视频素材节点。也可以从添加节点菜单新建“视频素材”后选择文件。每次最多 5 个视频，单个不超过 100 MB，总大小不超过 200 MB；受登录保护的网页链接、分享页和浏览器私有 blob 地址需要先下载成文件。

在视频素材节点选择支持图像输入的对话模型，点击“反推提示词”，会自动创建并连接可编辑的提示词节点和视频生成节点。分析使用覆盖全片的最多 12 个按时间排序的 JPEG 采样帧，包含主体、动作、构图、光线、风格及运镜；它是基于画面推断的提示词，不是原始提示词。时长上限为 60 分钟，长视频和快速剪辑建议截取短片段。无法解码的视频请转换为 H.264 MP4 或 VP8/VP9 WEBM。导入本身只保存本地素材，点击反推时才将采样画面发送给所选 API 服务。

提示词可以直接修改，也可以连接图片素材或参考图文件夹，并在编辑时使用 `@参考图N`。视频节点会使用当前选中提示词所连接的参考图，也保留直接连接视频节点的参考图；切换提示词不会混入其他提示词的参考图。连接带源视频时长的提示词或分镜后，“时长模式”提供“默认 · 跟随视频描述 / 分镜描述”和“手动输入”两种选项。默认模式显示原始描述时长，提交时匹配当前模型支持的最接近规格（距离相同时向上取值），有差异时另行提示；没有可用模型时不虚构 5 秒规格。手动模式可输入 1～120 秒整数，单个视频节点上限 120 秒；当前模型不支持手动时长时明确提示并阻止提交，不会自动缩短或延长。120 秒是应用输入上限，不表示所有服务商都支持生成 120 秒。未连接时长来源的节点直接使用输入框。

需要台词时，在视频素材节点勾选“摘录台词”，可在“台词提取模型”中独立选择支持音频理解的对话模型；不指定时跟随实际使用的视觉对话模型，模型选择随画布保存。这里使用对话模型目录，不会把语音合成模型当作语音识别模型。视觉与台词使用**两次独立请求**：采样帧只发送给视觉模型，保留现有的 Responses 等视觉协议；本地音轨转换为单声道 16 kHz PCM WAV 后，只发送给台词模型，通过 Chat Completions 的 `input_audio` 输入。台词模型不必支持图像，视觉模型也不必支持音频。模型 ID 不设白名单，所选台词模型及 API 必须实际支持该音频输入协议；不支持时明确提示，不会悄悄删去音轨或改用其他模型重试。两次请求分别按所选服务规则计费；画面分析失败时不继续调用台词模型。

台词摘录当前限 10 分钟以内的视频，音频编码须能被内置 Chromium 解码。成功后创建独立可编辑的“台词”节点，与提示词一起连接视频节点。没有音轨、解码失败、台词模型不可用或请求失败时，仍保留视觉结果，并创建可手动填写的台词节点及明确错误提示。无人声结果保持为空，不从画面猜测对白。生成时台词作为文本要求提交，实际配音、口型及原音复刻能力取决于视频模型，不保证逐字还原或音色一致。

视频回归：`node scripts/video-regression.mjs` 检查导入、边界校验、回滚、各协议的单次图像与音轨对话请求，以及台词持久化和时长匹配；`scripts/canvas-regression.mjs` 还覆盖真实抽帧和音轨解码、反推、重试、提示词与台词编辑、参考图继承、时长覆盖和跨画布结果隔离。构建后运行 `scripts/electron-video-regression.mjs` 可验证真实沙箱预加载导入、IPC、播放与进度跳转、无独立音频模型的台词工作流及保存重载；两种界面测试复用已安装的 Playwright（可通过 `PLAYWRIGHT_MODULE` 指定），不安装新包、不读取真实密钥或调用付费模型。测试素材为仓库内合成的色条动画，`video-dialogue.webm` 包含合成正弦音轨，测试台词由模拟接口返回，不将正弦音当成真实对白。

## 分镜与单镜视频

“分镜提示词”节点生成独立分镜列表后，可用每镜右侧的刷新按钮重新生成这一镜的提示词。请求沿用分镜的对话模型并携带原主题及前后镜头作为上下文，只替换目标镜头的标题和提示词，保留镜头 ID、顺序、时长、选择状态及其他镜头。生成期间发生分镜编辑、节点删除或切换画布时，不覆盖新内容。分镜列表底部可以更换单镜重生成所用的对话模型。

整组分镜合计最长 60 秒，每镜使用至少 1 秒的整数时长。模型返回超长的分镜会按比例分配到 60 秒以内；手动编辑时长及新增镜头也受剩余时长限制。旧画布中超长的分镜保留原数据并显示提醒，可点击“调整至 60 秒”后继续生成。

勾选需要的视频镜头（也可全选），点击分镜节点底部的“按所选分镜创建视频节点”，或在右侧端口的“选择下一个节点”菜单中点击同名选项。两个入口使用相同逻辑：只为勾选的分镜各创建一个视频节点，自动连接并绑定对应镜头提示词、跟随该镜头时长；不要求事先配置视频模型，也不提交付费生成请求。视频模型及参数在各视频节点中选择，点击各节点的“生成视频”才提交请求。未选分镜时创建按钮禁用。整组分镜仍限 60 秒，与单个视频节点 120 秒输入上限分别校验。

各视频节点可以独立播放、改模型及重试。实际生成时按对应分镜结合模型可用规格匹配时长，多节点生成复用最多 4 个并发的媒体队列，每次提交固定该节点当时的提示词和参数。任务排队时删除视频节点、切换或关闭画布会阻止尚未开始的提交，已经提交到服务商的任务不会自动取消或重复提交。视频调用按服务商规则分别计费。

分镜节点支持连接图片或参考图文件夹，节点内显示参考图缩略图，各镜头提示词可使用 `@参考图N`。从该分镜创建的视频节点会自动继承这些参考图，并在生成视频请求中提交；移除参考图时同步更新各镜头的引用编号。

MiniMax Hailuo 使用 6 / 10 秒规格，10 秒仅提供 768P，6 秒可选 768P / 1080P。输入不支持的时长或清晰度时会在提交前停止，界面显示、实际请求和保存记录保持一致，不将 5 秒静默改为 6 秒。没有时长来源的节点也会显示当前模型的真实默认时长。

画布顶部的“运行工作流”和“重试工作流”入口暂时隐藏，保留各节点的独立生成操作。

撤销或重做会停止工作流继续执行，并校验图片、视频节点是否仍有对应任务；已经失效的排队状态不会被恢复，也不会因恢复节点自动重新提交。已经完成且结果仍在画布中的同一任务会保留媒体结果。关闭画布后，迟到的对话结果不会写回旧画布或继续触发下游模型。

回归：`node scripts/storyboard-regression.mjs` 覆盖 60 秒预算、单镜重生成、上下文、输入校验和历史任务状态恢复；画布回归覆盖镜头选择、编辑冲突、视频任务快照、并发上限、撤销重做不重复提交及关闭工作流隔离；Electron 视频回归同时验证真实分镜 IPC 和选择状态的保存重载。所有回归均使用模拟服务，不调用付费模型。
