# 原版界面还原：UI-R0 / UI-R1 实施卡

> **图片导入与圆角增量（2026-12-10）**：空图片节点多选导入已接，首图填充原节点、其余按 330 间距向下新增，整批一步撤销/重做与保存重开；core305＋app192＝497 测试。用户截图所示节点色条和首页卡片方角按 GPUI 实际绘制机制修复，图片/文件夹缩略图/生成器参考图也改由图片层绘制圆角；真实窗口和最终构建范围见 [本批报告](../../.local-data/image-node-import-20261210/report.md)。先前面板等待、完整视觉/输入/平台、图库索引和其他导入入口仍未完成。契约见 [core §26](core-contracts.md#26-图片节点多选导入2026-12-10)。下文为各前批的历史范围。

> **当前基准（2026-12-09）**：按用户最新要求，以 `main@f4f5dde` 复刻功能与 UI/UX，见 [当前主版本对齐](main-parity.md)。七页/十三类节点，以及主版本后续新增能力均纳入。下文为旧版实施顺序与历史证据，禁用/占位不作为最终交付状态。

> **参考图添加增量（2026-12-10）**：“添加参考图”多选、取消/坏文件/重试、50 张禁用、整批撤销及保存冷启动已实际验证，50 张列表可滚动到底。文件夹 ExternalPaths 拖入已接，真实 drag 受 CUA `noWindowsAvailable` 阻断，暂未验收；一次快速面板快捷键等待仍保留观察。最终 core301＋app189＝490 测试及质量门通过。JPEG 源别名已接，图片库索引、其他导入入口、完整输入/视觉/平台仍缺，见 [core §25](core-contracts.md#25-参考图批量添加与拖入2026-12-10)与 [本批报告](../../.local-data/folder-import-20261210/report.md)。

> **参考图编辑增量（2026-12-09）**：展开缩略图已接前移、后移、移出操作，边界禁用与 hover/焦点可见；复用权威列表核对、串行图操作、原生撤销与保存。core300＋app186＝486 回归通过，实际窗口范围和质量门见 [本批报告](../../.local-data/folder-editing-20261209/report.md)及 [core §24](core-contracts.md#24-参考文件夹排序与移出2026-12-09)。移出按钮未在 GUI 最终执行；添加/导入/拖入、完整失败态与视觉仍待补齐。

> **图片组合增量（2026-12-09）**：两张不同可用图片的右键组合、整体撤销、三列缩略图和折叠/展开已接，文件夹可作为生成器参考来源；最新 483 测试和质量门通过。组合 GUI 来自 `26612cff…`，最终 `6a348f48…` 有折叠冷启动/预览/展开与保存证据。下文“组成参考文件夹未接”的判断属于前批范围；文件夹完整编辑、失败态与视觉仍待补齐，见 [core §23](core-contracts.md#23-图片组合与参考文件夹投影2026-12-09)。

> **节点剪贴板增量（2026-12-09）**：会话内节点复制/粘贴、全选、右键复制与整组撤销已接，文本框动作隔离、系统标记替换失效及保存重启已有 release `5531f8cb…` 的原生证据。当前 477 测试和质量门通过，契约见 [core §22](core-contracts.md#22-会话内节点剪贴板与原子粘贴2026-12-09)。剪贴板图片/文件/URL、组成参考文件夹及完整菜单视觉仍缺，不能计为完整复制粘贴验收。

> **最新增量（2026-12-09）**：基础图撤销/重做已由 [core §21](core-contracts.md#21-会话图历史与撤销重做2026-12-09) 接入，工具栏按钮、根焦点快捷键、未提交文本的确认后撤销、视口独立及重启清历史已有最终 release `59f36e31…` 的原生窗口证据。当前 core294＋app179＝473 测试和质量门通过。下文“core 无历史/按钮禁用/撤销重做待补”的判断仅代表历史状态；批量生成历史粒度、Home 保留会话历史、任务写回清历史等差异仍明示保留，完整文本字段快捷键/IME 和视觉尚未验收。

> **本次增量（2026-12-04）**：已接真实受管最近项目列表、Managed candidate 安全打开、新画布自动编号、用户所选 `.drawcanvas` 导出及首页更多/删除，具体能力边界见 [core §16](core-contracts.md#16-当前主版本对齐最近项目与保存文件2026-12-04) 和 [§17](core-contracts.md#17-受管项目删除2026-12-04)。Home 最多三卡，按 main 的 1120px 断点在窄窗口显示前两张；前批两列换行第三卡的判断已纠正。更多菜单阻止点击穿透，系统确认框沿用项目名及原警示；未保存/在途/任务保护与 Unknown 只确认缺席重试已接。release `5f0b0e89…` 已验证菜单、确认、Escape 取消后可打开原两节点画布；最终仅追加侧栏切页保护并重跑质量门，GUI 未重跑。外部操作导致的 A/B 变化另记，完整菜单键盘路径与 GUI 最终删除未计自动化通过。保存文件走原生面板和后台 core，成功/取消底部提示、失败/Unknown 可重试，不代替自动保存。下文无 list API、导出未接、删除禁用与“名称编辑”的旧判断均保留为历史；当前 main 的画布名称没有独立编辑入口。受管最后访问排序、独立失败/Unknown 与重试已由 [core §18](core-contracts.md#18-受管最近访问记录2026-12-04) 接入，原生重启和故障恢复有界通过；外部来源关联、缺失副本恢复及原“项目文件”标签/警示已由 [core §19](core-contracts.md#19-外部最近来源与缺失副本恢复2026-12-04) 接入，完整 Open/Save/恢复 GUI 来自 `14f0ebb5…`，最终 `446a8cd4…` 已验证坏索引的“仅显示部分项目”和恢复重读；文件面板的源身份复用已由 [core §20](core-contracts.md#20-文件打开的源身份复用2026-12-04) 接入，重复打开当前项目保留会话与编辑；历史身份缺失兼容、外部修改同步、完整日期、撤销/重做及完整视觉仍待补齐。

状态：开阳于2026-11-29核准首批实施，尚未视觉验收。依据用户“UI跟之前完全不一样”的纠正、保留React提交19d17618d200ba80280f8650e935fc2a72c3f41e，以及[摇光盘点](<../../.local-data/stage3-ui-baseline-inventory-lead-b7n2q5/report.md>)。不另设计、不换文案、不改原React源码或依赖。

## 1. 基线与盘点修正

开阳已直接核对 [App](<../../src/renderer/App.tsx:88>)、[AppShell](<../../src/renderer/components/AppShell.tsx:37>)、[画布](<../../src/renderer/features/canvas/InfiniteCanvas.tsx:2329>)、[CSS](<../../src/renderer/styles.css:332>)、[保存文件宿主实现](<../../src/main/index.ts:1516>)及固定Ely rev的图标源码。

- 应用初始页面是home；只有canvas路由绕过248px侧栏。文件/历史/图库/资源/模型/系统设置与独立全屏画布合计七页，不能把应用壳推到最后、始终让用户落在测试编辑器。
- 原画布没有属性侧栏；“属性面板”按钮没有行为。不能新造属性栏。prompt/note文本须在卡片内，320px测试文本栏移除；模型设置是独立页面，400px画布内模型栏不作为标准入口保留。
- 盘点字体表应按CSS级联最终值：389–391覆盖了早先7–9px，节点通用控件10px、标题输入/textarea/消息正文11px；语义缩放标题14px。不得照早期声明把原版字号缩小。
- 2600×1800是CSS世界容器尺寸，不是新领域坐标上限。不得钳制/裁掉/重写已支持的负坐标、远端节点或文档视口；小地图按原graphBounds＋160 padding算法。
- 当前原生已有选边后“删除所选”路径，不能把连线删除整体列为未实现；缺的是原版中点删除入口、贝塞尔外观及相应命中。保留已接disconnect/选边优先删除。
- “保存文件”会弹SaveDialog并写用户选定的.drawcanvas；与自动保存到受管projects目录不同。原版“运行工作流”有行为；被禁的是资源页“保存工作流”，不能把所有工作流能力归为原版缺口。

## 2. 九项裁决

| 项 | 裁决 | 完成口径 |
| --- | --- | --- |
| 撤销/重做 | 还原按钮及原快捷键语义目标；当前core无历史，首批按钮禁用，列明确依赖。选后续core权威历史API，不在app另存第二份可写文档栈 | 禁用只是中间态，不能算功能已对齐；core接口冻结后再启用 |
| 名称编辑 | 首批显示真实文档名、只读；禁止本地改名伪成功，后续走带expectedRevision的core重命名用例 | 原版可编辑仍在未完成清单，不因只读显示勾完成 |
| 打开/保存文件 | 顶栏按原标签/位置恢复。打开先选文件，后台准备一个未展示候选，成功后才对旧图走保存/关闭门并采用候选；候选准备失败/选择取消保留旧会话和画面。具体身份/清理见§6。保存文件不得接内部save_now冒充导出，导出用例未接前禁用 | 保内部autosave/明确失败重试；“重开最近”移出标准顶栏。Home可用已确认当前会话的真实项目卡恢复，同id直接显示同会话，不调用open_document；完整列表仍待core |
| 模型页面 | 提前到UI-R0，与AppShell路由同批；复用已有ModelPanel实体/ConfigScope/回调，但单独渲染设置页，不继续在画布加400px面板 | 所有普通切页/隐藏保稿、Unknown、在途与组合保护保留；阶段3无真实Key输入/测试连接 |
| 十二类body | 同意分批；UI-R1先prompt/note/image/generator四类，十二类菜单和卡壳可先还原；余八类列下一批 | 有壳不等于body/生成行为完成；M3前生成按钮禁用、不假成功、不硬填模板modelKey |
| 首页及数据页 | AppShell/home骨架提前UI-R0；其余页面结构可分批，数据能力另卡 | 数据不可用必须不同于成功空列表，禁止假项目/假0计数/假成功。允许原hero的明确装饰示意，不当真实任务/历史 |
| 调试状态栏 | 移除28px标准底栏，诊断信息留日志；保存状态移原顶栏状态位，必要错误/Unknown有可见反馈和重试 | 不因去状态栏丢未保存/失败/关闭保护，不把每次鼠标/拖动调试信息变toast |
| 窗口 | 原Electron默认1440×920、最小1080×720为尺寸依据；还原同时回归1200×820与最小尺寸 | GPUI内容区/系统外框需实测分别记录，不用跨平台硬编码标题栏高度凑值；单排58px顶栏与按钮可达性须验 |
| 图标 | 只用固定Ely927fe68a…确实存在的同语义IconName；缺失时复用原锁定Lucide图形为app内静态SVG并保真实许可证，不加依赖、不改vendor | 禁止查旧checkout猜枚举或用主观“近似”换语义；交原名→实际图形映射 |

已核固定Ely图标含ArrowLeft/Save/Undo2/Redo2/MousePointer2/Hand/Plus/Sparkles/PanelRight/ZoomIn/ZoomOut/Maximize2/Frame/FolderOpen/History/SlidersHorizontal/Play/Trash2/CircleHelp。FolderKanban/Images/Boxes/Settings2/Clock3/Layers3未在同名清单中匹配，不假称全部覆盖。Ely现有fonts特性已启用，按原Inter及系统中文fallback，不安装字体或联网取字体。

## 3. 实施顺序（本次放行UI-R0及UI-R1）

### UI-R0：应用入口与画布结构

1. 建app级AppPage路由，原七个ID保持；初始home。侧栏按原结构，canvas不画侧栏。未取得原生设置时用原fallback light，侧栏/画布按源固定深色，不为取主题读取真实旧prefs。复用一个长寿命Editor/唯一CoreBackend；页面切换不能重建CoreApp、复制EditorFlow或销毁ModelPanel/未提交表单。
2. 先恢复AppShell、home静态原结构及独立models页面，使标准入口回到原位置。真实新建/打开成功才切canvas，失败留原页。最近项目仅可来自权威已收到数据；无list API时保Unavailable状态，不能把未知当0/扫描完成，亦不伪造卡片。
3. 画布恢复58px深色顶栏、点阵22px、暗角与舞台层级；去全顶栏测试按钮/底部调试栏。应用页浅/深主题与画布固定深色分离，不能全窗口永久强制Dark或让深色画布的Input继承浅色黑字。样式取原CSS最终级联值，令牌集中在app色板，不改Ely。
4. **修订：返回文件是非破坏性换页，不关闭Core会话。** 原React的onClose只setPage('home')。节点文本/视口先提交并确认当前修订保存后换页，保留同一Editor、Core会话和后台任务；失败/Unknown保画布与重试，不静默放弃。普通模型页导航保全部草稿、表单、在途归属及Unknown事实；任何将隐藏组合输入的切页先拒绝。真正新建/换图/OS关闭才共用关闭门并等待匹配Closed；安全候选与单一导航意图按§6。原“返回文件匹配Closed后导航”裁决撤销。
5. 提取render区块即可，不复制第二套状态。建议shell/page、canvas_topbar、canvas_stage模块；保原业务方法/请求归属/epoch/ticket签名。首批不拆成每个小按钮一个文件。

### UI-R1：卡片、工具和文本

1. 加节点从顶栏移到原底部浮动工具栏与原右键菜单，十二类图标/标题/描述按源；选择/抓手、缩放/适应、小地图和提示按原位置。未实现的自动整理/帮助动作记清，不挂空回调假可用。
2. 卡壳按原圆角10、节点色顶边、45px头/图标/标题/删除/端口/右下柄/选中光；尺寸/颜色以权威文档值优先，默认投影沿原类型表。还原外观不写回未显式改动的width/height/color或重置viewport。
3. NodeView扩展读取core已有**类型化字段**，不是把modelKey/generationStatus等重新当extra解析；未知extra仍保留、不覆盖已知字段，不新增core公共DTO。
4. prompt/note内联复用既有TextInput实体与TextCommit/edits/组合观察；不每render重建字段或订阅。Input外框与根FocusScope保持，输入框/下拉/按钮的点击不触发节点拖动；滚动节点内容不误缩画布。根作用域只有一个，页面和覆盖层按实际固定Ely API管理焦点归还。
5. 标题栏拖拽、端口与缩放柄命中对应实际绘制几何；群移仍冻结按下集合、统一世界delta、一次MoveNodes，场景不乐观移动。连接画曲线时命中也用同一路径，按原18px屏幕命中宽度换算，不能画曲线仍以旧直线命中。原disconnect与节点删除规则保留。
6. image沿已验read_image_media；generator模型/尺寸来自U13和目录实例，未配置不塞模板key/建议尺寸。生成动作等M3，不加真实Key/网络。其他八类body、复制粘贴、工作流运行和媒体播放继续保在后续待办，不因菜单出现就标完成。

## 4. 文件归属与验证

摇光只改app源码/必要app内静态图形及UI契约/矩阵，不动core、旧React、根Cargo、锁、D10、vendor。不操作采证窗口、不自行Cargo；可用既有隔离rustc/clippy-driver/fmt自检，给全量命令与源码SHA。原branch/worktree只读，若需React运行参考图先交隔离方案，不能启动旧真实会话/读真实配置凭据。

UI-R0、R1各交一个可核固定版本：源码对应表、原有行为保留/未完成功能清单、私有自检原日志/公开面差异、布局尺寸和图标映射。开阳统一Cargo并用新合成窗口验真实外观/输入/交互；不拿源CSS或静态断言替代像素/焦点/IME实测。新UI尚未验前不说“已还原”。

验收至少覆盖：home与canvas导航/侧栏显隐；58px顶栏单排与最小尺寸可达；深色画布/原点阵/卡片/工具位置；文本真输入/组合/失焦/保存重开；群移与缩放命中；同曲线选边/删除；模型页切回保稿/Unknown/关闭保护；真实失败反馈仍可见。旧R4仅为临时测试壳记录，不作视觉基线。

## 5. core依赖卡（另冻结，不允许前端旁路）

原版已有但core尚缺的最近项目列表、重命名、用户选择目标的保存/导出、撤销/重做，交天玑只读提出最小接口与状态方案。尤其导出要区分受管保存与用户授权外部目标，不能在app回调直接任意路径write；撤销/重做只跟踪原版图快照粒度，保修订/保存/任务身份，不得用app文档栈越过core。接口发布后再接UI，中间禁用不计最终对齐完成。

2026-11-29主会话已完整读取[四项接口提案](<../../.local-data/stage3-ui-core-interface-proposal-tianji/proposal.md>)，**本卡未批准S3–S7、record_history或外部写能力实施**。受管列表的预算/不完整结果、带revision的重命名、导出不改变内部保存态和core权威图历史方向可保留；历史与异步结果/节点代次的关系、扫描确定性及预算、用户所选导出目标的具体能力边界另卡冻结。不让该提案阻塞本批视觉/交互恢复，也不把本批当前会话卡称为完整最近项目列表。

## 6. UI-R0定点收口与UI-R1执行卡（2026-11-29补充）

本节取代R0报告中冲突的导航口径。R0仅交结构批次，未接收；没有添加节点入口的中间壳不能作为成品预览。摇光先交R0定点收口的固定版本，再接本卡§3 UI-R1；两个交付的源码/资产/测试身份分别记录。core/根依赖归属不变。

### 6.1 页面、会话与单一意图

- **返回Home**：非破坏性导航。复用现有文本提交/视口合并/保存确认路径，等待已接收的可修改文档命令及当前修订保存，不调用close_document、不取消任务、不清Scene/选择/文本实体/epoch。保存Before/Unknown留在canvas，给真实重试。等待期间新文本、视口或IME组合取消该次导航，旧保存成功不得复活它。Home无活动文档可直接进入。
- **模型普通切页**：保持同一ModelPanel、ConfigScope和输入实体，普通草稿/表单/在途写/Unknown不因隐藏被清空，也不强制套用销毁会话的model_close_blocker；组合中拒绝隐藏输入并保持焦点。真正文档关闭和OS关闭仍保原严格模型关闭门及“知晓不清事实”边界。
- 只保留一个显式导航意图，包含单调intentId、动作（Home/New/Open/OSClose）、来源documentId/sessionEpoch、阶段和所拥有候选。替代pending_page/pending_open_path/pending_new_after_close/window_close_after_session的独立优先级拼接；不得复制第二套EditorFlow或可写文档。
- 已受理的Finalizing不可被重复新建/打开/返回的拒绝分支清空。Waiting保留意图直到准确完成/失败/用户取消/新编辑；text_pending只等待，不清意图。OS关闭与其他意图冲突时按确定规则拒绝重复意图，不改掉已排队close的归属。取消只作用于匹配intentId。
- 文件对话框与准备/保存/关闭回调均核intentId、来源会话及对应阶段。仅比较document_epoch不够；旧对话框不能在Finalizing/opening或新意图下触发第二个操作。新一轮对话框的所有权不能被旧回调清除。
- Home沿原最近项目卡位置恢复**权威已知当前会话**：id/name/nodeCount/colors只能来自已收到core文档投影，不造项目，不把本地计数称作扫描总数。当前同id点击只回到同一会话；关闭后按已知受管id重开。其余列表保持Unavailable/不完整，不显示假0。删除当前项目本批禁用。

### 6.2 先准备候选，再安全换图

比较方案：先close再import实现简单，但坏文件/读写失败会先丢当前工作界面；已排除。采用现有CoreApp多会话，在唯一worker中保一个未展示候选。主会话已核api.rs的create_document/insert_session/import_document/close_document；不新增core公共API或第二CoreApp。

app私有命令契约（可用等价类型名，但语义与归属不得省略）：

| 命令/结果 | 契约 |
| --- | --- |
| PrepareDocument(intentId, source) → CandidatePrepared(intentId, candidateId, document) | source为用户所选导入文件或新建参数；在worker调用现有core。保持当前WorkerSession和UI文档不变，不调用remember_open，不返回Opened，不推进当前sessionEpoch；一个窗口至多一个候选 |
| AdoptCandidate(intentId, candidateId) → Opened(document) | 只采用worker保存且所有权匹配的候选；有来源旧图时必须已收到同意图匹配Closed，或本来无活动图。候选完整文档在旧图关闭前已持有，采用不再重读外部文件。此时才remember_open/推进代次/发Opened |
| ReleaseCandidate(intentId, candidateId) → CandidateReleased | 只关闭该意图自有候选core会话，使用其实际revision和discard_changes=true；不能清当前WorkerSession/推进其epoch/发当前Closed。NOT_FOUND仅对该候选视作已释放；其他失败显式保清理责任，清理完成前拒绝新候选 |

流程：选择取消不动旧图；准备失败不close旧图、不清画面；候选成功后走原旧图保存/模型/组合保护及最终关闭门，再采用。等待期间新编辑取消意图时，清理自有候选并保旧图；Finalizing后继续冻结所有变更，拒绝新意图不能丢候选。无旧图同样先准备后采用。旧图关闭失败保原图并清理候选；清理失败必须可见/可重试，不无限堆会话。

候选路由独立于当前文档Opened/Closed归属，但必须绑定同一个backend根、intentId、来源会话和candidateId；来源epoch经过匹配Closed后的预期代次由意图记录，不把正常关闭推进误判为任意旧结果，也不放行不匹配结果。迟到CandidatePrepared不展示，仍负责释放自有候选；不能“忽略事件”后遗留会话。后台准备不在GPUI线程做I/O。不得绕过现有mutable/finalizing门。

**副作用边界**：import_document会发布新的受管文档/媒体；Release只关候选会话，不删除已发布文件，不声称整个导入被回滚。即使取消采用，也可能留下完整受管副本/孤儿，按事实记入交付报告，后续引用保护GC另卡；不加任意路径删除。导入After的save_warning必须随候选采用保留，不冒称Synced。

### 6.3 反馈与恢复入口

- 移除visible_notice的中文子串判断。用小型显式通知类型/操作上下文与后端结果枚举、错误码确定失败/Unknown/取消/不可用；文本只负责渲染。拖动/指针诊断不得覆盖尚未解决的失败或耐久告警。
- 顶栏保存状态合并core needs_save/save_warning、scheduler失败与保存票据、本地text dirty/composing/pending、viewport dirty及在途可修改文档请求。任何未进入/未确认当前修订的修改不得显示“已自动保存”或成功Check；与无文档/初始化/在途明确区分。
- 保存失败或Unknown须在原状态位/上下文反馈中有可操作“重试保存”；真正关闭被阻时保已有两步显式“放弃并关闭”和取消，不能只显示指向已移除按钮的文案。Home返回不等于discard。保config Unknown事实/知晓及关闭边界。
- 上下文入口不得重新堆成全顶栏测试条。现有可用控件采用固定Ely的Button/可聚焦语义或等价完整键盘实现；图标按钮有可访问名称、disabled状态、Tab/Shift-Tab及Enter/Space行为，不能只画带on_click的裸div。

### 6.4 原版结构及R1范围

- 侧栏只保原四主链接＋两设置链接，移除动态第七个Canvas链接。源CSS在内容宽≤1240时侧栏222、padding13、页面横向28；>1240为248/16/42。按真实内容宽判断，不用原生外框高度猜测。
- 恢复原位置的“运行工作流”入口；当前执行未接则真实disabled并列未完成，不删除已有原版能力。R1立即恢复添加入口：底部浮动工具栏/右键菜单、十二类卡壳与原类型默认，四类prompt/note/image/generator body、行内文本、曲线绘制及同路径命中。其余八类body及工作流/媒体行为继续明确未完。
- 保§3原卡壳/几何/文字/图片/模型实例规则；不为还原尺寸更改既有文档字段、重置视口或硬填modelKey。undo/redo、rename、export的core依赖未实现前继续禁用，不算已对齐。

### 6.5 本批验收证据

先交R0修后固定源码/资产快照与隔离自检，再交R1固定版本，统一Cargo与真实新GUI由开阳执行。快照须含app/assets内SVG及LICENSE，不能沿漏资产的旧脚本冒充完整。

回归必须驱动实际Editor方法/私有backend桥/真实隔离CoreApp，不能仅测试纯closed_action优先级：返回Home后同会话恢复；文本在途→保存→Home；等待中新编辑/组合取消且旧结果不导航；模型组合切页保焦点/普通草稿与Unknown隐藏恢复；选择取消与坏文件保持旧图；候选成功后关闭失败清候选；迟到候选与旧对话框不影响新意图；Finalizing重复动作不清已受理意图；候选Release失败保责任且不堆积；保存Before/Unknown恢复入口及本地修改不假Check。受控链不称真实GUI/IME，原生窗口另测1440×920、1200×820、1080×720与Tab/真实输入/卡内交互/曲线/群移。

## 7. 合并候选实测后的定点收口（2026-11-29）

R0收口与R1由摇光在同一固定树交付，未分别冻结中间快照；按一个候选审核，不补造历史。主会话新树统一385测试/fmt/严格Clippy/release通过，真实新窗口PID71663/CG4725完成46命令/14原PNG及三档内容尺寸采证，已结束收尾。见[构建](<../../.local-data/stage3-ui-r1-t1-integration-lead-p67mj7da/report.md>)、[真实GUI](<../../.local-data/stage3-ui-r1-gui-lead-bjo8vdsc/report.md>)和[后台两探针](<../../.local-data/stage3-ui-candidate-lead-probes-f_0_r743/report.md>)。结构/有限正常导航已观察，**R0/R1整体未接收**。

### 7.1 候选后台两项实证修复

- **C1**：真实worker仍有活动current旧图时，匹配intent/candidate即可Adopt并覆写WorkerSession；原正确期望“拒绝且保旧图”实际失败。worker采用前必须current为空，并核候选捕获的来源documentId/sessionEpoch及同意图成功Closed的允许过渡。给Close/候选保存最小私有意图归属即可，不新增core API/第二CoreApp/全局事务。不把任意一次epoch+1当同意图Closed；原来无旧图的初次采用和正常关闭后采用保持可达。
- **C2**：epoch1下交epoch0 Prepare仍创建core候选，原正确期望失败。Prepare在创建/导入前验证命令来源epoch，Candidate捕获当前来源文档/代次。Release可跨关闭代次但只按自有候选归属；Adopt仅放行记录的合法过渡，不能一概跳过所有候选身份门。
- 原[两探针源码](<../../.local-data/stage3-ui-candidate-lead-probes-f_0_r743/candidate_probes.rs>)0过2失败/101，152其他源测试过滤。保原两项作者候选隔离正向，并补初次/正常Closed后采用、错intent/错来源、重复Adopt/迟到Release的正向与拒绝；不能只修纯helper。

### 7.2 已观测外观问题

- 底部添加节点常态标签、缩放百分比在深背景上为近黑字，明确指定画布前景色及禁用/hover/focus状态，不依赖GPUI默认黑色；保原位置/图标/尺寸。[默认卡片](<../../.local-data/stage3-ui-r1-gui-lead-bjo8vdsc/tools/evidence/04-prompt-node.png>)。
- 内容宽1080时小地图遮挡节点body/应用按钮；原CSS max-width1120隐藏小地图，按该原规则还原，不自动移动/裁节点或改viewport。[最小窗](<../../.local-data/stage3-ui-r1-gui-lead-bjo8vdsc/tools/evidence/12-canvas-min-content.png>)。
- AX实际只暴露窗口/内容组/系统标题栏，未暴露自绘控件；静态tab_index/aria不计可访问性通过。查固定GPUI/Ely的实际角色和桥接，优先现有Ely Button/完整可聚焦实现；不改依赖/vendor。若固定版本确实缺能力，给精确源码依据和blocked边界，不假报已接。实际Tab/Shift-Tab/Enter/Space由后续新GUI验证。
- 卡内字体不随缩放为已明示未完成项，仍须保留，不能把几何缩放计为完整原版语义缩放。

### 7.3 保存与异步归属仍须回归

本轮只证明卡内Input出现、选择可见、返回Home/继续编辑的正常路径。Unicode注入未产生目标字符串不是可靠产品失败归因；原生单键临时a、Escape后无文件变动，未取得完整IME提交/文本保存重开证明，不能复活旧吞字结论。继续沿原实体/组合观察补可靠输入链，不引真实数据或输入源快捷键绕过采证限制。

失败回调也必须匹配本意图requestId/intentId，不能只看中文label或当前Preparing阶段；过期CandidatePrepared清理不得无条件清新nav。原模型组合保护须覆盖新建/打开/继续编辑等所有将隐藏输入的路径，不能只在navigate侧栏分支检查。候选跨代次迟到结果仍要保清理责任；这些是§6原契约的收口，不新扩功能。交实际Editor/worker受控链覆盖：旧prepare失败不取消新意图、组合中新建不隐藏输入、Finalizing重复动作、文本pending→保存→Home、新编辑取消旧导航、Release失败保责任且不堆积。

摇光仅按本节定点修app/UI契约/矩阵，保旧原子群移/保存/Unknown正向，不接未发布T2任务或四项新core接口、不自行Cargo/GUI。合并候选后续修复再交一个完整源码＋资产＋许可证固定版本与未完成清单；主会话另跑针对性/统一检查和新窗口，不改写本轮385或14图的身份。

## 8. §7修后有限接收与回调链补证（2026-11-29）

主会话固定worker `b9df0d45fddba98712c76f1d4c4af009cee48e4d718fe2c83a705951e4f56962`、view `73081e6cdc3938ca5f5369b4e01876b6fbf4bb3895ef9552bd9a858a0c40cc45`；新T2＋UI树统一fmt/严格Clippy/core250＋app154＝404/release通过，163文件含完整八资产逐命令稳定。原C1/C2探针字节及正确期望不变，由主会话在真实worker/隔离CoreApp复跑2/2全过；154源测试保作者正常匹配Closed后采用、初次采用、错intent/重复Adopt/迟到Release。**§7.1指定候选后台修复按固定范围接收**，见[报告](<../../.local-data/stage3-t2-ui-fixed-lead-20261129-r1/report.md>)及[原两探针输出](<../../.local-data/stage3-t2-ui-fixed-lead-20261129-r1/original-candidate-probes.stdout.log>)。

未开本轮新GUI；§7.2颜色/小地图/role只是源码修复，外观、AX、真实Tab/Shift-Tab/Enter/Space和输入仍待新窗口，旧14图不倒填修后通过。T2签名虽已发布，主会话实际新探针10失败尚未接收，**摇光暂不接任务/advance/关闭预取消，也不接四项新core扩展**。

当前只补§7.3已要求的实际Editor回调链证据；现有新增两测试集中worker，源测154不能替代这些场景。用既有私有测试上下文/实际Editor方法、受控后端事件和输入实体，不复制一套替身Nav状态机，不操作真实GUI/输入源：

1. 旧prepare失败与过期CandidatePrepared到达时，新nav的intent/requestId仍在，旧候选自有释放完成；失败回调不能仅按label清当前nav。
2. ModelPanel输入处于真实marked/preedit状态时，新建/打开/继续编辑/切页/OS关闭各隐藏路径均拒绝，保同Entity/草稿/组合；普通非组合草稿切页后保留。
3. 已进入Finalizing的已受理意图，重复新建/打开/返回/OS关闭和取消事件不得清除它；只由匹配Closed/Failed结束。
4. text_pending→匹配文本成功→保存当前修订→匹配Synced→Home的真实链可达；Unknown/失败不假切页、不close原会话，继续编辑保原实体/场景。
5. 新编辑/新组合取消尚未Finalizing的旧导航；迟到保存/准备/采用失败不复活或误清后来意图。
6. Release提交失败/后台失败保candidate_cleanup责任且不堆第二候选；匹配完成才清责任，迟到自有Release不关当前已采用会话。

仅app及UI文档/矩阵归属；测试揭示缺陷时定点修，不扩大节点body或新设计。交固定源码/资产/许可证集合、实际命令/日志、六链映射及未验清单。若固定依赖的测试上下文/AX桥确实受限，给准确源码位置与blocked项，不以静态role/helper替代。由开阳统一Cargo和另开新合成窗口验证，阶段3继续未过。

## 9. 测试支持阻塞确认与隐藏原生上下文工装（2026-11-29）

摇光关于固定rlib无TestAppContext的[blocked报告](<../../.local-data/stage3-ui-s8-blocked-h4k9q2c/report.md>)有依据，作为阻塞诊断接收，不算六链通过。开阳实际运行offline/locked的gpui/test-support no-run，退出101，缺gpui-pre-bench-metrics包，见[精确命令/锁不变](<../../.local-data/stage3-t2-fix-final-lead-20261129-r1/test-support-check.json>)与[stderr](<../../.local-data/stage3-t2-fix-final-lead-20261129-r1/test-support.stderr.log>)。该特性还有额外测试依赖，本轮不解除offline、不改锁、不补假包/vendor或上新版本。

替代路径已由开阳实际验证：用原四个app依赖，在私有固定源码副本追加入口，正常gpui_platform::application/WindowOptions{show:false,focus:false}可构造实际Editor/Context/Window与TextInput；直接调用EntityInputHandler的合成marked/preedit→unmark/committed断言通过。私有编译0、PID37328运行0/1.285669s、window.is_visible=false，隔离hidden-native-root，无系统输入/剪贴板/面板/输入源选择。见[工装源码](<../../.local-data/stage3-t2-fix-final-lead-20261129-r1/hidden_context_smoke.rs>)、[运行](<../../.local-data/stage3-t2-fix-final-lead-20261129-r1/hidden-context-run.json>)及[输出](<../../.local-data/stage3-t2-fix-final-lead-20261129-r1/hidden-context-run.stdout.log>)。stderr有macOS TIS缓存/布局提示，不能写0字节。进程已自然exit0并移除私有窗口。

这只是本机隐藏原生上下文构造/输入实体smoke，不是TestPlatform/headless跨平台测试，不算OS IME、AX/键盘/视觉或六条完整Editor链。生产app/view/worker/资产未改，入口不加入产品。

现在放摇光**只准备私有六链runner**：

- 在新的.local-data私有目录，从开阳本轮fixed/hidden-context-snapshot复制app源，保view/worker生产主体逐字前缀；以追加模块访问真实Editor私有方法，交入口、断言和最小工具差异，不改共享生产app或增加用户可见开关。若工装揭示产品问题，先交精确事件/失败断言，由开阳定点放修。
- 用正常App/隐藏Window而非TestAppContext，show=false/focus=false、不activate；使用合成事件、真实TextInput实体和EntityInputHandler preedit，不发送OS键鼠/快捷键、不读剪贴板、不弹原生文件框。打开路径分支可用匹配的受控选择结果，不把面板本身视作已测。
- 覆盖§8六链的实际request_*/apply_event/on_os_close_request/输入订阅，保原实体与权威来源；允许受控EditorBackend记录命令并注入匹配/迟到事件，但不得复制Nav状态机。worker/CoreApp原C1/C2正向仍保，必要时让受控队列连接真实execute/隔离CoreApp，不改生产契约。
- 明确取消或接管Editor::new自动init/poll任务，避免后台安装覆盖受控backend。所有CoreApp/环境根均只指私有合成目录，不能默认真实旧根。每链独立初态/实体或明确重置，无sleep忙等，结束移除owned隐藏窗口并退出；失败也保输出和超时收尾。
- 摇光可用既有四份固定rlib私有rustc编译工装，不自行Cargo/启动任何原生进程。开阳独占运行/窗口生命周期与最终采证；不改本轮smoke文件、二进制或旧证据。

交完整私有源码、入口命令、六链断言映射、生产前缀/依赖/资产SHA与未验项。T2仍有新六项失败，暂不接任务/advance/预取消或四项core扩展；可见新GUI的颜色/小地图/AX/Tab/IME和语义缩放仍另验。

## 10. 六链主会话执行与清理责任定点收口（2026-11-29）

作者私有runner经主会话固定/独立编译/实际执行，生产view73081e6c/worker b9df0d45/flow及资产未改。原版链1/5给同一prepare先Failed再CandidatePrepared，flow正确只消费首结果，随后工装expect release id导致PID49101/-6，无六链summary，不能算产品失败。主会话只修私有工装：两个独立旧请求各一终态、合成输入显式完整UTF16替换、每链catch前置错误；再修初始open_document已产生一次prepare的计数基线，不放宽“不得新增prepare”正确期望。

最终V3 PID52361/23:38:29–23:38:33 Asia/Shanghai，native进程exit0/3.466431s，39检查38过1失败、2观察、0工装前置错误；wrapper因断言失败101。V2的36过3失败中两项组合/Finalizing是假计数问题，已排除；三版日志/补丁/SHA全部保留。见[完整主会话报告](<../../.local-data/stage3-ui-six-chain-lead-20261129-r1/report.md>)及[V3逐项输出](<../../.local-data/stage3-ui-six-chain-lead-20261129-r1/v3-run.stdout.log>)。均show=false/focus=false、各版私有根、无系统输入/剪贴板/面板/输入源选择；stderr有macOS TIS提示。不算物理IME、可见颜色/小地图/AX/键盘、实际FileStorage保存重开。链4的保存结果是受控事件，不能写成落盘证据。

38个正向按实际Editor回调分支/真实TextInput合成组合和同Entity保护范围接收，保全部正确期望。6.5受控backend在旧Release失败后又成功准备/采用第二候选，Opened无条件clear_nav_silently确实清candidate_cleanup；但这条成功组合绕过现真实worker单候选门，**尚未证明真实worker完整可达或用户丢会话**。6.2观察则确认app清理未结仍会投递Prepare，真实worker应拒第二候选。2.8是直接seed Home+模型preedit的非正常可达状态，不计吞字产品回归。

现在只放摇光以下app状态保护与工装收口，不重设计UI、不接T2：

1. 已有candidate_cleanup责任未结时，在app准入层拒绝New/Open新意图/Prepare，沿用现有清理提示及重试释放；不能只依赖worker逐次拒绝。保Home非破坏性换页/普通草稿以及匹配Release完成后正常新建。不要把orphan集合中已失败旧请求变成永远阻塞新建的无解门。
2. 导航意图清理与候选清理责任分离：普通Opened/Closed/取消导航不能无条件抹candidate_cleanup；匹配intent/candidate的CandidateReleased才清，或在明确销毁该backend根/窗口时结束责任。不得以“新Opened就是旧Release完成”作替代确认。迟到自有Release不关闭当前已采用会话，失败保重试，单候选数量仍有界。
3. open_home_recent加同一模型组合隐藏保护，保普通继续编辑可达；这是原全隐藏入口契约的防御一致性，不声称修复了已测用户吞字。
4. 从主会话V3的正确工装前置/相对计数继续，在新私有目录交修后runner。不得再给同一请求双终态或把初始prepare算新操作；不修改本轮fixed/V1/V2/V3证据。新清理门应直接断言不投递第二Prepare；若旧6.5前置因此被正确拒绝，适配私有调用形状验证同一保责期望，不硬造真实worker不可能成功的事件串。补匹配Release→新建/正常Closed→采用的正向，并以现有真实CoreApp/worker证明第二候选拒绝，不用受控backend成功替代。

仅app与对应UI文档/矩阵、私有测试工装；不得改core/根Cargo/锁/依赖/vendor、不自行Cargo/启动原生进程。交一个完整源码＋资产＋许可证固定候选、实际私有编译/正确断言映射与未验项。开阳统一复验并运行新隐藏runner/可见GUI，T2按任务卡§14独立收两窄点；阶段3不pass。

## 11. §10独立执行后的无会话重试入口收口（2026-11-30）

主会话固定view `d6c2a4eb4592e2860042c4ae6966cbe82ad80eede9cc4311f90a80d40837ee9d`，worker/flow/八资产未变；同树统一fmt/严格Clippy/404/release通过。独立编译新私有runner后实际PID71064，2026-11-30 00:00:00–00:00:04 Asia/Shanghai自然exit0，输出46真断言/0假/0观察/0前置错误，作者预计45与实际不符，以[原stdout](<../../.local-data/stage3-t2-ui-fix3-lead-r1/ui-run.stdout.log>)为准。show=false/focus=false、无OS输入/面板/剪贴板，进程已结束；stderr有TIS提示。W1真实Mock CoreApp/worker证明第二候选STORAGE_CONFLICT与释放后prepare恢复，原C1/C2仍2/2。见[主会话报告](<../../.local-data/stage3-t2-ui-fix3-lead-r1/report.md>)。

三个定点修复按合法已测范围接收：cleanup未结app不新投Prepare/Open、普通清nav保责任、Home组合防御及普通继续编辑/匹配释放后正常Closed→Opened。链4仍为受控保存事件，不是FileStorage保存重开；6.5直接测共同clear方法，不能扩大成所有Opened/Closed组合都已跑。以下两窄点收口，**不是新增两个产品动态失败**：

1. **无当前会话时也有实际可用的释放重试入口。** 现重试按钮只在Canvas，非Canvas banner仅文字。静态故障链：Home首次New→Prepare成功→Adopt拒绝/失败→Release失败，此时session_open=false，New/Open/reopen被cleanup门挡，又无继续编辑可回Canvas，提示所说的重试动作不可达。尚未证明真实worker完整可达/用户丢会话；按已有防御故障契约，在现有Home/其他非Canvas错误条接同一release重试动作，保模型面板/实体/草稿/组合，不加新页面或重设计。按钮用现有key_button的鼠标＋Tab/Enter/Space路径，不另造手工清cleanup或清problem假成功。
2. **工装6.8纠正证据分类。** 原release在6.4已Failed，6.8又对它发CandidateReleased；该requestId已消费，只能证明Unknown/无效终态被忽略。允许保留为显式标注的无效事件负测，不称合法仍在途Release跨会话到达；若补合法迟到链，必须给完整独立已登记请求/单终态/worker单候选与epoch时序，不能硬造真实worker不可达的成功串。原C1/C2真实worker跨代次Release证据按原范围保留，不要求伪造另一条。

摇光只修以上入口及必要共用回调，新增私有runner覆盖**无当前会话**首次打开故障：采用提交拒绝或受控失败→自有Release失败→现有非Canvas重试实际回调投新请求→匹配释放→首次New/Adopt恢复。每请求单终态，拒绝提交不能伪造请求；保Home非破坏换页、普通草稿/IME守卫、已有45项合法断言与C1/C2/W1，46实际输出保原证据，不覆盖。真实worker未证明可达的故障明确标为app防御链；不能仅直接调用release_candidate声称已点可见按钮，至少复用按钮同一方法并核渲染分支存在。

交新完整26文件候选＋八资产/许可证、生产前缀/依赖SHA、工装编译与未验项。不得Cargo或启动原生进程，不动core/根依赖/锁/vendor。本轮T2 core已按任务卡§15接收，八方法可作为后续app契约基线；**本次只修清理入口，不顺带接任务/advance/close预取消、HTTP或四项core UI扩展**。新可见GUI的颜色/≤1120小地图/AX/键盘/真实IME与保存重开仍由开阳另验，阶段3不pass。

## 12. 无会话重试入口接收与app后台任务A批放行（2026-11-30）

作者view f8bf902a的新同源重试回调/非Canvas page_banner已主会话固定。首统一fmt1，仅一字符串换行；Clippy/404/release过。开阳cargo fmt只修该hunk并断言无其他生产变化，新view `9e0d298786e4ad2023006ae48c98b31fea3c166b4e8d3d563e6c4e010c925141`；作者原包保留，私有工装生产前缀仅同步格式、suffix不变。修正后fmt/严格Clippy/core250＋app154＝404/release及原18/另2/公平1/T1四＋十/M1 29/M3-P21/C1C2全过，163输入稳定。见[主会话完整报告](<../../.local-data/stage3-ui-home-http-lead-r2/report.md>)。

新隐藏runner PID30470，2026-11-30 08:09:24–08:09:27 Asia/Shanghai自然exit0，55真/0假/0观察/0前置错误；作者54为静态check调用位置数，不改写实际55。新增7.0–7.7实际无会话Home→Prepare→受控Adopt失败→Release失败→New/Open/reopen拒绝→page_banner真实按钮构造分支→同源回调投新Release→匹配释放→首次采用恢复。W1真实worker及原C1/C2均过；6.8/7.8明确无效/重复终态负测，不称合法迟到Release。6.8的文字还把原失败请求说成6.6重试完成，仅按无效事件实际路径记录，不因此重开产品修复。

**§11入口按此实际范围接收**，不代表真实worker可到达整条故障、可见点击/Tab/AX/IME或FileStorage保存重开。所有窗口show=false/focus=false，无系统输入/面板/剪贴板，进程已结束，stderr有TIS提示。链4保存仍受控；颜色/小地图/原生键盘等硬门保留。

现在放摇光按[app任务A实施卡](<app-task-contract.md>)实现后台单在途Advance＋Submit/Cancel/Repair/Refresh命令与U11/U3权威投影，公共core八方法稳定；不新建任务线程/文件表、不在UI等T锁/IO，Home保同会话/任务/草稿。A批顺带纠正重试拒绝仍写“已提交”的静态提示问题，保problem/cleanup，不撤销已接入口。产品生成按钮本批保持禁用，原生成工作流/关闭预取消为B批另卡，不加演示控件，不接HTTP或四项新core UI接口。app归属可改commands/model/core_backend/flow/view及必要私有task_driver/文档；根依赖/锁/core/vendor/Cargo/窗口仍不动。阶段3未通过。

## 13. app A运行正向与定点返工（2026-11-30）

主会话固定app四文件新候选与core H1，411源测/release/原回归全过，但fmt1与严格Clippy101不通过。原工装未给新Opened初始RefreshTasks回包、W2用post-open旧epoch、BUSY后未过250ms便要再提交，导致假失败/前置panic；只修私有前置/逻辑时间/真实epoch后，新隐藏V2 PID48337自然exit0，70真/0假/0前置错误，实际Mock CoreApp/worker W2成功/取消/失败后刷新/跨文档归属拒绝通过。保全部合法已证范围，不把原工装失败返产品。

另补实际Editor受控错误链及真实task_failure投影函数，extra PID49455自然exit0/wrapper101，72检查70真/2假/0前置错误：tasks=None+IO_ERROR仍显示“任务表已刷新 · 0 条”且无可见错误；真实UnsupportedImageSize detail被投影丢弃。只按[app任务卡§7](<app-task-contract.md>)收错误可见/保detail与app三项Clippy/fmt，保本轮70正向及同源重试提示已修路径。工装从[主会话V2](<../../.local-data/stage3-h1-app-a-lead-r1/ui-v2/>)继续，不重演初始刷新/旧epoch/250ms假失败；私有封套Box适配可改形状，不改场景/期望。

三隐藏进程均结束，show=false/focus=false、无OS输入/面板/剪贴板，stderr有TIS提示；链4保存仍受控，W2未保存重开，不算可见GUI/AX/真实IME或B批闭环。H1/H2实际socket与清退另卡未过，A批整体不接收，阶段3未通过。见[完整主会话报告](<../../.local-data/stage3-h1-app-a-lead-r1/report.md>)。

## 14. app A修后接收与B设计拆分（2026-11-30）

新固定view80c3dbfe/worker3b586642/commands847a4362/model7efc7bd2；flow/mod/main/八资产未变。主会话统一fmt/严格Clippy/413源测/release/原任务回归和C1/C2全过，166输入稳。新编译实际隐藏PID70637，09:13:44.843467–09:13:49.130942 Asia/Shanghai自然exit0，76检查76真/0假/0前置错误，保原70范围并新增链10六项全过：失败表保留/不假报成功/提示可见/原problem和retry优先/部分读取分别诚实/detail原样。W2真实Mock CoreApp/worker输出UNSUPPORTED_IMAGE_SIZE。

**接收app A后台驱动/权威投影范围**。仍不把6.8/7.8无效事件负测、受控存储错误回调、合成preedit、受控save或未重开W2当可见GUI/AX/真实IME/保存重开通过。进程已退出、无OS输入/面板/剪贴板，stderr TIS提示保留。HTTP合法前置16过但另有五原协议失败/静态资源缺口，另卡返修不撤A已证范围；[完整独立报告](<../../.local-data/stage3-h1-app-a-fix-lead-r1/report.md>)。

只放摇光按[app任务卡§8](<app-task-contract.md>)提交B1生成/真实image结果节点和batch、B2节点任务/取消repair、B3原NavIntent预取消/刷新/保存/精确close的React源码依据与分批设计，不放实现或临时演示控件。公共core扩展仍未批准。原视觉/颜色/最小窗小地图/可见Tab与AX/真实IME保存重开等UI硬门不撤，阶段3未通过。

## 15. B设计选型与第一批worker接口（2026-11-30）

原React生成入口/参数/布局依据经主会话核对，单worker接法A选定。只按[app卡§9](<app-task-contract.md>)及[B1a-I精确实施卡](<app-generation-b1-contract.md>)放commands/model/core_backend/必要私有generation模块与非GUI工装；先修提案的batch重试槽、部分创建、U9 Unknown与B3顺序/取消确认假设，再实施I。view/flow本批不变，原生成按钮仍不启用，不加顶栏/临时控件；真实结果节点/参数worker先定契约，II再接原入口，B2/B3/B1b不偷跑。

本轮app A源未变、154源测/C1C2重新通过，原§14隐藏76接收范围保持但未重新运行GUI；core/HTTP24场景22过2fixture失败另卡，不倒填新窗口证据。[完整报告](<../../.local-data/stage3-h1-r3-b-design-lead-r1/report.md>)。颜色/最小窗小地图/AX/Tab/真实IME/保存关闭重开等原硬门不撤，完整七页/十二节点/五适配器范围不缩，阶段3未通过。

## 16. B1a-I编译例外与预验证两点（2026-11-30）

168输入稳，统一413/fmt/严格Clippy/release和原回归全过。B1a-I原真实worker工装40/40；补充42为40真2假，只返[B1卡§5](<app-generation-b1-contract.md>)的设置目标Generator与全批尺寸变更前校验。40正向/部分创建事实/U11失败/U9身份保持，I不整体接收、II/B2/B3仍不启。

view0cf1b051较A只有新结果空匹配和注释，统一flow先路由回收，两新命令无UI构造/入口；批准这项穷尽编译适配，不要求另起消息通道，不称UI已接入。flow/main/资产不变。H1/H2另卡按固定实测24/24接收，不当UI任务闭环。[完整报告](<../../.local-data/stage3-h2-r4-b1a-i-lead-r1/report.md>)。本轮没有隐藏/可见窗口/AX/OS输入/真实IME，旧76不倒填新树。原视觉及保存关闭重开等硬门不撤，阶段3未通过。

## 17. I两拒绝路径通过，合法全局尺寸仍待收口（2026-11-30）

worker572475af、view/flow/main/八资产未变；主会话原40、原正确期望42和作者42均全过，统一413/fmt/严格Clippy/release及原回归过。但新增全局合法尺寸补测44为43真1假，supported_sizes模板并集误拒1152x2048；仅按[B1卡§6](<app-generation-b1-contract.md>)做现有core目录快照准确全局字段及worker消费，不开始UI/flow/II/B2/B3。I未整体接收；原A已证范围保持，无新隐藏/可见GUI、AX或真实OS IME输入，不倒填旧76。[完整报告](<../../.local-data/stage3-b1a-i-fix-lead-r1/report.md>)。

HTTP r6已24/24收口同步，仍不能替代原生成器入口、节点内任务取消/repair、关闭预取消和保存重开。原React布局/颜色/最小窗小地图/Tab与键盘/AX/真实IME/三档视口硬门及七页十二节点五适配器最终范围不撤，阶段3未通过。

## 18. I worker接收，II仅在原节点接线（2026-11-30）

§9.53主会话core api254e2d20/worker74af1546准确全局字段与消费最小差异，168稳、fmt/严格Clippy/413/release及原回归/新Retired全过；独立core新rlib下原40/主会话42/两版44分别全过。按[B1卡§7](<app-generation-b1-contract.md>)接I接口范围。view0cf1b051/flow/main/八资产仍未动，无新隐藏/可见窗口，不倒填旧A76/旧GUI。app invalid目录/外文档reuse跨会话/物理I/O未验项保留；[完整报告](<../../.local-data/stage3-b1a-i-catalog-final-lead-r1/report.md>)。

只按[II卡](<app-generation-b1a-ii-contract.md>)接原Generator body模型/尺寸/数量/参考条/生成按钮与共同键盘回调：先确认草稿/拒IME，单意图防重/冻结身份与参数，只ready逐U9，真实任务/媒体权威合并。不能新顶栏演示壳、静默取首prompt/忽略未接来源、改尺寸或伪造状态；B1b完整多prompt等保后续。Home非破坏、NavIntent/ConfigScope/输入实体/新视口/选择保持，B2/B3不偷做。真实视觉/三档视口/AX/Tab/OS IME与保存关闭重开仍开阳另验，II尚未接收、阶段3未通过。

## 19. II新隐藏链实跑与可见验收暂缓（2026-11-30）

§9.54固定view b12bfc9b等六app文件，169输入/417/四质量/原回归过，实际worker46/46。作者原隐藏Opened未登记，PID97041仅0真2假后refresh id panic/native-6，不计产品失败；只补合法前置后的PID97442自然exit0，原9/9过，show=false/focus=false、真实TextInput合成preedit而非OS IME，仍seed配置，不是生产模型读取可达性证明。

补充PID97782自然exit0但17为10真7假/wrapper101：自有配置Loaded丢失导致生成卡住、旧Some失败资格、匹配batch Failed永久门、破坏导航后仍新生成、fallback跳过首空prompt、停止意图后吞部分错误；按[II卡§8](<app-generation-b1a-ii-contract.md>)五组定点修，保部分图合并/零孤立U9正向及原9/46/I/A。不撤原视觉与操作基线，**不进新可见窗口，II未接收**。

三个隐藏进程均结束；以上为§9.54历史记录，当前以§20为准。

## 20. 新II窗口有限正向接收，语义缩放与确认投影定点修（§9.55）

新候选view a489159f/generation8d7f5361经169稳/420/四质量/原回归/worker46及原17/独立配置恢复32/纠正作者22通过，五组业务返修收口；L1入口参考载荷＋L2 core摘要10＋本轮core字节原叶按组合级别接收，不冒称单条端到端原始字节。[独立报告](<../../.local-data/stage3-b1a-ii-fix-lead-r1/report.md>)。

release b1cb25c5新可见PID3128/CG5727、11:16:06–11:21:29，68命令/16原图。真实鼠标新建/移动prompt/连线、原生ASCII g-u-i/CmdEnter提交并保存、鼠标和Space两次独立mock任务Succeeded/媒体落盘；AX参数按钮/文本框角色名称与焦点可读，ShiftTab到数量/Enter打开1–4选择器/count2确认、真实已确认模型picker、Home当前卡/继续同会话均有证。实际三档内容1440×920/1200×820/1080×720，底栏文字可见，1080小地图隐藏。命令10失前台守卫拒绝未输入，重新显式激活后继续。见[新GUI报告](<../../.local-data/stage3-b1a-ii-gui-lead-r1/report.md>)。

仍不收II整体UI：实际约62%缩放时node body固定字号/尺寸导致subtitle裁切/字段折行；默认模型已确认且任务成功但仍展示旧subtitle“模型未配置”。仅按[II卡§10](<app-generation-b1a-ii-contract.md>)修同坐标缩放与确认模型展示，不重设计、不改编排/core/根锁。原React world scale/threshold0.75/语义隐藏规则为依据；保Input Entity/preedit/草稿/选择/新视口与AX坐标，不以清实体绕过。

配置是私有根合法U14预布置，不称GUI配置编辑通过；两媒体是合法1×1 mock，不当普通可辨媒体视觉验收；系统IME/候选窗/中文组合保存重开等硬门保持。本节为§9.55历史记录，当前以§21为准。

## 21. 低倍Generator改善，但输入连续缩放与资格仍未收（§9.56）

新view e33a8ccb，169稳/422/四质量/原回归/worker46/隐藏32与22/参考10全部过。新release052236fe、PID6521/CG5825于11:36:43–11:41:38实际60命令/11原PNG；新建/gui原生按键提交/连线/点击和Space两mock成功媒体、三档内容1440×920/1200×820/1080×720有证。实际约55/63%下Generator size保持一行/参数同缩放、单候选确认模型显示且旧未配置字幕不再出现，按此有限范围认可。[GUI报告](<../../.local-data/stage3-b1a-ii-ui-gui-lead-r1/report.md>)。

提示词编辑模式仍固定大字/高度，低倍AX field119.5×114、大倍228×126，底边被node裁切；滚轮55→101→55焦点/三字符保持，不等Entity ID/preedit/OS IME通过。命令41后63→55视口变化原因未定，仅记录观察，不增确定失败根因。主会话另纯度量3项0过：负inset夹+0.01使端口公式偏6.01px，合法文档0.05被内部夹0.1，两个根因；不是实际鼠标无法连线证明。

固定Ely Input外框显式重设ControlSize字号，但同一TextInput实体继承GPUI父级font/line-height，公开接缝已实读，不是框架无解。按[II卡§11](<app-generation-b1a-ii-contract.md>)只做app局部frame/同实体，不复制输入引擎、不改vendor/全局Theme字体，保caret/选择/AX/IME坐标，下一窗口另验。

天玑只读后主会话真实默认双候选尺寸/显式provider差分7项5真2假已证app预检缺口，core正向保持；默认标签不可预报首项即实际winner，显式disabled/provider disabled必须诚实且建图前拒绝。与signed/文档zoom/输入frame同按§11四组定点修，不重设计、不启B2/B3/B1b、不改core/根锁。两隐藏自然0、十jobs全收，GUI-15非OS关闭；真实IME/参考条/完整AX/保存OS关闭重开等仍未验，II整体/阶段3不通过。本节为§9.56历史，最新以§22为准。

## 22. 短输入连续缩放与当前源中文上屏有证；多行/端口/picker仍定点返（§9.57）

新view0aea5750/generation9896864c，169稳、425/四质量/原回归/worker46/隐藏32与纠正22/扩展R2 46/参考10全过，原三纯度量3/3及七路由7/7。signed/合法文档zoom、默认None与显式provider/model资格已按范围收口，不返core/I/A/H1H2。[独立报告](<../../.local-data/stage3-b1a-ii-11-lead-r1/report.md>)。

新release7daafe28、PID10738/CG5971，12:10:55–12:20:00实际151工具命令、24成功原PNG；另1失败capture原图保留但排除，前台守卫/旧工具菜单名和一次已有文件名assert如实记账。短输入100→83.5→61.88→100的AX框238×102→198×84→145.5×66→238×102，font/line-height可见连续、焦点/内容保持；三档内容1440×920/1200×820/1080×720，小地图1080隐藏，上一轮短输入固定114高已不复现。扩展I1/I2创建frame时同Entity/draft/selection/cursor/合成marked保留，但无实际布局，不当caret几何证明。[新GUI报告](<../../.local-data/stage3-b1a-ii-11-gui-lead-r1/report.md>)。

本轮只读当前微信输入法pinyin身份，真实n/i/h/a/o形成可见underline的ni'hao，空格上屏你好并CmdEnter实际保存；gui预编辑在缩放/三档保持。未切输入源，未验外部候选窗位置/精确原生选区/其它输入法，不能把此当前源子集写成全部IME通过。命令98 Unicode多行注入没改变文本，16/17图名不算十六行，实际多行由原生逐键1/Enter形成。

**仅按[II卡§12](<app-generation-b1a-ii-contract.md>)返三组**：原生8行/16字符/末行12已真实保存，但100% AX[637,565,238,136]、61.88%[650.5,575.5,145.5,88]，只见前约五行，末行caret被父框剪；需输入自身真实bounds/内部scroll受可用高度约束，不能只overflow_hidden。端口signed/中心公式正确仍被card mask裁掉外半圆，原版外伸视觉未还原；62%本轮真实中心拖动建边/一次Mock成功保持，不称鼠标无法连线。disabled显式模型被选项过滤后fallback误称未在配置，是确定静态分支，需按确认DTO诚实标记，未做可见禁用配置实测。

默认多候选size picker首模板范围及首模板无default、低倍header/图标/空参考占位为静态提醒，不计新动态失败，不擅改路由政策/建议与全局合法表。12jobs/四隐藏全收，GUI SIGTERM/native-15非OS关闭；B2/B3/B1b不启，II整体/阶段3未过。完整参考条/可辨媒体、原视觉、取消repair/保存OS关闭重开/十二类与跨平台硬门保持。本节为§9.57历史，当前以§23为准。

## 23. 默认note/端口/picker有限收口，prompt仍需真实运行期限高（§9.58）

新view87de14d6、generation9896864c不动，169稳、425/四质量/原回归/worker46/原32＋Q-I扩展46/度量3/路由7/参考10全过。新releasebdd8d593/PID16144/CG6189，13:08:42–13:15:26实际111命令10成功图，前台守卫拒绝命令3/15。默认prompt八行/16字符保存，100% AX238×112与footer重叠、末行12/caret不可见，62%隐藏footer后145.5×70/末行可见。真正note100%八行末行23/caret在238×80内可见；端口100/62%完整外圆按此有限视觉收口。picker禁用/缺失fallback源码/源测分支认可，不称可见配置全验。[GUI报告](<../../.local-data/stage3-b1a-ii-12-gui-lead-r1/report.md>)。

resize尝试未建立节点宽高改变，04/05/10图名不当缩小节点证据；06/07重叠区域仍为旧prompt，09才是实际note八行。创建期预算漏footer22/gap4/固定px边框、同节点不更新rows不能满足runtime。只按[II卡§13](<app-generation-b1a-ii-contract.md>)先交同Entity原Render根限高＋单轨grid公开接缝私有原型，实际布局后查输入内部bounds/caret/选区，不只父div或cached盒；先验证再动生产，不清实体、不改vendor/锁。十jobs/一隐藏全收，GUI-15非OS关闭；本轮未新验IME/源切换/三档/生成/关闭重开，旧证据只保原候选范围。II整体/阶段3未过，原视觉/参考条/取消repair/保存OS关闭重开/十二类与跨平台硬门保持。本节为§9.58历史，最新以§24为准。

## 24. 先修私有工装重入，尚无新布局或GUI通过（§9.59）

生产仍view87de14d6/generation9896864c。首次私有原型独立编译0，但hidden在持InputProbe根update借用时draw触发重复借用SIGABRT/-6，七项实际输出0/summary缺失，没有可核内部bounds/caret/选区数值。两PID已wait/reap，不当adapter布局失败或七项通过，更不冒称新可见GUI/IME。[首次报告](<../../.local-data/stage3-b1a-ii-input-layout-lead-r1/report.md>)、[静态审查](<../../.local-data/stage3-b1a-ii-input-layout-review-lead-r1/static-review.md>)。

只按[II卡§14](<app-generation-b1a-ii-contract.md>)修私有调度，补内部bounds、空selection末行caret/非空选区及真实frame/zoom/预编辑保持；完整私有门通过前不改生产。§9.58默认note/外端口/picker仅保已证范围，默认prompt裁剪未收。未新做AX/键鼠/真实IME/配置/生成/关闭重开；II整体/阶段3未过，原视觉/参考条/十二类/跨平台硬门及B2/B3/B1b冻结保持。




