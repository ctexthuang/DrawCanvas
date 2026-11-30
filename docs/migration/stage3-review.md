# 阶段 3 编码前技术评审与裁决

负责人：开阳。初审日期：2026-11-27；冻结裁决：2026-11-28。状态：**核心 §14（1870 行）与 UI v4（233 行）的语义契约经复核通过；按 §7 放行首批 Rust 接口、核心基础和 UI 纯交互模块**。D10 生成/检查端与最小依赖接入已验收；Rust 消费、JCS 业务校验、画布与任务闭环尚待实现。§1–§6 保留前两轮审查历史；当前批准范围、补充接口与文件归属以 §7 为准。UI 业务接线须先消费已发布的同一份 Rust API 类型，不另造一套。

## 1. 对天玑八项待裁决的答复

| 项 | 裁决 | 理由、边界与修订要求 |
| --- | --- | --- |
| 依赖集合 | 现有锁版本的 serde/serde_json/sha2/uuid 路线原则认可；新增 canonicalizer、ryu-js、security-framework 等等待逐版本审查，**尚未批准修改 Cargo** | 保持最小 feature 与固定版本。下载量不替代维护/API/安全核验；需检查实际锁版本、MSRV、传递依赖、许可和 OSV。JSON 重复键拒绝不能靠 serde_json::Value 或 flatten 自动得到。 |
| 语音 text→prompt | 接受统一投影键 prompt | 必须是实际传给语音适配器的原文，不做 trim 或 Unicode 归一化；与展示文案分开。该决定只定义摘要投影，不改旧磁盘 text 字段。 |
| 参考图去重 | 接受原版已有的“保留首次出现”的**请求准备语义**；禁止把它当 JCS/摘要层自己的操作 | 原版 app-state.ts:877 起 loadStoredImages 会先稳定去重；video-generation-service.ts:44–49 还按实际模型限制参考数。D12 的 media 必须来自准备完成、实际交给适配器的同一数组；JCS 层不得再排序/去重/截断。增加原始 [A,A,B]→有效 [A,B] 的准备测试，以及直接规范化重复数组不变的测试。模型限制和截断/拒绝策略要逐模态说明，不能用统一 ≤12/16 掩盖差异。 |
| 修订冲突 | 接受既有 STORAGE_CONFLICT | 返回结构化 expected/current 修订用于调用方协调，不增加错误码、不解析 message。冲突必须不写文件；同一标识的不同内容不能被当作重复请求静默吞掉。 |
| 阶段 3 不写历史 | 接受 | 核心闭环先验媒体→节点，历史/图片库在阶段 4 接入。UI 的历史断言按“未接入”记录，不把空历史当已实现能力；最终仍需媒体→历史→节点及失败一致性。 |
| macOS 真钥匙串 | 阶段 3 保留安全存储接口，macOS 实现待依赖审查后接入；mock 不要求真实密钥 | 不用合成 store 冒充真实已保存凭据。若本轮 OS 实现尚未落地，真实模式返回 ENCRYPTION_UNAVAILABLE/未配置，不能降级为明文；必须在首个真实供应商路径前完成 macOS store。Windows/Linux 对应实现与实测属于阶段 5 硬门槛。任何 OS 集成测试仅使用独立 preview/隔离根/合成 provider 的命名空间，不查询旧产品条目、不输出密钥。 |
| 保存策略 | 不接受把所有阶段 3 写入默认保持 LEGACY_COMPATIBLE | 文档显式保存、模型配置、任务表、定位/manifest 及已被引用的新增媒体采用 DURABLE；任务先持久再执行。先建立正确性基线再测耗时；若自动保存有性能问题，另评审，不直接削弱确认语义。旧 Electron 不 fsync 不是新可靠性功能继续不 fsync 的依据。 |
| 受管项目路径 | 接受 projects/<UUID-v4>.drawcanvas | 仅限制保存位置；**画布导入仍在阶段 3**。必须有 import_document(sourcePath) 的有界只读解析→新受管副本流程，支持当前 version=1 合成 .drawcanvas/.json；源文件不改。任意路径原地可写打开、另存、旧 locator/旧 autosave 发现和旧配置逐版本迁移可留阶段 4。 |

## 2. 必须修正的核心/UI 冲突

### 2.1 画布导入与新建状态

核心 §14.3 目前只有 open_document(documentId) 与 import_media，无法满足 UI document.import、阶段出口“新建/导入”和合成画布兼容验收。新增明确的 import_document，用原有有界校验/恢复规则处理当前 version=1，保留十二类节点全部字段/额外字段、连线、视口与有效媒体引用；外部项目 ID 与当前已打开/已受管项目碰撞时不覆盖，分配新受管文件身份或显式冲突，写清策略。媒体引用不能仅复制 JSON 后留下指向源目录的悬空引用；阶段 3 可限定到获授权的完整合成 fixture 集，但缺图必须有诊断且不静默替换原引用。源目录只读。

新建采用**内存新文档**：revision=0，尚无落盘确认（lastSavedRevision=None），needsSave=true。首次显式保存/自动保存才创建受管文件；不声称新建时已经持久落盘。新建后 UI 为 Dirty，解决核心“初始落盘”与 UI U1“未保存”冲突。若传入已存在 ID，明确调用者应 open，不悄悄覆盖现存文件或以新名称假装打开成功。

### 2.2 模型配置与运行模式

核心缺少与 UI models.select 对应的实际持久配置更新契约；补齐 provider/model/route 的最小读取与更新、修订/校验/错误结果。凭据接口不能代替模型选择接口。D10 产物中的目录身份、已配置模型实例身份与远端模型 ID 必须分别命名，不手造第二套 modelKey。

本阶段 mock 由组合根/测试依赖显式注入，并具有明确的 Mock 运行模式。UI 显示并验收“模拟生成”；没有真实 Key 时可以 MockReady，但 hasApiKey 仍为 false，不能标 RealReady。真实模式绝不在网络/鉴权失败后回退 mock。错误场景由 fixture/测试适配器和可控时钟/存储故障边界确定性注入，不改产品源码。六类主结果及 NETWORK/DNS 的模拟分类都列出来；模拟错误不等于真实 DNS/TLS 或协议网络验证，后续仍须本地 mock HTTP 的真实协议测试。

### 2.3 保存结果与关闭行为

AfterReplace 是“目标已替换、目录同步失败”，不是“旧内容未变”。DURABLE 失败仍保留 IO_ERROR 等既有码及 targetReplaced/修订信息，禁止盲目重放跨文件业务、回滚或声称尚未写入。

核心的 SavedWithUnknownDurability 必须在 UI 有独立 SaveWarning 状态（文案可表述已写入但持久性未确认），不能掉进普通 Saved 或只记录日志。可以记录 lastReplacedRevision，但不能把它冒充已完成同步的确认；关闭时保留该告警。SavedStale 必须同时保留真实写入结果和同步告警，不因修订变旧丢掉 durability/error 信息。只有当前修订、完整确认的保存才进入普通 Saved。

“保存并关闭”仅在当前修订确已确认成功且期间没有新编辑时关闭；失败、旧修订确认或持久性告警时保留窗口和明确状态，让用户选择下一步。放弃与取消按 UI 既有草案保留。

### 2.4 图操作与任务用例对齐

UI 调用面需逐项对齐核心实际命令，不要同时冻结两套不同 API：resize/delete_nodes/image.import 创建节点、set_viewport、update_node/提示词编辑、validate_connection、model config/select、task.retry 与任务订阅/快照，都写清“调用哪个核心命令、输入哪个修订、返回哪个结果”。import_media 只返回文件元数据时，创建 image 节点是独立图命令还是应用层组合用例也要明确。图规则细分使用结构化 reason，不把可读 message 当类型分支。

同一 documentId+nodeId+batchIndex 的 queued/running 重复提交，只有**有效输入快照相同**才幂等返回原任务；输入已改变时不得悄悄返回旧任务。阶段 3 选显式 STORAGE_CONFLICT/忙状态，要求先取消再重试；core 负责取消与结果提交互斥，回写校验和写入在同一串行边界内，不能校验通过后再并发被取消。

若后续默认路由要换候选，必须在发送每个候选前原子登记该候选的实际快照/身份；候选路由变化后，旧快照结果不得回写。阶段 3 可以仅验证固定 mock 路由，把真实候选协议验证留后续，但不能在摘要中假定路由永不变化。

验证/读取媒体得到的字节与求 contentSha256、实际适配器输入必须来自同一份不可变准备结果；不能求摘要后重新读文件发送，避免外部修改使摘要和请求不一致。阶段 3 mock 也按此边界实现。

## 3. UI 参数与不扩大结论

- 自动保存防抖固定为 1200 ms；测试使用可控时钟，不依赖真实 sleep 或 1–2 s 随机区间。持续编辑的最大等待/关闭时 flush 行为需写明。
- 约 150 ms 后显示耗时进行态可接受，但命令受理/按钮防重复必须立即生效，不能等 150 ms 才禁用入口。
- 拖动期间只保留 UI 预览、抬起提交一次图操作可接受；不能把“不可每 move 落盘”误写成应用层不得有临时交互状态。
- task/attempt/inputRevision 的权威匹配与丢弃由 core 完成；UI 只订阅已提交快照，不重复实现业务 R4。可以用 view/document 身份防止旧视图刷新，不另做第二套输入哈希。
- UI U18 的 NETWORK/DNS 目前是 mock 故障分类验收，不能宣传为真实网络/TLS/DNS 已验。
- 只读数据根不一定能在所有平台/权限下可靠制造写入失败；用受控存储适配器故障注入作确定性核心验收，真实 GUI 的操作系统失败另记录环境和实际结果。

## 4. JCS 审查结论与补测要求

已实际运行 jcs_vectors.cjs，V0/V1/V2/V2r/V3/V4/V5 的打印 canonical/hash 与草案对应，包含固定 RFC 数字样例和本次快照样例。这个脚本是有限输入的独立 oracle，**不是生产 JCS 实现或完整 RFC 符合性证明**：普通 JSON.stringify 对 NaN/Infinity 等会返回 null，不能据此验证拒绝语义。

保留固定字节/哈希与 UTF-16 排序测试，并补：稳定去重属于准备层且 JCS 不自行去重；重复 JSON 键在进入 Value 前拒绝；有限数/负零/ECMAScript 边界、非法 UTF-8/孤立代理项、深度/体积限制、不规范值失败不建任务。D12 各模态投影必须逐项对应实际请求的模型默认/归一化参数；未完成实际适配器的模态，注明为契约预留而非已实现能力。

## 5. 当前归属与下一步

- 天玑：只修改 core-contracts.md 与其向量脚本，修订本文件列出的核心冲突和决定；不运行 Cargo/改 root/deps。
- 摇光：只修改 ui-contract.md，对齐核心用例、MockReady/RealReady、SaveWarning、新建/导入状态及参数；不并行改核心契约。
- 开阳：维护本评审与 plan.md，收口 D10 模型目录、依赖审查、根配置和文件归属。接口冻结后再分派实现。

后续冻结时必须检查三份契约的字段/返回值互相一致，并明确哪些测试是 mock、哪些是本机原生证据。完整七页/十二节点/五服务商、旧数据迁移、WebM、三平台和三项可靠性仍按群目标后续阶段验收，不以核心闭环代替完整交付。

## 6. 第二轮裁决：精确依赖与剩余兼容冲突

依据核心契约修订稿 2（1784 行）、UI v2（212 行）和 [精确依赖审查](<stage3-dependency-review.md>)。第一轮的新建/导入、DURABLE、SaveWarning、请求准备层、D10 身份与任务幂等方向基本已落实；以下定点修订完成后收口，避免反复扩大草案。

### 6.1 JCS 与依赖：批准最小集合，边界不可豁免

批准由开阳接入：serde=1.0.229（derive）、serde_json=1.0.154（**float_roundtrip**）、sha2=0.10.9、uuid=1.29.3（default-features=false，std+v4）、serde_json_canonicalizer=0.4.1，传递 ryu-js 锁定为已审查的 1.0.4。所有旧锁版本尽量复用；若出现其他新包/升级，必须报告并逐项审查，不能无声更新整个锁文件。实际 features 需以新的 metadata/tree 核实，不能以清单意图代替特性并集。

主选仅接受私有构造的 ValidatedEffectiveRequest/ValidatedInputSnapshot：字段校验先于 to_value/json!，所有浮点先 is_finite、业务整数先做有界校验（摘要中的语义整数不超过安全整数范围）。不要公开通用 Serialize/Value→inputRevision 入口。非法值先变成 null 后再检查已经太晚。原始 JSON 必须先受限解析并拒绝重复键；大整数策略只约束请求快照，不擅自扩大为旧文档额外字段的拒绝政策。RFC 自检数值与业务参数范围分开测试，不把应用安全整数限制说成 RFC 禁止所有大 double。

原因：审查已复现主选数组内 NaN/Infinity→[null]、u64 2^53+1 精度损失；没有 float_roundtrip 的 serde_json 会让 RFC 数字样例偏移。备选 serde_jcs=0.4.0 的错误边界更强，但版本观察期短且多 serde-transcode 依赖；本期狭窄的有效快照字段可通过强类型前置校验封闭，保持较小且已审查的主选。若实现不能证明该前置边界，不得放宽测试，回到备选评审。两个库都不能恢复 Value 已丢掉的重复键。

暂缓接入 security-framework/keyring，不加入本轮锁文件。阶段 3 mock 使用合成 store，真实模式在 store/adapter 不可用时如实失败；真实 macOS store 在第一条真实服务商路径前实现并实测，Windows/Linux 仍需各自环境。不能把本轮 API 审查当成真实 Keychain 通过。

### 6.2 模型配置必须继续满足 D1，不准改口为 schema v1

核心 §14.4.2 当前把 settings/model-config.json 定成新 schemaVersion=1，并将 Electron model v8 支持整体推到阶段 4，与已冻结 D1“阶段 3 支持 model v8；旧版迁移阶段 4”冲突，**不批准这一格式变化**。

保持该文件的旧模型主体形状：schemaVersion=8、providers[].id/name、models[].key、modelRoutes.<kind>.modelKeys，并保留旧 encryptedApiKey 以及需保留的既有字段；旧密文不解密、不当成可用凭据、不覆盖为新密文。UI DTO 仍可使用 providerId/displayName/modelKey/routes，但存储层必须明确映射，不能把 DTO 直接当旧磁盘格式。

原生元数据允许放同一文件的独立 `_native` 扩展对象：schemaVersion=1、configRevision、按实际 providerId 关联的 secretRefs。它不是 model-config 的顶层版本；只保存非敏感引用，不暴露给 UI。读入合法 v8 且无 `_native` 时 configRevision=0、无可用原生凭据；先做无损/有界导入再使用。全量非敏感 set_model_config 按 configRevision 协调、保留凭据引用和既有字段，不能因 UI 首版只显示 builtin 就删除读入的 discovered/manual 模型或未显示字段；未实现交互的既有条目照常保留，是否可生成按实际能力校验。prefs v3/recent v1/canvas v1 的既有承诺也不移动。

Provider ID/名称/URL、模型 key 与每类路由上限延用核心既有 §4.2（每类最多 3 候选），不要在新段改成 ID 允许冒号/点/下划线、名称200或8候选等第二套范围。mock 模式的空 baseUrl 如需测试，在显式 fixture 组合根中提供，不把不合法地址作为可移植 model v8 文件保存；可使用保留测试域名的合法 HTTPS 地址，mock 适配器不实际联网。

### 6.3 凭据更新必须按新代次提交，禁止覆盖后删除

security-framework 同 service/account 的 set 是 upsert。当前“写 secret 后配置失败就删除刚写项”不能用在覆盖已有凭据时，也不能用在配置 AfterReplace 时。

接口和合成 store 测试按以下顺序：创建独立 generation UUID 的新 secretRef/新项→DURABLE 提交配置引用→完整确认后再清理旧项。BeforeReplace 失败只清本次新项，旧项/旧配置保留；AfterReplace 时新引用已可见，保留新旧两项并返回持久性告警，待对账确认再清旧项，不能删除新项。clear 先提交移除配置引用，再删除精确旧项；任何不确定提交保留待清理事实，不全盘枚举/清理系统钥匙串。

阶段 3 不调用真实 OS store，但合成 store 必须覆盖替换已有凭据、配置 BeforeReplace/AfterReplace、清理失败与清除的次序。凭据操作参与同一 configRevision/配置写串行边界；全量配置与凭据修改不能互相覆盖。后续真实实现不得把孤儿清理当成静默丢钥匙的回滚策略。

### 6.4 错误上下文与 UI 最终对齐

批准可选 context 的四种封闭形状（revision/config_revision/task_input_changed/media_limit），它只协调修订、任务和限额，缺省/未知 kind 按 code/detail 降级；不写磁盘、不装任意对象、不含提示词/密钥/路径。修订号溢出须可判定失败，不能回绕。

UI 调用表按核心当前返回逐项对齐：import_media 为 byteLength；create/open/import/apply/save 带 session；字段统一 lastConfirmedRevision/lastReplacedRevision，不另造 lastSavedRevision；图操作是 add/update/move/resize/delete_nodes/connect/disconnect/set_viewport；补 get_document_state、list_document_tasks。图命令只修改内存/会话，持久化由保存调度负责。

import_media 与 add_node 按两个明确命令执行：媒体成功不等于节点成功，第二步失败如实显示，不伪造“图片导入为节点完成”。核心可允许留下受管但未引用的媒体供后续引用保护清理；不擅自删除可能被其他文档引用的文件。

get/set_model_config 按非敏感全量 DTO + expectedConfigRevision 协调，调用端不得解析 message。UI 只消费 core 的 mockReady/realReady；阶段 3 realReady=false，hasApiKey=true 本身不足以形成 RealReady。读取新版字段前先更新 UI 表，避免实现时按旧草案硬接。

### 6.5 保存与恢复的最后边界

SavedWithUnknownDurability 可以 needsSave=false，但 saveWarning 必须保持 true；普通 Saved 只在当前修订完整同步确认时出现。SavedStale 若未发生同步错误，是待保存的新修订，不应丢弃实际 durability；关闭条件继续按 needsSave=false 且 saveWarning=false。

提交任务的 queued 写入若 AfterReplace，则已登记但未获耐久确认，禁止执行；必须在查询结果保留未确认/未执行事实，让显式修复/取消可完成，不得后续重复提交仅返回一个永不运行且无法恢复的 queued 任务。阶段 3 mock 先用合成故障覆盖此分支；不因此发请求或假报成功。

打开既有文档的 clean 基线只表示读取了现存快照，不声称本次打开执行过 fsync；如恢复迁移修改内容，needsSave=true。导入/保存发生 AfterReplace 时不能用打开基线抹掉尚未处理的告警。

本轮其余方向认可：超限参考图显式拒绝不静默截断，语音 prompt 投影及 APIMart 参数区别，历史留阶段4，mock NETWORK/DNS 明示模拟。此处是第二轮历史状态；当前放行与归属见 §7。

## 7. 冻结与首批实现裁决（2026-11-28）

### 7.1 已复核的出口

开阳已实际读取核心 §14 的完整修订（1870 行）、UI v4（233 行）、依赖接入报告与原始检查记录。模型配置 v8 主体 + `_native`、凭据新代次、任务登记未确认的修复/取消、D10 实际字段及尺寸判断、私有有效快照入口均通过语义评审。不再以这些已解决项阻止基础代码落地。

依赖接入任务 `k_884426` 已完成，开阳另用 Python 3.12/TOML 独立比较当前锁与接入前后副本：671→673 包，仅新增 `serde_json_canonicalizer 0.4.1` 与 `ryu-js 1.0.4`；无旧包删除/升级/checksum 改动，旧条目只变更 core 的五条直接依赖；当前文件等于接入后副本。新锁 SHA-256 为 `6f05bc8ccc6315d741fc6e665f6a1bda2c748ae1fc04f8b18f77cc2c0c5d7de6`。385 个 metadata 包/节点；`float_roundtrip` 实际启用。core 请求 uuid std/v4 不代表关闭其他成员特性。fmt、严格 Clippy、41 项既有核心测试、release 均退出 0；原始日志已读，不重复运行同一基线。

证据：[依赖接入报告](<../../.local-data/stage3-dependency-integration-k884426-20261127T1528Z/report.md>)、[命令记录](<../../.local-data/stage3-dependency-integration-k884426-20261127T1528Z/checks.json>)。这些检查只验依赖与既有回归；不是尚未实现的 JCS/目录消费/核心 GUI 通过。D10 生成端验收不替代 Rust 消费验收。

### 7.2 一次性补齐的调用闭环

以下为架构裁决，天玑/摇光同步回各自契约即可，不另开一轮选型：

1. 图命令最终集合为 `add_node/update_node/move_node/resize_node/delete_nodes/connect/disconnect/set_viewport`。UI 调用表中的 `remove_node` 是旧名，删除；新增缩放/批量删除按此集合实现。
2. 图片导入明确两步：`import_media` 返回元数据，然后 `apply_graph_operation(add_node)`；第二步失败不得显示节点成功。不是待定组合用例。
3. 导入是创建新受管副本：**总是分配新的 UUID v4 documentId**，返回 `sourceDocumentId`；保持源只读。即使源 ID 合法且未碰撞，也不复用源身份。此条统一核心 U3 与 UI U2 的身份断言。
4. 增加只读 `get_document_snapshot(documentId) -> {document, session}`：读取活动内存会话，不读写文件；`NOT_FOUND` 表示无活动会话。图冲突及任务提交后的 UI 内容刷新使用它；`get_document_state -> {session}` 继续作轻量关闭检查，不能声称仅查询 session 就已重新载入正文。
5. 增加 `close_document(documentId, expectedRevision, discardChanges) -> {documentId, closed:true}`：同一会话串行边界内检查修订；有 needsSave/saveWarning 且未显式 discard 时返回 STORAGE_CONFLICT，不移除会话。关闭前取消该文档活动任务并确认本地取消登记；取消未确认则返回 IO_ERROR、保留会话，已完成的部分取消不回滚。正常关闭后移除会话，才允许重新 open；迟到结果找不到活动会话时丢弃。它不负责关闭 GPUI 窗口。UI 只在显式“放弃”选择时传 discardChanges=true。
6. `set_model_config` 的“完整快照”指完整**可编辑请求投影**，不是直接回传 get DTO。请求/响应各自强类型；去掉 hasApiKey/credentialState/available/source 等派生字段后再提交，保留现有未显示磁盘字段的 upsert 语义。凭据写入后重新 get_model_config 获取最新 configRevision，不能沿用旧修订。
7. 每次 submit/repair/cancel（包括登记 IO_ERROR）后，UI 查询 list_document_tasks 和 get_document_snapshot 读取权威状态。submit 的精简返回不假装已经包含所有 repair 字段；不在 UI 根据提示词/错误文本重建任务或节点。
8. 任务登记/修复的 fsync 结果只能由写入结果确认。不得因为待写 JSON 内 executionStarted=true/durabilityWarning=false 就认为已经执行或同步；修复再次 AfterReplace 时同一进程保持未确认覆盖状态、不启动，查询仍可修复/取消。重启对 queued/running 按 interrupted 处理，不凭落盘标志自动重发。测试必须覆盖“首次 AfterReplace → 修复再次 AfterReplace → 再修复成功只执行一次”。
9. 已存在 saveWarning 的会话，后续 BeforeReplace 失败不能清掉先前告警；保存表中的 false 仅适用于此前无未确认替换。只有当前修订 Synced 清告警。额外覆盖 AfterReplace→新编辑→BeforeReplace 失败。
10. V2/V2r/V2d 中的合成 modelKey 与 remoteModelId 命名不完全符合生产身份约束：保留既定 canonical/hash 作为规范化器原始 fixture，不为通过该向量而放宽 `${providerId}:${remoteModelId}` 的业务校验。生产 ValidatedEffectiveRequest 另以合法配置构造；V0/RFC 数值同样是规范化器自检，不是可提交业务请求。

### 7.3 Rust 调用面和执行边界

- 唯一公开调用入口位于 core 的 `api` 模块；实现入口名 `CoreApp`，方法 snake_case，与核心 U1–U17 及本节两项补充同名。所有调用返回既有 `DesktopResult<T>`，沿用 `DesktopError/ErrorCode/ErrorDetail`；AppError 是文档概念名，不再建平行错误枚举。
- Rust DTO 按核心 JSON 字段定义，使用 snake_case 成员、serde camelCase 映射；保存结果使用带 kind 的枚举、图操作使用封闭枚举、错误 context 仅四种封闭形状。不公开可任意塞 Value 的通用命令。文档的有界额外字段可在存储模型内部保留 Value，但不能借此跳过受限解析。
- 首批必须实际发布并测试 `DocumentRevision/ConfigRevision/DocumentSession/CanvasDocument/GraphOperation/SaveOutcome/TaskSnapshot/ModelConfigSnapshot/SetModelConfigRequest/RunMode` 及各命令 Request/Outcome；ValidatedEffectiveRequest/ValidatedInputSnapshot 的构造与敏感 PreparedMedia 保持私有。凭据 Request 使用既有 Secret，禁止 derive 明文 Debug/Serialize。
- CoreApp 使用内部串行/互斥边界，供后台执行器以共享句柄调用；耗时读取、fsync、校验、生成等待不在 GPUI render/事件线程同步执行。时钟、mock 生成和存储故障由组合根显式注入，生产视图不暴露故障选择器。
- **先落 Rust API 和请求/返回类型，再接 UI 业务**。首批允许天玑发布并实现基础，摇光并行做纯几何/保存调度与视图结构；类型发布后由开阳读码确认再进行实际 CoreApp 接线。无需再提一份重复的架构文档；不得把返回固定成功的 stub 当实现。

### 7.4 文件归属与首批出口

| 负责人 | 可修改范围 | 首批交付与检查 |
| --- | --- | --- |
| 天玑 | core 的 src/、tests/（既有 D10 生成 fixture 除外）、examples/；core-contracts.md 与既有向量脚本 | API/DTO 优先；受限 JSON + 有效快照/JCS 固定向量；D10 只读消费与语义差分测试。随后继续文档/图/存储/配置/任务，不等全量功能完成才报告 |
| 摇光 | app 的 src/、自有 tests/，ui-contract.md、feature-matrix.md | 同步本节旧名/两步导入/快照与关闭命令；先实现纯几何和可控时钟保存调度及有意义的测试，准备 GPUI 核心视图；类型未发布前不手造第二份 core DTO |
| 开阳 | 根清单/锁/工具链、D10 生成工具与生成产物、plan/review/dependency 文档、统一集成与 Cargo | 复核实际 API、统一锁定构建、审核失败与 GUI 闭环；不把首批基础出口当阶段3通过 |

成员不改 Cargo 清单/锁、原 Electron 源/清单/锁、D10 生成文件或他人归属文件；不切分支/提交/推送。统一 Cargo 仍由开阳排队运行；成员可对自己文件运行 rustfmt，报告测试目标，由开阳运行工作区测试。首批检查需覆盖重复键（含转义同键）、深度64/65、UTF-8/代理项/数值/体积、硬编码 JCS 字节与哈希、目录 tamper 与语义 fixture、几何锚点、保存1200/5000ms及旧响应/告警不误清。全目标阶段仍为3，完整文档/任务/真实 GUI 闭环未完成。

## 8. 首批实现复核与返工（2026-11-28）

本节记录首批源代码（核心 api 1107 行、json 428 行、input 659 行、model_catalog 701 行；UI 纯逻辑三模块）的复核，不能将成员独立 rustc 的 68/28 项通过当作工作区或行为出口。开阳负责 API/旧格式兼容；只读任务 k_b6ef29 负责 JSON/JCS/D10，k_6b2cd6 负责几何/调度；工作区锁定检查由 k_914406 独占采集。**当前核心首批不通过，UI 业务接线继续受阻**，不是回退已冻结的语义契约。

### 8.1 天玑定点返工

| 编号 | 实际问题 | 修复与验收要求 |
| --- | --- | --- |
| C1 | json 深度只在进入 value 时检查，65 层空容器可被接受 | 按容器层数一致计数；64/65 层空数组、空对象、混合与带标量分别测试 |
| C2 | 未知 key 的 supports_image_size 返回 false、default_image_size 返回 None，与 unknownImageSizing 不符；测试另取 fallback 字段绕过实际入口 | 实际查询执行回退；108 尺寸组逐个调用真正的 support/default/options/normalization 入口。回退不等于允许任意模型生成 |
| C3 | 有效快照未将 adapter 与音频 Parameters 变体绑定；MiniMax 恰好10000字被接受；媒体 UUID 校验漏 variant；音频仍可带图片媒体 | 构造器拒绝错配与越界；MiniMax <10000，APIMart ≤4096；复用既有受管媒体名校验；audio media 必须空。投影层仍不去重/截断 |
| C4 | 大部分固定向量只有 hash，没有 frozen canonical bytes；RFC UTF16排序、NFC/NFD、±Infinity/-0/数字及输出1MiB边界不足 | 补完整固定字节+hash；合法规范化器 fixture 与生产快照校验分开；通用 Value 规范化 helper 加 cfg(test) |
| C5 | configuredModelCases 未消费，missingNormalizedSize 只比较 fixture 自身两个预期字段 | 实现并调用对应 Rust 行为，覆盖全部语义族；无法接入的族明确未验，不称全差分通过。语义 fixture 常量/解析仅放测试构建 |
| C6 | api Durability 只有 synced/bestEffort，无法表示配置/凭据 AfterReplace 的 unknown，也不能表达 SavedStale 的未知耐久性 | 增加 Unknown 的准确 wire 值；覆盖配置/凭据 unknown、SavedStale{unknown,warning} 序列化，不用 bestEffort 冒充 |
| C7 | Revision 的元组字段公开且派生反序列化直接绕过 new；闭合请求 DTO 默认忽略未知字段，NodePatch flatten 任意 Value 可带 id/type/派生字段 | 修订号私有并提供只读 accessor，构造/反序列化都验安全上限；命令请求/配置输入/路由/图操作 deny_unknown_fields。NodePatch 只保留允许编辑的强类型字段，不接受任意 extra；原文档 extra 在应用更新时保留 |
| C8 | 画布只在顶层和节点保存 extra，连线/视口及图层bounds/切片/聊天/分镜对象反序列化会丢未知字段 | 按 D3 在所有画布对象边界保留有界额外字段（flatten 或受控原始树合并）；补各层额外字段 round-trip；不得将请求闭合策略套到磁盘文档 |

NodePatch 对可选字段须可明确区分“未改/设置/清除”（至少 modelKey、媒体引用与可选文案），不能让 Option 同时吞掉省略和 null 后无法清除；身份 id/type 仍不可更改。变更公共字段前先在群内同步，摇光不写平行 DTO。

PreparedMedia/ValidatedEffectiveRequest 目前仍可在 crate 内任意拼装。当前尚无生产发送调用，不冒称已经发送错误请求；但接任务前必须以唯一工厂封闭 bytes、digest、snapshot 关联，同一不可变字节贯穿校验与发送。CoreApp 当前尚无业务方法，mockReady 等不记通过；下一批构造器还需显式注入隔离 NativeLayout、时钟、mock/存储边界，再接实际业务。

### 8.2 摇光定点返工与接线裁决

| 编号 | 实际问题 | 修复与验收要求 |
| --- | --- | --- |
| U-R1 | note_save_failed 将 SavedStale 也归失败，清 follow_up 并阻断后续自动保存 | 显式 stale 完成路径保留未保存年龄并安排立即 follow-up；完整测试 mark_edit→begin→期间编辑→finish→stale→poll，不跳过结果处理 |
| U-R2 | resize 无条件钳制宽高，单轴拖动会改写未触碰的契约内小尺寸；零位移也可发 resize | 只限制实际变更的轴；East 拖动保留高度10、South 保留宽度10；零位移/未达阈值不产生修改 |
| U-R3 | 未达移动阈值的 pan 结束没有 SetViewport 却保留本地偏移 | 正常结束无意图时恢复 start_pan；重复1point短拖不累积 |
| U-R4 | 移动阈值声明 canvas points，实际部分按 world delta | 统一 canvas 距离；zoom 0.2/1/2.5 下2point阈值一致 |
| U-R5 | NaN/Infinity、零zoom、非法尺寸可进入拖动预览/意图 | 单一受检入口拒绝，保持原状态且无意图；补非法origin/delta/min_size/zoom测试，不靠后续落盘才发现 |
| U-R6 | 初始dirty会话没有first_edit_at就永不自动保存；完成回调无请求身份可释放新一轮槽 | 挂载dirty会话时初始化一次未保存年龄，普通刷新不重置；本地保存ticket/会话身份拒绝迟到完成，不清新槽/新编辑；附完整生命周期测试 |

北/西手柄改变 x/y 与尺寸时，**映射为一次 `update_node` 的强类型几何 patch（x/y/width/height）**；东/南仅尺寸变化时可用 resize_node。不扩大 resize_node 的“只改尺寸”语义，不拆成两个可部分成功的操作，不新增一套图命令。意图中未触碰的字段不随意覆盖。

saveWarning 权威仍属于 core；调度器不自建告警状态。AfterReplace→新编辑→BeforeReplace 告警保持，应在真实 session 结果适配测试验证，当前纯计时测试不称该路径已验。GPUI/CoreApp 尚未接线，main 仍运行阶段2 prototype；几何/调度修复通过也不等于真实交互通过。

### 8.3 检查与下一步状态

统一验证任务 k_914406 已完成。修复前快照：fmt 退出0，严格 Clippy 退出101，test 退出0（core68 + app28 = 96 passed），release退出0；锁保持673包及 `6f05bc8ccc6315d741fc6e665f6a1bda2c748ae1fc04f8b18f77cc2c0c5d7de6`。Clippy 的17条诊断为 json 的 redundant_field_names/collapsible_if 两条，加 DesktopError 至少136字节引出的15处 result_large_err。后者根因在新增的内联 ErrorContext，不能通过在 layout/secret 等调用处加 allow 掩盖。

天玑补 C9：将 DesktopError 内部 context 改为 Option<Box<ErrorContext>>（保持 context() -> Option<&ErrorContext>、with_context 与序列化 wire 形状），修复 json 两项 lint；不改变 DesktopResult 的公开返回类型，不升级依赖。补相同错误/上下文序列化回归，统一严格 Clippy 复验。

[验证报告](<../../.local-data/stage3-batch1-checks-k914406-20261128T1335Z/report.md>)及[原始Clippy日志](<../../.local-data/stage3-batch1-checks-k914406-20261128T1335Z/clippy.stderr.log>)。运行结束后检测到 geometry 源码变化，以上只属于修复前快照；无逐命令源码SHA，不能倒填该证据，也不能用96项通过代替本节缺失反例。下一轮收齐两位修复后，对稳定源码逐命令记录SHA并重新验证。当前无该任务遗留Cargo作业。

返工只修既定语义和测试，不升级依赖、不改生成目录或既有 canonical/hash；完整闭环仍按阶段3出口执行。

### 8.4 冻结快照的第二次只读复核

k_c71e9e 与 k_e71422 已完成，只读结论：C1/C2/C3/C6/C7/C8/C9 的本批类型/实现修复通过；U-R1–U-R4 与初始dirty初始化通过。测试执行另以当前统一复验 k_938caa 为准。还剩以下五项，限定为原有要求的收口，不扩大业务范围：

- C4-a：1 MiB 正好/超限测试只测 cfg(test) helper，未保护生产 canonical_bytes 的独立检查。生产检查实际存在，不冒称当前能放过超限；让两者复用同一私有限额实现并测试，或直接覆盖有效快照入口，不为造超限样本而放宽业务限制。
- C4-b：补既定 IEEE754/ECMAScript 数字边界的硬编码规范化自检（最小subnormal、最大有限值、1e-6/1e21邻值、大可表示整数），与业务参数范围分开。
- C5-a：SEMANTICS_BYTES 仍无条件 include_bytes；移入测试模块或加 cfg(test)。不据此断言链接后的release必然包含整份fixture。
- U-R5-a：finite 输入经缩放/差值仍可溢出；在变换计算后、写预览/状态前检查结果，非法候选保持原状态、无非法意图。补 zoom0.2 + f32::MAX 有限指针、有限差值溢出、零node尺寸/零minimum等反例；节点尺寸保持契约范围，通用绘制矩形的空框可另作区分。
- U-R6-a：SaveTicket 只含每个scheduler从1开始的局部序号，新会话的首个ticket会与旧会话碰撞；saturating_add到上限也会复用。采用可验证的会话身份加请求序号，或标准库全局唯一且耗尽拒绝的ticket；不能靠调用约定。移除会复制活动保存身份的scheduler Clone，或明确安全克隆语义。补两个独立scheduler交叉完成、同文档重开、耗尽不复用，确保旧回调不释放新槽。

k_938caa 已完成，21:48:40–21:48:48 五项检查均退出0：fmt、严格Clippy、test（core82+app42=124 passed）、release、D10 --check。十份逐命令前后快照均与32文件基线一致，集合摘要 `50bfdb4e1aead682a9c3ff06c0b505f2610e5220280034a39ed897e7c7eab772`；锁673包及原SHA不变，原TS清单/锁无差异。见[稳定快照复验报告](<../../.local-data/stage3-batch1-recheck-k938caa-20261128T134730Z/report.md>)和[快照验证](<../../.local-data/stage3-batch1-recheck-k938caa-20261128T134730Z/snapshot-validation.json>)。该结果是构建/已有测试通过，不抹掉上面五项缺口。

本轮采集结束、无相关Cargo作业，解除源码冻结，五项一次性交回成员。U-R6-a 技术选择采用标准库全局唯一保存ticket，分配耗尽时拒绝、不得饱和复用；SaveScheduler不再Clone活动身份。U-R5-a 对变换结果作受检提交，节点尺寸满足1–10000且未触碰轴原样保留；合法读入zoom0.05–10不被强行改成UI操作范围。

完成后先读实际补丁和回归，再对变更复验；不重做已完成的依赖审查/生成端全套测试。GPUI/CoreApp和真实文档闭环仍未验收。

### 8.5 首批基础验收通过（2026-11-28 21:58）

开阳已读取 k_9aeac6 的最后五项语义核验和原始验证报告，接受首批基础实现。C4-a/C4-b/C5-a 与 U-R5-a/U-R6-a 均闭合；fmt、严格Clippy all-targets、workspace test、release 全部退出0，core85+app52=137 passed/0 failed。八份逐命令快照及结束后的当前源码复核相同，32文件集合SHA为 `59dfcf82629092a29184e5a9f2d5b8fa603c10b580ade1208d3da771904f0fec`，锁673包及原SHA未变。D10八个源/工具/产物文件与上一轮相同，沿用已成功 --check，不重复审计/Node全测。

证据：[基础验收报告](<../../.local-data/stage3-foundation-final-k9aeac6-20261128T135536Z-gn2vdtbc/report.md>)。无相关Cargo遗留作业，解除源码冻结并放行 §9。§8.1–§8.4 为发现与返工历史，不继续把已经闭合的缺口当当前阻塞。业务文档/图/存储/模型/任务、GPUI及真实保存重开仍未验收，**阶段3保持进行中**。

## 9. 文档与 GPUI 接线任务卡（已放行）

§8基础验收已通过，本节于2026-11-28生效。目标是获得可编辑、可保存重开的真实文档窗口；最小模型配置与 mock 任务随后在同一阶段3继续，不把此小批当阶段出口。

### 9.1 核心调用面与实施要求

- 复用已发布 api DTO，落地 `create_document/open_document/import_document/import_media/apply_graph_operation/validate_connection/save_document/get_document_state/get_document_snapshot/close_document` 方法，统一 `(&self, request: XxxRequest) -> DesktopResult<XxxOutcome>`；`save_document` 返回 `DesktopResult<SaveOutcome>`。不再增加同名传输桥或平行数据类型。
- 本批允许将构造器调整为 `CoreApp::new(CoreAppConfig) -> DesktopResult<CoreApp>`；config 增加必填 `layout: NativeLayout`，保留 `run_mode`。隔离根/manifest 无法安全初始化时失败；目录无效只禁生成，仍可打开编辑。时钟和存储故障通过显式依赖注入/测试构造器进入，不能在产品视图放故障开关；具体注入类型先由天玑发布给摇光。
- 解析复用受限 JSON，完整已知字段校验、版本1、十二节点及恢复迁移；画布额外字段在各对象层透传。额外字段总量首版上限 **64 KiB**（紧凑UTF-8序列化的合计字节）、额外嵌套≤32，同时受总文档20 MiB/全JSON深度64限制；失败不写目标。禁止 extra 与已知字段碰撞构成重复键。
- 图命令只改内存会话，expectedRevision/checked_next/no-op 保持原约定。新建连线按白名单/单入边/参考就绪/重复/新边成环检查；读入既有悬空/重复等边保留并可诊断，不用新建规则清空旧文档。北西 resize 使用一次 UpdateNode 几何patch，保留未改字段及extra。
- 保存：先在会话锁内核修订/复制快照，持有独立保存槽进行序列化和DURABLE I/O，允许其间产生新修订，再以当前会话计算 Saved/Stale/Unknown/Failed。不得为了简化而整段fsync期间锁住所有文档编辑，从而让stale路径在测试里消失。可控存储屏障测试替代 sleep。
- 初次保存/导入新副本/媒体写入必须在存储发布边界保证不覆盖既有目标，不仅是 exists 检查后调用会覆盖的rename。可使用标准库同卷临时文件 + 不覆盖发布；失败保留既有内容。既有文档替换继续复用原子写，所有关键写明确DURABLE。
- 目录 fsync 不可用不能返回 Synced：既有 atomic 非Unix分支的空成功须在真正使用关键业务写入前修正为可判定未知/不支持，平台等效保证后续实测；不冒称Windows本机已验证。
- 导入总是新UUID、源只读、媒体按原契约复制/复用/改名，失败只清本次新建且未引用媒体；AfterReplace 不回滚或盲重放。关闭先核修订和Dirty/Warning，保存中保留会话；活动任务取消协调在任务层接入时补真路径，不能伪造已取消。
- 新增只读 `read_image_media(ReadImageMediaRequest{file_name}) -> DesktopResult<ReadImageMediaOutcome>`，供GPUI合法展示图片；只接受合法受管图片名、有界读取并验证，返回不可变编码字节与格式/摘要/长度元数据，不返回任意本地路径，不落日志原始字节。UI不得拼数据根直接读文件；用例及DTO由天玑在同一api模块发布。此入口不扩展D12摘要的受管媒体范围。

### 9.2 UI 接线与文件归属

- 摇光只改app源码/自有测试与UI文档：复用实际 api，落实GPUI窗口中的新建/受管打开/导入、节点显示与选择、提示词/便签编辑、移动缩放/连线/删除、图片导入两步与展示、保存/自动保存/关闭重开。
- 耗时CoreApp调用走GPUI后台执行器，回调绑定活动文档/会话与保存ticket；未保存/告警只消费core session。保留Ely TextInput/组合输入约束；对同文档乱序快照按修订协调，不重建第二套业务哈希。
- 在新命令落地前可并行准备真实GPUI元素与请求映射；不能用固定成功stub掩盖尚缺方法。先由天玑发布9.1的构造/读取图片类型，直接同步摇光；公开签名变动立即报开阳。
- 现有prototype保留为显式spike入口，新文档窗口为新路径；本批成员只写源码，不自行启停当前采证窗口。最终由开阳使用新的隔离根启动验收，避免并发写现有根。
- 移除已实际使用模块的临时dead_code豁免；未接模型/任务/历史/播放的入口明确不可用，不渲染假成功控件。沿原版视觉基线实现，不另做产品范围或文案设计。
- 天玑仍独占core业务源码/测试；摇光独占app/UI；开阳独占根配置/Cargo及集成，生成合成兼容样例在docs/migration/fixtures/stage3独立目录，不覆盖成员fixture。成员不改清单/锁/D10产物/原Electron源，不提交或推送。

本批出口：核心隔离测试证明新建未落盘、完整12类往返、额外字段/媒体引用保留、合法与非法图操作、no-op/冲突、首次保存冲突、Before/AfterReplace/stale/告警修复与关闭；app调用真实CoreApp并可编译。真实GUI证据由开阳另采，不用构建/0测试声称交互已过。

### 9.3 内部依赖接入与业务审查（进行中）

开阳已在[根清单](<../../Cargo.toml:14>)和[app清单](<../../crates/drawcanvas-app/Cargo.toml:11>)补入本地 workspace core 依赖。锁仍为673包；逐项解析比较确认只新增 app→core 内部边，registry/Git包条目、版本和checksum均未改动。当前[锁文件](<../../Cargo.lock>) SHA-256 更新为 `7c817a58804eb50e87db817720044f22ec43a076a6d35fa6b9d03e82888bb93c`。这次变更不引入新第三方包，不重复既有精确版本审查。

首次未限定平台的离线 metadata 在更新内部边后，因缺 Linux 专用 `accesskit_atspi_common v0.19.1` 缓存退出101。随后限定 `aarch64-apple-darwin` 的 `metadata --locked --offline` 退出0，385 packages/385 resolve nodes，实际 app→core resolve 边存在，命令前后锁字节相同。见[内部依赖接入报告](<../../.local-data/stage3-app-core-integration-20261128T1416Z-druw9j_2/report.md>)；这不是工作区构建或跨平台实测通过。

天玑已报告文档/图/存储和合成样例111项独立测试；摇光已报告真实CoreBackend接线和66项独立测试，且继续实现文本/IME、两步图片导入显示、显式放弃关闭。以上为成员报告，统一Cargo及真实GUI尚未验收。核心与UI各有一项只读业务审查在进行，审查记录实际源码SHA，不把编辑中树的暂时未穷举编译错误计为稳定交付缺陷。

开阳实读接线已确认：已保存文档仅平移/缩放时，当前视图没有提交core，也不触发自动保存，直接关闭会丢视口。裁决：平移按手势结束一次提交 `set_viewport`，滚轮允许合并；真实变化进入core内存修订并以core session驱动既定1200ms/5000ms保存调度，不每个mousemove落盘，不只在手动保存时补写。保存中新编辑/视口变化不能被旧确认清除或触发提前关闭；WorkerSession缓存也必须从每次SaveOutcome的真实session刷新needs_save/save_warning。摇光按本批收口，确定性事件顺序回归与真实窗口另验。

### 9.4 核心业务只读审查与定点返工（未通过）

开阳已完整读取 k_2e9183 的[审查报告](<../../.local-data/stage3-business-review-k2e9183/report.md>)、[真实源码探针](<../../.local-data/stage3-business-review-k2e9183/business_probes.rs>)、[运行日志](<../../.local-data/stage3-business-review-k2e9183/probes.stdout.log>)和[执行记录](<../../.local-data/stage3-business-review-k2e9183/probe-results.json>)。八个观察用例断言当前错误行为成立，另一个恢复碰撞用例由独立进程2秒超时杀止；这不是九项功能通过。七份受审源码起止SHA相同，未运行Cargo或GUI，未改被审实现。核心111项成员自检不能排除这些反例，本批不验收。

| 编号 | 实测问题 | 收口要求 |
| --- | --- | --- |
| B1 | `projects` / `library/images` 受管父目录链接逃逸 | 根初始化与每个受管读/写/发布入口均约束目录，拒绝预置链接与初始化后替换；研究目录句柄锚定安全I/O，不把单次canonicalize/exists前检称作无竞态防护。具体最小依赖与实现由开阳先审定 |
| B2 | 导入A失败清理删除已被导入B成功复用的媒体 | 采用保守保留：已发布媒体不由失败路径主动删除；仅清本次独占、尚未发布的临时文件。不能让RAII Drop或错误分支按“曾由本次创建”直接删媒体；不加会阻塞全部文档编辑的全局fsync锁。引用保护/孤儿回收留阶段4接回 |
| B3 | 被引用新增媒体的AfterReplace被吞成普通成功 | 任一媒体发布AfterReplace则fail-fast：返回IO_ERROR + STORAGE_WRITE_FAILED，不发布新文档/不建新会话，保留已发布媒体不回滚；之后复用同名同内容文件时须确认该文件及父目录耐久性，再允许普通成功。仅存在/内容相同不能证明先前发布已Synced；可扩内部Storage耐久确认方法及故障注入，不扩公开Outcome/磁盘schema |
| B4 | `set_viewport` 几何变更擦除extra | core只更新x/y/zoom，既有extra原样保留；请求extra不能覆盖磁盘扩展字段。UI继续只提交已知几何 |
| B5 | 长ID＋恢复节点/边ID碰撞导致永久循环 | 使用有界且不会截掉唯一后缀的身份分配，或UUID＋有限重试；补合法128字符ID与已有结果/边碰撞，恢复须有限完成或明确错误 |
| B6 | 省略一轴的同值resize误增修订 | 先物化候选几何再比较；同值保持revision/updatedAt/needsSave且affected为空 |
| B7 | 整个旧文档媒体集合为新节点缺失引用放行 | 按节点身份及具体媒体字段变化校验；仅未变化的既有缺失引用保留，新节点/新增字段重新校验存在性 |
| B8 | 非法图参数返回INVALID_FILE | 图命令参数边界返回INVALID_INPUT；文件解析与新增无效媒体仍保各自明确的INVALID_FILE分支 |
| B9 | 未知schema/错误application的既有manifest被接受 | 4KiB有界严格解析并验证schemaVersion=1/application=draw-canvas；损坏/未知/重复键/非普通文件拒绝且原字节不改；初始化关键写仍DURABLE且不得竞态覆盖已有清单 |

B2是本批失败清理规则的安全收紧：不具备完整引用证明时宁可留下已发布候选，也不误删成功文档的引用。B3选择中止组合导入而非增加一套跨媒体/文档告警状态机；调用方收到明确失败，只有后续显式导入且媒体耐久确认成功才能完成。两项均不引入全量GC、数据库或新磁盘版本。天玑同步更新自有契约中的U3细则并补确定性屏障/故障回归。

统一Cargo任务 k_41c62e 已完成修复前稳定树验证。fmt退出0/0.159s、严格Clippy all-targets退出0/2.057s、test退出0/4.614s、release退出0/4.318s。开阳已实际读取报告、结构化记录、测试stdout与Clippy日志：core111+app70=181 passed/0 failed、doc-tests0、Clippy无告警。142文件保护集含30 Rust/52原Electron源/45 fixture，八份逐命令快照及结束后复核均相同，集合SHA `31474b8f49a158053839af7172b4f1b9f25d06d73e39e4912d32c97e8d70d119`；锁673包与§9.3 SHA不变。原Electron相对HEAD三次保护检查均退出0，D10八文件与已通过基线相同，沿用check。

[修复前构建报告](<../../.local-data/stage3-business-integration-k41c62e-20261128T142116Z-hm_9v_sq/report.md>)及[快照验证](<../../.local-data/stage3-business-integration-k41c62e-20261128T142116Z-hm_9v_sq/snapshot-validation.json>)。release 18,138,800字节、SHA `714e5994c8103088927a87473bbac9f85575c96ef0249116a8b0256c1585aab9`，未启动GUI。唯一作业已收集无遗留。以上只证明修复前构建与既有测试，不覆盖B1–B9或UI事件链缺口。

采集完成后已通知天玑/摇光解除源码冻结：天玑先修B2–B9，B1句柄依赖待审；摇光先修GraphApplied错误以affected非空判changed导致set_viewport/disconnect不启动保存计时的问题，按本次core前后revision传递内部changed，不改公开core API。须覆盖clean挂载→affected空/revision增加→1200ms/5000ms调度→保存确认完整事件链；no-op不重置年龄。U4仍按每次导入新UUID、不去重，不能把U3的同名同内容复用规则引入U4。UI其余只读审查仍在进行，真实GUI与完整阶段3未验收。

B-U1后续定点复核：开阳已实读app适配器和view，`GraphApplied.changed`由单次调用前后core revision比较产生，view用唯一`note_graph_changed`触发保存计时；不再用affected是否为空判业务变化。首版链测试在真实保存前手工确认且将Unknown合并接受，已交回收口；当前测试改为真实`save_document`→`save_outcome`→仅Confirmed且无warning才确认ticket，并单独覆盖Unknown映射为告警，不冒充Synced。此项生产代码及回归顺序读码通过；成员最新自检74项，尚待全部业务修复后的统一Cargo复验与GUI。当前适配器SHA缩写`42aa8d18…`、view`ed281063…`，不继续将旧快照的B-U1当未修复结论。

### 9.5 UI生命周期/兼容审查与定点返工（未通过）

开阳已实读 k_6cb7ca 的[完整审查](<../../.local-data/stage3-ui-business-review-k6cb7ca-20261128T1416Z/report.md>)、[真实适配器反例输出](<../../.local-data/stage3-ui-business-review-k6cb7ca-20261128T1416Z/adapter-probes.stdout.log>)及[原样Editor方法事件链输出](<../../.local-data/stage3-ui-business-review-k6cb7ca-20261128T1416Z/headless-save-failure.stdout.log>)。审查锚定已保存的view `69af5027` / backend `920f9310`，后续SHA单独记录，没有倒填；3个真实adapter合同断言失败为反例，不是当前工作区构建失败。无窗口探针保持原事件方法控制流但替换通知/队列/文本缓冲，不冒称GUI或真实IME实测。

B-U1已另行读码收口，不重复派修。B4 viewport.extra归核心。其余问题一次性交回摇光，沿用现有公开core API与UI基线，不新增产品范围：

| 编号 | 证据与问题 | 冻结修复要求 |
| --- | --- | --- |
| B-U2 | 关闭保存期间输入second草稿，旧保存确认仍排Close；取消关闭意图不完整 | 未确认草稿/IME组合纳入关闭保护。关闭等待期间出现新草稿/组合即取消旧关闭意图并保留窗口，显式取消同样清意图；迟到旧保存不得恢复关闭。不得把未入队草稿遗漏在CloseGate外 |
| B-U3 | 连续两次New都成功，首个dirty session孤立；对话框与New可交错 | 生命周期请求受理即防重，执行边界再核单文档会话；对话框回调重验会话代次，命令与事件绑定document/session代次，拒绝过期目标。不只依赖50ms后session_open |
| B-U4 | 文本受理即记committed；core拒绝后仍保存旧内容并显示已保存 | 按requestId记录待确认文本，core成功才更新已提交基线；失败保留草稿可重试。Save/Close等待文本依赖成功，错误不可被旧正文保存确认掩盖。Ely `.text()`包含preedit，使用固定版本公开`edits().1`/`committed()`语义，组合中不把拼音串当已提交文本、不截断组合或吞键；subtitle上限20,000 |
| B-U5 | 当前未注册OS关闭hook；固定macOS后端缺callback即YES | 使用固定Ely `shell::guard_close`覆盖OS及绘制关闭控件；所有路径共用草稿/Dirty/Warning/在途操作检查，core关闭确认后才移除窗口。工具栏关闭文档与关闭窗口意图区分；真实OS关闭另采证 |
| B-U6 | 只pan后保存，原zoom1.234567890123变成f32回转值 | 保存原始f64与字段触碰信息；显示f32不得整份回写正文。仅平移保留zoom，保存兜底也保留未触碰字段，不扩公开core API |
| B-U7 | video height=None，仅East增宽却写height=Some(180) | 原字段有无/精度与触碰轴保留；单轴Resize只填对应Option，N/W几何patch亦只写实际改变字段；缺省显示尺寸从原版逐类型基线读取，不统一272×180 |
| B-U8 | CoreApp::new/layout.ensure在GPUI创建窗口线程同步执行 | 改后台初始化Ready/Failed边界，再受理文档命令；不声称已有启动耗时或线程池耗尽实测。可随worker生命周期改造处理 |

开阳已对实际构建输入核对：Ely `TextInput::committed()`在组合中返回组合前文本，`edits()`的bool为marked是否存在；按钮保留焦点，不能假定点保存必结束组合。固定GPUI `Window::on_window_should_close`允许拒绝关闭，macOS缺hook默认放行；Ely `shell::guard_close`同时登记按窗口检查并注册OS回调，优先复用以覆盖绘制Close。不改Ely/vendor，不执行其仓库清理脚本。

出口是实际生命周期回归：close-save中新草稿/组合、取消关闭后旧确认、重复New与导入对话框交错、文本失败后保存及原样重试、pan未触碰zoom精确保留、None尺寸单轴编辑。不能只手动改CloseGate布尔值当完成。修复后统一Cargo与新窗口的OS关闭、中文组合/提交、图片保存重开由开阳复验，阶段3不通过。

### 9.6 GUI采证准备与新建/断边入口补齐

k_214da2已交付[独立采证驱动说明](<../../.local-data/stage3-editor-gui-preparation-k214da2/README.md>)及[可操作性清单](<../../.local-data/stage3-editor-gui-preparation-k214da2/ui-readiness.md>)。开阳已完整读取两份Swift辅助源、构建/核验记录：主驱动与前台输入法辅助分别编译退出0/0.666s、0/0.570s；主驱动源SHA `f725ba433b7831d0b181c009eaefccc524678c8fc54b5fd3e4261ee55bf70962`，前台输入法源SHA `b209d942412c13169ec3ffcca21b66f9ea93c15256f978aad01f0309b3980b87`。只读私有源包5文件/11,500字节，副本与源摘要相同，文件0444/目录0555。工具仅编译，未启动应用、执行GUI输入、截图、切源或读取剪贴板；三项作业已收集。**准备通过不等于运行路径或GUI通过。**

后续由开阳以新的隔离nativeRoot启动统一构建产物，登记新PID/CGWindowID/标题与源码/二进制SHA。驱动逐事件核CG/AX/前台与frame，面板只选择其私有copies下文件；无法核精确选中AXURL时停止，不盲按Open。所有运行路径仍待实测；原spike窗口不动。

准备期同时确认两个实际入口缺口。开阳已核原版[新增节点](<../../src/renderer/features/canvas/InfiniteCanvas.tsx:1026>)、[删边](<../../src/renderer/features/canvas/InfiniteCanvas.tsx:1059>)及[创建默认值](<../../src/renderer/features/canvas/InfiniteCanvas.tsx:3564>)，技术裁决将本批闭环必要入口补入摇光任务：

- **B-U9**：新建空画布可经真实UI添加prompt/note/generator三类最小节点；图片仍走两步导入。沿原版新增入口、屏幕中心/指定位置、既有默认值，命令映射现有core AddNode；没有真实模型配置时可选模型字段保持未配置，不手抄D10模型表或假称生成可用。其余节点完整交互仍按阶段4对齐，十二类字段保留范围不减。不能只导入已有fixture来替代新建添加路径。
- **B-U10**：独立选边/断开连线，按原版selectedConnectionId与deleteSelectionOrConnection优先删选中边的语义，映射现有Disconnect；删除节点连带删边不算通过。覆盖选边、断开、no-op、保存重开，命令/回调继续绑定document/session代次。

这是既定核心编辑闭环的入口接线，不引入新产品页面、视觉方案、依赖或公开core签名。成员不操作采证窗口；驱动白名单等后续实际UI标签稳定后由开阳调整，不能为让脚本通过而绕过UI调用core。

### 9.7 B1句柄方案批准与依赖接入（已放行实现，未验收）

开阳已完整读取[精确设计评审](<../../.local-data/stage3-managed-path-design-k87236d-qxd0ji7s/report.md>)，并另取[官方精确版本API](https://crates.io/api/v1/crates/rustix/1.1.6)确认版本/未yanked/MSRV/checksum。推荐方案B已批准：复用锁内rustix1.1.6的安全openat/mkdirat/linkat/renameat/unlinkat/fsync，以目录FD逐组件NOFOLLOW约束受管I/O；方案A的symlink_metadata/canonicalize前检/后检无法撤销竞态写入，不能作B1验收或失败回退。自有unsafe继续forbid，不引cap-std/nix/自有FFI。

根workspace已接 `rustix={version="=1.1.6",default-features=false,features=["fs","std"]}`；core仅cfg(unix)声明。开阳实际离线macOS metadata及locked复核均退出0，真实core→rustix resolve边与fs/std存在。锁仍673包，逐项比较只增加该直接边，所有registry/Git条目/版本/checksum不变，新增第三方包/版本0；新锁SHA `c2e6c02062e07cb3d3e1c1e0cdb087c1a054614b5c6e84b95889cb541ea84829`。见[接入证据](<../../.local-data/stage3-rustix-integration-20261128-mjy6z2zj/report.md>)。全局统一特性仍含上游default/其他能力，不称局部default-features=false关闭了上游特性。

原crate426,484字节，归档332普通文件与缓存匹配；MSRV1.65，许可可选MIT并保留版权许可。既有2026-11-26 OSV查询覆盖同精确版本、成功无命中，不称本次重扫或无漏洞保证。此接入尚未跑新源码构建/安全后端实测，设计评审不冒充B1已通过。

B1交天玑实施：NativeLayout保配置，CoreApp一次安全初始化并保留私有ManagedRoot/ManagedFile能力，不旧ensure后丢FD重开。根/已有祖先/managed各组件逐个DIRECTORY|NOFOLLOW|CLOEXEC；mkdirat EEXIST后仍安全重开；已知旧根重叠在写入前拒绝，不自动扫描真实locator。受管参数封闭，manifest/读写/发布/复用比较/缺图检查/confirm_durable统一走anchor；无界read和任意绝对路径fallback移除。外部源另用只读能力，包内路径也不以canonicalize后重新路径打开替代。读取以NOFOLLOW|NONBLOCK打开后同FD fstat/有界读取，拒绝FIFO/目录/链接；发布和清理均相对目录FD，新建目录链的父入口同步。保留故障注入、真实发布后AfterReplace、锁外I/O/stale，B2不重加已发布媒体失败清理。

边界裁决：能力锚定防链接重定向，不阻止同UID/特权进程搬移授权inode。观察到绑定漂移则拒新操作，发布后Unknown，不能称未写入或宣传完全无竞态沙箱。DURABLE本批保持文件fsync＋目录fsync语义，不新增FULLFSYNC、不断言硬件断电永久落盘；更强保证阶段5另测。/tmp、/var原始系统别名本批严格拒绝，测试使用已授权私有根的真实绝对拼法，不在后端无条件canonicalize用户root。非Unixfail-closed不回退弱std；Linux仅API审查，原生仍未验证。回滚禁用受影响原生I/O，不重新放行B1有洞实现，React及旧根不动。

入口已放行，不必等B2–B9私有快照复核才写B1；公开CoreAppConfig/DTO不变，成员不Cargo/GUI/改锁。B2–B9报126项自检，独立复核k_b526ea进行；UI新报B-U2–U10/83项自检；k_fde80d返回内容偏离UI审查，仅重复B1摘要且未找到约定UI报告，已明确排除为UI验收证据，重新启动限定UI范围的k_4b31cb。上述均未成为新业务/GUI/阶段3验收证据。

GUI准备后续：开阳仅给主驱动补入实际已存在的三个新增节点按钮白名单，并重编译退出0/0.626s；当前驱动源SHA `2c1c3727856f816af66691c40e20f550fb33182f56a91d3d9943ae56f0d723eb`、二进制SHA `d8b57cf1f53c7f31169badb96abc35a67ee2062e8e5a5140aba62fd976e6b53f`。见[增量驱动构建](<../../.local-data/stage3-editor-gui-preparation-k214da2/driver-update-build.json>)；前台输入法辅助未变，没有运行任何驱动或GUI。

### 9.8 B2–B9固定快照复核通过，B1/当前集成另验

开阳已完整读取 k_b526ea 的[复核报告](<../../.local-data/stage3-b2-b9-recheck-kb526ea/report.md>)、[9项组合探针日志](<../../.local-data/stage3-b2-b9-recheck-kb526ea/probes.stdout.log>)、[命令记录](<../../.local-data/stage3-b2-b9-recheck-kb526ea/commands.json>)与[编译业务前缀完整性](<../../.local-data/stage3-b2-b9-recheck-kb526ea/observer-integrity.json>)，并直接检索三份原始日志的test result。接受**指定B2–B9固定快照的单项修复**：126项核心源测试＋9项独立组合/并发/API探针＋1项manifest发布边界探针，三轮执行均退出0，共136 passed/0 failed；编译退出0。10项独立探针不加进工作区测试计数。

证据确认A失败不再删B成功引用媒体；媒体AfterReplace、复用耐久确认失败均不发布文档/不建会话，显式修复重试才成功；U4新UUID与8次发布冲突有限重试；viewport extra真实保存重开保留；长ID恢复碰撞有限返回；resize no-op、按节点/字段/重复计数校验、稳定错误码和strict manifest均闭合。manifest探针送入生产AlreadyExists分支，不冒称两OS进程竞态实测。私有20文件前后不变，两个包装仅追加只读测试观察，业务前缀SHA匹配六份指定实现。

本结论不覆盖后续B1改造：天玑已另报新增managed后端、core131项自检，旧atomic路径工具保留但受管业务不得调用。该时点主会话已通知天玑/摇光保持源码稳定，原安排k_3ac94f统一Cargo、k_43a124独立B1复核、k_4b31cb专项UI复核。后续实际执行与最新结论见§9.9–§9.11，不能将B2–B9固定快照通过扩张成后续B1已通过。

### 9.9 当前core/app主会话统一构建通过，解除本轮源码冻结

k_3ac94f最终返回偏题交接，没有执行四命令，明确排除为统一构建证据。它内部消息被宿主拒绝不撤销主会话已经发出的冻结通知（群#565/#566，摇光#567确认）。主会话接管，实际在2026-11-28 23:02:24–23:02:47（Asia/Shanghai）完成[统一构建](<../../.local-data/stage3-managed-integration-lead-r1-gnr51gx_/report.md>)。fmt0/0.145s、严格Clippy0/2.690s、test0/14.235s、release0/5.843s；原始Cargo日志确认core131＋app83＝**214项通过**，doc-tests0，不计外部探针。143保护文件/31Rust/52原TS/45fixture的八份前后及最终快照一致，集合SHA `655f2fbd20f976017b07c981c5d9fcd00811658512c50203cd0d03f9f5714ff1`。锁673/SHA c2e6c020…不变，D10八文件不变，原Electron保护前后退出0。

release18,223,760字节/SHA `6e35154a2f436e567d5b10119112c88c403115e63b5bba4e14f84ac49f72f52a`，未启动。唯一作业bash-318dbf4c63e94093已显式收集退出0。**现在解除core/app及自有契约冻结，仅允许本节以下定点修复。** 根清单/锁/依赖/D10仍归开阳，成员不Cargo、不操作GUI。本轮为以下剩余缺陷的可构建基线，不是业务/GUI/阶段3验收。

### 9.10 B1独立复核：保留FD正确性质，只修已证实差距

开阳已完整读取k_43a124的[报告](<../../.local-data/stage3-b1-review-k43a124/report.md>)、[六探针原始输出](<../../.local-data/stage3-b1-review-k43a124/probes.stdout.log>)、[命令](<../../.local-data/stage3-b1-review-k43a124/commands.json>)和[观察点完整性](<../../.local-data/stage3-b1-review-k43a124/observer-integrity.json>)。131源测试独立通过；六probe中四项确认差异、两项验证正向性质，不能写成六项产品通过。私有managed仅加五处cfg(test)屏障，删去即恢复原业务字节；22保护文件稳定，唯一作业已收。

正向接收：在目录FD打开、temp填充后交换projects为外部symlink，renameat/linkat均只向原授权目录对象发布，外部sentinel未变；发布后绑定漂移正确报AfterReplace。非普通读取、bounded read、Storage封闭参数及无绝对路径回退保留；旧atomic公开工具不扩大删除。

天玑按以下定点收口，不重做B2–B9、不回退std路径：

- **B1-a**：实际CoreApp首次保存→目标换末级symlink→再保存仍Saved且替换symlink；外部目标未变，是契约缺口而非外部写逃逸。write_atomic在锚定dirfd上以不跟随链接的statat等检查当时已存在目标，symlink/FIFO/目录等禁止类型在发布前明确失败并保原目标/外部sentinel。保留rename发布本身不跟随链接的边界，不宣称一次预检消除了所有同UID末级交换竞争。真实打开后换symlink再保存的API回归必须加入。
- **B1-b**：root及child mkdir前另一执行流建立普通目录时，当前EEXIST直接失败。按§9.7保留原裁决：EEXIST后DIRECTORY|NOFOLLOW安全重开，普通目录可继续，胜出为symlink/非目录则拒绝；新建成功的父目录同步不丢。补root/child确定性屏障回归，不靠sleep或概率循环。
- **B1-c回归**：将已验证的atomic/new发布前目录交换→AfterReplace性质纳入自有永久测试，保外部sentinel字节/mtime/目录项不变；不要把操作前静态替换或FaultStorage的模拟AfterReplace称作同一覆盖。
- **B1-d已知旧根注入**：现reject_legacy_overlap只有定义/测试，尚未接CoreApp创建前。批准在NativeLayout增加显式已知旧根构建入口（私有保存已知根，CoreAppConfig/DTO仍不变）；由NativeLayout::from_environment读取可选的`DRAW_CANVAS_LEGACY_DATA_DIR`这一显式绝对旧根声明，不读locator、不猜用户自定义旧根。NativeLayout::ensure与CoreApp初始化在任何mkdir/manifest写入之前统一验证，重叠报STORAGE_CONFLICT。未提供声明只能声称对已知根防护，不能宣传自动识别未知旧根。无该环境变量的隔离GUI运行继续使用全新私有nativeRoot。覆盖相等/双向嵌套/别名拒绝且无新目录或清单产生，非重叠可初始化；全用合成路径，不访问真实旧根。

read在目录FD已解析后发生绑定交换仍返回原授权对象字节，下一次操作拒绝；本轮接受这种已解析读的对象边界，不追加读后必须拒绝的硬门槛，也不称读到了外部对象。temp名称身份/复用比较与耐久重开等handoff读码点尚无独立反例，保留为后续可靠性审查点，不伪称本轮已复现或无限扩大B1安全承诺。

### 9.11 UI专项实际事件链仍有四项剩余问题

k_4b31cb此次交付了真实UI[复核报告](<../../.local-data/stage3-ui-fix-recheck-kfde80d-4ixi73ei/report.md>)，尽管证据目录仍沿用kfde80d前缀，不能因此与第一次偏题返回混淆。开阳已完整读取报告、[原始事件链输出](<../../.local-data/stage3-ui-fix-recheck-kfde80d-4ixi73ei/probe-v3.stdout.log>)、[执行记录](<../../.local-data/stage3-ui-fix-recheck-kfde80d-4ixi73ei/execution-v3.json>)和[27方法清单](<../../.local-data/stage3-ui-fix-recheck-kfde80d-4ixi73ei/copied-methods.json>)，并核当前view/固定Ely IME源码。9文件稳定；编译0/0.239s、探针0/0.341s；七条观察是错误反例，另两条正向断言通过，不是七项业务通过。无Cargo/GUI/真实IME，通知/队列/文本缓冲是替身，不扩张证据范围。

摇光仅修以下实际剩余项并同步自有契约，不再重复退回B-U1、已注册OS hook、后台初始化、重复New已修部分、闲置单次pan保f64、Option单轴resize或U9/U10入口：

| 编号 | 实测/证据 | 冻结要求 |
| --- | --- | --- |
| R1/P1 | Saved/Unknown到达时把新wheel触碰清掉，屏幕zoom2却提交1；连续pan V1/V2时V1确认又让保存目标回退V1 | 本地视口编辑、提交与响应按递增代次/request绑定。旧Save/GraphApplied不得清较新触碰或覆盖当前意图；viewport_dirty仅表示未提交，不能代表无新在途修改。保原始f64与未触碰字段，补Confirmed、Unknown、两个SetViewport在途三条完整事件链 |
| R2/P1 | clean→core Close已受理→late-draft Changed虽取消窗口关闭，Closed仍text_editor=None丢稿 | 采用明确finalizing-close阶段：受理Close之前同步停止TextInput可变输入及画布/图/导入/保存等可变命令，保证没有草稿/组合；Closed匹配后才清会话/关窗。失败恢复原编辑器/草稿与交互，不能仅取消布尔值假称撤回已排队Close；显式放弃路径也共用终结阶段 |
| R3/P2 | 外文档旧save request999先pending_save.take再比编号，吞当前槽且scheduler仍saving；FIFO自然可达未证，不冒称跨文档误写 | 先只读核身份，完全匹配才take/计数/ticket。落实§9.5原定document/session代次：WorkerCommand及BackendEvent携目标会话身份，受理/执行/响应核对；同documentId重开仍必须拒旧代次。旧事件不能清新槽/计数/新会话。Opened也必须匹配当前opening_request，不只特判放过 |
| R4/接线缺口 | 固定Ely preedit只改edits/marked并notify，不emit Changed；组合取消回原文后旧关闭意图可继续 | 订阅TextInput实体通知/edits计数变化或等价完整信号；新组合活动立即取消尚未终结的旧关闭意图，即使后续取消回原文。过滤blink/无编辑notify，不拦组合键，不只依赖Changed或瞬时composing布尔；补start/update/cancel→旧Save→maybe_close链 |

R2冻结输入只作用已经进入最终core-close阶段；关闭保存等待阶段仍遵守§9.5：用户新草稿/组合取消旧关闭，继续可编辑，不能通过全程锁死输入规避原要求。测试必须走实际Editor方法控制流/adapter，不能只改CloseGate布尔。修复后统一Cargo及新窗口GUI由开阳执行；模型v8/合成凭据/mock任务仍待实现，阶段3不通过。

### 9.12 B1-a–d与UI新flow修复树：239项统一构建通过，业务复核进行中

天玑已报告B1-a–d/core141项自检，摇光已报告R1–R4新增flow/实际接线与app98项自检，均未跑Cargo/GUI、未改锁。主会话在2026-11-29 11:44:21–11:44:34（Asia/Shanghai）实际完成[本轮统一构建](<../../.local-data/stage3-b1-ui-final-integration-lead-r2-usc9vwm9/report.md>)：fmt0/0.206s、严格Clippy0/2.170s、test0/4.342s、release0/5.824s。直接核Cargo原始日志为core141＋app98＝**239项通过**，doc-tests0；不是将成员报告相加。144保护文件/32Rust/52原TS/45fixture八份前后及最终快照一致，集合SHA `4b74f74c9cb490d844fea128f37887f79cadcaa03773f3d4eed6a4b7ea09bf0b`，锁673/c2e6c020…及D10八文件未变，原Electron保护前后退出0。

release18,263,248字节，SHA `1df47a60e7609449ccccee4c70912e7518a89362e8ed3ff15c2babe2190640de`。唯一作业bash-54880dcde7a8410d已显式收集退出0，本轮构建冻结解除；成员只按后续明确修复卡改动，不启动模型/任务下一批。另准备了[只读固定GUI候选产物](<../../.local-data/stage3-editor-gui-run-r2-9k6de75s/preparation.json>)，尚未启动、未初始化nativeRoot、无PID/窗口、未做任何输入/截图。

独立任务k_89b743复核B1-a–d实际初始化/发布边界，k_539f07复核实际Editor→flow→worker/响应链，均只读。主会话读新view发现apply_event仍在flow.accepts前递减in_flight，已交UI审查以实际方法核验；未把该读码点伪称自然FIFO跨会话故障。**239项构建通过不替代这两项业务复核、真实GUI或完整阶段3。**

新app测试canonicalize(temp_dir)用于兼容默认macOS /var别名；上一轮214项真实Cargo在私有TMPDIR已全部通过，不回溯改写为历史Cargo失败。

### 9.13 B1-a–d指定快照正式接收

开阳已完整读取k_89b743的[最终报告](<../../.local-data/stage3-b1-final-recheck-k89b743-ipr1o_aa/report.md>)、[13项独立探针原始输出](<../../.local-data/stage3-b1-final-recheck-k89b743-ipr1o_aa/probes-v2.stdout.log>)、[最终执行参数](<../../.local-data/stage3-b1-final-recheck-k89b743-ipr1o_aa/probe-execution-v2.json>)、[业务完整性](<../../.local-data/stage3-b1-final-recheck-k89b743-ipr1o_aa/observer-integrity-v2.json>)和[最终核验](<../../.local-data/stage3-b1-final-recheck-k89b743-ipr1o_aa/final-verification.json>)，并直接检索原始源测试日志：141 passed/0 failed。另13探针通过；顶层1 ignored是由父探针在12个子进程实际调用的环境辅助入口，不是漏测，12次不再重复计数。

接受§9.10本批四项修复，锚定managed `1b713aab…c45256`、runtime `b92b7113…ccba35`、layout `60f0f644…c94b59c`、api `f2fa0cec…5e9738`。真实编辑后symlink/FIFO/目录目标均在发布前失败、target_replaced=false、外部sentinel字节/mtime/目录项不变；root/child×普通目录/链接/文件的6条双线程Barrier走真实mkdir EEXIST/NOFOLLOW；atomic/new发布前交换目录仍只写原授权对象并报AfterReplace；ensure/CoreApp及from_environment子进程均在创建前拒绝显式已知旧根相同/嵌套/别名，相对声明拒绝，非重叠允许，不读locator。

源内永久回归实际已执行，但其TestHooks是同步物理交换；独立审查另用了双线程Barrier，不把两者覆盖方式混称。业务模块原样，探针仅追加cfg(test)模块；22份业务/清单/锁/D10/core契约采样稳定，技术评审文档并行更新单列。首次私有探针E0026已修正且保留失败记录，三项作业均已收无遗留。该接收不覆盖UI/GUI、后续M1改动、模型/任务、跨平台或完整阶段3；不再重开已裁决的读后绑定/同UID移动inode无限强门槛。

### 9.14 M1最小model v8与合成凭据：批准core独立实施

B1接收后，天玑可先提交模块划分/串行边界再实施M1，与UI剩余审查并行。GUI使用§9.12已固定候选二进制，新源码/新测试另记SHA，不倒填239项构建与GUI候选。只改core源码/测试和core-contracts，不改app/根清单/锁/D10/fixture源；不运行工作区Cargo/GUI、网络、真实Keychain或收费AI。任务执行器暂不并入本小批。

- 复用已冻结api U13–U17/ConfigRevision/Secret类型，CoreAppConfig与公开DTO不扩张；私有配置模块承载v8模型，CoreApp只编排。`settings/model-config.json`与_native.schemaVersion=1分清，不写成顶层schema1。所有I/O走受管ManagedFile/Storage，保留BeforeReplace/AfterReplace和故障注入，不重开绝对路径写入口。
- 按core-contracts §14.4.2实现get/set_model_config及get_provider_status；无文件返回空v8/revision0且读不创建文件，无_native合法v8为revision0；损坏/重复键/非法UTF8/未知版本拒绝且不重置。使用现有受限JSON机制；建议本批配置总字节上限沿文档20MiB、容器深度64，若实际最大合法v8需要不同限额，先交明确常量/边界依据再改，不自行无界读。
- set请求是非敏感可编辑投影，按providerId/modelKey upsert，省略不删；保旧encryptedApiKey及discovered/manual/隐藏条目与既有已知字段。provider≤50/model≤1000/每模态route≤3，ID/name/URL/身份/kind/启用/目录查找严格按冻结契约。不写派生source/available等请求字段；不将D10模板当用户配置，APIMart零内置不抹除其身份。
- 配置与凭据共用同一configRevision/写串行边界，先校验后发布，no-op不写不增；冲突有结构化context.config_revision，上限不回绕。DURABLE保持file+dir fsync；AfterReplace成功侧unknown且以实际内容更新可见revision，不盲重放/回滚，不以Unknown当Confirmed。
- 合成store只用于隔离mock/测试，密钥仅RAM、不落文件、不宣称跨进程安全凭据恢复；真实模式store不可用明确ENCRYPTION_UNAVAILABLE。精确注入点可私有实现或cfg(test)复用现有测试构造器，不为测试扩CoreAppConfig。按SecretStore既有put/get/delete边界，新UUIDgeneration始终新项，命名空间含应用/root/provider，禁止覆盖旧项再删除。
- set凭据：新项→DURABLE引用替换→Synced后清精确旧项；Before只清本次新项，After保新旧并告警。clear先提交去引用，再删精确旧项；清理失败pendingSecretCleanup必须持久保留，不全盘枚举。日志/错误/DTO不含secret、secretRef、旧密文或Authorization，Secret仍不可序列化。
- mockReady仍要求真正mock适配器已注入、目录/模型/路由可用；M1尚未接任务适配器时不能仅凭runMode=mock伪造ready，测试可用明确隔离注入。realReady本阶段恒false，真实能力未实现不得降级mock。凭据操作后由调用方重新get取新修订，hasApiKey不等于可用或RealReady。
- 验收使用现有合成v8配置的只读副本：无_native→读写保留、源字节不改、upsert不删隐藏条目、非法URL/route/key/版本拒绝、no-op/冲突/上限、真实Before/After阶段、凭据替换/clear顺序、清理失败和并发配置/凭据不互相覆盖。给实际自检日志、文件SHA、未验证项；不将mock合成store说成真实OS安全存储。

真实Keychain、本地mock HTTP协议和mock图片任务登记/执行/取消/修复/重启仍在阶段3后续小批，完整任务/凭据契约不缩减。

### 9.15 UI实际Editor复核：接收主要修复，仅返工五项剩余边界

开阳已完整读取k_539f07的[报告](<../../.local-data/stage3-ui-flow-final-recheck-k539f07-di1gahuh/report.md>)、[主探针输出](<../../.local-data/stage3-ui-flow-final-recheck-k539f07-di1gahuh/v3-probe.stdout.log>)、[真实关闭失败链](<../../.local-data/stage3-ui-flow-final-recheck-k539f07-di1gahuh/extra-probe.stdout.log>)、[执行参数](<../../.local-data/stage3-ui-flow-final-recheck-k539f07-di1gahuh/commands.json>)、[完整性](<../../.local-data/stage3-ui-flow-final-recheck-k539f07-di1gahuh/integrity.json>)和[最终核验](<../../.local-data/stage3-ui-flow-final-recheck-k539f07-di1gahuh/final-verification.json>)，并复读当前view相关分支。36个Editor方法、3个回调体原样；backend完整生产前缀未变；91份业务输入稳定，父会话评审追加单列。16项探针含确认剩余错误的观察断言，不计为16项产品通过；私有替身编译E0507已修正并保留，4作业均已收，无项目改动、Cargo或GUI。

**接收指定快照的R1、R2普通关闭主路径、R4逐通知路径，不再重退原P1。** 原样Editor→实际worker→真实隔离CoreApp已确认新wheel最终zoom=2、pan保未触碰f64、V1/V2不回退；Close受理前TextInput同步禁用，匹配失败恢复原缓冲/会话且后续真实图编辑成功；Waiting仍可编辑，新草稿取消旧关闭；逐通知组合活动取消Waiting且blink被过滤。上述不是GUI/真实IME证据。

摇光仅按以下五项收口，自有app/UI契约文件可修改，不改core/根清单/锁/D10，不Cargo/GUI；天玑M1独立继续。保持现有公开core API与UI基线，不增加产品页面或新依赖。

| 项 | 已核反例及裁决 | 必需回归 |
| --- | --- | --- |
| R3-a 计数/目标身份 | view.apply_event在flow.accepts前减in_flight，foreign/旧epoch使3变2；pending/ticket已保住。采用在途request登记或等价明确归属，先核request+目标document+session，再清算该请求；不能只挪减一而遗留旧请求。WorkerCommand显式绑定目标文档与epoch，响应区分原请求目标身份和成功后的新会话身份，STALE_SESSION拒绝不得伪装为当前请求目标 | foreign、旧epoch、同ID重开旧epoch、错误Opened、重复事件均不动新会话计数/槽/ticket；真正所属请求只释放一次，旧代次清算不污染新代次 |
| R3-b 关闭失败身份 | 同doc/epoch、request999的Failed(关闭)可abort正在Finalizing的Close11，真正Closed11反被拒。只有当前finalizing request的失败才能解冻，Failed与Closed共用明确request/会话约束 | 错request失败保持Finalizing和输入禁用，随后真正Closed正常完成；匹配失败才恢复同稿同会话 |
| R2-a 显式放弃草稿 | 两次确认后begin_core_close(true)仍被draft_dirty无条件挡住；仅草稿dirty时按钮也禁用。裁决：显式二次确认可丢普通未提交草稿，按钮计入草稿脏态；普通关闭仍必须提交，IME组合中继续拒绝。确认后只冻结，缓冲到匹配Closed才清，失败恢复 | core clean仅草稿dirty时入口可达、两次确认才排Close(discard=true)，第一次不排；真正Closed才丢稿；提交/关闭失败恢复原稿；composing仍保留 |
| R2-b 旧手势/面板冻结 | Finalizing前已有pan仍被mouse_move改显示，finish才回滚；未发生持久化丢失。进入终结阶段同步取消已有gesture，mousemove阻止可变更新；导入图片也在开面板前核冻结，回调仍核目标/代次 | pan/move/resize/connect既有gesture进入Finalizing后不再改变显示/提交；finish不续改，失败恢复可重新操作；冻结时不新开导入面板 |
| R4-c 合并通知 | start/update/cancel回原文仅一次notify，edits增加→TextActivity给Edited，但当前dirty/composing已false，Waiting不取消，旧Save仍排Close。固定GPUI按entity去重notify，不能假设逐次交付。确认是真实编辑信号后直接取消Waiting，不因回到clean忽略；blink仍由TextActivity过滤 | 真实observer控制流接受合并后(edits=3,marked=false)时取消旧Waiting；旧Saved/Unknown不续关；blink不取消，Finalizing不被该信号私自解冻 |

R3两项是明确防御契约的原方法反例，**未证明当前单worker/FIFO自然产生这些跨会话或错request事件，未观察跨文档误写**；R4合并为源码+受控通知证据，不宣称真实IME必现。R2两项为可达功能/冻结边界差距，未观测持久化丢失。不要再次把这些问题写成原两个P1仍未修，也不要以239测试构建通过覆盖本轮事实。§9.12固定GUI候选暂缓启动，待此批修复后另构建并记录新产物，不用旧binary冒充修后验证。

### 9.16 M1＋UI五项当前稳定树：259项构建通过，独立业务审查中

摇光已报五项修复/app104项独立自检，新增request身份登记/route_event、匹配关闭失败、显式放弃草稿、终结阶段取消drag/入口冻结、合并编辑通知取消Waiting；没有启用gpui/test-support。天玑已报M1/core155项独立自检，新私有model_config/synthetic_store与U13–U17编排，公开DTO/CoreAppConfig/SecretStore trait不变。成员自检不自动视为业务接收。

主会话原拟以已验B1 core＋新app隔离构建，但M1同时完成，改为直接统一本次稳定工作区；拟议隔离构建未创建/运行。实际[四命令与快照记录](<../../.local-data/stage3-m1-ui-integration-lead-r3-r7v792ls/report.md>)确认fmt0/0.183s、严格Clippy0/2.481s、test0/6.014s、release0/6.361s。主会话实读原始日志：core155＋app104＝**259项通过**，doc-tests0；不是相加成员报告、不计独立探针。146保护文件/34Rust/52原TS/45fixture逐命令八份及最终快照一致，集合SHA `d6da5ff51aecef645a782aa79d12695b1fea7e20df916cfc18ffdc31a00aed43`；锁673/c2e6c020…、D10八文件、原Electron源码未变，原保护命令前后退出0。

release18,290,784字节，SHA `90e3fa9d8afa107003ccdf1162731283cc761b637ca1165a8e002699cbbf8c41`。已准备[本轮固定GUI候选](<../../.local-data/stage3-editor-gui-run-r3-q6paenqx/preparation.json>)，尚未启动或初始化其nativeRoot，无PID/窗口/输入/截图。旧239候选不作为修后GUI证据。唯一构建作业bash-abcbd8201a25449f已显式收集退出0，本轮构建冻结解除，成员仅按后续明确修复卡动源码，不自行启下一批。

k_32b2fd独立复核五项实际Editor/回调链（core使用其已固定B1快照），k_2d6639独立审查M1真实API/提交/凭据清理边界。两项业务尚未接收，259项构建通过不替代真实GUI或完整阶段3。

M1边界补正：读盘→CAS→rename的进程内Mutex不提供跨进程原子CAS，write_new只保护首次创建；本批只承诺同一CoreApp配置/凭据串行，不宣称两个独立进程并发写安全。线程约束位于持有处Arc<dyn SecretStore+Send+Sync>，不为此扩公开trait。RAM合成store不宣称重启凭据可用；mockReady生产false直至实际mock适配器注入，真实Keychain/任务引擎/本地mock协议仍待后续。

### 9.17 UI五项固定快照正式接收，开始真实编辑器GUI采证

开阳已完整读取k_32b2fd的[复核报告](<../../.local-data/stage3-ui-five-final-recheck-k32b2fd-z5j43jjd/report.md>)、[17项探针原始日志](<../../.local-data/stage3-ui-five-final-recheck-k32b2fd-z5j43jjd/v1-probe.stdout.log>)、[命令](<../../.local-data/stage3-ui-five-final-recheck-k32b2fd-z5j43jjd/v1-commands.json>)、[完整性](<../../.local-data/stage3-ui-five-final-recheck-k32b2fd-z5j43jjd/integrity.json>)与[最终核验](<../../.local-data/stage3-ui-five-final-recheck-k32b2fd-z5j43jjd/final-verification.json>)。**接受§9.15五项固定快照修复**：17 passed/0 failed/0 ignored，101项其他测试未执行，不加入新的Cargo计数。编译0/0.456s、执行0/0.400s，均同步结束无作业。

锚定flow `22e97023…aeae8`、view `36787c27…3be82f`、backend `e18815cd…019cf3`、model `cd209ec5…e0f65`；19份保护文件与源集合前后不变。37个Editor方法、4个回调和草稿放弃按钮条件原样，backend生产前缀不变。未知/外文档/旧epoch/重复事件保护计数与ticket，只有匹配Close失败能解冻，显式二次放弃保留缓冲至Closed，终结阶段取消既有四类gesture并冻结导入，合并edits回原文仍取消Waiting。真实Editor→实际适配器→已接受B1 core的zoom2/同ID重开旧epoch拒绝/真实关闭失败恢复也通过。

本专项编译明确使用前一轮固定B1 core及rlib，没有混入现场M1，不扩张为M1通过；GPUI Context/TextInput/面板为明示替身，不是GUI/实机IME证据。当前工作区M1＋新app另有§9.16的259项真实统一构建，两个证据边界分别保留。

已启动唯一真实GUI执行任务k_04c0a0，使用§9.16 SHA `90e3fa9d…bf8c41`的只读固定候选与全新私有nativeRoot；负责实际新建/三类添加/文本和真实IME/连断/图片/视口自动保存/保存重开/草稿二次放弃/原生红钮。启动前核SHA，进程起来后登记新的PID、CGWindowID、AX/frame与准确标题；旧spike不动。工具来自已核准备目录，文件面板只选只读copies且必须精确AXURL；不以直接core调用或改磁盘视口替代GUI。此处记录的是任务已开始，**尚未收到PID/窗口或任何GUI通过结果**；M1审查、模型UI/任务及完整阶段3仍未接收。

### 9.18 M1独立审查：保留正向性质，四项返工与两项分类裁决

开阳已完整读取k_2d6639的[报告](<../../.local-data/stage3-m1-business-review-k2d6639-rniapnae/report.md>)、[20项探针原始输出](<../../.local-data/stage3-m1-business-review-k2d6639-rniapnae/probes-v1.stdout.log>)、[业务完整性](<../../.local-data/stage3-m1-business-review-k2d6639-rniapnae/observer-integrity.json>)、[最终核验](<../../.local-data/stage3-m1-business-review-k2d6639-rniapnae/final-verification.json>)，并直接检索源日志确认155源测试独立通过；复读现场clear/cleanup/Bookkeeping/readiness/route校验分支。20探针含7项确认差异的观察，不能记作20项产品通过。五份指定SHA准确匹配；73份业务输入/私有快照不变，评审文档并行追加单列；两个作业已收。故障After为真实发布后DI返回AfterReplace，不是物理fsync/断电测试；全为合成数据，无真实凭据产物输出。

保留已证正向性质：严格有界读、v8/无_native往返/upsert保留、revision/no-op、首次Before/After与新UUID代次替换、正常删除失败持久pending、同一CoreApp/clone写门并发、real store不可用fail-closed、生产mockReady未注入则false。**M1整批不接收。** 天玑只按以下收口，既有DTO/CoreAppConfig/SecretStore trait、依赖/D10/文件归属不变，不Cargo/GUI：

| 项 | 独立证据 | 裁决与必需回归 |
| --- | --- | --- |
| M1-1/P1 | clear发布去引用后Unknown→以新revision重试，active=None分支直接删旧项，一次confirm都未调；删除失败且无写/无确认时Bookkeeping::Unchanged还返回Synced | 任意pending-only重试/对账在精确删除之前，必须确认当前去引用配置file+dir耐久或重写同一记录得到Synced。确认失败/仍Unknown则保旧项、pending与Unknown，不能凭内容无变化推Synced。仅在本轮已有明确耐久确认后才允许Unchanged继承Synced。测Unknown clear→确认失败＋记账Before、Unknown clear→删除失败且无进展、恢复确认后再精确清理；no-op不涨revision、旧revision仍冲突，不盲重放 |
| M1-2/P2 | disabled provider＋enabled model＋route被setter接受；显式注入mock构造器得到mockReady=true，生产尚false/无任务联网 | 合并后的route校验必须检查存在且启用的provider、启用/可用/kind匹配的model；readiness也按同一候选政策，不仅看model.enabled/catalog。测试disabled provider route在写前拒绝且旧字节不变，已读旧v8含此引用时保留数据但不ready，不伪称已向禁用服务商发请求 |
| M1-3/P2 | LoadedModelConfig derive Debug打印Value中的旧密文/ref；SyntheticSecretStore Debug打印ref键，值已脱敏；只在RAM断言，未发现产品日志实泄 | 移除新内部Debug derive或手写只含安全状态/计数的Debug；禁止正文/ref/旧密文/Authorization。测试只做布尔断言、不打印格式化串；公开DTO正向脱敏继续保留，不扩大真实Keychain范围 |
| M1-4/P2 | 新CoreApp重启RAM后同一磁盘ref在U13/U17成decrypt_failed，既有resolver却把NotFound映射PROVIDER_NOT_CONFIGURED | 逐项匹配：NotFound/InvalidRef→Missing/需要重新配置；Unavailable→Unavailable/ENCRYPTION_UNAVAILABLE；真正DecryptFailed或空secret→DecryptFailed/KEY_DECRYPT_FAILED。hasApiKey仍只表示ref存在，可true但Missing，保磁盘ref不自动清掉；不宣称RAM跨进程恢复。测试真实新CoreApp及两个查询分类一致 |

两项审查观察统一裁决，避免UI自行解释：

- **旧available=false**：本阶段采用保守有效可用性=`D10目录确认kind/identity`且`磁盘available不为false`；provider/model启用状态仍各自校验。读取不删除/重置已有false条目，不伪造可用；U14派生字段仍不可写，阶段4真实目录发现/重新验证再设计刷新该事实。setter不得将route指向有效available=false；旧文件可保留该引用但readiness=false。与确定的provider.enabled漏检分开举证。
- **20MiB+1错误分类**：容量属于配置内容约束，报INVALID_FILE且原字节不改；真实权限/设备等I/O失败仍IO_ERROR。不扩大上限、不加新detail、不用字符串解析错误；可按受限读的结构化错误或准确ErrorKind区分。
- 已确认主提交Synced且旧项已删后，仅cleanup记账Before失败，保守Unknown/pending可以保留；诊断须区分“主提交已确认、维护记账未完成”，不能谎称旧项未删或主提交未发生。此情形不等同M1-1未经确认便删旧项。

GUI k_04c0a0只测固定SHA90e3…二进制的画布/保存，不调用尚未接UI的配置/凭据用例；源码返工另记新SHA，不能把GUI证据说成修后M1通过。

### 9.19 M2最小模型配置接线：冻结新增只读目录投影

摇光只读方案确认真实缺口：U13.catalog只有状态/来源，无法从空配置选择适配器和内置模板。比较两种可行方案：A扩U13携完整目录，少一个用例但每次配置刷新耦合静态目录并改既有DTO；B独立只读get_model_catalog，既有U13/U14保持稳定、静态目录按需读取。**批准B**，不要求用户盲填adapterId，不手抄模型表，不把D10模板当用户配置。

天玑先修§9.18，再新增此只读入口/共享DTO，并更新自有core-contracts供摇光消费；这是明确授权的加法API，不声称与旧公开声明逐字节相同。根清单/锁/D10产物不改，不网络、不自动创建用户配置。冻结如下camelCase形状：

```text
GetModelCatalogRequest = {}                         # deny_unknown_fields
ModelCatalogSnapshot = {
  catalog: CatalogStatus,                          # 复用U13状态/版本/来源，不改该类型
  adapters: CatalogAdapterView[],
  models: CatalogModelTemplateView[]
}
CatalogAdapterView = { adapterId: String, fixedBaseUrl: String | null }
CatalogModelTemplateView = {
  adapterId: String, remoteModelId: String, kind: ModelKind,
  displayName: String, description: String, badge: String | null,
  imageSizing: CatalogImageSizingView | null
}
CatalogImageSizingView = {
  options: [{ value: String, label: String }],
  defaultSize: String, supportedSizes: String[]
}
CoreApp::get_model_catalog(GetModelCatalogRequest) -> DesktopResult<ModelCatalogSnapshot>
```

- adapters按已校验D10.adapterIds提供，保留APIMart即使0模板，不把0内置模型当协议能力结论。models仅从已校验D10生成产物投影，原序/原值；通过模板provider→adapter映射，不暴露模板providerId/key作为实际配置身份。新增实际modelKey仍=实际providerId+":"+remoteModelId。imageSizing只在image模板有，UI建议不是支持证明，supportedSizes才是支持集合，不提供静默uiNormalization改尺寸入口。
- fixedBaseUrl不是另造服务商默认地址表：仅从现有core地址校验策略暴露强制地址（本批openai固定官方地址），复用同一常量/函数；其余null，由用户显式输入合法地址。不让UI重复该权威策略、不猜默认网关。
- catalog无效时复用静态脱敏CatalogStatus.error，数组均为空，不解析/回退第二模型表；编辑/画布保留。只读查询无密钥/引用/用户文件/网络副作用。测试51模板/5adapter与D10对应、APIMart空模板仍在、image选项/支持尺寸与来源摘要一致、失效目录不泄/不回退、空配置查询不创建model-config文件。

摇光在core实际DTO发布前仅准备接线，不扩DTO、不改产品代码或采证窗口。发布后最小入口沿原版ModelSettingsPage的新增/编辑/启停与四类route语义，不做新视觉方案：

- U13与只读目录加载后，协议/模板选择有真实数据；provider ID/名称/地址/启用可编辑，按实际provider拼modelKey。U14只提交非敏感可编辑投影，去掉source/available/hasApiKey等派生字段，省略不删；整个保存是一个逻辑变更。
- 当前无删除用例，只显示停用，不能说已删除。禁用provider/model时应在同一次请求移除其不可用route候选，或明确要求先清路由；不能期待core默默放行非法route。
- 成功采用服务端revision与状态；因U14返回不含完整catalog/runMode/readiness，写后重新U13取得权威状态，不以旧mockReady/凭据状态拼装。冲突重新get、保草稿/提示重选，不自动重放；Unknown显示告警、按新实际revision刷新，不乐观+1或当Synced。
- catalog无效按core冻结政策禁配置写，不清既有项。M1生产mockReady/realReady仍false，待mock适配器真正接入才启生成，不捏造任务能力。
- **本批不展示真实Key保存/清除输入入口**：合成store仅core隔离测试，不能把用户真实Key存入RAM后显示为已安全持久保存。凭据状态可只读；真实凭据UI与首个真实provider前的OS Keychain实现/实测一并接入。测试连接/模型发现均阶段4，不画成已可用。

M2不是七页全量设置页完成；原版删除/网络发现/真实凭据仍保留阶段4对齐范围。无需用户为常规接口加法另作选型，保持既有桌面Rust/Ely架构和React数据隔离。

### 9.20 M1返工与M2实际类型发布：固定快照进入独立复核

天玑已报§9.18修复和§9.19目录加法API，core166项独立自检。开阳实读clear/confirm/cleanup、readiness、状态分类、Debug、目录DTO/投影及core契约§14.4.3；主会话直接核对五份完整SHA均与交付相同：api `22aa05e5fdb0a5abfdbc8acde79058e5101970b9976b943049c4d310f578e852`、model_config `2e6417b12010fd1e84807e868cb83e9b94d4bf7050e6e5bbc78661667b6abf34`、synthetic_store `374b380bffe4fce703eb1d070bb37bb52fc9a78cde916c3b6a4694fc1469668d`、model_catalog `f6ca687e30b13f254165bef247fb2dc05f4563efd45418dc5e95bdd3ffb6fcc6`、core-contracts `ada27f34d7db2986703f09299b2ee6de6d103f98bf96dbf4e02f9aa7e202fcdd`。lib仍`1086ea9a…`，锁仍`c2e6c020…`，原TS保护命令退出0。**这里只确认交付身份，不提前接收M1业务**。

新增DTO与§9.19一致，adapters/模型从校验D10投影，fixedBaseUrl复用core策略；已第一时间向天玑、摇光同步实际接口并放行M2接线。k_e75a78独立复核真实API/发布/确认/清理顺序、四项修复与两项分类，以及5adapter/51模板完整字段/只读副作用。core及core-contracts保持此SHA冻结，直到该复核收口；不在等待时自行接任务引擎或改公开API。

摇光随后已交M2/app119项自检，8份交付SHA由主会话核对一致。主会话把app/core源码、目录产物、合成fixture、清单/锁/契约共90文件按源前/复制/源后SHA固定到[独立审查快照](<../../.local-data/stage3-m2-ui-review-snapshot-lead-2t5983we/snapshot.json>)，[主会话核验](<../../.local-data/stage3-m2-ui-review-snapshot-lead-2t5983we/lead-verification.json>)确认身份；k_0f626b仅在此副本复核实际View/worker/CoreApp/面板回调与冲突/Unknown/迟到/草稿边界，允许现场app另按§9.21定点修。模型面板源码的候选政策区分既有known.available与新模板确认；不把成员报告中的“或”误读成已有available=false被目录覆盖，实际边界以独立探针为准。**119自检不是统一Cargo、真实GUI或M2正式接收；259仍是上一轮构建基线**。

### 9.21 固定90e3…新编辑器真实GUI：接收已证子集，新增缺口不掩盖

开阳已实读k_04c0a0的[完整报告](<../../.local-data/stage3-editor-gui-run-r3-q6paenqx/report.md>)、[逐项结果](<../../.local-data/stage3-editor-gui-run-r3-q6paenqx/cases.json>)、[启动](<../../.local-data/stage3-editor-gui-run-r3-q6paenqx/launch.json>)、[窗口登记](<../../.local-data/stage3-editor-gui-run-r3-q6paenqx/registration.json>)、[语义/时序分析](<../../.local-data/stage3-editor-gui-run-r3-q6paenqx/analysis.json>)、[截图清单](<../../.local-data/stage3-editor-gui-run-r3-q6paenqx/screenshots.json>)、[清理](<../../.local-data/stage3-editor-gui-run-r3-q6paenqx/cleanup.json>)，并用read_image检查双选/拖后/组合采样/保存失败原图。主会话另直接重算31份原PNG、固定binary和5份copies当前SHA/mtime/模式，均与记录一致，结果写在§9.20主会话核验内；read_image返回的规范化显示副本摘要不是原PNG摘要，不混用。

实际新PID18059/CGWindow4656，标题DrawCanvas — 画布，外框(80,80,1200,852)，子进程仅用新nativeRoot、移除旧根环境变量且不传--spike。共141条守卫命令/31张图。**接收G01/G02、G03三类新增及单移/合法连线子集、G05 South/NW尺寸子集、G06合法/重复/自连/禁止类型子集、G07独立断边保节点、G10停止后自动保存、G11真实存储失败/恢复子集、G12工具栏关闭重开、G14红钮存储失败保窗及恢复后关窗。** 不把上述子集扩大成整项或完整GUI闭环通过。

- G02新建后0.2246秒采样尚无文档，随后自动保存revision0，不说立刻写盘；G07/G12重开仍3节点0边、文件SHA一致。
- G11/G14只在新根对GUI已保存文件做可逆物理阻挡；IO_ERROR与未保存可见、失败保窗、恢复后可保存/重开。两轮故障全部恢复；无直接core调用或JSON正文改写造GUI成功。
- 原生窗口真实移除后进程仍驻留，随后仅清理本任务PID，exit=-15，不冒称正常自行退出0；两个managed jobs均显式收集。原输入源通过前台菜单唯一打勾项显式重选，全部原生面板清理，旧spike未动。

**本轮新增修复/诊断卡，保留§9.17已接收五项，不重退旧P1：**

| 项 | 已核事实与技术边界 | 定点动作/验收 |
| --- | --- | --- |
| G05群移/P2 | 双节点选中图和落盘明确：指针(+30,+20)只把prompt(120,102)移至(150,122)，note仍(100,372)。CanvasIntent/DragSession/GraphOperation目前全为单节点，属于跨层缺口，不能只归咎某个selection helper | 采用§9.22一个原子move_nodes操作；不循环单节点RPC伪装原子群移。UI保按下时选中集合和各自位置、统一世界delta、一次提交、失败全体保旧位；多选预览也必须一致。core新增类型发布前只准备，不越权手写共享DTO |
| G10持续缩放/P1 | 36次滚轮持续10.140秒，36份磁盘样本zoom始终1；停止后才为0.763380229473114。ViewportFlow只有last changed_at的300ms静默门，on_tick又在viewport dirty时挡save，因此会饿死最大等待 | 在现有局部视口合并/保存调度上贯通“首个未确认编辑”的年龄，持续滚轮也须在约定5000ms最大等待启动有效检查点；不得每次wheel重置首编辑时间，或flush后再等另一轮5000ms。保同一epoch/request/save ticket边界、不让旧响应清新意图；实际Editor→worker→core时序回归，之后新GUI补证 |
| G13入口布局/P2 | 默认1200pt宽外框，放弃按钮右界1291、窗右界1280，真实截图裁切且守卫拒点；未证明可见部分真人完全不能点击 | 沿现有视觉做可用性修复，工具栏在默认宽及min-width内可达，完整二次确认标签也不得越窗；不要求放宽驱动守卫。M2新增入口一起纳入约束；不得以缩小窗口最小范围掩盖 |
| G08输入/待定位 | 前台源菜单正确、字段enabled/focused=true，原始pojun/space和Unicode诊断均未改14字符，深色底正文为黑。未做物理键盘，不能认定特定IME或vendor必坏 | k_b4f982只读对比已成功prototype、新Editor、宿主/FocusScope/Input包装与驱动分发；无根因不盲改vendor。不以Unicode代替真实IME通过。文字前景跟随既有主题，真实组合/提交及仅草稿二次放弃补GUI |
| G04/G09面板/采证阻塞 | 精确路径回读后缺选中文件AXURL，因此Open未按。未取得12类/媒体/extra导入GUI证据，不能认定产品导入坏 | k_b4f982只读诊断精确面板AX遍历；后续驱动适配保PID/window/前台/精确文件身份，禁止盲Open/Return、读取真实默认目录或降级按文件名猜测 |

摇光可在§9.20固定M2副本之后定点修G10与布局，不改core/清单/锁/D10、不Cargo/GUI；群移等待core加法类型，输入根因由独立诊断先定位。成环GUI、East纯宽度resize、保存中编辑交错、GUI Unknown、完整包/图片导入、真实文本/仅草稿放弃、模型UI/mock仍未验。阶段3不放行。

### 9.22 群移跨层接口裁决（先冻结，M1复核后另启core实施）

比较A：UI/worker循环现有move_node；改动少，但中途失败/保存交错会部分移动、多个revision，与一次手势的一致性不符。B：在已有apply_graph_operation上加一个原子move_nodes；改动有限且复用文档锁/候选副本/校验/单次revision，失败可以整体拒绝。**选择B**，不引入泛型事务或新的依赖/存储格式，不改旧move_node行为。当前core仍按§9.20冻结，本节是下一张实施卡的接口冻结，不是已经落地或授权绕开冻结修改。

```text
NodeMove = { nodeId: String, x: f64, y: f64 }        # camelCase, deny_unknown_fields
GraphOperation::MoveNodes { moves: Vec<NodeMove> } # JSON kind="move_nodes"
```

- 沿用ApplyGraphOperationRequest及其expectedRevision、返回结构、错误码与context；不新增单独RPC、不改文档version1。moves数量1..=500，重复nodeId/缺失节点/非有限坐标/未知字段均INVALID_INPUT；任何一项失败时文档、updatedAt、revision、dirty完全不变。全量候选通过现有文档/媒体/目录校验后一次发布到会话。
- 全部目标坐标与原值相同→no-op，不涨revision、不改updatedAt、affectedNodeIds空；否则只返回实际移动节点ID，按moves请求顺序，无重复；一次操作revision只加1，修订上限保持checked_next失败全拒。
- UI按下时固定选中集合及每个节点原位置，统一世界delta，只改x/y；未选节点、尺寸/optional/extra/连线不动。取消手势或进入Finalizing整组取消；预览、最终提交与失败恢复同一集合，避免逐节点部分接受。冲突刷新后保明确失败，不自动用旧手势重放。
- core验收：两节点一修订、混合no-op/变化、全no-op、重复/缺失/NaN/Infinity/超数量任一失败全无副作用、旧revision冲突、修订耗尽、保存重开。app验收：Shift双选→真实Editor鼠标回调→worker→隔离CoreApp，两个节点相同delta/仅一次提交，并复验zoom!=1、取消/关闭冻结/失败恢复。
- 在core新类型和契约实际发布后，第一时间通知摇光；在此之前不得先写依赖未发布类型的产品代码。回滚为停用新增群移入口并保留单节点操作，不回退成半成功群移。

### 9.23 M1修后独立复核：接收四项修复与目录，仅剩读取readiness-kind返工

开阳已实读k_e75a78的[报告](<../../.local-data/stage3-m1-catalog-final-recheck-ke75a78-7hsddbfx/report.md>)、[29探针stdout](<../../.local-data/stage3-m1-catalog-final-recheck-ke75a78-7hsddbfx/probes-v1.stdout.log>)、[失败stderr](<../../.local-data/stage3-m1-catalog-final-recheck-ke75a78-7hsddbfx/probes-v1.stderr.log>)、[业务完整性](<../../.local-data/stage3-m1-catalog-final-recheck-ke75a78-7hsddbfx/observer-integrity.json>)和[最终核验](<../../.local-data/stage3-m1-catalog-final-recheck-ke75a78-7hsddbfx/final-verification.json>)，检索原源测试日志确认166 passed/0 failed；并复读实际失败探针与现场routes_have_ready_candidate。新增29探针为**28通过/1失败/0忽略，执行退出101**，失败保持正确产品期望，不能记作29全过或166+29全通过。

**正式接收§9.18原M1-1至M1-4四项指定反例修复、available=false/20MiB两项分类裁决和§9.19只读目录投影**，锚定§9.20六份固定SHA。pending-only retry确认file+dir成功才精确清理，失败保旧项/pending/Unknown；本轮确认成功但delete失败可Synced+cleanupPending，不伪称清理完成；主提交已确认仅记账Before失败仍保守Unknown且诊断不倒置。disabled provider/model、available=false、Debug脱敏、重启RAM Missing/两查询分类、实际PermissionDenied和超限分类均通过。目录5adapter/51模板全字段/原序原值与D10一致，查询Storage/SecretStore零调用，目录失效脱敏空数组。保留正常upsert/revision/Before/After/同CoreApp并发正向性质。

六份期望SHA均匹配；旧22份声明及serde/derive、SecretStore未变；core/根配置/锁/D10/fixture与私有业务快照稳定，app并行修改单列。源编译0/2.348s、源执行0/1.564s、探针编译0/2.102s、探针执行101/1.052s。After故障仍是实际FileStorage发布后DI返回After，不是物理fsync失败或断电。两个managed jobs已显式收集，无遗留。

**M1整批暂不放行，仅返工M1-5/P2：** 旧v8将一个image模型键放入audio route，U13保留文件但mockReady错误为true。真实setter已拒这种请求；读取旧文件允许保留引用，却用四类routes无kind平铺集合核readiness，漏了route modality与model.kind一致。反例用显式注入mock构造器；生产尚未注入适配器时仍false，没有任务/网络调用，不夸大为已经向错误模态发请求。

天玑解冻范围仅此：按(image, Image)/(video, Video)/(chat, Chat)/(audio, Audio)逐类匹配候选，同时保持model enabled/available、provider存在且enabled；只要存在一条有效同kind候选才满足该聚合readiness。旧文件/route保留、不自动清空重写、不扩DTO、不加依赖、不改U13/U14结构，不以UI重算补core漏洞。保原生产mockReady注入门和realReady=false。补永久回归：旧v8错误kind读取为false且字节不变、同kind正向为true、四类kind×四类route配对、混合有效/无效候选仅按有效项决定，并保disabled/available=false的已验行为。重新给源测试/严格自检日志与新SHA；不Cargo/GUI，不接任务引擎。§9.22群移仍等待此小修复固定并复核后另启，不把已接收四项重新返工。

### 9.24 新Editor输入诊断接收：确定样式/焦点缺口，吞字仍待因果复验

开阳已实读k_b4f982的[只读报告](<../../.local-data/stage3-editor-input-panel-diagnosis-kb4f982-af53ah_4/report.md>)、[18份来源清单](<../../.local-data/stage3-editor-input-panel-diagnosis-kb4f982-af53ah_4/source-manifest.json>)及[最终核验](<../../.local-data/stage3-editor-input-panel-diagnosis-kb4f982-af53ah_4/final-verification.json>)。实际归因使用与259构建一致的旧Editor SHA36787c27…，不是现场M2；vendor来自固定927fe68及gpui-pre0.3.14缓存。诊断未运行GUI/测试/编译/进程操作，无managed jobs。

- **黑字样式原因接收**：旧Editor直接渲染TextInput，其字段祖先无主题fg，兄弟标题的fg不会继承；Ely TextElement取window.text_style().color，GPUI默认black。已通过prototype用Input::new外框设置theme fg，解释原图深色底黑正文。摇光可只在app用现有Ely Input外框恢复这一既有路径，不需vendor修改。
- **根FocusScope缺失是宿主完整性差距，不是已证吞字根因**：prototype有root FocusScope，Editor只有普通div；漏掉焦点遍历/回退，可按既有模式补齐。但TextInput自身已有ElyInput context/track_focus/action/handle_input，初始化也一致。不能声称“忘接原生handler”或“缺Scope必然吞所有字”。
- 摇光可在§9.25固定副本之后分别补Input外框和root Scope，保原TextInput实体、订阅/observer、edits/marked、commit request、草稿关闭/终结冻结边界；M2表单也使用既有外框及主题。不用额外读写真实内容的诊断日志，不加新依赖、不改vendor、不Cargo/GUI。变更分别记录，修后成功不能反推任一项是先前吞字唯一原因。
- 下一轮真实输入复验先用同一严格驱动、新登记Editor/--spike窗口做ABC ASCII/选区/删除对照，原历史spike不动；再测前台系统菜单真实IME组合下划线→上屏→应用/保存重开。必要时仅私有诊断构建用公开keystroke observer记合成窗口的计数/context/焦点/edits/组合布尔/长度，不记正文、不消费事件；Input外框与root Scope做单变量对照。GPUI模拟keystroke只作诊断，不算真实IME通过。当前此复验尚未执行。

**文件面板方案裁决：选A，保完整选择身份守卫。** 已读工具确有三处差距：未沿AXSelectedRows/Cells/Children返回的对象引用取身份；probe的URL(string:)过滤可能漏绝对POSIX路径；AXConfirm之后未独立证明Go sheet退出/隐藏与导航完成。这不等于产品导入失败，也不能称系统永久无AXURL。

k_7f2cf5获准仅在新的私有工具目录复制并适配原驱动，编译和纯合成自测，不启动GUI、不做实时AX查询、不修改原准备工具/旧证据。补有限选中引用遍历/CFEqual去重/祖先归属、CFURL/file URL/POSIX完整路径分型和精确copies普通文件身份、导航后置状态及当前合成目录独立身份。在证明合成目录之前不遍历/读出默认真实文件值；任何关键身份缺失继续停止，不盲Open/Return、不按basename或Go输入框回读猜选中。原PID/窗口/title/frame/前台/焦点/唯一可见Open/copies无链接守卫全保。方案B“单文件目录＋当前目录身份”的等价证明本轮未启用；后续若A实证不可用，再凭证据裁决，不自行降级。仅准备不记作导入GUI通过，当前没有新GUI执行者。

### 9.25 readiness-kind与G10/G13新交付：主会话固定副本复核中

天玑报core168自检及逐模态匹配/16配对/混合候选；摇光报app126自检及视口最大等待检查点/工具栏换行。主会话核全部新SHA与报告相同：api `318452fe1f7bf06e731d8bb5de067869b278ecb7a8cfbc31b377eae470a6903a`、flow `ee9ccdd81fa5cfc5d7bb805e2112b8fbfac41b28cb4b32f99ba93895b3a8a0a8`、view `cfad23350cf18e4eae4f4764abf22be4ae386ebb896a7075272d18b13e94d32f`、backend `f04e50fcc663e95a82f789cf5a51133c9cb5de53a2d231169e7e258ea7ea9f13`、scheduler `8a9193c98f9f7946eb22733380eacea9fc407010964df3e585b1f35459519c84`、UIv16 `5ed7fec65acf04295430274b06c1178dac11022f4ad8a62c48e15a82ed8121ac`；其他已冻结core模块/core契约未变。

90份源码/数据/合成fixture/清单/锁/契约已按源前/复制/源后SHA固定到[本轮审查快照](<../../.local-data/stage3-readiness-checkpoint-snapshot-lead-fl1yw6np/snapshot.json>)，k_e649fd仅用此副本独立复核M1-5及G10真实Editor/worker/CoreApp与新意图/保存故障交错。M1须原29探针全部正确通过；G10不能仅凭纯helper预设成功。工具栏仍须新二进制真实默认/最小窗GUI才能接可达性，不把flex_wrap静态源码当实测。现场app可继续§9.24两项输入宿主修复，core仍保持新SHA等复核，不先接群移。M2另有k_0f626b用旧固定90文件审查，不能将这些不同快照/自检计数相加冒充新统一构建或GUI通过；阶段3仍未过。

### 9.26 严格AX驱动子任务产物：离线准备记录，待实机验证

开阳已读k_b4f982的[只读诊断](<../../.local-data/stage3-editor-input-panel-diagnosis-kb4f982-af53ah_4/report.md>)、18份[来源清单](<../../.local-data/stage3-editor-input-panel-diagnosis-kb4f982-af53ah_4/source-manifest.json>)及[最终核验](<../../.local-data/stage3-editor-input-panel-diagnosis-kb4f982-af53ah_4/final-verification.json>)，直接核Input外框主题色、TextElement继承色、GPUI默认black及FocusScope行为，复读当前宿主与原Swift面板/输入路径。归因使用真正已运行Editor SHA36787c27…与同binary prototype，不用后来M2源码倒填旧GUI。

- **黑字已定位到app宿主**：旧prototype用Input外框，明确theme fg；新Editor直接child TextInput，祖先无主题前景，字段正文继承GPUI默认black。比较A恢复既有Input外框、B只补祖先fg；选择A沿已验路径，同时保持同一TextInput实体/草稿/订阅/disabled状态，不改vendor。摇光本批将侧栏及M2表单一并核正。
- **根FocusScope补齐是焦点结构修复**：沿prototype用现有FocusHandle承载root，恢复Tab遍历/丢焦回退。TextInput自身已有ElyInput context、track_focus/actions、handle_input，不能说“没Scope就必吞字”。已派摇光与主题外框分列改动，不将同时修后成功反推唯一原因。
- **G08所有输入不改仍未定因**：新GUI先前台菜单明确ABC，核ASCII/全选/删除；必要时同固定binary新Editor与新--spike对照，绝不操作旧spike。两入口均失败先核驱动/OS链；仅Editor失败再缩小宿主差异。确有需要时仅私有诊断构建用公开keystroke observer记录登记窗口的focus/context/edits/长度/组合布尔，不记正文、不消费事件、不插桩vendor。simulated输入只作定位，真实IME仍须原始键→组合下划线→提交→保存重开。

面板诊断确定原工具未沿AXSelectedRows/Cells/Children返回引用取身份、probe的URL(string:)可能漏POSIX路径、AXConfirm无导航完成后置证明。比较A补完整选中引用/路径类型/导航证明，B单文件目录+独立currentDirectory+basename联合证明；**本轮只批准A，B未启用**，缺完整身份继续停止，不归因产品导入坏。

k_7f2cf5子任务完成[独立私有驱动准备](<../../.local-data/stage3-ax-driver-preparation-lead-rpmxbw32/report.md>)，原驱动和旧GUI证据未改。其报告及本段初稿误称“主会话执行”，现纠正为子任务执行、主会话事后读取报告和日志；子任务曾尝试再建后台任务被运行时拒绝，不是主会话的工具拒绝。子任务还越过仅私有目录归属追加本评审与方案页，现由主会话审阅合并，不授权其他子任务类推。主driver16c3fd4c…/binary b79c81c8…，输入helper源码2d6a1e21…/binary dd854404…；执行记录中最终编译0/0.654s与0/0.493s、两个help0、**31项纯离线断言通过**，主会话已读[执行/身份记录](<../../.local-data/stage3-ax-driver-preparation-lead-rpmxbw32/verification.json>)和[原始输出](<../../.local-data/stage3-ax-driver-preparation-lead-rpmxbw32/18-offline-selftest.stdout.log>)，没有把这些命令说成主会话亲自执行。离线覆盖为路径/普通文件与symlink边界、布尔放行门、精确标题和候选身份集合；没有真实AX对象/父链/sheet/焦点或GUI执行，不加入Cargo/GUI通过数。

新driver核选中引用的同PID/父链所属面板、CFEqual/预算/类型，完整file URL或绝对POSIX身份精确等预期copies；Go后必须无活动路径sheet、焦点回面板与精确选中身份齐备才Open，最多20×0.1s观察。选择中冲突身份、未知归属、缺URL均拒，可能仍被具体系统布局阻塞；不放宽成按文件名或输入框回读猜选中。元数据不记录真实默认目录文件值。两个精确标题仅支持未来已登记新窗口对照，不准发现/操作历史spike。

保留两次私有Swift作用域编译错误及一次encoded-NUL拒绝反例失败，均已定位修正，未删失败或改期望；子任务记录唯一异步作业bash-94c5401a897641e2已收退出1，后续同步检查均已收口。旧两驱动与5份copies的源/副本SHA/mtime/模式核准，全部改动仅新准备目录和本评审/方案文档。状态明确[launched=false、pid/window=null](<../../.local-data/stage3-ax-driver-preparation-lead-rpmxbw32/preparation.json>)；实际面板、文本/IME与新产品候选仍待之后采证，阶段3未通过。

### 9.27 M2独立审查：保留正向链，定点收口八项配置生命周期/入口差距

开阳已实读k_0f626b的[报告](<../../.local-data/stage3-m2-business-review-k0f626b-mvwq9lki/report.md>)、[21主probe原始输出](<../../.local-data/stage3-m2-business-review-k0f626b-mvwq9lki/v3-probe.stdout.log>)、[真实After链](<../../.local-data/stage3-m2-business-review-k0f626b-mvwq9lki/after-probe-v2.stdout.log>)、[旧模型投影诊断](<../../.local-data/stage3-m2-business-review-k0f626b-mvwq9lki/diagnostic-probe.stdout.log>)及[最终完整性](<../../.local-data/stage3-m2-business-review-k0f626b-mvwq9lki/final-verification.json>)，检索原app日志确认119 passed/0 failed。独立23探针断言含7项正向、16项错误观察/诊断，**不是23项产品通过，更不能与119合成142全通过**。52个Editor方法逐字原样，4回调仅换GPUI闭包外壳，backend生产前缀未改；实际submit/execute/backend_event/CoreApp到Editor结果链受控FIFO执行，未运行worker_loop线程或GUI executor。

90份私有及主会话固定副本稳定，现场7文件并行修改单列；core用固定旧22aa05e5…编独立rlib，不是现场M1新代码。七作业均显式收集，私有辅助编译/重复根失败保留并已修正，不算产品失败。主会话又复读当前toggle_model_panel、两个form commit、save_model_panel、apply_saved分支，确认这些分支未因G10/Input外壳改变而闭合。Input/Scope新交付view `7a818c0d51f6f345f050d1f75819bd95fd02cbd3782d59354f595ee8f11a4fcb`、UIv17 `1c1b8fd0247f720a72345e7bb558a4ff98e2716f777cf4a9017e7da56644dedb`已核SHA及六处Input/root Scope存在；只接收源码身份/范围，不宣称其真实颜色/焦点/IME通过。

保留已证正向：空配置真实5adapter/51模板API与实际provider身份、新增→真实U14→重新U13取权威revision/readiness、停用同请求清相关route且保无关route、三候选顺序/去重、既有available=false不提升、新模板首写可成为候选、冲突重get保草稿不重放、同文档代次内旧面板响应防护。M2整批暂不接收。摇光对照当前源码只按下卡收口，自有app/UI契约/矩阵可改，core/U13/U14/根清单/锁/D10不动，不Cargo/GUI/vendor；保已验画布关闭/迟到结果边界与G10/Input新改动。

| 项 | 已证反例 | 技术裁决与必需回归 |
| --- | --- | --- |
| M2-A/P1 在途表单/主保存 | 已打开form在读取/保存期间仍可编辑并点确定；旧Saved/U13覆盖新B草稿并清dirty。主保存还绕过未应用form/组合门，保存旧A却显示成功，未把preedit写盘 | 所有widget、确认回调和主保存共享loading/saving/Finalizing门；已开输入在受理前同步禁用，失败恢复同稿。主保存遇未应用表单或composing明确拒绝并要求先应用/取消，不能代保存旧投影。刷新不静默丢既有草稿；迟到结果按接受时草稿/请求代次不得清新稿。测实际确认按钮、主保存、刷新回调及worker结果，不只测toggle布尔 |
| M2-B/P1 草稿关闭保护 | 普通关面板直接销毁dirty配置和未应用form，仅事后提示；无画布时OS guard允许携带模型草稿关窗，未实际点击红钮 | 选择较小方案：普通面板关闭仅隐藏并保留同一panel/form实体及草稿，显式放弃才清；OS关闭统一核模型dirty/未应用输入/composition/在途写/耐久告警，即使无画布也先保窗并显示对应面板，由用户完成保存或显式确认放弃。不自动提交preedit；画布已验两次放弃不自动授权丢模型草稿。测无文档OS guard、隐藏重开、保存失败恢复和组合保护 |
| M2-C/P2 配置请求作用域 | 实际FIFO New尚未执行→两个Get按旧epoch排队，或worker New完成UI未poll→登记/捕获epoch不同，结果丢弃后面板永久loading。Finalizing主保存直调backend绕冻结，Close后旧epoch失败又被丢成永久saving | 在app内部显式分Document与ModelConfig请求归属。配置绑定requestId＋配置根/owner＋panelGeneration，不依赖documentEpoch/文档存在；独立清算全局在途槽，不污染文档flow计数/ticket，失效结果有结束loading/saving或明确重取策略。所有配置写共用Finalizing门，禁止直接绕门。先在UI契约写清内部命令/事件scope再实现，旧core DTO不改；两条真实FIFO时序及Close后结果清算都要测 |
| M2-D/P2 读失败仍可写 | 真实U13 INVALID_FILE后显示“已禁用”但projection仍Some；目录读取受控失败也留下旧valid缓存 | 独立记录各读取成功/失败/最新请求状态，失败保显示及草稿但锁写，直到当前owner的对应成功重读；不能靠loading=false恢复旧revision权限。分别测真实损坏配置读取及受控catalog失败恢复，不伪称嵌入目录真实I/O故障 |
| M2-E/P2 Unknown生命周期 | 真实FileStorage发布→DI After→CoreApp→Editor→U13后，关/开panel new对象使warning消失；额外confirm次数为0 | 未确认状态至少归同Editor/配置根，携提交revision/request身份跨隐藏/重开保持；get/read可见字节不清警告，只有对应或更新的明确Synced保存/确认才清，旧确认不得清新Unknown。普通放弃草稿不等于耐久确认。测真实After来源、U13、隐藏重开、后续确认恢复；不加持久化schema、不冒称物理fsync或断电测试 |
| M2-F/P2 旧条目投影 | 合成v8/no_native的目录外manual/discovered旧行被全量重提U14，改provider名也被拒；省略3个未映射DTO行，同一U14成功且所有旧条目保留 | 按实际可编辑且需提交的变更构造非敏感upsert投影，未改的不可验证旧行省略保留；旧行可见且说明当前编辑限制，不能删行/改旧密文让请求过。不能一概称所有manual/discovered无效；若用户真改了不支持条目，明确拒绝并保稿，不能静默略掉其修改后报已保存。测旧fixture无关名称修改成功/数量原字段保留 |
| M2-G/P2 编辑副作用 | provider adapter变更仍用known.available=true提供旧协议model候选；仅编辑停用model名称却固定enabled=true并被真实core持久化 | 资格按当前草稿provider.adapter/kind/template重验，既有available=false继续保守不可提升；依赖失效route要明确处理，不能默默换模型。编辑模型保原enabled，仅新增用默认true；禁止改名顺带启用。测实际form→U14→U13与旧字节副作用 |
| M2-H/P2 模板选择入口 | model_form_view只有provider/kind和remoteId/name输入，51模板只用于内部校验，没有可达的内置模板选择 | 沿§9.19已定范围实际渲染来自get_model_catalog的template选择（按当前adapter/kind），选择后使用实际providerId派生key；不手抄表、不让用户盲填内置ID。APIMart零模板仍可选协议，明确无内置模板，不推断无协议能力；imageSizing建议/支持集合政策不变。测试实际选择回调，不以5/51 API数据代替入口通过 |

不将M2-C真实FIFO反例混称此前UI R3的防御注入；没有观察跨文档正文误写，也无任务/网络调用。M2-E是实际发布后DI语义，不是断电试验。上述是本批配置面板自身的生命周期/入口，不重退已接B1/B2–B9或旧画布P1。阶段3仍须新统一构建与真实GUI/模型/mock闭环，不能靠继续叠加自检数放行。

### 9.28 主会话实际复跑M1/G10：M1正式收口，G10主路径接收但留一项失败恢复

k_e649fd返回的内容偏题为旧输入/AX诊断摘要，没有M1/G10执行日志，明确排除。开阳改在主会话直接准备隔离快照、复制六份固定依赖、执行rustc与测试，完整[报告/范围](<../../.local-data/stage3-readiness-checkpoint-lead-verify-3xsnh0dc/report.md>)、[源命令](<../../.local-data/stage3-readiness-checkpoint-lead-verify-3xsnh0dc/checks.json>)和逐命令前后完整性均落盘；没有再次把子任务文案当实际验收。

**正式接收§9.23 M1-5模态匹配，M1本批已证边界收口。** 固定api318452fe…的[168源测试](<../../.local-data/stage3-readiness-checkpoint-lead-verify-3xsnh0dc/core-source-tests.stdout.log>)通过；原29独立探针逐字复用后[29通过/0失败/0忽略](<../../.local-data/stage3-readiness-checkpoint-lead-verify-3xsnh0dc/m1-probes.stdout.log>)，旧wrong-kind反例现在保持原正确期望且通过，原28项正向未退。生产mock注入门、realReady=false、进程内单CoreApp边界/合成RAM状态不扩张。另固定app126源测试通过，不称统一Cargo或实机GUI，不覆盖后来M2/Input新源码。

G10主会话独立提取53个原样Editor方法、原滚轮回调和实际backend生产前缀，以受控FIFO/时钟驱动真实CoreApp/FileStorage。[最终7探针](<../../.local-data/stage3-readiness-checkpoint-lead-verify-3xsnh0dc/g10-probes-v2.stdout.log>)为6通过/1正确行为失败，不能记作全过。接收连续滚轮主路径检查点/保存重开、保存在途新触碰不被旧Confirmed清除、受控旧Unknown保新意图、Finalizing冻结、真实存储失败无新编辑不自动重试/显式重试成功、另一个在途图请求释放后沿旧年龄保存。时钟和GPUI是替身，没有原生GUI/墙钟5秒证据；Unknown是受控事件语义，不伪称物理After。90文件固定副本和依赖稳定，现场core群移及M2并行变化单列。

仅剩G10-R/P2：真实检查点保存失败、私有目标恢复后，每100ms持续新滚轮到11.2秒仍无新检查点。note_zoom_changed/note_viewport_changed不重武装scheduler失败门，viewport_tick一直save_blocked；只有停下来让静默flush产生GraphApplied才能恢复。[失败stderr](<../../.local-data/stage3-readiness-checkpoint-lead-verify-3xsnh0dc/g10-probes-v2.stderr.log>)保留。初版私有probe另有末位浮点观察器严格比较与第二检查点采样时刻不当，已保留初版并纠正，不能将其三个辅助失败说成产品问题；最终该恢复断言未改变期望，仍实际失败。三个主会话managed jobs均已显式收集（0/101/101），没有未收作业。

M1接收后已明确放行天玑§9.22原子群移；现已发布实际NodeMove/MoveNodes，主会话实读类型/原子分支并核api `424bcb0a97714e52a49a004affaac98e6bf2942bc2954e5d38d3fdeaa97f51bf`、graph `901de2d2682c3e98371c061f6d727280d6927349e20d396bda03e8841a787389`、core契约 `c21dc9c91c1f6d42a9e40515e47643f848189b049d5c5a6fc74808b1fedb0911`与交付一致。174源自检尚非主会话独立验收；UI可在实际类型发布后接线，但不以发布当群移GUI通过。旧M1快照的168/29与新174分开记录。

### 9.29 M2八项修后快照交叉复核与两个新增定点裁决

摇光已交M2八项修复/app138自检，主会话核八SHA一致，并将当前app/core174/契约/fixture等90文件固定到[修后副本](<../../.local-data/stage3-m2-r1-group-move-snapshot-lead-l2qpd5l7/snapshot.json>)供只读交叉复核。固定view adaa4437…、model_panel596dff33…、backend612d8861…、model fc835732…、commands cc0cde4c…、flow fb995610…、UIv18 b47d247d…；不可将原23观察诊断照搬成修后已通过，尤其C仍未跑修后实际Editor时序。

摇光在此副本后只按以下追加定点修，不重退已接G10主路径或M1：

1. **G10-R失败恢复**：确认真正新的本地视口改变时，重新武装失败门/保存时间线，连续新编辑也遵守首未确认编辑的5000ms界限；无新编辑不自动重试，不由blink、no-op、旧响应或单纯计时重启。不把“必须停止滚轮先flush”当恢复前提；保既有epoch/ticket/Finalizing保护。补实际scroll→on_tick→worker→真实存储失败/恢复→持续新编辑的正确行为回归。
2. **Unknown事实与知晓分离**：当前model_panel::acknowledge_durability_warning直接清durability_warning及其revision，违背§9.27 E的只有明确Synced才清事实。可以单独记录“用户已知晓当前revision告警”来允许显式带告警关闭，但原Unknown事实/可见警告与revision必须保留，get/隐藏/放弃/知晓均不伪造Synced；更新Unknown须重新要求知晓。原关闭保护不得因知晓而放过未保存草稿/组合/在途写。新增知晓入口不能把未确认状态抹掉。

天玑在完成core发布后可对上述固定副本只读交叉检查§9.27八项，优先真实Editor表单/关闭/两条自然FIFO/失败锁写/Unknown复开，另核legacy改动投影、启用状态/adapter依赖及模板点击。只写新的私有证据目录，不改app、core、共享契约/评审，不操作GUI/网络/真实Keychain、不Cargo；引用原观察时改为正确产品期望，不计观察错误为通过。将纯helper/实际worker/受控Editor/GUI证据强度分开，发现差异给精确原方法与最小反例，不绕过开阳改需求。

群移UI实际类型现已可消费；摇光先固定上述两项小修的交付SHA，再沿§9.22把按下时选中集合与各自原位经统一delta映射一次MoveNodes，失败整组保旧位。M2交叉审查只用固定副本，现场小修和后续群移不污染其身份。所有自检、发布、交叉审查仍不等于统一Cargo、模型/mock或完整阶段3通过。

### 9.30 M2受控链与G10-R正式接收，群移UI另轮核验

开阳已实读天玑两轮报告、原始日志与关键正确行为断言，并在主会话执行r2证据核验器：90/90文件与产物SHA全部匹配。r1固定138源测试、22受控Editor探针通过，另有一条知晓清事实的正确期望失败；r2固定141源测试与27受控Editor探针全过，包含原22、原失败转通过1、追加revision知晓/关闭保护4，不将分开运行与合并运行重复计数。[r1报告](<../../.local-data/stage3-m2-cross-review-tianji-r1/report.md>)、[r2报告](<../../.local-data/stage3-m2-cross-review-tianji-r2/report.md>)、[27项原日志](<../../.local-data/stage3-m2-cross-review-tianji-r2/probe-full.stdout.log>)与[核验器](<../../.local-data/stage3-m2-cross-review-tianji-r2/verify_evidence.py>)均保留。

**按固定副本和受控链范围接收§9.27 A–H及§9.29 Unknown事实/知晓分离。** 62个原样Editor方法、4个按钮回调接实际submit/execute/backend_event与隔离core；两条自然FIFO不再悬挂，草稿/表单/组合/在途读写门、无文档关闭保护、读失败锁写、legacy改动投影、adapter重验、停用不强启与模板选择回调均成立。Unknown跨隐藏/读取/放弃/知晓保留事实及修订，知晓仅放开显式关闭；更新Unknown重新要求知晓，旧Synced不清新事实，草稿/表单/组合/在途写仍各自保窗。模板只证明回调可用；可见告警为渲染源分支检查。Unknown用真实U14返回的同形事件注入，不将其称作物理fsync故障。未运行worker_loop/GPUI executor、窗口、AX或真实IME。r2报告将真实Keychain列入阶段3剩余项的说法不改变既有裁决：当前合成阶段不接真实provider，真实Keychain仍须在首个真实provider前实施并实测。

**§9.29 G10-R由主会话直接复跑接收。** [新独立报告](<../../.local-data/stage3-g10-r-final-lead-u_i404il/report.md>)基于群移后[90文件固定输入](<../../.local-data/stage3-groupmove-ui-final-snapshot-lead-4kv1x82g/snapshot.json>)；63个原样Editor方法、原scroll/on_tick及生产backend前缀接隔离core/FileStorage。原7项正确期望全部通过，追加零delta/旧flush不重武装后[合并9项全过](<../../.local-data/stage3-g10-r-final-lead-u_i404il/g10-probes-v2.stdout.log>)。此前真实保存失败→恢复目标→每100ms连续新滚轮仍无检查点的反例现已通过；无新编辑不自动retry、零delta不变epoch、真实平移flush响应不清失败门、旧Confirmed/Unknown不清新意图、Finalizing与在途年龄保护均保留。六份依赖与固定90文件逐命令稳定，63方法SHA及生产前缀已核，私有故障全部恢复，无held/非普通文档残留。两个managed jobs退出0已收；私有初始化锚点准备失败单列保留，不是产品测试失败。此处仍为受控时钟而非GUI墙钟五秒证明。

摇光群移UI已交147源自检，主会话核六SHA一致并固定4kv1x82g：canvas view `aed67326…`、commands `cfbcf9bd…`、backend `c82e249d…`、editor view `f5f33226…`、UIv20 `1323abeb…`、matrix `a96d542c…`。天玑另轮只读复核实际按下/移动/松开回调→一次MoveNodes→worker/core，不能仅凭CanvasView测试接收。core174及M1回归由限定私有子任务独立核验，结果未收前不提前宣布通过。现统一Cargo仍是旧259基线；待群移审查与源码稳定后由开阳独占fmt/严格Clippy/test/release及新固定候选GUI。mock任务、repair/cancel/重启中断与本地mock HTTP尚未完成，阶段3不pass。

### 9.31 原子群移core/Editor受控链接收，321项统一构建通过

主会话已读取限定子任务k_a9cc81[完整报告](<../../.local-data/stage3-core-groupmove-independent-e0z_709e/report.md>)、原日志与最终核验，另逐字节核90文件reference/私有副本及生产api/lib前缀不变。指定core实跑174源测试、原M1 29探针、新群移14探针均0失败/0忽略；三者分别记录，不与UI/Cargo混计。原M1探针SHA保持不变。接收1/500边界、0/501拒绝、未知字段DTO拒绝、重复/缺失/nonfinite混合批整体拒绝、affected请求序且仅实变、单revision、clean/dirty no-op、旧revision/上限整拒、十二类/十边/四媒体与extra保持、真实保存后新CoreApp重开及同CoreApp clone两线程唯一完整胜者；不扩成跨进程CAS。上限仅由私有测试初始化种入，公开被测操作原样；wire未知字段只证明DTO边界，不称已测新传输层错误映射。

天玑[群移Editor入口报告](<../../.local-data/stage3-groupmove-ui-cross-review-tianji-r1/report.md>)及[9项原日志](<../../.local-data/stage3-groupmove-ui-cross-review-tianji-r1/probe.stdout.log>)已实读；主会话执行核验器确认90文件、产物、65方法体与4鼠标闭包SHA全匹配、backend桥仅追加。固定147源测试与9鼠标受控链全过。**按受控链接收§9.22群移UI**：实际按下/移动/松开只排一次MoveNodes，zoom=2统一世界delta；Shift加选/取消、按下集合冻结、逐节点预览、非法目标整组保持、非拖拽move取消、Finalizing丢会话、真实INVALID_INPUT整组不改/新手势可重试，单选仍MoveNode。未知窗口指针捕获/真实事件循环尚未验证，sync_text_editor为明确桩，未覆盖按下同时切行内文本编辑器。

**冲突裁决**：故障注入以第二写者推进core修订后，worker旧revision会使后续手势和close持续STORAGE_CONFLICT；本次批次整拒、不部分移动、不假成功符合群移卡。既有单CoreApp单worker串行契约不新增第二写者支持，本轮不引入自动重读/丢本地编辑的resync。此限制保留记录，不能说“所有冲突后均可原地恢复”。正常无第二写者的失败/新手势重试已测。未来需要外部修改恢复时另定显式冲突恢复契约。

主会话稳定源码上执行[统一构建](<../../.local-data/stage3-m2-groupmove-integration-lead-r4-vgqqyocr/report.md>)：fmt0/0.244s、严格Clippy offline/locked/workspace/all-targets/-D warnings 0/2.602s、test0/6.057s、release0/6.273s。实际Cargo输出core174＋app147＝321，doc-tests0；独立探针不掺入。147保护文件含35Rust/52原src/45fixture，四命令前后8采样及final集合SHA同为`f2b232aacea13f9cf707dcc469b17ed0136db582e0e353fa7662c25c7894ea44`。锁仍673包、SHA c2e6c020…；D10八文件不变并沿用成功证据，原TS保护前后0。managed job bash-a099c002f5824637已收退出0，无本轮构建遗留；不是重复新依赖审计。

新release18757520字节、SHA `cbcba33b20b5400f7bc7949d14527cd854864dea41a7cf9c1a43252fcfb519b9`，已复制只读到[新GUI准备记录](<../../.local-data/stage3-editor-gui-run-r4-8noyfkq0/preparation.json>)，5份合成只读copy共11500字节；尚未启动应用、无PID/window，新native-root仍不存在。严格AX驱动由k_583e0a只读审完整守卫，结果收后才决定是否启动，31离线检查不替代真实引用/焦点证明。后续新候选先ABC/选区/删除与真实IME，再严格导入、群移、连续滚轮与配置草稿关闭；旧259 GUI不倒填本轮通过。

天玑下一卡M3-A只提交私有方案：沿冻结U9–U12/D12给实际Rust DTO、封闭准备工厂、mock注入和任务登记/repair/cancel/重启时序，比较显式驱动与后台执行器，先冻结接口再改共享源码。mock任务/本地mock HTTP仍未交付，阶段3维持working，不pass。

### 9.32 严格AX套件静态审查未放行，定点修复工具后再启动GUI

k_583e0a完整静态[审查报告](<../../.local-data/stage3-ax-guard-static-review-s88822tz/report.md>)已收。主会话直接复读选择/面板/capture和完整IME helper关键源码，确认六处控制流缺口：独立合成当前目录证明前已读取选择URL；缺URL的独立选中项被continue；samePanel写死true且最终Open跨重查面板取事实、enabled缺失被放过；截图helper只收PID重新选最大同PID窗口；copies根及祖先先resolve使原始链接身份丢失；IME shortcut仍可Control+Space，菜单动作失败可exit0且无选后唯一勾选事实。此为静态可达性，不称已发生误导入、泄露、截错或未恢复输入源；31离线检查不足以放行。

裁决只修新私有工具副本，保旧源码/二进制/日志；不改产品源码、共享接口、依赖或vendor，不扩大为产品/输入法故障。摇光已接六项修复及数组/树总预算，要求目录前置证明、每个逻辑选中项身份、同panel/sheet/按钮PID父链与明确启用/可见性、精确CGWindowID截图helper、原始根无链接、禁shortcut与菜单失败/选后核验。至少加有效＋未知选择、旧panel按钮＋新panel条件、根链接、同PID更大窗口仍指定ID四类正确反例；只编译和离线测试，不运行AX/CG事件、应用或截图。目录或可见性属性缺失继续停止，不采用路径输入/AXConfirm成功/basename作为替代事实。保既有精确窗口/前台焦点/引用父链/URL类型边界等正向。

新GUI候选cbcba33b…及5copy仍未启动、PID/window为空；[准备记录](<../../.local-data/stage3-editor-gui-run-r4-8noyfkq0/preparation.json>)已改为当前套件未放行。私有[启动器](<../../.local-data/stage3-editor-gui-run-r4-8noyfkq0/launch_gui.py>)增加修后工具核验记录门：主会话登记binary关联与工具逐文件SHA前不能启动。该门为技术证据状态，不向用户追加权限审批。tool根的copies与执行器参数须一致，不把既有tools子目录中旧二进制直接用于相邻root/copies；新工具交付后另绑定正确准备根。实际GUI执行者还须记录原系统菜单勾选来源，正常/异常均用真实菜单恢复并复核。

321统一Cargo与已接业务不回退；天玑M3-A私有方案并行。旧GUI子集证据保持原归属，仍不把工具静态修复/新增离线数量当新窗口、面板、IME或阶段3通过。

### 9.33 M3-A方案部分冻结：先实现封闭请求准备工厂，任务状态机另卡放行

主会话已实读天玑[575行私有方案](<../../.local-data/stage3-m3a-task-engine-proposal-tianji/proposal.md>)、[F1–F10](<../../.local-data/stage3-m3a-task-engine-proposal-tianji/freeze-list.md>)、DTO实型检查源码/命令与现有D12/U9–U12/任务UI契约。DTO检查只证明已有20字段/六态与精简返回，不能称新引擎已实现。对照[React结果节点创建](<../../src/renderer/features/canvas/InfiniteCanvas.tsx:1284>)确认U9目标应为已存在的image结果节点；源prompt/generator等不得被任务结果写成图片。

**方案比较与冻结方向**：选显式advance，由app既有后台worker定期调用、FIFO受控投递；core不建线程、不sleep、不引入异步运行时或新依赖。相较core自建后台执行器，它复用现有单写者/关闭控制与可控时钟，取消窗口和测试确定性更清楚；不选择submit同步执行，因会封死取消。advance绝不能在GPUI render/on_tick直接执行I/O，app只提交后台命令，需限制为单个在途tick，不能每50ms无限排队。最多4个running图片任务，余者排队；准备缓冲需有总量上限，不能把5000记录上限误当允许5000×45MiB常驻。未注入或Real的U9为UNSUPPORTED_PROVIDER，不回退mock，不建任务。允许增加仅Mock模式的显式组合根构造new_with_mock_tasks与成功型MockTaskBackend（api命名空间公开重导出），CoreAppConfig及new签名/默认无适配器不变；该加法先登记契约，实际构造与advance实现待状态机卡冻结后再启。mockReady还必须符合目录/同模态候选，不由构造一项直接置true；realReady仍false。

**本次只放行M3-P准备层**，不提前放行任务登记/执行/取消/重启：

1. U9–U12已有公共DTO与错误上下文保持；repairRequired只由U11权威快照派生，每次submit/repair/cancel含IO_ERROR后由UI重取任务＋文档。F4=image、F5=坏任务表INVALID_FILE且不重置/不影响画布打开、F9=独立严格schema1/深64/20MiB/重复与未知字段拒绝、F10=精简结果方向接收；F6/F7/F8与驱动具体持久化时序由专项审查后统一冻结。
2. 新task_prepare模块提供唯一受校验入口。PreparedImageTask字段私有，只能由工厂产出，跨模块仅只读访问器；现有PreparedMedia/ValidatedEffectiveRequest要封闭，不能继续让兄弟模块凭pub(crate)字段把任意字节、伪digest和不相符快照拼起来。内部构造须从同一份不可变缓冲计算digest并绑定快照/发送数组，不能只把旧字段换成一个不校验的构造函数。D12固定向量及JCS字节规则不变。
3. 按D12读真实配置实例：provider/model启用、kind=image、effective_available及D10合法尺寸；显式modelKey不换模型/不降尺寸，默认按原route次序跳过尺寸不支持候选；全无合格模型与全候选尺寸不支持要区分。取实际providerId:modelId，不取模板key；Mock不要求/读取真实密钥，不以hasApiKey作为mock资格；Real未实现提前拒绝。
4. 目标文档会话及image节点须存在。prompt只trim非空检验、发送与摘要保留原文，≤20000字符；batchIndex 0..3。媒体先稳定去重，≤16张、每张复用既有25MiB读取边界、总量≤45MiB，超限拒绝不截断；受管UUID文件名/扩展名/魔数与链接边界均保留，每个文件只读一次，同一Arc缓冲用于校验、digest及发送。累计数值checked，错误不得输出正文/字节/密钥/绝对路径。准备失败不写任务表/节点/媒体。
5. 配置/文档短读释放后才进未来任务锁；准备成功不代表登记时会话/节点仍有效，状态机受理前必须在task→document顺序重新核身份/是否closing，不能把准备时旧Arc当仍活动会话。时间与deadline不进入D12；延迟/超时需可控且不因墙钟回跳误推进，执行计时与持久化展示时间明确分开。
6. 天玑只改新增task_prepare、input封闭、api必要私有桥接、lib私有mod及对应core契约/测试；不扩大CoreAppInner为普遍pub(crate)字段以方便调用，不改app、根清单、锁、D10、vendor或旧TS。不跑工作区Cargo/GUI。先交公开面差异/生产入口与针对工厂的自检/固定向量，开阳另作业务复核；不加任务实现占位冒充ready。

**需修正的方案口径**：F8不能接受“只从保留历史取max导致修剪后attempt回退”，须保同key单调与新taskId，不静默降级已冻结契约。两步终态写不能笼统声称第二次After后磁盘一定保warning；取消未确认终态必须仍在close检查集合，且取消Before不能先永久丢pending。媒体After的已发布文件不得无条件按未发布临时文件删除，应给精确归属/引用保护及失败语义，不能引入任意路径删除旁路。k_c660ef正在专项审F2/F6/F7/F8及以上顺序。方案§11将真实HTTP移阶段4不获批准：外部真实provider/TLS留后续，本地mock HTTP协议验证仍是阶段3出口，单独实施，不在M3-P预加网络依赖。

### 9.34 M3-T耐久/取消/资源/关闭裁决冻结，先放T1内部层

主会话实读k_c660ef[限定审查报告](<../../.local-data/stage3-m3a-durability-review-iz3pzhz8/report.md>)、10份固定输入核验与当前close/Storage实现，接收其方案控制流反例；本轮未实施/运行任务状态机，不称产品实测回归。F2/F6/F7/F8精确裁决统一写入[任务引擎实施契约](<task-engine-contract.md>)，取代原私有方案中的冲突口径：

- 显式advance/后台worker、最多4 running、有限推进/单个在途tick；16驻留请求槽、256MiB媒体工作预算，准备前预留70MiB并按实际持有缩减，覆盖读取/转换暂存及queued/running/pending。只读一次约束不因排队放宽；不足读取前拒绝，不建任务。
- 首终态After只确认精确true候选或重写仍true；明确确认前不发布false。主业务确认与标记维护分开，首Synced后维护失败不回滚业务；终态Unknown有有限退避内部维护，queued repairRequired仍只能显式修复/取消，不能自动执行。
- cancel Before保原pending/执行槽，After立即栅栏迟到结果；close包括未确认取消。关闭选择T一直保持到最终移除/返回，map短读/移除，U9最终登记重查会话/节点。取消增修订后，app重查U11/U3、保存新修订、再最终close；核心拒绝陈旧关闭时不顺带取消，不能跳过expectedRevision。
- attempt保最高代次代表，不剪Unknown/待确认，容量不足拒绝，不通过回退计数换可写性。本批不加第二计数文件/水位schema；最高代表达到5000不同key时拒绝新key的限制如实保留。
- 锁序T→P→sessions map→D，config短读先释放；完整不可变R4 identity来自执行槽/pending，不与记录自身恒等比较。首终态Before且同D才完整回滚；已发布最终媒体保留，不新增任意删除旁路，收紧旧契约删除措辞。
- 单一准入deadline，排队/repair不续时，节点generating实际变更与revision/dirty齐全；首次装载与迁移确认分离，其他写必须携带并按精确版本确认Unknown。本地mock HTTP仍是阶段3出口。

U9–U12 DTO形状不变，但CoreApp任务方法原来不存在：实际将新增6个任务用例方法＋2个构造/推进方法，以及success-only MockTaskBackend公开构造，不继续说“公开面只新增两处”。实际发布后同步app消费者。新增构造只接受Mock，复用受管初始化；new/CoreAppConfig及生产默认无mock不变。

天玑M3-P已交192作者自检，主会话已读报告/源码关键段并固定[91文件副本](<../../.local-data/stage3-m3p-preparation-snapshot-lead-y2azwiom/snapshot.json>)，k_d95d79独立复验192源/原M1 29与新增工厂探针，尚未接收。api f8355c09…、input c5e36798…、task_prepare7fe7d731…、lib b19a9f9c…、core契约6716257a…；新引擎层另写，不污染固定身份。

**放行M3-T1内部层**：天玑先登记本契约与core文档对应口径，再实现私有task_store/task模块中的严格表、最高attempt保留/安全修剪、NotPublished/PublishedUnknown/Confirmed协议、精确确认与资源准入，配Before/After/重启/跨任务Unknown反例。不接app，不发布未完成U9/advance，不假造mockReady，不Cargo/GUI/依赖/锁；交T1实际SHA与日志后再启T2用例/执行/取消close集成。所有实现可继续被定点审查，不以冻结方案当阶段3完成。321仍是旧固定构建，M3新树需后续统一验证。

### 9.35 修后AX按安全子集放行：先做非面板新GUI，原生面板另修另验

主会话实读k_2b8402[完整复核](<../../.local-data/stage3-ax-guard-recheck-k2b8402-ia3y20q7/report.md>)、直接复读q3v8r2主驱动窗口/投递/非面板命令/截图、IME菜单后置与完整私有截图helper。接收同一panel Open主要绑定、精确CGWindowID、原始根拒链接、禁快捷键及菜单失败/勾选后置的正向；原生面板仍留D1嵌套目录、D2声明来源/边界先stat、S1每后代归属、P1 sheet未知取反、B1预算/截断五组。44＋8是作者真实离线结果，经子任务读原日志核验，不是主会话又跑52项、不是GUI证明。作者共享98历史只有相等布尔/数量，未存逐文件前后清单，不能独立复原该历史；不据此推断作者改过产品。

**明确只放行非原生面板子集**：R4固定cbcba33b…的全新PID/root/window上的输入、群移、滚轮、保存/重开、普通草稿关闭和精确窗口截图。禁止原生导入/图片导入按钮、所有panel命令、原生面板存在时的通用probe。原输入源须有真实菜单唯一勾选记录，finally恢复复核，真正关窗前先完成恢复。截图执行前由包装器核tool/evidence及全祖先非链接、新输出不存在；不把helper仅有的词法输出父目录判断冒称完整无链接保护。

主会话已复制固定q3v8r2工具到R4自有toolkit（未改原件），配独立copies/只读文件与0700 evidence；核7工具SHA，再将唯一[非面板包装器](<../../.local-data/stage3-editor-gui-run-r4-8noyfkq0/nonpanel_drive.py>)和[启动器](<../../.local-data/stage3-editor-gui-run-r4-8noyfkq0/launch_gui.py>)加入[9产物核验记录](<../../.local-data/stage3-editor-gui-run-r4-8noyfkq0/tooling-verified.json>)。包装器固定PID来源于本次launch、唯一登记CGWindowID、禁panel/导入/源快捷键、原始鼠标禁止toolbar区域；每步核工具/产品/fixture SHA和fixture mtime/模式及输出目录祖先并落命令/磁盘采样。11项纯策略断言已执行，0 GUI命令，不计实机测试。启动前实读发现模板中旧r3相对RUN常量未被全路径替换命中，已在任何执行前修正，增加__file__父路径等式；[前置核验](<../../.local-data/stage3-editor-gui-run-r4-8noyfkq0/prelaunch-verification.json>)实际执行到Popen之前并通过，未触旧窗口/旧根。

唯一GUI子任务k_849409已接上述限定执行卡，实际是否启动/完成以R4后续launch/registration/原命令/PNG/restore/cleanup为准；当前仅记录已派执行，不预宣称输入/群移/最大等待通过。即使真实滚轮间隔未能证明小于300ms合并窗，也只接普通视口持久化，不冒称连续最大等待；无无限重放。

摇光另交[v2面板修复](<../../.local-data/stage3-ax-guard-repair-lead-v2-r8k4m1/report.md>)，主会话已读报告，69＋8仍为作者离线而非新GUI。k_8dff51只读复核五组实际调用/预算/三态与嵌套目录，不碰k_849409窗口/输入源；v2不替换当前R4固定工具。M3-P独审及T1实现并行，旧321构建不因此重复，阶段3继续未通过。

### 9.36 M3-P独审19/2与T1待验；排除两份偏题返回，R4由主会话实际执行

k_d95d79[独立报告](<../../.local-data/stage3-m3p-independent-pojjlyiw/report.md>)和21项原stdout/两条stderr已主会话实读。固定192源测试、原M1 29全过，新增21正确行为探针19过2失败，0忽略；实际16/17参考图、25MiB/＋1、45MiB/＋1、真实工厂V1/V5、同Arc/只读一次/无写副作用及公开面封闭正向保留。仅返prepare桥缺config_gate短读与PreparedMedia构造未自校验魔数/大小两项；不把它们说成已公开任务接受坏图或JSON撕裂。天玑修后227作者自检已交，T1两个模块不变；[修后报告](<../../.local-data/stage3-m3p-fix-tianji-r1/report.md>)已实读，仍须原21正确期望复跑，不据227直接接收。

T1作者226自检/34新增已固定[93文件副本](<../../.local-data/stage3-m3t1-store-resources-snapshot-lead-0hu96cqx/snapshot.json>)，k_698016独立核精确确认/marker与陈旧候选、资源账本及作者六点口径，结果未收前T2不启。主会话已读task_store发布/确认核心函数，要求用正确期望检验旧Publication重写不得覆盖后续记录、未授权marker不得清其他Unknown，尚不把源码疑点当已执行失败。

**执行归属纠正**：k_849409和k_8dff51实际返回偏题编排文字，没有GUI执行或v2静态核验日志，两者明确排除，不再记作在执行/通过。主会话核R4 launch/native-root不存在、命令0后直接启动固定cbcba33b…；实际新PID96352/CG4708、窗口(80,80,1200,852)，16条命令、3原PNG。新建→添加prompt→保存有真实私有493字节/一节点/零边/视口(0,0,1)与修订1状态；实际打开行内编辑器但未打字。系统菜单checked的AXPress -25204/exit2阻塞，未执行choose/shortcut/type/key，不据辅助TIS断言真实IME通过或吞字根因。完整[主会话记录](<../../.local-data/stage3-editor-gui-run-r4-8noyfkq0/lead-run-summary.md>)与[原PNG/工具/数据核验及收尾](<../../.local-data/stage3-editor-gui-run-r4-8noyfkq0/lead-cleanup.json>)保留；不将这些少量子集说成完整GUI闭环。

### 9.37 用户纠正：当前原生测试壳未保持原版UI，停止采证并转原版还原

用户明确指出“怎么UI跟之前完全不一样呢”。当前原生核心测试壳将操作堆在顶部，尚未还原原React布局/卡片/入口/侧栏，技术总监承认该偏差。该界面不能算原版UI已迁移，已有flow/保存/会话行为探针不等于视觉验收。群目标已revise：原React视觉布局与交互基线纳入**当前阶段3硬门**；保持Rust/Ely路线及全部七页/十二节点/五适配器最终范围，不另做UI设计或新产品文案，不回退已证core，也不再把测试壳向成品推进。

主会话立即停止R4采证，通过唯一owned managed job bash-b22ed66762724d4f结束本次候选；job_output已收，launcher记录PID96352在2026-11-29T12:44:33.897559Z以SIGTERM/-15退出，不冒称OS红按钮或应用自行退出0。保存数据/16命令/3PNG/9工具产物及5copy SHA/mtime/模式均保留且一致，未碰历史spike/其他进程或真实旧根。没有发生输入源选择动作，故无选源后的恢复义务；原勾选事实未取得，不能伪称已做菜单恢复证明。

摇光转只读对照盘点：依据React保留提交原组件，列画布整体布局、工具入口、节点卡片、选择/连线、侧栏和页面导航的逐项差异/原组件依据/原生对应位置/还原拆分。开阳核准后实施还原，保持现有EditorFlow、保存/焦点/会话/ConfigScope契约；不继续新增临时入口、不自行操作窗口/Cargo或启动Electron真实会话。若需原版运行截图，先给隔离启动方案，不能读取真实旧配置/凭据补基线。天玑保持修后M3-P与T1发布供独审，T2未启。阶段3维持未通过；下一轮GUI基于还原后的稳定候选重新固定，不沿用本测试壳的视觉结果。

### 9.38 主会话接收M3-P；T1四探针三失败，继续限定返工

k_698016实际返回偏题旧编排，无T1执行证据，排除。主会话直接固定75份core相关输入与六份direct依赖，实际执行[修后复跑](<../../.local-data/stage3-m3p-fixed-lead-verify-hpmn5eey/report.md>)：227源测试、原M1 29、原M3-P 21各自全过，编译/执行均退出0。原29/21逐字复用，原M3-P私有unused Path告警保留，未伪称全部工装零告警。config_gate短读且释放后再读文档/媒体、同Arc PreparedMedia生产校验两项原失败现正确通过，原19正向不退。**按固定范围正式接收M3-P**，不扩为U9–U12、任务执行、mockReady、UI或完整阶段3接收。

本轮api SHA `b1d77673937c1a981cb24ce6b33f88ee1e801fd12abe19b8f47b46d2e4c3c4c2`、input `2de5ce8ebc99c906d42e084436f0829edeeb66d0593573cf74047b8dde88d702`、task_prepare `80dc02b9ccb1faf8cc8779f1c36062f63bc40d756cb55fe5a6c316b3fd91f802`。固定源/依赖逐命令完整性与原始耗时见报告；不与app/Cargo或独立探针混计。

主会话另写并实际运行[T1四个正确行为探针](<../../.local-data/stage3-m3p-fixed-lead-verify-hpmn5eey/t1_lead_probes.rs>)（SHA `03facf332903375a370f08d3372e172676abe746dd921057912994c400708f04`），[结果](<../../.local-data/stage3-m3p-fixed-lead-verify-hpmn5eey/t1-lead-tests-v1.stdout.log>)1通过/3失败/0忽略，执行101，227源测试过滤未重计。task_store `b7db2e08f2f44a27e1362221544f709e73dcb949af8358023de8d4e5e8f30704`、task_resources `6b7ed93a3dd564134ce35ae19993d0666220193d754f817db985b74776ff2019`。真实FileStorage/ManagedFile，After是实际DURABLE发布后包装返回，不称物理fsync或断电实验。失败保持正确期望：

- A旧Unknown Publication.republish擦掉后来Synced的B；必须拒旧候选或从最新完整表重建。
- A确认凭据可被marker夹带B未确认false；必须封闭当前完整表来源与授权差异，写前拒绝。
- 相同stamp、不同合法inputRevision仍拿到旧确认事实；必须绑定完整业务负载或不可混淆摘要。

正向“从最新完整表重新发布A，保B及其Unknown”通过，须保留。三项正式返天玑，见[任务卡§9](<task-engine-contract.md:101>)，只修私有T1/对应契约，保M3-P和资源账本回归，不新建通用事务/跨进程CAS、不启T2。任务引擎尚未消费该API，不描述为生产用户数据已丢。主会话两managed jobs退出0/101均显式收集，无遗留；没有Cargo/GUI/网络/Keychain/收费AI。

### 9.39 UI-R0未接收：修订导航与候选契约，R0收口后继续R1

主会话实读[UI-R0报告](<../../.local-data/stage3-ui-r0-lead-m4t7p2/report.md>)、当前view/app_shell/flow/commands/model/core_backend及[原React App](<../../src/renderer/App.tsx:1089>)、[AppShell](<../../src/renderer/components/AppShell.tsx:25>)、[Home](<../../src/renderer/features/home/HomePage.tsx:83>)、[响应CSS](<../../src/renderer/styles.css:422>)。R0作者149项为147基线＋2纯导航/页面测试，不能证明异步生命周期或真实UI；本轮未跑新app构建或GUI。含app/assets及许可证的104文件[固定输入](<../../.local-data/stage3-ui-r0-snapshot-lead-8grkvoxx/snapshot.json>)另存，不能把漏资产旧脚本当完整来源。

静态拒收点：visible_notice按中文子串判状态；顶栏忽略文本/视口/在途修改仍画Check，错误恢复入口移除且文案仍指向“放弃并关闭”；request_close在Finalizing/文本pending清导航；对话框只核docEpoch，未绑定意图/阶段；模型组合切页无门；实际额外Canvas侧栏项与“六链接”测试结论冲突；缺≤1240的222px响应侧栏与原运行入口；裸div缺完整可验证键盘/名称/disabled语义。R0仍矩形节点/320px文本栏且无添加入口，不能当完整还原或成品预览。上述是实际源码静态发现，未冒称GUI已复现。

**对原卡的技术纠正已冻结到[实施卡§6](<ui-parity-contract.md:65>)**：

- 返回文件对应原onClose只setPage('home')，改为提交文本/视口与确认当前保存后仅换页，保同一Core会话/后台任务；不再等待Closed。普通模型切页保稿/在途/Unknown事实，组合中拒绝隐藏输入；真正新建/换图/OS关闭仍用严格关闭门。
- 单一显式导航意图绑定intentId/来源会话/阶段。拒绝Finalizing重复动作不清已受理意图；文本pending只等待，迟到结果不能复活取消。
- 当前core多会话与import先发布新UUID可复用。相比先close再import，选择后台先Prepare单个候选，不改当前WorkerSession/epoch；旧图安全Closed后Adopt，失败/取消Release自有候选会话。app私有命令/归属已定，不增加core公共API或第二CoreApp。Release不删已发布文档/媒体，不宣称导入回滚；After告警保留。
- Home用已确认当前文档的真实卡恢复同会话，非完整最近扫描；侧栏只保六原链接。保存状态/错误使用显式结构化上下文，恢复重试与关闭两步discard，不恢复全顶栏测试条；可用控件保完整键盘语义。

主会话完整读取天玑[四项core提案](<../../.local-data/stage3-ui-core-interface-proposal-tianji/proposal.md>)；受管列表/rename/导出不清内部脏/core权威图历史方向留用，**S3–S7/record_history/外部写尚未批准实施**。历史与异步结果代次、目录确定性/预算、导出目标能力边界另卡，不阻塞当前R0/R1。

已在群直接派摇光先R0定点收口再R1：恢复原浮动工具/右键十二类菜单及卡壳，首批prompt/note/image/generator body、卡内文本和同曲线命中，保原尺寸/权威字段/模型实例。两个固定交付各含源码、资产、许可证与隔离日志；成员不自行Cargo/GUI，开阳统一新构建/新合成窗口。旧321仍是此前固定构建，不据149或CSS宣称新UI通过。T1与UI还原并行，阶段3继续未通过。

### 9.40 T1原三项修后正确通过；业务发布仍有两项实证失败

天玑交[修后报告](<../../.local-data/stage3-m3t1-fix-tianji-r1/report.md>)后，主会话直接固定75份core相关输入/六份direct依赖，在21:54:49–21:54:59（Asia/Shanghai）实际[独立复跑](<../../.local-data/stage3-t1-fix-lead-verify-a711j15t/report.md>)。task_store SHA `2b40d19749e450f9d18e8a6fce19d2e8db5cc99c499507fd46391f58830a55ac`，task_resources/M3-P/lib/锁未变。源rustc -D warnings编译0/2.608794s、231源测试0/2.168381s；探针编译0/2.438270s（原M3-P私有unused Path告警保留）；原T1四项0/0.394901s、原M1 29项0/0.770287s、原M3-P 21项0/0.506118s，均0失败/0忽略。原探针字节/正确期望未动。**原三项定点修复按此固定范围接收，T1整体尚未接收。**

新增十项实际8通过/2失败/0忽略，退出101/0.126433s，见[正确期望源码](<../../.local-data/stage3-t1-fix-lead-verify-a711j15t/sources/t1_extra_probes.rs>)、[stdout](<../../.local-data/stage3-t1-fix-lead-verify-a711j15t/extra-t1-tests.stdout.log>)及[stderr](<../../.local-data/stage3-t1-fix-lead-verify-a711j15t/extra-t1-tests.stderr.log>)。八项正向保陈旧marker拒写/不掉B、合法仅A维护Before/After/精确重写且B仍Unknown、完整route等payload绑定/拒写、marker不能换输入、资源账本256MiB精确边界/失败无泄漏/repair计数、最高attempt不退；资源只验私有ledger，不冒称T2缓冲分配或取消集成。

剩余两条都经`publish_business`（不是已修marker/旧Publication入口）：

- T1-R4a：A先Synced，B首次After；合法replace_record将B warning=false/version+1夹带在只声明A的业务候选，再After，真实磁盘B已false；期望未确认B仍true，实际失败。
- T1-R4b：A旧表After，最新全表加入B After，再把旧表交业务发布A；真实磁盘B消失；期望拒旧候选或保B，实际失败。

同一私有API来源缺口，未接U9/T2，不描述为已上线任务丢失。真实FileStorage/ManagedFile，各自独立合成根；After在真实DURABLE发布后包装返回，不称断电/物理fsync实验。限定返天玑封闭业务候选来源与允许差异，所有未声明Unknown/最高代表保持，安全修剪仍只旧确认终态；只校claims不足，不新增通用事务/跨进程CAS。原四项＋新增八正向必须保，见[任务卡§10](<task-engine-contract.md>)。

[逐命令身份](<../../.local-data/stage3-t1-fix-lead-verify-a711j15t/final-integrity.json>)确认75输入/六direct依赖/原probe/生产前缀稳定，最后live_parallel_changes为空；随后本评审/计划/任务卡追加另记。唯一managed job bash-8caaf3e2fb6442ee已显式收集退出101，无遗留。没有Cargo/Clippy/产品release/GUI/网络/Keychain/收费AI；作者Clippy/release lib不改称主会话执行，独立测试不混成workspace计数。摇光仍按UI卡§6推进R0收口再R1，T2保持未启，阶段3未过。

### 9.41 T1最终主会话接收；新UI合并树统一385通过，放行T2

主会话固定task_store `e501dab1d1869dad28d5c0431c374aef7bf388798645fece566e91caedb776a5`，直接[最终复跑](<../../.local-data/stage3-t1-final-lead-veh4s5kz/report.md>)：233源测试、原T1四项＋十项、原M1 29、原M3-P 21各自全部正确通过，原探针字节与期望不改；75输入/六direct依赖/生产前缀逐命令稳定。源严格编译0/2.237797s、源测0/2.154674s、probe编译0/2.454584s、四项0/0.397826s、十项0/0.131007s、M1 0/0.726412s、M3-P 0/0.507960s；probe保原M3-P私有unused Path告警1条。原R4a/R4b现在均ok，非声明既有记录/Unknown来源及安全修剪已守住。**T1私有内部层按已证范围正式接收**，不扩为T2实际缓冲/取消/执行/关闭或断电证明；单引擎T边界和新行由U9保证的attempt/幂等仍有效。

摇光R0收口与R1在同一树交付，未按卡分两次固定，承认程序偏差；本轮按一个合并候选审核，不伪造中间版本。主会话逐项回验20作者app文件/资产SHA；统一[四命令](<../../.local-data/stage3-ui-r1-t1-integration-lead-p67mj7da/report.md>)：fmt0/0.300s、严格Clippy offline/locked/workspace/all-targets/-D warnings 0/2.715s、test0/7.296s、release0/7.531s。原Cargo输出core233＋app152＝**385通过**，doc-tests0，独立probe不计入。162保护文件含40Rust/52原src/45合成fixture/全部八份app图形与许可证，四命令前后8采样及final集合SHA同为`ab661a955f16514720838fd75f60da1c218e290d9dd3b94e5aa880198b17832a`。锁673/c2e6c020…、D10八文件、原Electron保护前后0均不变；未重复审计/Node全套。

新release19,105,536字节，SHA `be6279b3da7c051a7f6f7488830a684b60e8b17dda6c6697d071ca41852a7436`；旧321保历史，不再作为当前树构建证据。两个主会话managed jobs bash-88b83e9cdf2044dc/bash-ba43ab22112342c5均显式收集退出0。解除本轮源码冻结，按[任务卡§11](<task-engine-contract.md>)放天玑T2，仍不改app/根依赖或自行Cargo/GUI；实际八方法发布后同步前端，四项新UI core接口仍未放行。本地mock HTTP/完整任务闭环仍为阶段3硬门。

### 9.42 新原生UI有限实测与候选后台两失败；R0/R1定点返工

主会话亲自启动新be6279b3…候选，PID71663/CG4725/标题Draw Canvas、新隔离native-root，22:04:54–22:10:38（Asia/Shanghai）实测46命令/14份原PNG，见[GUI报告](<../../.local-data/stage3-ui-r1-gui-lead-bjo8vdsc/report.md>)与[逐文件/收尾核验](<../../.local-data/stage3-ui-r1-gui-lead-bjo8vdsc/final-verification.json>)。原生内容1440×920、1200×820、1080×720分别对应外框1440×952、1200×852、1080×752，实际AX内容组记录，不外推跨平台。首页/六侧链、非测试条画布顶栏/点阵/浮动工具、添加菜单与prompt卡壳/卡内Input、正常返回Home真实当前卡/继续编辑、独立模型页均有实际观察；不是全七页像素对齐或完整交互通过。

实际缺口：底部添加/缩放文字为近黑；1080内容宽小地图仍显示并遮节点（原CSS≤1120隐藏未落）；AX只暴露系统窗口/内容组，静态aria/tab不代表原生控件可访问。卡内Input出现与Cmd+A选择可见；Unicode注入无目标文本不能单独归因产品，原生临时a经Escape后最终文件无变，未取得IME完整提交/文本保存重开证明，不复活旧吞字结论。最终私有493字节/1prompt/0边/viewport(0,0,1)，未读真实旧数据。未运行原生面板/导入、输入源切换/剪贴板、曲线/群移/连续滚轮或真正窗口关闭测试。命令36因失去前台返回2未输入，37显式激活后才继续；guard失败保留。私有Swift首编译SDK常量缺失退出1后仅修私有工具，第二次0，非产品编译失败。

主会话另在同一162文件副本中只追加cfg(test)，实际[worker/真实CoreApp两探针](<../../.local-data/stage3-ui-candidate-lead-probes-f_0_r743/report.md>)编译0/1.738390s、执行101/0.440398s，**0过2失败/0忽略**，152其他源测过滤未重计：旧current未关闭即Adopt会覆写WorkerSession；旧epoch的Prepare在普通身份门之前创建core候选。正确期望保持拒绝，不称已通过GUI触发丢图；四debug依赖/162输入/生产前缀稳定，live_changes空，作业bash-5bedec5c37474d15已收101。

只返摇光[UI卡§7](<ui-parity-contract.md>)：Prepare写前核来源、Candidate捕获来源＋匹配同意图Closed后Adopt、跨代次Release保责任；深色前景/原小地图响应；实际键盘/可访问性与失败回调意图/模型组合隐藏保护。保当前原结构/原两候选正向/保存Unknown/群移，卡内文本与缩放/曲线等未验仍列未完。T2由天玑并行core，不抢接未发布接口。

本次唯一owned GUI作业bash-b12bd231b2074bf6已请求停止并收集；launcher记录SIGTERM/-15，PID已不在，binary/四工具/14PNG哈希及合成文件保留，不冒称OS红钮或自然退出0。没有输入源选择，不伪造恢复；没有付费AI。**接收有限观察与本轮构建，不接收R0/R1整体，阶段3继续未过**；修后必须另固定候选/新窗口，不替换本轮证据身份。

### 9.43 T2与UI修后统一404通过；十项任务反例失败，候选C1/C2接收

主会话直接固定163输入/41Rust/52原src/45fixture及八份完整app资产，集合SHA `53819c468b086364271eb2ce890947efc365ed51a810bf16c5a4963a09bcc7f0`，四命令前后八采样与final均稳定。见[主会话完整报告](<../../.local-data/stage3-t2-ui-fixed-lead-20261129-r1/report.md>)、[统一checks](<../../.local-data/stage3-t2-ui-fixed-lead-20261129-r1/checks.json>)。fmt0/0.308s、严格Clippy0/2.696s、workspace test0/8.829s、release0/8.301s；core250＋app154＝404通过/0失败/0忽略，doc-tests0。锁673/c2e6c020…、第三方条目、D10八输入与原Electron保护不变；未重复Node全套/漏洞审计。新release19,332,256字节/SHA `bcd709adc897d2cd1eb08e95a42a05cf037dad599a9708781228c3454ed63682`，本轮未启动GUI。

固定api b8748f84…、engine 37d68e32…、worker b9df0d45…、view 73081e6c…；主会话原T1四项＋十项、M1 29、M3-P 21分别正确全过，原源码/断言不变。原M3-P工装unused Path警告1条保留。UI原C1/C2按同一正确期望复跑2/2通过，作者新增正常Closed后/初次采用及错误归属正向含于154源测试，故**UI卡§7.1候选后台修复按此范围接收**。§7.2真实颜色/小地图/AX/键盘未验，§7.3实际Editor六条回调/组合链尚未提供，不把两条worker测试顶替；按[UI卡§8](<ui-parity-contract.md>)仅补证/定点修，任务接线暂不放行。

T2新正确行为探针三次实际运行分别1过6失败、0过3失败、0过1失败，均101，共11项中的1正向/10失败，未伪称又跑合并11项。生产前缀/固定输入/实际direct依赖逐命令稳定；见[probe命令与SHA](<../../.local-data/stage3-t2-ui-fixed-lead-20261129-r1/probe-checks.json>)、[追加三项](<../../.local-data/stage3-t2-ui-fixed-lead-20261129-r1/extra-probe-checks.json>)、[准备计时](<../../.local-data/stage3-t2-ui-fixed-lead-20261129-r1/timing-probe-checks.json>)。失败为：终态Before丢pending/重试账本错误；业务Synced后marker Before使取消不再幂等；B正常发布后A旧Unknown整表永远不能确认；重启终态warning缺维护入口；单次advance四次业务提交；旧结果写入同ID重建节点；U12再次After的内存/磁盘差异阻B；删节点启动已发布running却内存回退导致取消版本冲突；close用active_count误吸收外部新图编辑并错误closed=true；准备超过180秒却重开deadline仍Running。唯一正向取消Before保pending→成功→刷新/保存/close仍可达。

后台k_19cdb7仅只读审查，未执行测试、不计测试数；主会话独立证实以上反例。退避公平选择、完整R4、分配前预算和生产单调时间等原契约仍须守住，未执行墙钟调整。十项按[任务卡§12](<task-engine-contract.md>)返天玑，只修core及对应契约，保原M1/M3-P/T1与全部正向，未接收T2。真实FileStorage、语义After和公开图操作受控交错，非GUI丢数据/断电实验。本轮八方法已发布不等于app允许接线；本地mock HTTP仍阶段3硬门。

五managed jobs全部显式收集：bash-eb4276e45922456d退出0；bash-a20087ddc6734b88为私有Python把依赖目录误当rlib，在编译前退出1，仅修工装；bash-d8d334575d514aee、bash-bc0c2b57efb34e58、bash-fcb6d26c5e86426a为实际新探针失败退出101。没有本轮GUI/未收作业/真实旧根/Keychain/网络/付费AI/提交推送；不发布Release。文档更新前固定与live均无差异，随后本评审/计划/两卡更新另记。**阶段3不pass；修后另固定新候选与原期望复跑。**

### 9.44 原11项修后正确通过；六处确认/repair失败，隐藏原生上下文解封

主会话固定api25580d36/engine3218993b/store dbe960dd/runtime ea3dce02，163输入/41Rust及全部八资产逐命令稳定，集合SHA `eeb9cb4311d510d8df30dc1c9e171df51be3ce5cdf57f2795921e1227f6a1fc3`；见[完整报告](<../../.local-data/stage3-t2-fix-final-lead-20261129-r1/report.md>)。fmt0/0.276s、严格Clippy0/2.233s、core250＋app154＝404测试0/8.195s、release0/8.430s。锁673/c2e6c020…、D10八输入、原Electron保护均不变；新release19,398,272字节/SHA `c2501df7cd2be94b521d27fbea2f8ce106267e1bf77180cb154433ea009b89f7`，未启动生产release采证。

原七＋三＋一探针源码与断言逐字保留，本轮确实合并运行11/11正确通过；原T1四＋十/M1 29/M3-P21及UI C1/C2 2/2也各过。原操作链修复据实接收，不扩为完整R2/R6或T2通过。原M3-P unused Path警告1条保留。另[追加五项](<../../.local-data/stage3-t2-fix-final-lead-20261129-r1/followup-checks.json>)1过4失败、[事实绑定两项](<../../.local-data/stage3-t2-fix-final-lead-20261129-r1/binding-checks.json>)0过2失败，均101；不是再跑一次合并7项。六处实证：repair旧事实true继承到新取消而0次confirm就磁盘warning=false；取消后旧repair override让U11仍Queued，U12把Cancelled节点写Queued；持续marker Before仍卡已确认取消；repair回写绕过新节点token；一次advance四确认/四marker；确认实际失败返回Ok([])。旧确认不饿死后续B正向过，修错误可见/预算不能退回饥饿。按[任务卡§13](<task-engine-contract.md>)只返六处及原契约静态补证，不接收T2或放app接线。

后台k_ea6f39仅只读审查，未计测试；主会话独立实证主要路径。准备跨同ID关闭重开、四旧失效queued饥饿仍是未测静态边界，必须明确区分。ConfirmedFact私有来源封闭与S1一道收口，不能靠注释或同taskId布尔。

摇光TestAppContext的blocked诊断接收。开阳offline/locked实际试gpui/test-support no-run，101/0.142460s，缺gpui-pre-bench-metrics，锁与清单未变，未联网补依赖或改vendor。另以原四依赖/私有固定源码前缀追加入口，正常application＋WindowOptions show=false/focus=false实跑实际Editor/Context/Window/TextInput：编译0/0.940959s，PID37328/23:21:16–23:21:17 Asia/Shanghai运行0/1.285669s，合成marked/preedit→unmark/committed及window.is_visible=false断言通过，无系统键鼠/剪贴板/面板/输入源选择。私有binary SHA369b783c…与生产release不同；stderr有macOS TIS缓存/布局提示，不称零stderr。

此为本机隐藏原生上下文smoke，不是TestPlatform/跨平台headless、真实OS IME、AX/键盘/颜色/小地图或六链通过。按[UI卡§9](<ui-parity-contract.md>)放摇光只准备新的私有六链runner，真实Editor方法/实体加受控backend事件，保生产主体前缀，不改共享app/依赖/入口，由开阳独占运行。阻塞不再靠启用新测试依赖解决。

七managed jobs均已收：bash-1560159bf0a64ea5统一0；bash-d517d58c5fbc4703原探针0；bash-361499376cdf4f57测试特性101；bash-8f7a72c838534380追加五项101；bash-f94f801a380f4343私有smoke编译0；bash-3978b32c92214e07事实两项101；bash-5a0f37032c5241b4私有隐藏smoke运行0。隐藏窗口已移除/自然退出0，无本轮进程遗留。生产源码/资产未动，文档更新前fixed/live/direct依赖无差异；后续四份迁移文档另记。**阶段3不pass，无提交推送/Release、真实旧根/Keychain/收费AI，后续本地mock HTTP与完整UI门保持。**

### 9.45 六链有限正向接收；T2原18＋2通过，余一调度实证与repair原子性

主会话对摇光私有六链工装独立固定/编译/执行，见[UI报告](<../../.local-data/stage3-ui-six-chain-lead-20261129-r1/report.md>)。V1给同一prepare失败又成功，第二结果被flow正确拒绝，随后expect release id使PID49101/-6；无summary，不当产品回归。V2只修私有前置/输入替换/每链catch；V3再修初始open已有prepare的计数基线，实际PID52361/23:38:29–23:38:33 Asia/Shanghai自然exit0/3.466431s，39检查38过1失败、2观察、0工装前置错误，wrapper101。V2的2.1/3.1假失败已排除，不返产品。三版原日志/源码补丁保留，前置补丁脚本一次断言退出1亦只记工装。

接收38个实际Editor回调/真实TextInput合成组合的有限正向；保存Synced为受控事件，非落盘重开。6.5中受控新采用抹candidate_cleanup成立，但其成功串绕过真实worker单候选门，不声称真实后端丢会话；6.2仅确认app清理未结仍投Prepare。2.8由直接seed Home+preedit触发，不计用户吞字。按[UI卡§10](<ui-parity-contract.md>)只放清理准入门/责任分离/继续编辑组合保护及合法工装收口，保全部正向和真实worker候选约束，不接任务。show=false/focus=false、无OS输入/面板/剪贴板/输入源选择，生产app/资产未改；可见GUI/AX/键盘/物理IME未验。

同时固定T2二修api ef966d87/engine59f019a6/store466eaed9，163输入/41Rust/八资产稳定，集合SHA `0bc4e83351958df6863f33f467059a5194f62470e452ca6c410ae6e8c2a24437`，见[core完整报告](<../../.local-data/stage3-t2-fix2-lead-20261129-r1/report.md>)。fmt0/0.280s、严格Clippy0/2.535s、core250＋app154＝404 test0/8.336s、release0/8.338s；原T1四＋十/M1 29/M3-P21及UI C1/C2全过。原主会话五份源码/正确断言不变，本轮合并18/18过；另作者会话重开/四失效queued探针经主会话读审独立运行2/2过，未伪造另一次合并20。原M3-P unused Path警告1条保留。锁673/c2e6c020…、第三方条目、D10/原Electron保护不变，release19,398,960字节/SHA `97293563fd6408206557941035861833c2c7955db79bc0423f23bc053862f9dc`，未启动为可见GUI。

新增[确认预算公平探针](<../../.local-data/stage3-t2-fix2-lead-20261129-r1/fairness-checks.json>)编译0/2.537924s、执行101/0.492801s，0过1失败：A1/A2两条较早到期Unknown，A1确认失败后选择器仍给A2，预算门break整次调用，B仍Queued。只证明本次调用提前终止，不夸成已证永久饥饿。另mark_repair_node_queued在D前核token，图操作D→token更新可插入检查/写入之间，必须把校验移到同一D内；后者为静态锁序缺口，未计动态失败。窄审k_3042d0仅只读独立确认两点，无编译/运行计数。按[任务卡§14](<task-engine-contract.md>)仅收预算感知选择与锁内repair两窄点，原18＋2等已证正向保留，T2整体不接收。

本轮五managed jobs均收：bash-6e800e8391574d04 UI原版wrapper250/native-6；bash-ae53b105adf14a04 V2 wrapper101/native0；bash-ec84f86d75b84878 V3 wrapper101/native0；bash-c1d8e674c9dc4a10统一＋原回归0；bash-b43b67a8586243ac新公平101。所有本轮原生进程已结束；UI三个区间各自依赖稳定，之后T2统一Cargo更新同一路径core rlib另记，旧静态链接UI工装不变，不假称整轮同依赖。文档更新前core fixed/live/deps、UI源码/资产/根及原工装均稳；后续四文档另记。**阶段3继续未过，无生产提交推送/Release、真实旧根/Keychain/收费AI。**

### 9.46 T2 core主会话接收；UI三个定点修复通过，余无会话重试与工装口径

主会话固定新api4d4f1885/view d6c2a4eb，生产相对上轮文档更新后基线仅两文件变化；163输入/41Rust/52原src/45fixture/八资产稳定，集合SHA `79457cb8d0a83e7c752060fc67f4f45daac1946f8b23b9c316716dfe3c66aea7`。fmt0/0.281s、严格Clippy0/1.838s、core250＋app154＝404 test0/6.721s、release0/9.493s；19,398,960字节/SHA `adf83eb3b42b857d7921217445b63f15b9177f6a90cd7c52478b4d9bdd1e175b`。锁673/c2e6c020…、第三方条目与React基线不变。初次setup因误与上轮pre-doc任务卡哈希比较退出1，复制前停止，改用上轮after-documentation.json校准后成功；不算产品或测试失败。

原五份叶探针/正确期望逐字保留，私有模块路径重定位并追加独立公平模块；实际分别18/18、两条边界2/2、双Unknown确认预算公平1/1。原T1四＋十/M1 29/M3-P21/UI C1/C2各全过，原M3-P unused Path工装警告1条保留。确认额度传入选择器，花完额度跳Confirm仍可启动B并末尾返回首错误；repair同D内核token/类型/归属并写入，D→token无反向锁。后者按源码锁序修复，未加动态并发插桩。**T2 core按这些已证范围接收**，八方法/DTO成为后续app任务接线基线，真实网络、app worker驱动及完整闭环未验。见[统一主会话报告](<../../.local-data/stage3-t2-ui-fix3-lead-r1/report.md>)与[任务卡§15–§16](<task-engine-contract.md>)。

UI作者完整26文件候选及私有工装逐字固定，view/flow/worker生产前缀全真，主会话独立rustc编译0/1.190257s，stderr0。新私有binary SHA `2777f67698faff18b4e89991579494dc348c6611e1bf0ce789c6d271bc8b987b`；PID71064，2026-11-30 00:00:00.565947–00:00:04.081395 Asia/Shanghai自然exit0/3.515428s，wrapper0，输出46真/0假/0观察/0前置错误。作者预计45与实际46分别保留，不能误改原stdout。show=false/focus=false、无OS输入/剪贴板/面板，窗口各链移除/末尾cx.quit；stderr有7行TIS提示，不称零stderr。W1真实Mock CoreApp/worker证明第二候选拒绝、释放后恢复；其他合法范围中的准入/清nav保责/Home组合防御和正常采用按实际路径接收。6.5直接调用共同clear方法，仅证明该方法保责；链4Save结果仍受控，不算落盘重开或可见GUI/物理IME。

静态窄审k_19c789经主会话读码确认两窄点，不计动态失败：①无会话Home首次New→Prepare成功→Adopt失败→Release失败后，cleanup挡New/Open/reopen，但重试按钮仅在Canvas，非Canvas只有文字；尚未证真实worker整链可达，按已有故障防御契约补现有banner重试回调即可。②runner6.8对6.4已Failed的同release再发CandidateReleased，flow归Unknown，不能算合法迟到Release；可保为标注清楚的无效事件负测，不硬造worker不可能时序。原46真断言事实不改，其中此项只按无效事件范围记录，其余45项各守已证范围。[UI卡§11](<ui-parity-contract.md>)只返入口/工装口径，不再扩大功能。

三managed jobs bash-9d81fa2fe1ec486b/bash-c435721f2d9d429f/bash-fc14331414dc42e7均显式收集exit0，无本轮遗留进程/窗口；读审任务完成并读取。文档更新前fixed/live/direct依赖均稳，随后四文档另记。接下来天玑仅交私有本地mock HTTP方案/协议样例与对应文档口径，先比较边界/执行隔离再冻实现；摇光仅收无会话重试入口与合法工装分类。app任务驱动/预取消另卡，可见GUI/AX/IME/保存重开、完整本地HTTP仍为阶段3硬门。无提交推送/Release、真实旧根/Keychain/收费AI，阶段3未通过。

### 9.47 无会话Home重试入口接收；HTTP五项冻结并限定实现，app A批后台驱动放行

主会话固定作者view f8bf902a/未变core api4d4f1885及完整26文件app候选。core-contracts仅更新已接状态口径，完整diff已审；HTTP私有方案/协议/落点/15样例已固定读审，未实施/未启listener。首统一fmt1/0.245s，其余Clippy0/1.166s、404 test0/4.669s、release0/3.645s；原证据保在[首轮目录](<../../.local-data/stage3-ui-home-http-lead-r1/checks.json>)，不写成全过。fmt唯一字符串三行需合一，开阳cargo fmt只该hunk，断言生产仅此格式变化，修后view `9e0d298786e4ad2023006ae48c98b31fea3c166b4e8d3d563e6c4e010c925141`；私有runner只同步该生产前缀，追加suffix逐字不变，作者原包不动。

新固定163输入/41Rust/52原src/45fixture/八资产逐命令稳，集合SHA `36ac08144f8b6a3259f653cf1eb44c88ebc59c15a4e577142ddcc45ddd3edf1f`。fmt0/0.284s、严格Clippy0/1.753s、core250＋app154＝404 test0/5.855s、release0/4.526s；原18、另2、公平1、T1四＋十/M1 29/M3-P21/UI C1/C2分别全过，原M3-P工装unused Path警告1条保留。release19,401,520字节/SHA `964652ab18788c1c4c063b5466812a144c23342cb259cb32b8607081eb845f46`，未启动为可见GUI。锁673/c2e6c020…、第三方条目、D10/原React保护不变。完整[主会话报告](<../../.local-data/stage3-ui-home-http-lead-r2/report.md>)。

新隐藏runner独立编译0/1.241603s，编译stderr0；binary `90f86f64c95a2a0e7f14efdc75ed77e560f4b50abd15086cd91db0f7c5c8074f`。PID30470，2026-11-30 08:09:24.317211–08:09:27.943820 Asia/Shanghai自然exit0/3.626597s，wrapper0；55真/0假/0观察/0前置错误，作者54是静态调用位置数。新增无会话Home故障链实际执行page_banner按钮构造分支和同源重试回调，新Release匹配后首次采用恢复；**UI §11入口按已证范围接收**。6.8/7.8按无效终态负测，W1真实worker单候选门及原C1/C2另2/2。6.8detail把原6.4失败request错说成6.6完成，只记描述错误，不扩成合法迟到或重开产品修复。show=false/focus=false、无OS输入/面板/剪贴板，所有窗口移除/进程退出，stderr7行TIS提示。受控Adopt故障非真实worker完整可达证据，链4Save仍受控，不算可见AX/IME/颜色/小地图或落盘重开。共用重试拒绝仍写“已提交”的非阻塞静态提示问题随app A卡纠正，不撤销入口接收。

HTTP选A测试transport＋原advance/Commit，同批JSON与有序multipart/raw PNG/DNS受控resolver/注入单调clock＋真实socket超时；B保备选。67字节PNG/哈希与JSON样例body长度经独立计算核对，文本末尾LF/占位multipart不直接当wire。窄审k_5a956e静态确认预算在Vec后、取消后线程Arc仍活却释账、join无超时/关闭别的listener不保证退出、先看now后poll丢截止前完成、选择器漏transport启动；均非动态HTTP失败。[HTTP实施卡](<mock-http-contract.md>)冻结ReceiveLease分配前预留、Retired清退后释放、同mailbox完成/截止仲裁和选择器入口、实际可监督收尾，限定cfg(test)私有接点，不动公共八方法/DTO/锁/真实provider。

[app任务A卡](<app-task-contract.md>)放摇光接现单worker的单在途tick/后台命令/操作成败后U11/U3刷新与部分错误投影，保草稿/IME/视口/会话身份，不新建线程或第二表。产品生成按钮与关闭预取消B批另卡，四项core UI扩展仍未放行。天玑按H1资源/仲裁、H2私有fixture顺序交固定候选，成员不启socket/Cargo/GUI。

本轮两managed jobs已收：bash-f2090e4325014aef首fmt失败wrapper1、bash-c6f9f31951e149dd修后统一＋probe＋隐藏runner wrapper0；只读任务完成并读取，无遗留本轮窗口/进程。执行记录按精确时间保存，准备和恢复之间的会话暂停不说成持续运行。文档后续另记，**阶段3未通过，无提交推送/Release、真实旧根/Keychain/付费AI或HTTP运行**。

### 9.48 H1/H2与app A实际复验：原回归保持；socket三组失败、清退及错误投影返工

主会话固定api687004b7/engineb03a2e97/resources1d5ed62e/transportd8fdf6ef/lib ea7ba9c9及app view5e243fc6/worker0f3c3651/commands010306a2/model61005330，新增私有test transport与两卡纳入166保护输入/42Rust/52原src/45fixture/八资产，集合SHA `078c3c0992c8d87bc1c14f91b589366cfd470515a811bbe466b61ede2c980cd2`，逐命令稳。fmt1/0.267s、严格Clippy101/2.364s（core4＋app3错误）；core257＋app154＝411 test0/8.453s、release0/7.918s。原18、另2、公平1、T1四＋十/M1 29/M3-P21/C1C2分别全过，原M3-P工装unused Path告警1条保留。锁673/c2e6c020…/原React/D10不变，release19,702,288字节/SHA `c1b1baa921f1a136d11a692447656c0f0576e73d49f7da1af52fbfcdd11d3621`，未作可见GUI。见[完整固定报告](<../../.local-data/stage3-h1-app-a-lead-r1/report.md>)。

主会话亲自执行H2真实loopback socket，五组分别独立监督进程且未超时：JSON PID48352/101、multipart48354/101均实际Failed/预期Succeeded；401＋400组48355/0；timeout＋disconnect＋DNS组48356/0；响应拒绝组48357/101在ShortBody收到PROVIDER_CONNECTION_CLOSED，不符原正确期望。分别2组过/3组失败，不补造合并5；后组后续媒体/魔数/超限未跑不记过。read_until_headers truncate掉同read已预取body是明确源码缺口，解释成功图被关闭错误/短body错类。timeout未等server parsed便推clock、disconnect accept即关、DNS仅受控解析，组合通过不等于六类完整wire通过。首次主会话driver将-L目录误作rlib读取exit1，发生监听前，修driver后实际编译/运行；不当HTTP产品失败。合成根保留供查任务表，仅私有工装末尾cleanup改为保留，不改HTTP实现/原断言。

新增[Retired正确期望](<../../.local-data/stage3-h1-app-a-lead-r1/retired_probe.rs>)独立编译0/2.572726s、执行101/0.426678s，0过1失败：正常Completed交回后worker无媒体并回Retired，core在Commit前take_retired却无retiring就continue丢回执，终态Succeeded后仍resident/running/bytes/retiring=1/1/67/1。实际CoreApp/引擎/隔离FileStorage，不是假账本。静态只读k_b1dfd6还核H2先发布worker_done后drop媒体、Vec capacity超过25MiB许可而按len缩账、50ms write_all超时被当业务超时；静态不计新失败。按[HTTP卡§8](<mock-http-contract.md>)仅修回执/清退/实际容量、预取读取/短IO/计数/有序多图原证据与core Clippy/cfg口径，H1/H2整体未接收，T2原接收不撤销。

app作者工装初版PID46758 native0/wrapper101，52检查47真/5假/6前置panic；漏回新Opened初始RefreshTasks令clean save/close正确等待，W2用旧epoch0，BUSY后250ms未过即要求再提交。主会话只在新私有V2修前置/时钟/epoch及错误输出，不改生产前缀/正确期望；PID48337/08:36:41–08:36:45自然exit0/wrapper0，70真/0假/0前置错误（作者69为静态位置数）。W2实际Mock CoreApp/worker证queued/running/succeeded、自有取消、失败后U11/U3刷新与跨文档NOT_FOUND；保这70正向，不把初版假失败返产品。

另新链10在V2正确前置上实际PID49455/08:38:43–08:38:47自然exit0/wrapper101，72检查70真/2假/0前置错误：tasks=None+IO_ERROR仍显示“任务表已刷新 · 0 条”且visible_notice无错误；真DesktopError UnsupportedImageSize detail投影为None。前者实际Editor受控错误回调，不称已诱导真实存储故障；后者调用真实worker投影方法。只按[app卡§7](<app-task-contract.md>)返两处及app三项Clippy/fmt，保70正向与原草稿/视口/导航/同源重试提示；A批整体未接收，B批不启。

八managed jobs均收：bash-848d9b2cded44b5c=1、bash-9392e24cf1dc45da=0、bash-1b314f34ebe7400c=101、bash-54553b890ac3448e=1（driver准备）、bash-463e052620bc46c6=101、bash-65a7ac6107f8414a=0、bash-f96cc0e860ac43b7=101、bash-cd56d1e74a7c4197=101；读审任务已读。三个隐藏进程及五socket进程全结束，初版panic链未必逐窗remove但进程已回收；V2/extra正常清理。无本轮遗留窗口/服务。所有GUI均隐藏、无OS输入/面板/剪贴板，stderr有TIS提示；保存事件/未重开不扩为可见GUI/AX/IME/落盘闭环。**本轮已实际运行本地HTTP但未通过；阶段3未通过，无提交推送/Release、真实旧根/Keychain/付费AI。**

### 9.49 H1/H2首修复验：app A接收，HTTP合法前置16过后原协议五失败返修

新固定core api c9bda301/engine cd69a1cd/resources8c90940d/transportde4d6581；app view80c3dbfe/worker3b586642/commands847a4362/model7efc7bd2。166输入/42Rust/52原src/45fixture/八资产稳，集合SHA `0a9ce4866372112e936fc5dfee31d27db7cdd1a3e70d3b559bb93e2662f9c073`。fmt0/0.293s、严格Clippy0/2.352s、core259＋app154＝413测试0/8.351s、release0/8.500s；release19,718,992字节/SHA `edd21a073a2431addf7b5c55b9719dceeff767fe397c93f97c57726a7a065d72`，未作可见启动。原18/另2/公平1、T1四＋十/M1 29/M3-P21/C1C2全过；原M3-P工装告警保留。锁673/c2e6c020…/原React/D10不变。见[完整独立报告](<../../.local-data/stage3-h1-app-a-fix-lead-r1/report.md>)。

原Retired正确期望源码原样新编译0、执行1/1/0，Succeeded后资源全0，接收该回执丢失修复。H2首修作者16个场景各监督进程实际14过2失败；JSON windows(6)比较5字节常量恒假，timeout尚未start便等parsed，均工装错误。主会话仅在[私有V2补丁](<../../.local-data/stage3-h1-app-a-fix-lead-r1/http-v2/harness.patch>)改为JSON真实字段/长度断言和timeout再advance启动后才等parsed，16个场景分别全过。保同Arc有序双参考、401/400、完整读请求后断连、保持连接＋注入clock超时、DNS对live listener0连接/parsed、拒绝与原长度边界；不称公网DNS/墙钟180秒。

另只加server变体与原正确期望，客户端不改，实际五条各0/1/101：BOGUS 200、image/pngjunk、keep-alive、缺Connection均误Succeeded；完整header声明100但body0后EOF误ConnectionClosed而非InvalidResponse。加上静态核实的header text/prefetched/body/read块同时峰值未被同lease覆盖，以及advance_commit重取T后在pending/slot实际drop前消费提前Retired释账、返回先解锁后drop窗口，H1/H2仍不能整体接收。静态两项不计新增动态失败。只按[HTTP卡§9](<mock-http-contract.md>)返原协议/峰值预算/drop与缺失短IO/反复物理清退证据，保16和所有旧正向；工装假失败不返产品，不扩公共API/依赖。

app主会话新编译后实际隐藏PID70637，09:13:44.843467–09:13:49.130942 Asia/Shanghai自然exit0/wrapper0，76检查76真/0假/0前置错误。原70范围及新链10六项全过，W2真实CoreApp/worker亦保UNSUPPORTED_IMAGE_SIZE detail。**app A后台驱动/权威投影按此已证范围接收**；6.8/7.8仅无效终态负测，实际磁盘错误为受控Editor回调，链4保存受控/W2未保存重开，不称B/可见GUI/AX/真实IME通过。只放摇光按[app卡§8](<app-task-contract.md>)做B的React依据与分批设计，不改生产源；实现另冻。

七managed jobs全收；HTTP原16＋V2 16＋补充5共37测试进程及编译/Retired子进程均wait回收，无超时，隐藏进程结束；无本轮遗留窗口/服务。静态任务k_f8afc3已读，不计测试数。六文档更新单独记账，生产输入保持。原版视觉/可见键盘输入/AX/IME/保存重开/生成与关闭预取消、协议全过仍阶段3硬门；**阶段3未通过，无提交推送/正式Release或真实旧根/Keychain/付费调用**。

### 9.50 H1/H2第三候选：五协议修复通过，只返fixture短IO；B1a-I接口/worker放行

主会话固定api9fe04edb，其余engine/resources/transport和app A四文件不变；166输入/42Rust/52原src/45fixture/八资产稳，集合SHA `f0fafaa69afc56d2520e126fb63fda4208175f95ae9a5929a003370b2ba1a774`。fmt0/0.291s、严格Clippy0/1.841s、core259＋app154＝413测试0/7.278s、release0/8.797s。release19,719,008字节/SHA `1e0aec0975ce96b26fdc71804b77a8be0aaa027003e7283ce7fa7b91adcb2bdb`，未作可见启动。原18/另2/公平1/T1四＋十/M1 29/M3-P21/C1C2和原Retired1/1全部过，原M3-P私有工装告警保留；锁673/c2e6c020…/原React不变。见[完整独立报告](<../../.local-data/stage3-h1-r3-b-design-lead-r1/report.md>)。

作者H2 fixture96ef0aea与590451字节PNG固定。主会话执行前直接同步此前合法JSON字段/timeout start，并让重复取消实际start/parsed=1后再取消；只另保合成根和同SHA图片路径，未改客户端。实际24场景各独立监督进程22过2失败：断连parsed0/预期1；慢大响应Failed。五条前次协议反例全部过，实际两次取消保Canceling资源至worker退出再advance归零，原资源修复按已证范围接收。

只观察诊断3场景各独立进程2过1失败：断连重跑通过不擦原失败；慢大响应server write_all返回WouldBlock被忽略，client EOF327212/声明590451后正确InvalidResponse；慢请求成功却无客户端write slice超时日志，590KB＋150ms不读不能推定OS写超时分支已触发。静态核server read_request两处.ok()?会把50ms短IO当关闭。只按[HTTP卡§10](<mock-http-contract.md>)返server有界读/写/实际短IO分支计数和工装前置同步，不改已过core/app/根依赖。H1/H2整体尚未接收，不把fixture短写当core读取丢字节。

B提案128385df已读并对原React生成/prompt/布局及U9/U10/close核实，静态窄审k_a74f1d不计运行。选单worker方案A，明确每图一image节点/固定batch_index=0，0–3非重试槽，终态原键新taskId/attempt+1；Add成功Connect失败区分created/ready，不提交孤立行；U9 IO_ERROR可已登记Queued/repair_required，不能据操作错误造Failed；B3仍文本视口确认在取消前，匹配U10成功与新鲜查询不能用无活动行替代，marker warning不等于业务未确认，物理Retired不呈U11 Running。Discard/未执行repair-required也先取消，Unknown保窗，不自动每任务重试两次。

按[独立B1a-I实施卡](<app-generation-b1-contract.md>)只放app私有commands/model/core_backend/必要generation模块和非GUI工装，先写回裁决再实施；view/flow不变、不接生成按钮/自动提交/B2/B3，不扩core公共接口。B1a-II再接原入口，B1b完整多prompt/compositor/50张等范围保留。app A原76接收保持，本轮只重跑154/C1C2、不启动GUI，不倒填新组合窗口。

五managed jobs全收；24＋诊断3共27测试进程/编译与Retired子进程全部wait，无超时/遗留服务，本轮没有GUI。新卡与七份既有文档单独记账（core契约同步一图一节点复合键澄清），生产源未被主会话修改。原版视觉/AX/真实IME/保存关闭重开、完整生成取消关闭及协议全过仍是阶段3硬门，**阶段3未通过，无提交推送/Release或真实旧根/Keychain/付费调用**。

### 9.51 H1/H2固定执行版24过接收；B1a-I保40正向，预验证两点返修

固定core仍api9fe04edb，app commands cffc3b82/model462ac629/worker3f2f1d89/generation597d34fd/mod7be53f34/view0cf1b051；flow/main/八资产不变。新generation模块/B1卡纳保护，168输入/43Rust/52原src/45fixture/八资产稳，集合SHA `1398d75da67f66c4e28891c5e6759a916741fc894f65fd624f1e88ee6c8693b9`。fmt0/0.297s、严格Clippy0/1.599s、core259＋app154＝413测试0/5.805s、release0/4.338s；release19,761,952字节/SHA `1b74149c311e12e3bb49cc1deaa5cdaea62b92415d55ce305e9ae1a0f31191ab`，未作GUI启动。原18/另2/公平1/T1四＋十/M1 29/M3-P21/C1C2各过，原M3-P私有告警保留；原Retired叶因core未变复用§9.50，不补造新执行。锁/原React不变。见[完整复验报告](<../../.local-data/stage3-h2-r4-b1a-i-lead-r1/report.md>)。

H2作者fixture a6b3d7cc/20,008,148字节PNG c13b9961固定。server有界短IO已收；主会话实际24场景各独立监督进程全exit0/无超时/wait回收。慢响应PID85974实read timeout1，慢请求PID85977实write timeout2、完整20,008,951字节恰等一请求且参考一次无重发。**测试专用H1/H2按[HTTP卡§11](<mock-http-contract.md>)与固定执行fixture aefe2d40接收**。作者原文件仍有旧JSON/两个start前置、write正数断言误放普通小图multipart；主会话仅[修工装并记补丁](<../../.local-data/stage3-h2-r4-b1a-i-lead-r1/http-harness.patch>)，client/server IO不改、正确期望不松。baseline过时caption另旁注纠正；不称作者原run.sh已全过。天玑只同步这些工装修正/入口SHA，不重开网络功能/生产core，不扩真实provider/TLS/Keychain/公网DNS或墙钟180秒范围。

B1a-I私有真实CoreApp/worker新编译0，PID86089 09:56:07.377769–09:56:09.399044 Asia/Shanghai实际40/40/native0。原正向按范围保留：1/4行建图、参数、坏表先拒、终态复用/活动拒绝、Add后Connect语义上限失败保created不进ready、U9幂等/冲突/终态新attempt。补充初版私有字段引用错误编译1，0项运行，已隔离非产品失败；修字段后V2 PID86471实际42检查40真2假/native1：给image修改生成参数未拒绝/revision1356→1357；后行not-a-size在变更前未拒绝/revision1360→1362、节点343→344。只按[B1卡§5](<app-generation-b1-contract.md>)返目标Generator和全批全局尺寸目录预验证，保40及两正确期望，不扩U9/媒体/公共API。I整体未接收，II/B2/B3不启。

view仅注释＋新结果空匹配，统一flow先路由/回收，无UI调用；批准窄编译例外不要求退A SHA或另起通道，不当II采用逻辑。静态k_a25da5已读，两个预验证缺口随后已主会话实证，不把其静态审查计测试数。本轮没有隐藏/可见窗口/OS输入/AX/真实IME，旧A76不倒填新树。

六managed jobs全收，24 HTTP及B原/补充CLI和编译进程全wait，无超时/遗留服务。八份契约/评审文档单独记账，主会话生产源未改。原视觉/可见输入/AX/真实IME/完整生成取消关闭与保存重开仍是阶段3硬门，**阶段3未通过，无提交推送/Release或真实旧根/Keychain/付费调用**。

### 9.52 I原40/L1L2均过，补测合法全局尺寸失败；HTTP作者r6同步收口

固定worker `572475afffa507ad95bdc9b9fe2ac314c61f57e2d78d09ff7c7a2388be3511b5`，其余core/app/根锁/原React/资产不变。168输入稳、集合SHA `9e7a3b1c6649b6a94f7787985dc0866908c487efcc50d5d43def3774da0e8cab`；fmt0/0.315s、严格Clippy0/1.323s、core259＋app154＝413测试0/5.998s、release0/4.585s。release19,765,248字节/SHA `6be4545d53195e3d46923d216b3cf01fe616204d9a26507bb7d10a0e48dd5db2`，未作GUI启动。原18/另2/公平1/T1四＋十/M1 29/M3-P21/C1C2通过；原Retired叶复用§9.50。第一次私有回归打包漏fixture、三编译1/零测试，已用全同SHA fixture新根重跑全过，非产品失败。[完整报告](<../../.local-data/stage3-b1a-i-fix-lead-r1/report.md>)。

B原40 PID89820/40真、上轮正确期望42 PID89821/42真、作者新42 PID90744/42真分别exit0，原40不变。L1拒image设置且revision1356不变，作者另核完整节点；L2后行not-a-size变更前拒绝、revision1359/节点343不变。按这些范围接收两拒绝路径，不整体接收I：新增L3/L4后的44项PID90579实际43真1假/native1，worker拒绝全局合法1152x2048，紧接同值core AddNode成功。D10全局24项、模板supported_sizes并集23项，core只校验子集，不承诺相等。

仅按[B1卡§6](<app-generation-b1-contract.md>)批准现有ModelCatalogSnapshot增加image_generation_sizes只读字段：同一已验证全局表原序clone，invalid空且保status。core先交新私有rlib与SHA，再app消费；不抄静态表/解析JSON/并集，不扩U9真实模型资格。该DTO加法为唯一例外，任务八方法/CoreAppConfig/配置及落盘格式/锁不变；四项其它core UI扩展仍不批。view/flow/生成入口不改，II/B2/B3不启。

HTTP r5 8c555628同步报告与源码不符，主会话静态指出后作者r6 e511501e纠正。主会话只保根/重定位同SHA PNG、不再改断言/前置，执行fixture882e93f8独立新编译0/2.593416s，24例分别exit0/无超时/wait。慢响应PID90621/read超时1，慢请求PID90623/write超时4/精确单请求20,008,951字节无重发，Succeeded/资源全0/server write_failures0及原协议/取消保持。按[HTTP卡§12](<mock-http-contract.md>)收口同步，H1/H2测试专用接收不扩大为真实provider/TLS/Keychain或UI闭环；未执行原run.sh。

八主会话managed jobs已收，四B CLI/24 HTTP与编译/回归均监督wait，无本轮GUI。系统ps被沙箱拒绝未绕行，不声称全机进程扫描。只读任务k_8a073f越权去重复动态工作已停止，其另目录产物不纳本轮验收；主会话执行区间保护源/依赖稳定。文档单独记账，**阶段3未通过，无提交推送/Release/真实旧根或付费调用**；原视觉/AX/真实IME及完整生成取消关闭保存重开硬门保持。

### 9.53 B1a-I目录准确消费最终接收；仅放原生成器入口II

固定core api254e2d20/worker74af1546，只变现有目录快照全局字段/两个分支及已有断言、worker成员集合来源。其它core/app/原React/资产/根锁不变，168输入稳，集合SHA `4d42f2ef1863fd73749ad9f2382c84e0c21e7c9342366b5ddb8d9eb592d0f18b`。fmt0/0.275s、严格Clippy0/1.700s、core259＋app154＝413测试0/6.587s、release0/8.722s；release19,762,912字节/SHA `80f89288b9965429e530c62bc8bd6bb72184a421c74a4fd60b94f607424f952e`，未作GUI启动。[最终独立报告](<../../.local-data/stage3-b1a-i-catalog-final-lead-r1/report.md>)。

主会话从固定core源码/六依赖新编译生产rlib1d3865c2/exit0/1.465634s，不只信作者6c0cd40e或旧target。原40 PID92917、原正确期望42 PID92934、原正确期望44 PID92951、作者新44 PID92976分别全过；不将重复覆盖合成170个独立业务场景。L1 image设置拒绝/revision与完整节点保留，L2后行非法尺寸整批零变更，L3合法1152x2048成功真实image/连线/尺寸原样且不提前任务，L4同值core正向；原部分创建/U11坏表/U9身份保持。新增全局字段原序24项/wire相等和invalid空/error/无设置文件由259源测既有测试内增强断言实际覆盖，不虚增源测数量。

原18/另2/公平1/T1四＋十/M1 29/M3-P21/C1C2全部新跑通过；原Retired叶另新编译0/2.678419s，PID93092实际1/1/0/0.503801s。原M3-P工装unused Path告警仍保留，生产严格Clippy另过。HTTP本轮未重跑：r6 fixture未变，目录加法不改client/server/任务资源算法，§9.52实际24/24和测试专用接收保持，不补造新HTTP日志。

**按[B1卡§7](<app-generation-b1-contract.md>)接收I worker接口与准确目录投影范围**。app invalid/空目录动态防御、外文档reuse跨会话/物理Add-Connect I/O未单独实测仍标未验。view仍I空臂/按钮禁用，无新隐藏或可见GUI，旧A76不倒填。只按[独立II实施卡](<app-generation-b1a-ii-contract.md>)开始原Generator节点入口/参数/有序image参考/单prompt×1–4；先草稿确认/拒IME，单意图防重复/身份冻结、只ready逐U9、Unknown/读取失败停未投，破坏导航停新/Home保会话。无core新方法/根锁/磁盘形状变更，B2/B3/B1b仍另卡，II尚未接收。

五managed jobs已收；四B CLI/原Retired/各编译与原回归子进程均wait，无超时，本轮无socket/GUI。纯文字k_0fd1c0只审三条编排约束已完成，不计动态测试。七既有文档及一新II卡单独记账，新卡是执行后创建、下轮纳入保护；固定/live/直接依赖稳。原视觉/AX/Tab/真实OS IME和完整生成取消关闭保存重开硬门保持，**阶段3未通过，无提交推送/Release、真实旧根/Keychain或付费调用**。

### 9.54 II首轮独立复验：保46/合法隐藏9，五组编排边界返修

固定app worker d54bf6e6/flow64cf08fb/generation2aeb83e6/model f06b4593/model_panel3827a65a/view b12bfc9b；commands/mod/scene/main/八资产/core/根锁/原React不变。II卡纳保护，169输入/43Rust/52原src/45fixture稳，集合SHA `94f9e1baa36a013636f51f971f664743bf1c31d664b07a14558bf346b7f87bdf`；fmt0/0.323s、严格Clippy0/2.010s、core259＋app158＝417测试0/6.653s、release0/4.976s。release19,870,112字节/SHA `6c90c7db09e96ee359a82945479a5b894fa9788c5f82a751b04b25645c51f603`，未作可见启动。原18/另2/公平1/T1四＋十/M1 29/M3-P21/C1C2分别全过；Retired/HTTP原接收复用未重跑。[完整独立报告](<../../.local-data/stage3-b1a-ii-lead-r1/report.md>)。

主会话链接固定I独立core rlib1d3865c2的新worker工装PID97040实际46/46/native0/2.310090s，保原40/L1–L4及1/4节点逐U9至成功媒体；该CLI直接执行worker命令，不证明Editor入口可达。作者原隐藏PID97041前两0真2假后refresh id panic/native-6，原因未登记Opened请求与opening marker；属工装假失败。主会话只补合法前置/初始Refresh回包，新PID97442实际原9/9/natural0/1.329288s；原seed配置仍不能证生产读取。

追加合法正确期望新PID97782实际17检查10真7假、natural0/wrapper101/2.552585s。按[II卡§8](<app-generation-b1a-ii-contract.md>)仅返五组：R1/R1b同一配置owner读回复误导document flow被Unknown；R2旧Some失败/pending资格（直接note_failed防御状态非物理U13故障）；R6匹配批次Failed不清意图而永久Creating；R3破坏导航准入后仍可新生成/Home正向保持；R4生产helper错误跳过首空document prompt；R5a部分事实/零孤立U9过而R5b停意图后吞operation_error。其它为真实Editor合法请求/单终态受控回包，不冒称物理I/O或OS鼠标事件。

天玑只读审查独立核同SHA，确认配置路由和批次Failed阻断及迟到错误；不计动态测试。纯文字k_181d38建议的稀疏ready未执行，生产I连续前缀不当真实失败。保守遇建图error停止所有未投ready可接受，诚实保部分事实即可。两参考app命令→core准备的字节/顺序仍需本路径实证/精确阻塞，不用helper＋旧H2拼通过，不增生产core API。

六managed jobs全收；编译/worker/三隐藏进程全wait无超时，原工装abort与合法/补充正常退出分别记录。show=false/focus=false，无可见窗口/OS输入/AX/剪贴板/HTTP；stderr TIS提示保留。六份文档单独记账，执行区间169固定/live/直接依赖稳。I/A/H1/H2已接不撤；**本段为§9.54历史状态，当前以§9.55为准**。

### 9.55 II五组业务和参考组合证据收口；新可见入口通过子集，语义缩放仍返修

固定view a489159f/generation8d7f5361，仅两app生产文件变动；worker d54bf6e6/flow/core/原React/根锁不变，169输入/43Rust/52原src/45fixture稳定，集合SHA `7cf15ab89dfbe1402a5f490ffebf06ec3089e3089d98c2742d56ee775ca63f39`。fmt0/0.371s、严格Clippy0/2.048s、core259＋app161＝420测试0/6.079s、release0/4.667s。release19,869,168字节/SHA `b1cb25c51a20590f1dcbb0e8879507939e7debcfebaa76d62ae5bd30925f172c`。原18/另2/公平1/T1四＋十/M1 29/M3-P21/C1C2分别全过；原M3-P工装告警不抹。HTTP24/Retired1复用既有实际接收未新跑。[完整报告](<../../.local-data/stage3-b1a-ii-fix-lead-r1/report.md>)。

主会话固定core独立rlib1d3865c2下新编译worker工装PID1515实际46/46/native0。首两隐藏编译错选main导致unused/0测试，属主会话driver接线错误，修main_ii新目录后再跑；不改生产不计产品失败。作者补L1后实际22，补合法初始Refresh后PID2005为20/22/native0：2.10错误固定文案、2.12错误累计0是假失败，正确断言修后PID2834实际22/22/native0。原17正确期望保持PID2004实际17/17；主会话独立追加不seed C1–C15，PID2835实际32/32/native0。覆盖两读成功→新鲜U11/U3→一批、旧Some pending/匹配Failed保留但零建图、明确重读恢复、旧重复/错document终态保新门、导航准入/取消不复活；五组返修按受控Editor范围收口，不称物理U13 I/O或OS IME。重叠覆盖不合称独立场景总数。

两参考组合证据按[II卡§9](<app-generation-b1a-ii-contract.md>)接收：L1共同入口真实SubmitImageTask载荷保文档A/B顺序（边数组反序）；L2新PID3004真实命令→worker同一execute→core prepare摘要差分10/10，AB两路径相等、BA两路径相等且不同AB、AAB==AB、empty相等且不同AB，八Queued/batch0/fixture原SHA；L3本轮core259中的字节/read-once/同Arc/顺序原叶实际过。app只可观测input_revision、私有prepare/Mock无记录面，**不是单条端到端原始字节证明，也不称worker_loop排队实测**；不增API、不用旧H2替代。

随后同release新可见PID3128/CG5727，于11:16:06–11:21:29 Asia/Shanghai实跑68命令/16原PNG：新建/真实prompt移动、原生ASCII g-u-i/CmdEnter落盘、实际连线、鼠标与Space各一独立mock任务Succeeded/两真实67字节1×1媒体，四节点三边/count2/新viewport保存；AX按钮/文本框名称角色焦点、ShiftTab/Enter数量picker、实际确认模型picker、Home继续同会话有证。三档内容1440×920/1200×820/1080×720，底栏文字可见、1080小地图隐藏。命令10失前台拒绝且未输入，显式activate后继续；命令55坐标尝试后视口约62%、未打开picker，原因未定不计模型选择正向，命令64重读AX位置后才打开。配置事先合法U14合成布置，不称GUI配置编辑；1×1 mock不当可辨媒体显示验收。[GUI报告](<../../.local-data/stage3-b1a-ii-gui-lead-r1/report.md>)。

仍有真实UI缺口：62%节点外rect缩放而body固定字号/间距/部分尺寸造成subtitle裁切/size折行；模型已确认可用而旧subtitle仍称未配置。只按[II卡§10](<app-generation-b1a-ii-contract.md>)交摇光做同坐标缩放/确认模型展示，保Input实体/草稿/preedit、命中与AX坐标，不动编排/core/根锁、不重设计。原React统一world scale、语义threshold0.75为依据，不以增高node/缩范围遮问题。真实OS IME/完整AX-disabled/参数写入/非空参考条/保存OS关闭重开及B2/B3/B1b仍未过，II整体UI未接收、阶段3不pass。

本轮15managed jobs已全部收，四隐藏自然0、worker/L2和编译回归均wait无超时；GUI自有SIGTERM/native-15收尾，不冒称OS关闭，无遗留自有窗口，不作全机ps结论。k_c04e5f只回继承状态、无新增验证证据，不计入。六迁移文档及两报告为执行后单独记账，生产/fixed/依赖稳定。I/A/H1/H2不撤；**本节为§9.55历史记录，当前以§9.56为准**。

### 9.56 UI度量候选：保422/46/32/22/10；输入未同缩放及新增资格差分定点返修

固定view e33a8ccb，仅一生产文件变；generation8d7f5361/worker d54bf6e6/flow/core/原React/八资产/根锁不变。169输入稳，集合SHA `0c5ff31b95bb5101c7c9ce59128bec7a04caffb5d7d261bcd238233eaf9caa3a`；fmt0/0.348s、严格Clippy0/2.259s、core259＋app163＝422测试0/6.083s、release0/4.933s。release19,869,232字节/SHA `052236fe095e150989c0a001b475b1a0bb2964acd5b0dd953f0a03caa96344be`。原18/另2/公平1/T1四＋十/M1 29/M3-P21/C1C2全部新跑过，原工装告警仍保留。[完整报告](<../../.local-data/stage3-b1a-ii-ui-fix-lead-r1/report.md>)。

主会话固定core独立rlib1d3865c2下，worker PID5935实际46/46，自有恢复隐藏PID5939实际32/32（含原17）、纠正作者隐藏PID5937实际22/22、参考L2 PID6181实际10/10，均自然0/wait/未松正确期望。参考仍仅L1载荷＋L2摘要＋本轮core字节原叶组合证据，不冒称单条原始字节端到端。§9.55五组业务、I/A/H1H2不回退，HTTP24/Retired1复用已接未新跑。

新纯度量probe独立编译0，PID6381实际3测试0过3失败/exit101：NodeMetrics::px的max把-6变+0.01，端口公式同根因偏±6.01px；from_zoom把已接文档合法0.05夹0.1，外/内部不同scale。两个根因不计三个；是生产helper/相同布局公式测，不当原生布局/鼠标无法连线或实际文件面板极值导入证明。已接文档0.05–10与UI操作0.2–2.5不得混用。

同release新可见PID6521/CG5825，11:36:43–11:41:38 Asia/Shanghai，实际60命令11原PNG。实际prompt原生gui/CmdEnter保存、连线、点击和Space各一mock任务Succeeded/真实媒体，四节点三边；三档内容1440×920/1200×820/1080×720；Generator在55/63%下参数尺寸一行且不再显示旧“模型未配置”，单候选确认展示改善按此范围认可。Input编辑模式仍固定较大字体与高度、底部裁切，AX小倍119.5×114而大倍228×126；55→101→55实际焦点/三字符保持，不当preedit/IME/Entity ID已证。命令17失前台守卫拒绝未输入；命令41后63→55原因未定，仅观察不计新确定根因。[新GUI报告](<../../.local-data/stage3-b1a-ii-ui-gui-lead-r1/report.md>)。

只读task k_0b1ecd定位固定Ely公开输入样式接缝，主会话实际读Input143行重设ControlSize字号、TextInput Render不设字号且TextElement用window.text_style/line_height布局，GPUI Styled公开继承font/line-height。故Input外框三级不等连续文本缩放框架无解：批准app局部frame直接包同TextInput entity，不复制输入引擎/清实体/改vendor或全局Theme，真实caret/选择/AX/IME仍另验。

天玑先只读核模型/路由后交私有差分，主会话读完整源码、固定原生产前缀/私有label观测，独立重编0/0.836716s，新PID7465自然exit2/0.507765s/wrapper101，实际7项5真2假＋2观察。Primary3/4：真实合法U14两候选gpt-image-1.5→doubao、确认U13、exact2048，无显式key；core U9正确Queued/route_candidate_index1/第二模型/原尺寸，app首模板预检误拒（L3.3假）。Secondary2/3：真实禁用显式provider且model仍enabled/available，app preflight错误Ok（L4.1假），core正确PROVIDER_NOT_CONFIGURED，未造受理/Queued。标签只取first/available也会误导，是本轮未覆盖资格分支，不撤前述五组正向。此为helper＋真实config/图/U9，不冒称GUI完整多候选点击；该L3路由编号不等参考L3字节层。

**仅按[II卡§11](<app-generation-b1a-ii-contract.md>)四组返摇光**：signed/合法文档zoom同坐标、同TextInput连续frame、默认None有序候选尺寸资格与展示、显式provider/model禁用门。相对§10只为资格收口定点放generation helper，不改intent/flow/worker/core/根依赖锁/vendor/落盘；默认仍None交core决定真实route，显式不替换、exact size不改。保422/全部原回归/46/32/22/参考10及三个度量/七路由正确期望，B2/B3/B1b不启；II整体/阶段3未通过。

本轮十managed jobs全收，两隐藏自然0、worker/L2/路由/编译回归全部wait无超时，唯一GUI SIGTERM/native-15收尾，不称OS关闭，无自有窗口遗留。无HTTP/真实旧根/Keychain/付费调用/提交推送Release，不作全机ps结论；六迁移文档/两报告执行后单独记账，固定/live/直接依赖后核稳定。真实OS IME、参考条/可辨媒体、取消repair/预取消保存关闭重开、十二类与跨平台硬门均保持。本节为§9.56历史状态，最新以§9.57为准。

### 9.57 §11度量/资格收口，输入多行bounds与端口/picker窄点仍未收

主会话固定view0aea5750/generation9896864c，仅两生产文件变化；文档后基线已覆盖旧文档SHA，169保护输入稳定、集合SHA d121d3f1。fmt0/0.325s、严格Clippy0/1.605s、core259＋app166＝425测试0/6.025s、release0/5.020s；19,870,384字节/SHA7daafe28。全部原18/另2/公平1/T1四＋十/M1 29/M3-P21/C1C2新跑过；原工装unused Path告警保留。[独立报告](<../../.local-data/stage3-b1a-ii-11-lead-r1/report.md>)。

真实worker46/46、独立恢复32/32、纠正作者22/22、扩展R2 46/46（原32＋Q12＋I2）、参考摘要10/10均主会话新编新跑自然0；扩展R1文本提交计数用了不存在label，主会话保留原记录并改为直接匹配UpdateNodeText枚举重编重跑，R2仍全过，不把原计数当证据。四隐藏show=false/focus=false，无OS输入；I1/I2创建真实frame保持Entity/draft/selection/cursor/合成preedit，但未布局，不能当caret几何。Q实际Editor按自有配置Loaded→新鲜U11/U3→唯一batch与显式禁用零batch/U9正负链过，provider缺失/错kind属防御DTO。参考仍L1载荷＋L2真实core摘要＋本轮core字节原叶组合，不冒称单条原始字节端到端。core/worker/根锁不变，HTTP24/Retired1沿已接范围复用，未起socket。

原纯度量三个正确期望本轮3/3，所有原循环值完整达到；路由原7项本轮7/7＋2观察，默认None/exact2048真实core候选1/原尺寸、显式provider禁用app预检拒绝/core仍PROVIDER_NOT_CONFIGURED、标签不预报首项winner。被删除effective_model_key只在私有观察行改读显式node key，未松七个原断言。signed/合法文档zoom与默认/显式资格、原五组业务/I/A保持接收。

同新release可见PID10738/CG5971于12:10:55–12:20:00实际151工具命令、24成功原PNG＋1失败capture文件排除；前台守卫/旧标签误称和一次文件名assert均原样记账，不把exit0命令当目标必过。短输入100→83.5→61.88→100，AX238×102→198×84→145.5×66→238×102、焦点/内容保持；三档内容1440×920/1200×820/1080×720，1080小地图隐藏。只读当前微信输入法pinyin，真实ni'hao预编辑→空格上屏你好→CmdEnter实际落盘；gui预编辑跨缩放保持，未切源/未验外部候选窗位置、精确原生选区或其它输入法。62%实际中心拖动建边＋原生成按钮一次Mock Succeeded/媒体落盘，4节点2边，1×1媒体不当可辨图。[GUI报告](<../../.local-data/stage3-b1a-ii-11-gui-lead-r1/report.md>)。

**II整体/阶段3仍不通过，只按[II卡§12](<app-generation-b1a-ii-contract.md>)三组定点返摇光**：①原生逐键八行/16字符/末行12准确保存，100% AX[637,565,238,136]和61.88%[650.5,575.5,145.5,88]，只见前约五行、末行caret被父frame裁；要约束输入自身bounds/scroll，不只裁父框，保同Entity，不退离散Input、不清草稿或改vendor。②signed公式已过，真实外伸端口仍被card mask剪半；只分离必要body clip/外端口层，保绘线/hit/resize同坐标，保本轮鼠标连线成功，不虚构“不能连线”。③disabled当前显式模型被model_choices过滤，picker fallback误称未在配置；按钮label虽然正确，picker须按确认DTO区分禁用/缺失，此为确定静态分支非GUI禁用配置已测。

默认多候选size picker只列首模板、首模板无default与后模板有default、低倍header/图标/空参考占位为静态提醒，不计本轮新动态失败，不擅自改候选政策/把建议并集当全局表。12managed jobs全收、四隐藏自然0、唯一GUI SIGTERM/native-15监督wait/PID不存在，不称OS关闭/全机扫描；六文档执行后单独记账。无旧根/Keychain/付费AI/HTTP/提交推送Release。B2/B3/B1b不启，取消repair/完整保存OS关闭重开/十二类/原视觉与跨平台硬门保持。本节为§9.57历史，当前以§9.58为准。

### 9.58 默认prompt仍漏footer预算，转为运行期输入bounds私有验证（历史；当前以§9.59为准）

固定view87de14d6/generation9896864c，仅view变，169稳、集合b19d2763；fmt0/0.331s、严格Clippy0/1.758s、core259＋app166＝425测试0/5.930s、release0/5.237s，19,870,368字节/SHAbdd8d593。原T2 18/边界2/公平1/T1四＋十/M1 29/M3-P21/C1C2 2全部新跑过，原工装告警保留；主会话新编新跑worker46、原32＋Q-I扩展46、原度量3、真实路由7＋2观察、参考摘要10均过。纠正作者22本轮未单跑，不倒填；参考仍组合证明，HTTP24/Retired1按已接范围复用未新起socket。[独立报告](<../../.local-data/stage3-b1a-ii-12-lead-r1/report.md>)。

新release/PID16144/CG6189于13:08:42–13:15:26实际111命令10成功图；前台守卫拒绝命令3/15，随后重建前置。默认prompt原生八行/16字符保存，100% AX[817,665,238,112]与footer按钮区重叠，末行12/caret被裁；62%隐藏footer后AX145.5×70、末行可见。真正note八行/末行23在100% AX238×80内可见；外端口100/62%完整圆未再剪半，picker禁用/缺失fallback源码与源测分支按有限范围接收，不称可见禁用配置全验。部分重叠区域尝试实际改旧prompt，resize尝试未建立宽高改变，按原日志排除图名误解，不新增鼠标resize失败结论。[GUI报告](<../../.local-data/stage3-b1a-ii-12-gui-lead-r1/report.md>)。

输入创建式漏footer22＋gap4及固定px边框，选中默认prompt实际内容区约92而非112；同节点提前return又不随高度变化更新（静态确定，本轮无成功resize动态证明）。只调创建期rows不接收。固定Ely无set_rows，但公开GPUI View＋原Render根Stateful<Div> downcast/Styled＋定高零最小轨道grid可表达另一候选；主会话已实读源码，**仅静态可表达，未编译/布局，不称已解决**。cached(style)单独只定外盒不是内部bounds。

只按[II卡§13](<app-generation-b1a-ii-contract.md>)先交私有原型与编译runner，保原Entity/原键鼠角色/输入引擎；布局后用公开bounds/caret_bounds/bounds_for_range核输入自身/末行/选区与frame内容区。先过短/6/8/16行、节点大小变化、选中边框/阈值/zoom往返与草稿/合成身份，再批准最小生产接线；downcast失败明确blocked，不复制事件、不静默裁剪、不擅改vendor/锁。十jobs/一隐藏已收，GUI-15非OS关闭，无旧根/Keychain/付费AI/提交推送。原core/I/A/H1H2/signed/资格/五组业务保持，B2/B3/B1b不启，II整体/阶段3未通过。




