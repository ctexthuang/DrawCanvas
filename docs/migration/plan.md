# DrawCanvas Rust + Ely GPUI 迁移方案

> **当前进展（2026-12-10）**：用户要求功能与 UI/UX 完整对齐当前 `main`。基准更新至 `f4f5dde`（v0.0.10、七页/十三类节点），范围、差距与验收统一见 [当前主版本对齐](main-parity.md)。参考图文件夹已接前移/后移/移出、多选添加及拖入处理，含列表过期保护、整批撤销和保存往返；系统拖放尚未通过工具实测，范围见 [core §25](core-contracts.md#25-参考图批量添加与拖入2026-12-10)。多行输入运行期适配已通过私有门后接入；图片节点多选导入已接首图填充、其余向下新增及整批撤销/保存，用户指出的节点顶边和首页卡片圆角已修正，详见 [core §26](core-contracts.md#26-图片节点多选导入2026-12-10)与 [本批报告](../../.local-data/image-node-import-20261210/report.md)；最新 core305＋app192＝497 测试、fmt、严格 Clippy、release 通过；前一输入布局批次 2,065 项证据保留，本批未重跑。十三类节点与新版文档字段、真实受管最近项目/安全切换、自动编号、所选文件导出和首页更多/删除已接；删除保修订/hash/任务/dirty，Unknown 只确认缺席，保存准入与会话退休串行。原生菜单/确认/取消/重开及三卡→两卡有界验收已记录，外部操作改变 A/B 合成项目不冒充自动最终确认。受管最后访问排序与 RFC3339 展示时间解析已补，最近记录失败不影响画布保存；原生顺序/重启及故障恢复重试有界通过。外部来源关联、缺失副本按同原生 id 恢复、文件卡标签/确认文案已接且实际导入/导出/重启恢复通过；原文件与导出字节保持。文件打开已复用源身份并保留当前会话编辑，历史 remap 来源在导出后继续保留；历史身份缺失兼容、外部修改同步、完整日期、键盘/视觉与其他业务仍待补；一次未复现的保存面板等待继续跟进。基础图撤销/重做、原工具栏与根快捷键已接，未提交多行文本的撤销/重做、视口独立、保存后重启内容保持/历史清空已有最终 release `59f36e31…` 的原生证据；任务写回清历史、Home 会话历史与批量粒度差异见 core §21。会话内节点复制/粘贴、全选与右键复制已接，整组撤销、文本复制隔离、标记替换失效与重启保留已在 `5531f8cb…` 原生验证，剪贴板图片/文件/URL 等仍缺（core §22）。图片右键组成参考文件夹、缩略图/折叠、生成器参考解析及原子撤销已接；组合 GUI 与最终冷启动/展开分别有 `26612cff…`/`6a348f48…` 的证据，文件夹完整编辑仍缺（core §23）。阶段3、全部业务与完整视觉对齐仍未通过。**下方2026-11-30及更早“当前/冻结/只放”表述均为当时的历史范围，后续以本条和新对齐记录为准。**

**当前以§9.59为准（2026-11-30）：生产继续冻结view87de14d6/generation9896864c，未产生新生产候选。§13私有原型28源/169保护项/11公开API源/四extern前后稳定，独立rustc PID28252 exit0/1.773257s，新binary005fb8b1；原样hidden PID28267在首次显式draw时因根InputProbe重复借用SIGABRT/-6，1.235996s，检查输出0/summary缺失，不是七项失败或通过，也不能判adapter无解。两PID已wait/reap，未开可见窗口。仅按[II卡§14](<app-generation-b1a-ii-contract.md>)修私有工装调度并补真实bounds/caret/选区、frame/zoom/preedit矩阵，再由开阳执行；生产接线仍不放。§9.58的425/四质量与既有业务证据保原范围，本轮未重跑、不倒填。core/I/A/H1H2/资格/端口与picker有限接收不返，B2/B3/B1b不启，II整体/阶段3未通过。[首次独立运行](<../../.local-data/stage3-b1a-ii-input-layout-lead-r1/report.md>)、[静态审查](<../../.local-data/stage3-b1a-ii-input-layout-review-lead-r1/static-review.md>)。下文§9.58及更早为历史范围。**

**当前以§9.58为准（2026-11-30）：view87de14d6仅一生产文件变，169稳、425/四质量/原回归/worker46/原32＋Q-I扩展46/原度量3/路由7/参考10全过。新releasebdd8d593/PID16144/CG6189实际111命令10图：默认prompt八行100% AX112px高，与footer重叠、末行caret仍裁，62%隐藏footer后可见；默认note100% AX80px内部滚动末行23可见，外伸端口100/62%完整圆与picker禁用/缺失源码源测分支按有限范围接收。GUI resize尝试未建立尺寸变化，不按图名当已测；本轮未新验IME/生成/三档/关闭重开。十jobs/一隐藏全收，GUI SIGTERM/-15非OS关闭。只按[II卡§13](<app-generation-b1a-ii-contract.md>)先做私有运行期输入bounds原型，验证保同Entity的原Render根限高＋grid公开接缝，未实际布局过前不再直接改生产输入；cached外盒/创建期减rows不等已解。core/I/A/H1H2/signed/资格/原五组不返，B2/B3/B1b不启，II整体/阶段3未过，最终硬门不缩。[独立报告](<../../.local-data/stage3-b1a-ii-12-lead-r1/report.md>)、[新GUI](<../../.local-data/stage3-b1a-ii-12-gui-lead-r1/report.md>)。**

**§9.57历史记录（当前以顶部§9.58为准）：view0aea5750/generation9896864c仅两生产文件变，169稳、425/四质量/原回归/worker46/独立隐藏32与纠正22/扩展R2 46/参考10过；原三纯度量3/3、原七路由7/7，signed/文档zoom及默认None/exact尺寸/显式provider-model资格收口，不返core/I/A/H1H2。新release7daafe28/PID10738/CG5971，151工具命令24成功原PNG：短输入100→83.5→61.88→100连续font/line-height和AX框238×102→198×84→145.5×66→238×102保持焦点；当前微信输入法原生ni'hao→中文你好→保存有证，未切源/未验候选窗定位。新原生八行便签末行12与caret被父框裁剪，100% AX136高/62%88高仍未收；端口负偏移已正但外半圆被card mask剪掉，实际中心拖动/连线与一次Mock Succeeded保持。另disabled显式模型picker误标“未在配置”为确定静态分支。只按[II卡§12](<app-generation-b1a-ii-contract.md>)收这三组渲染/展示窄点，不启B2/B3/B1b，不改core/根锁；II整体/阶段3未通过。12jobs/四隐藏全收，GUI SIGTERM/native-15非OS关闭，无旧根/Keychain/付费AI/HTTP/提交推送。完整关闭重开/参考条/十二类/原视觉与跨平台硬门不缩。[独立报告](<../../.local-data/stage3-b1a-ii-11-lead-r1/report.md>)、[新GUI](<../../.local-data/stage3-b1a-ii-11-gui-lead-r1/report.md>)。**

**§9.56历史记录（当前以顶部§9.57为准）：view e33a8ccb仅一生产文件变，169稳、fmt/严格Clippy/core259＋app163＝422/release/全部原回归/worker46/隐藏32与22/参考摘要10过；既有五组/I/A/core/H1H2保持。新度量3项0过（负偏移被夹正与合法文档zoom再夹两根因），路由差分7项5真2假（默认两候选exact2048 core取候选1正确而app误拒；禁用显式provider时app预检误放、core正确拒绝）。新release052236fe实际PID6521/CG5825，60命令/11图，Generator低倍参数和单候选确认展示改善，输入框仍固定字号/高度裁切；同TextInput可公开继承连续font/line-height，非必须改框架。只按[II卡§11](<app-generation-b1a-ii-contract.md>)四组定点修signed/文档zoom、局部输入frame、默认None候选资格、显式provider/model禁用门；不改core/根锁，不启B2/B3/B1b。GUI已SIGTERM/native-15，两隐藏和十jobs全收，无HTTP/旧根/Keychain/付费调用。II整体/阶段3未通过，真实IME/关闭保存重开等硬门不撤。[独立报告](<../../.local-data/stage3-b1a-ii-ui-fix-lead-r1/report.md>)、[新GUI](<../../.local-data/stage3-b1a-ii-ui-gui-lead-r1/report.md>)；下文§9.55及更早段落均按历史保留。**

**§9.55历史记录（当前以顶部§9.56为准）：view a489159f/generation8d7f5361，仅两app生产文件变动，169稳，fmt/严格Clippy/core259＋app161＝420/release/全部原回归/真实worker46通过。原17正确期望全过，独立不seed配置成功/旧Some失败与明确重读恢复/身份/导航实际32/32，纠正作者22/22。两参考L1载荷/L2真实core摘要差分10/10/本轮core字节原叶组合接收，单条原始字节端到端未测不冒称。五组业务返修收口，不回退I/A/core/HTTP。新release b1cb25c5实际PID3128/CG5727，68命令/16图：原节点ASCII按键gui落盘、连线、鼠标与Space各一mock任务成功/真实媒体、AX/ShiftTab/Enter子集、Home继续编辑、三档视口有证，1080小地图隐藏/底栏文字可见。真实62%缩放仍裁切控件，确认模型可用却显示旧“模型未配置”，只按[II卡§10](<app-generation-b1a-ii-contract.md>)定点修UI；II整体/阶段3未通过，B2/B3/B1b不启。真实OS IME/配置编辑/参考条/取消关闭保存重开与原视觉硬门保持，1×1 mock不是可辨媒体验收。GUI已SIGTERM/-15收尾，四隐藏与全部15job已收，无本轮HTTP/Keychain/付费调用。见[评审§9.55](<stage3-review.md>)、[独立报告](<../../.local-data/stage3-b1a-ii-fix-lead-r1/report.md>)与[新GUI](<../../.local-data/stage3-b1a-ii-gui-lead-r1/report.md>)；以下历史按日期保留，当前以本段为准。**

状态：第1阶段基线/契约与第2阶段macOS本机原生可行性已通过；当前第3阶段核心画布闭环尚未通过。首批API、受限JSON/JCS、D10消费、UI纯几何/调度及合成样例已验收；B2–B9指定快照126源测试＋10独立探针、B1-a–d指定快照141源测试＋13独立探针正式接收。UI五项最后边界经17项独立原样Editor/回调探针接收，见[阶段3评审](<stage3-review.md>) §9.17。最新固定为api687004b7＋app A四文件：166输入/42Rust/八资产稳定，core257＋app154＝411测试/release过，fmt1与严格Clippy101未过，见[完整独立复验](<../../.local-data/stage3-h1-app-a-lead-r1/report.md>)。锁673/c2e6c020…不变，release c1b1baa9…/19,702,288字节，未作可见GUI。原18/另2/公平1、T1四＋十/M1 29/M3-P21/C1C2分别全过。app原工装漏初始任务刷新/旧epoch/250ms门前置已隔离，私有V2 70真全过；extra72为70真2假，错误可见/detail仍缺。H2五组分别2过3失败，Retired正确期望0/1失败；不把通过的组合/未跑后续算完整网络验收。旧T2/55链正向保留，私有binary非可见GUI；本段为§9.48历史记录；当前以顶部最新状态为准。

M1已由主会话独立168源测试＋原29探针全过正式收口，见[实际复跑证据](<../../.local-data/stage3-readiness-checkpoint-lead-verify-3xsnh0dc/report.md>)；k_e649fd偏题返回已排除。M2八项与Unknown事实/知晓分离已按天玑固定141源测试＋27受控Editor探针接收，主会话实读原日志并回验90文件/产物SHA，见[交叉报告](<../../.local-data/stage3-m2-cross-review-tianji-r2/report.md>)；不是GUI或物理fsync故障证明。G10-R由主会话在群移后固定副本复跑原7项全部通过，追加零delta/旧flush后合并9项全过，见[复跑证据](<../../.local-data/stage3-g10-r-final-lead-u_i404il/report.md>)；仅受控时钟，真实墙钟最大等待待新GUI。core原子群移经独立174源测试/原M1 29/新增群移14接收；群移UI经固定147源测试/实际Editor鼠标受控链9项接收，未覆盖真实窗口或行内文本切换。此前321 release cbcba33b…的R4由主会话实际启动PID96352/CG4708，仅16条命令/3PNG与一节点私有保存子集；菜单AXPress -25204/exit2阻塞，未打字或切源，不能称IME或完整GUI通过。用户指出UI偏差后已SIGTERM停止并收集作业，见[运行收尾](<../../.local-data/stage3-editor-gui-run-r4-8noyfkq0/lead-run-summary.md>)及[评审](<stage3-review.md>) §9.36–§9.37。k_849409/k_8dff51偏题返回无执行证据已排除；v2原生面板五组尚无有效独审，新UI前不复用旧窗口作视觉验收。q3非面板正向/原panel限制保留，离线工具数量不算GUI。固定259候选真实GUI已执行（新PID18059/CG4656、141条命令/31图），新建/新增节点/连断/保存重开/存储失败保窗等子集有证据；不倒填本轮修复通过。Input外框/根FocusScope已核源码，实际颜色/焦点/IME及原吞字根因仍待新GUI。精确面板选择仍未验；新严格AX驱动31项离线检查通过、未启动GUI，见[工具准备](<../../.local-data/stage3-ax-driver-preparation-lead-rpmxbw32/report.md>)、[GUI报告](<../../.local-data/stage3-editor-gui-run-r3-q6paenqx/report.md>)及[阶段3评审](<stage3-review.md>) §9.30。M3-P请求准备层已由主会话固定227源测试＋原M1 29＋原M3-P 21全部通过正式接收，见[实际报告](<../../.local-data/stage3-m3p-fixed-lead-verify-hpmn5eey/report.md>)；k_698016偏题返回已排除。T1原三项及业务来源两项失败修后，task_store e501dab1…已主会话233源/原四项＋十项/原M1 29/原M3-P 21全部正确通过，私有内部层正式接收，见[最终报告](<../../.local-data/stage3-t1-final-lead-veh4s5kz/report.md>)。按[任务卡§11](<task-engine-contract.md>)已放天玑T2，任务执行/repair/cancel/关闭/重启与本地mock HTTP完整闭环仍未实现验收。新UI PID71663/CG4725实跑46命令/14图与三档内容尺寸后已SIGTERM收尾；结构/正常Home恢复有证，深色文字/最小窗小地图/原生AX与输入未完，且真实worker候选两探针0过2失败，按[UI卡§7](<ui-parity-contract.md>)返摇光，不接收R0/R1整体；见[GUI报告](<../../.local-data/stage3-ui-r1-gui-lead-bjo8vdsc/report.md>)、[候选失败](<../../.local-data/stage3-ui-candidate-lead-probes-f_0_r743/report.md>)及[评审](<stage3-review.md>) §9.41–§9.42。四项core接口提案仍只读未放行。Windows/Linux环境与各自原生实测仍为第5阶段硬门槛；D1–D13为实施裁决，不代表完整GUI、完整重写或跨平台已通过。

## 1. 目标与范围

- 将现有 Electron / React / TypeScript / electron-vite 实现保留在 `React` 分支。
- `main` 的最终桌面应用改为 Rust + 用户指定的 [Ely GPUI Components](https://github.com/ELY-Open-Source/Ely-GPUI-Components)。
- 全程以现有七个页面、十二种节点、五类服务商及其实际支持的模态作为功能对齐基线；核心画布版是中间里程碑。
- 本期完善三项可靠性能力：自动保存失败与未保存反馈、任务取消、远端视频任务重启恢复。
- 平台按桌面 macOS、Windows、Linux 规划。优先本机 macOS arm64 验证；其他平台必须在对应环境完成构建与核心冒烟后才标记支持。移动端、平板与浏览器版另行定义目标。
- 图片库标签等其余待办继续留在后续清单，不能混入当前里程碑而不更新目标。

## 2. 已核实的仓库基线

| 项目 | 核对结果 |
| --- | --- |
| 仓库 | `https://github.com/ctexthuang/DrawCanvas.git` |
| 原始提交 | `19d17618d200ba80280f8650e935fc2a72c3f41e` |
| 初始状态 | `main` 与远端 `main` 一致，工作区干净 |
| 本地保留分支 | 已建立 `React`，准确指向原始提交；未切换当前工作区 |
| 远端保留分支 | 本轮未推送；不能称 GitHub 上已完成分流 |
| 原版技术栈 | 锁文件解析为 Electron 43.3.0、React 19.2.8、TypeScript 7.0.2、electron-vite 5.0.0、Vite 8.2.1 |
| 原版校验 | `pnpm typecheck`、`pnpm build`、`node scripts/model-regression.mjs` 均返回成功 |
| 校验限制 | 未运行 Playwright 画布回归、安装器、实机 GUI 操作或真实上游 AI；构建成功不等于功能全部验收 |
| 本机 | Darwin arm64；Node 22.23.2、pnpm 11.7.0、rustc/cargo 1.99.0 |
| Apple 环境 | `xcode-select -p` 为 `/Library/Developer/CommandLineTools`；clang 可用；macOS SDK 为 27.2；`xcodebuild -version` 因当前仅为 Command Line Tools 而失败；未在标准 Xcode/Xcode-beta 路径发现完整 Xcode |

Node 实测版本与 `package.json` 的 Volta 声明 22.23.1 不完全相同；本轮未修改任何全局或项目工具链配置。上述 JavaScript 依赖只用作原版基线，本轮没有引入或升级依赖，也不据此声称已经完成依赖安全审计。

## 3. 路径比较与裁决

| 路径 | 优点 | 代价与风险 | 裁决 |
| --- | --- | --- | --- |
| 先固定兼容契约，再按核心纵向闭环逐步迁移；每阶段保留可运行 React 回退 | 提前发现 GPUI 输入、画布、媒体与平台问题；UI/核心可并行；每一步可验证 | 必须维护功能矩阵，防止阶段性缩减变成永久遗漏 | 推荐 |
| 全量功能一次性翻译，最后统一替换主线 | 中间阶段对外版本数量少 | 反馈晚；跨平台、密钥、媒体任一问题都会阻塞交付；难定位回归 | 不采用 |

两条路径均可实现 Rust + Ely 目标；差别是风险暴露时点。无论采用哪条路径，保留分支、数据隔离与兼容验收都是前提。

## 4. 架构与数据流

初期采用两个 Rust 包的简单工作区，边界由模块表达，避免把每个用例拆成独立包：

```text
桌面应用包 app
  Ely / GPUI 视图、画布交互、应用组合入口、平台宿主适配
             |
             v
可测试核心包 core
  应用用例：项目、模型配置、生成、资源、任务
  领域：文档、图规则、模型能力、任务状态、错误
  适配器边界：存储 / 网络 / 密钥 / 媒体 / 文件对话框
```

- UI 只调用明确的应用用例；不在视图回调直接访问业务目录、保存密钥或调用供应商 HTTP。
- 纯领域代码不依赖 GPUI、操作系统 UI 或具体 HTTP/存储实现。
- 文件打开：平台对话框选文件 → 有界读取与运行时校验 → 兼容迁移/领域文档 → UI；解析失败不修改源文件。
- 文档保存：UI 编辑状态 → 文档校验 → 单写者/串行更新 → 同目录临时文件 → 原子替换 → 成功确认；失败保留旧文件和未保存状态。
- AI 任务：命令校验 → 任务登记 → 模型路由 → 服务商适配器 → 安全下载/本地媒体保存 → 历史与节点结果更新 → UI 状态事件。
- 网络、解码和耗时任务不得阻塞 GPUI UI 线程。任务结果回写校验任务身份、文档身份和任务代次，防止取消/切画布后的迟到结果覆盖新状态。
- 最终 Rust 版本没有 Electron 的进程间通信需求，不机械复制 54 个 IPC handler；仍然保留窄接口、运行时校验、路径与网络安全边界。

## 5. 接口与兼容约定

详细契约由天玑维护，功能与验收矩阵由摇光维护，二者审查通过后才冻结实现入口。

1. 画布保留 `version=1`、节点 ID、连线、视口与现有可选字段；保持 500 节点 / 1000 连线上限。核心阶段遇到尚未支持的节点也要保留内容，禁止静默删字段。
2. 旧版本配置按版本分步迁移；遇到不支持的未来版本明确拒绝写入。迁移过程使用合成样例；真实数据副本另经授权。
3. 应用用例返回可判定的成功/失败结果，错误区分取消、校验、存储、密钥、网络、鉴权、限流、远端拒绝和超时。界面不解析错误文本判断分支。
4. 任务状态至少覆盖排队、运行、成功、失败、取消；持久化远端任务 ID 与轮询信息以支持恢复。未取得远端任务 ID 时，不能在重启后盲目重新提交可能收费的请求。
5. 显式模型选择不自动换模型；默认路由保持候选顺序。鉴权失败与参数拒绝不自动降级，图片尺寸不静默降低。
6. 模型配置对 UI 暴露 `hasApiKey`，不回传已保存明文。旧 Electron `safeStorage` 密文是否能由 Rust 解密必须单独验证；不成立时保留密文并让用户重新配置。
7. 继续使用版本化 JSON 与媒体文件；不预先增加数据库、云服务、媒体 HTTP 服务或新的并行工具链。
8. Windows/macOS/Linux 的默认目录与应用身份差异必须在宿主适配器处理。验证版本使用独立数据目录；不能因为复用产品名而自动写入原版目录。
9. 旧项目的同一业务字段由一份契约定义；若需要 JSON 模型目录共享，先定义生成来源和版本，禁止手工维护两份能力表。

### 5.1 第 1 阶段技术裁决（供两份契约同步）

| 编号 | 裁决 |
| --- | --- |
| D1 旧版本 | 核心纵切先支持 prefs v3 / model v8 / recent v1 / canvas v1；阶段 4 补齐现有源码支持的旧版本迁移，并用逐版本合成样例验证。最终不把“必须先运行 Electron 升级”作为未说明的前提。 |
| D2 任务持久化 | 可恢复任务使用独立的 `{nativeRoot}/tasks/generation-tasks.json`（带自身 schemaVersion），不能放 `cache/`；清缓存不得破坏恢复能力。提交前登记任务，取得远端 ID 立即原子持久化；取消/完成为持久状态，恢复能力不能以“统一标失败”代替验收。 |
| D3 字段与节点 | “未支持节点”仅指既有十二类中暂未实现交互的类型，仍需保留所有既有字段。对已支持文档版本，保留有界、可序列化的额外字段（例如 serde flatten），不能让已知投影覆盖原字段；未知版本或不在白名单的节点类型拒绝可写打开、原文件不变。本期不增加未知格式浏览器。 |
| D4 JSON 输出 | 不要求字节级一致；以解析后的语义与媒体引用一致验收，允许稳定排序、缩进与尾换行差异。 |
| D5 密钥回退 | 先验证旧密文互操作；不成立时旧 `encryptedApiKey` 原样保留，新凭据写操作系统安全存储的原生应用命名空间，原生配置只存非敏感引用。不把 Rust 新密文覆盖进旧字段，不退回明文文件。 |
| D6 媒体 | 先验证原生播放与 seek，再选择实现；不自动采用 HTTP 服务或嵌入式 WebView。 |
| D7 取消表达 | 任务状态统一拼写 `cancelled`；旧画布 `generationStatus` 四态不扩展，取消/不可恢复中断映射 `failed` 与已有错误字段，原生 UI 可由独立任务表显示细分状态。重启后显示取消原因不需要把画布改为 version=2。 |
| D8 保存错误 | 沿用 `IO_ERROR` 等既有公共码；保存上下文和状态机区分未保存/保存中/失败/成功，只有当前文档修订号的落盘确认才清除未保存标记。 |
| D9 数据切换 | 验证版及正式首次导入均使用独立 nativeRoot；旧定位文件只作读取发现，不更新。流程为检测→有界只读校验→复制到新目录 staging→版本迁移/数量与内容校验→提交原生定位文件；失败不改源目录。原目录就是 React 回退依据。原生新增内容不会自动同步回旧目录，需通过兼容项目导出另行转移。 |
| D10 模型目录 | 阶段 3 前从受版本控制的 `models.ts` 数据源生成带来源提交/版本的目录产物供 Rust 使用，并加一致性检查；保留分支不为迁移被动改动。若将来共同维护两线，再评审统一 JSON 源；禁止两份手抄能力表。 |
| D11 错误细分 | 批准原生用例结果增加可选 `detail` 枚举，首批为 `MODEL_NOT_CONFIGURED` / `PROVIDER_NOT_CONFIGURED` / `KEY_DECRYPT_FAILED` / `UNSUPPORTED_IMAGE_SIZE` / `RESPONSE_TOO_LARGE` / `STORAGE_WRITE_FAILED`。`code` 仍使用既有码；未知或缺省 detail 必须按 code 降级，不允许把远端任意错误文本当 detail。React 保留分支和旧磁盘格式不改。 |
| D12 输入修订号 | `inputRevision` 定义为 `input-v1:sha256:<64位小写十六进制>`。对经过校验并补齐默认值的请求输入快照，按 [RFC 8785 JCS](https://www.rfc-editor.org/rfc/rfc8785) 规范化为 UTF-8 后计算 SHA-256；对象键规范化，数组保持业务顺序，参考图不能转成集合或排序。快照包含模态、有效提示词、模型/服务商适配标识、尺寸/时长/比例/音色等实际请求参数及有序媒体标识；不含密钥、文案、节点位置和运行状态。具体模态投影、规范化边界和固定测试向量必须在阶段 3 编码前通过评审，禁止用普通 JSON.stringify 冒充 JCS。 |
| D13 原型身份与目录 | 原型标识 `com.ctexthuang.drawcanvas.native-preview`，显示名 `DrawCanvas Native Preview`；默认数据根：macOS `~/Library/Application Support/DrawCanvas Native Preview`，Windows `%LOCALAPPDATA%/DrawCanvas Native Preview`，Linux `${XDG_DATA_HOME}/drawcanvas-native-preview`（仅接受绝对 XDG 路径，缺省用 `~/.local/share/drawcanvas-native-preview`）。阶段 2 全部实测显式设置 `DRAW_CANVAS_NATIVE_DATA_DIR` 为仓库内隔离目录 `.local-data/native-preview/`，不触碰用户旧数据。原生 locator 仅存放在自身目录；路径规范化后如与旧根相同或嵌套则拒绝。系统安全存储命名空间包含应用身份、数据根标识及 providerId。正式产品身份在交付阶段单独冻结，不能自动去掉 preview 后继续写旧目录。 |

任务记录最小字段：`taskId/kind/documentId/nodeId/batchIndex/attempt/state/providerId/adapterId/providerTaskId/deadlineAt/createdAt/updatedAt`，以及经校验的模型标识与恢复轮询所需非敏感信息。字段名统一用 `providerTaskId`，不与 `remoteTaskId` 混用；不写明文密钥或提示词正文。回写必须同时匹配任务 ID、文档 ID、节点 ID、任务代次及节点输入修订号；取消或已被新任务取代的迟到结果不得写节点/历史。图片批次按 `batchIndex` 区分，不能把用户请求的四张图误判为重复提交。

取消只承诺停止本地执行/等待、阻止迟到回写；上游接口不支持撤销时，不能承诺远端停止或不再计费。若请求已发送但提交结果未知且未取得 `providerTaskId`，重启后记录不可确定的提交结果，不自动重发 POST；人工重试前需让调用方知道可能已提交。已取得 ID 的恢复只查询原任务，不重新创建任务。

补充验收：旧数据未改动、新根导入失败可恢复、React 旧密文未覆盖、取消状态不破坏旧画布、同一节点重复点击与图片批次区分、清缓存后远端任务仍可恢复。所有自动化样例合成生成，不能直接把真实 autosave 作为入库 fixture。

早期P0顺序已由2026-11-29的[原版UI实施卡](<ui-parity-contract.md>)修订：首页/原导航与独立模型页提前当前阶段，视觉入口按原基线保留，功能未接的真实disabled并列未完成；不伪造搜索、属性面板或工作流成功。最小服务商/模型路由配置仍为当前核心能力，真实凭据另按安全存储边界。工作流保存/恢复在阶段4补真实闭环，原版运行入口保留并待执行器接通。快捷键面板、画布搜索、分组等额外新功能留后续清单。脱敏诊断不输出正文/凭据/真实路径，不强制加日志依赖或上报服务。

## 6. Ely 与平台门槛

已对专项调研的一手来源再次核验，隔离 Rust 工作区、依赖 pin 与真实应用锁文件已落盘，固定来源与平台 features 已核对。PNG/API 问题修正后，工作区 fmt、严格 Clippy、41 项核心测试和 release 构建均通过。2026-11-27 录屏与辅助功能权限已实测 granted；现有单实例 PID 3372 / CGWindow 4374 已完成真实窗口、中文 IME、图片、指针/缩放、拖放、剪贴板、键盘与文件面板采证。667 个 registry 精确版本的 OSV 查询、许可覆盖边界及 macOS vendor 差异已记录，不作生产安全放行。阶段出口以本节与 `gpui-spike.md`、`platform-spikes.md` 的最新结论为准；不再把历史录屏拒绝或旧 PID 9547 当作当前状态。

| 项目 | 核验结果与来源 |
| --- | --- |
| Ely 固定候选 | `927fe68a18e7f3da1ee59d7db631f488ce6ba2ee`；入口 `ely-gpui-component 0.2.0`，核心 `ely-core 0.3.0`；[根清单](https://github.com/ELY-Open-Source/Ely-GPUI-Components/blob/927fe68a18e7f3da1ee59d7db631f488ce6ba2ee/Cargo.toml) |
| Rust 声明 | 上游 Edition 2024、最低 1.98；本项目冻结 1.99.0，本机 macOS arm64 工作区 fmt / 严格 Clippy / test / release 构建均通过 |
| GPUI 对齐 | 必须统一到 `gpui-pre =0.3.14` 与 `gpui-pre-platform =0.3.14`；[crates.io 元数据](https://crates.io/api/v1/crates/gpui-pre/0.3.14)标识为 Zed 快照 `f126950`，未 yanked、Apache-2.0；这不等于已完成漏洞审计 |
| 维护成熟度 | [README](https://github.com/ELY-Open-Source/Ely-GPUI-Components/blob/927fe68a18e7f3da1ee59d7db631f488ce6ba2ee/README.md)明确 early；[稳定性台账](https://github.com/ELY-Open-Source/Ely-GPUI-Components/blob/927fe68a18e7f3da1ee59d7db631f488ce6ba2ee/tasks/stability.md)全部 crate 为 unstable；先做隔离原型，不宣称可直接生产交付 |
| 许可证 | Ely 为 MIT；GPUI 上述包为 Apache-2.0；README 标注 Lucide 图标 ISC、所列字体 SIL OFL 1.1，发布时需按实际打包资产保留许可 |
| 三平台证据 | [上游 CI 配置](https://github.com/ELY-Open-Source/Ely-GPUI-Components/blob/927fe68a18e7f3da1ee59d7db631f488ce6ba2ee/.github/workflows/ci.yml)包含 Linux/Windows/macOS 检查和 Gallery 构建；尚未核验具体运行结果，更不代表本项目通过 |

macOS 前提修正：[README 的 Build notes](https://github.com/ELY-Open-Source/Ely-GPUI-Components/blob/927fe68a18e7f3da1ee59d7db631f488ce6ba2ee/README.md)明确 `runtime_shaders` 默认启用，这条路径不要求完整 Xcode。[GPUI 快照 shader 构建源码](https://github.com/zed-industries/zed/blob/f126950f9d3b62666f97437ae5d4ccac2272c4db/crates/gpui_apple/build.rs)也区分运行时拼接与调用 `metal` / `metallib` 两条分支。因此现有 CLT 可作为原型验证起点，不把缺完整 Xcode 列为已确认阻塞；关闭该 feature 或其他构建步骤另有要求时再按实际失败处理。不自动安装系统软件或修改全局开发目录。

应用必须显式核对以下接入细节：

1. `gpui_platform` 需要 `font-kit`，否则 macOS 无文字；Linux 后端启用 `wayland` / `x11`。注册 Ely `Assets`，对 `init` 失败给出明确错误，不能忽略初始化结果。
2. Ely 上游根清单包含 `gpui-pre-macos` 与 `pulldown-cmark` 两项 vendor 补丁。[Cargo 官方规则](https://doc.rust-lang.org/cargo/reference/overriding-dependencies.html#the-patch-section)规定依赖中的 `[patch]` 被忽略，只有应用工作区根配置生效。本原型仅采用同 Git / 同 rev 的 `gpui-pre-macos`，Cargo metadata 和编译依赖记录均指向隔离 checkout `927fe68/vendor/gpui-pre-macos`；不依赖 Markdown 组件，因此没有引入 `pulldown-cmark` 补丁。审查 API 必须以实际构建输入为准，不能引用 `~/.cargo` 下另一旧 checkout 的实现或行号。
3. 依赖冻结前核对直接与传递依赖的官方支持/安全公告、许可证与审计结果，提交应用自己的 `Cargo.lock`，将无法检查的 Git/vendor 依赖单列，不能将“未 yanked”或“上游有 CI”当作无漏洞证明。
4. 原型验证中文输入、焦点、图片、自定义画布坐标与连线、剪贴板/拖放、平台文件对话框及异步任务；视频/音频另外验证原生播放、seek、解码授权与平台前提。未验证前不确定媒体架构。
5. 不采用宽泛的“最新 GPUI”版本范围，不混用不兼容 GPUI 类型。上游未稳定的风险继续保留在决策记录；原型成功不能自动替代正式稳定性评审。

### 6.1 本机真实窗口与交互验收（2026-11-27）

原始证据分为三轮：

- [整轮报告](<../../.local-data/evidence/k-c72fc3/report.md>)及[开阳复核](<../../.local-data/evidence/k-c72fc3/lead-review.md>)：P1、P4–P10 的已测范围；P7 旧字段 `(420,11)` 是末次画布内读数，实际工具栏释放点为全局 `(500,140)`。
- [IME / 面板 / 窗外释放补测](<../../.local-data/evidence/k-a98889-20261127T2103/report.md>)：微信真实组合、候选窗与「破军」上屏；P7 整个窗口外释放后 pan 保持 `(715,70)`；P11 独立原生面板的受控文件区和按钮区真实像素。
- [Apple 拼音前台系统切源复验](<../../.local-data/evidence/k-7cf344-20261127T2208/report.md>)：原型前台通过系统输入菜单选择简体拼音，核验可见勾选及中文模式；raw 键产生带组合下划线的 `po jun`，空格后「破军」，状态栏 6→2 字符。微信与 Apple 的真实组合/提交均有证据；旧的 Apple 兼容缺陷归类撤回，旧装置未证明目标输入上下文切源成功。helper 进程的 TIS 读回不能冒称原型内部状态。

已测范围：1100×760 内容区与 Retina 2×；当前深色 token；32×32 合成图在 100%/50%/20% 渲染；原点与平移坐标；锚点及 20%–250% 缩放界限；画布内、工具栏和整窗外释放后停止平移；中文剪贴板回环及原剪贴板 RAM 恢复；真实 OS 拖放 1/2 合成文件；六控件 Tab/Shift-Tab 与 Enter/Space 激活；原生面板选择、取消和防重入。

边界：P2 最早启动首帧与浅色视觉未验证，不把稍后深色截图当首帧证据；Apple 候选窗独立像素、多屏/移动跟随/长组合串未验；不声称完整 pointer capture、画布外持续平移、大图适配、启动默认输入焦点或全应用可访问性。上述范围继续留在后续 UI/平台回归，不等于完整产品通过。原始 PNG、动作、AX/像素数值及完整哈希在各证据目录；证据目录是本机产物，未纳入 Git，正式交付时须另行归档。

媒体方面，macOS AVFoundation 已有 MP4(H.264/AAC、HEVC)、MP3、WAV 的解码/seek/播放样例；尚未与 GPUI 媒体节点集成。WebM(VP9/Opus) 原生失败是明确阻塞，保留在阶段 4 全功能对齐，不静默转码或新增解码依赖。Windows/Linux 原生构建、交互、媒体和安装仍需对应环境验证，不能由本机证据外推支持。

### 6.2 阶段顺序裁决与遗留硬门槛（2026-11-27）

开阳按用户授予的技术决策职责调整实施顺序，已先修订群目标，再按新出口通过阶段 2：本阶段证明 macOS 原生可行性，并明确其他平台的环境与能力缺口。原阶段中未满足的 Windows/Linux 原生环境条件没有被记为满足；两平台环境准备、锁定依赖的各自原生构建和真实窗口/IME/拖放/对话框/媒体/核心冒烟列入阶段 5 不可豁免门槛。缺任一平台环境或实测证据，阶段 5 必须保持 blocked，不能用 macOS 交叉编译、锁文件含平台包或上游 CI 代替。

最终三平台范围、七页、十二节点、五类服务商与三项可靠性要求不变。WebM 原生失败属于阶段 4 全功能对齐阻塞；P2 首帧/浅色、多屏/长组合、正式画布可访问性等仍待后续回归，不在阶段 2 伪造通过。裸原型、核心闭环和正式交付分别验收。

阶段 3 的编码前出口：天玑维护 `core-contracts.md` 的 D12 各模态投影/固定向量、文档/图/任务/保存用例与依赖比较；摇光单独维护 UI 调用/状态映射与真实闭环操作清单，不并发改核心契约；开阳负责 D10 模型目录生成规范、依赖裁决与文件归属。不改原版模型源、React 保留分支或共享工作区分支。

### 6.3 阶段 3 首批实现放行（2026-11-28）

当前语义冻结与文件归属以 [stage3-review.md §7](<stage3-review.md>) 为准。核心 §14（1870 行）与 UI v4（233 行）已复核：model v8 主体 + `_native`、凭据新代次、任务登记修复/取消、D10 实际消费字段及尺寸支持、私有有效快照/JCS 边界已定。补齐活动会话的 get_document_snapshot 与 close_document；导入总是新建受管身份；图片导入为媒体与 add_node 两个命令。

D10 生成端已实现，Node 定向测试 23 passed / 0 failed，开阳独立 --check 通过；Rust 消费器及真实查询的语义差分测试随后已实现并通过基础验收。2026-11-28最后五项修复闭合，core85+app52=137 passed，fmt/严格Clippy/release均通过，见[基础验收](<stage3-review.md>) §8.5；目录八个源/工具/产物文件不变，沿用上一轮成功 --check。最小 Rust 依赖接入已通过：锁文件 673 包（669 registry、2 Git、2 workspace），仅新增 canonicalizer 0.4.1/ryu-js 1.0.4，旧包无升级；锁 SHA-256 为 `6f05bc8ccc6315d741fc6e665f6a1bda2c748ae1fc04f8b18f77cc2c0c5d7de6`。实际启用 float_roundtrip；依赖接入的 fmt/严格 Clippy/41 项既有核心测试/release 均退出 0，见 [接入报告](<../../.local-data/stage3-dependency-integration-k884426-20261127T1528Z/report.md>)。旧 671 包锁及其哈希属于阶段 2 历史证据。

首批天玑交付唯一 core Rust API/DTO、受限 JSON/JCS 与 D10 消费；摇光并行交付纯几何、可控时钟保存调度和核心视图结构，实际业务接线先读同一份已发布 API。根配置/锁与统一 Cargo 由开阳独占，成员只改各自源码和文档。基础通过后继续文档/图/存储/模型/任务与 UI 集成，最后重新跑业务集成和真实 GUI。此放行不等于阶段 3 出口通过，完整功能/网络/媒体/Windows/Linux 仍按后续阶段验收。

## 7. 分工、顺序与审查

| 阶段 | 天玑 | 摇光 | 开阳与阶段出口 |
| --- | --- | --- | --- |
| 1 基线与契约 | 数据/模型/错误/任务契约 | 功能矩阵与行为验收 | 分支保护、架构、上游核验；两位交叉评审文档 |
| 2 GPUI 关键验证 | 宿主、存储/密钥/媒体试验 | 最小窗口、画布、输入与图片试验 | 冻结工具链和依赖；实际窗口/平台证据 |
| 3 核心纵向闭环 | 文档/图规则/存储/图片任务 | 核心画布与模型配置入口 | 独立验收编辑→模拟生成→保存→重开 |
| 4 已有功能对齐 | 各模态、迁移、媒体/历史/资源 | 其余节点与管理页 | 逐项对照原版与安全审查 |
| 5 可靠性与交付 | 取消/恢复/故障与不重复提交 | 状态反馈与跨平台回归 | 构建、安装器、校验和、版本/更新入口与最终验收 |

文档归属：开阳维护 `plan.md`，天玑维护 `core-contracts.md`，摇光维护 `feature-matrix.md`。成员不自行切共享目录分支，不覆盖他人文件；根配置和集成修改由开阳收口。实现阶段在契约中确定具体模块文件归属。

## 8. 风险与回退

| 风险 | 应对与回退 |
| --- | --- |
| Ely/GPUI 固定版本无法满足关键平台能力 | 阶段 2 单独验证，不在未通过时拆除原版；保留 React 可运行版本，报告阻塞后再调整计划 |
| 旧密钥不可解密 | 旧密文不修改，不导出明文；新版本允许重新配置；用户可回到 React 版本 |
| 数据丢字段或目录漂移 | 版本校验、合成 golden 样例、隔离目录导入/回写比对；失败保持原始文件不变 |
| 同目录并行写或错误回退 | React/Rust 不共同写真实目录；验证版不抢占原定位文件；避免所谓真实数据双写 |
| 取消后回写或视频重复计费 | 任务代次/文档身份检查，先保存远端任务 ID 后查询恢复；未知提交结果不盲目重试 |
| Chromium 媒体能力没有原生等价实现 | 在大规模节点迁移前验证解码、播放、seek 和平台支持，不提前引入 localhost 服务 |
| 原版清单与实现不一致 | 原版缺口单列；工作流保存被禁用、属性面板无行为、保存失败无提示均不能算作已实现 |
| 安装身份和更新源混淆 | 保留回退安装路径，正式切换前验证应用身份、数据定位、不同技术栈的版本/更新隔离 |

代码回退以 `React` 分支和原始提交为锚，不使用破坏性 reset 或改写主线历史。数据回退依赖未被新版本改写的原目录；新版本自己的数据变更只在独立目录发生，不能承诺旧版能读取新增格式。

## 9. 验证与时间估算

原版基线本轮已通过：

```sh
pnpm typecheck
pnpm build
node scripts/model-regression.mjs
```

Rust 工作区本机已通过的检查（后续 Rust/依赖变更继续按此复验）：

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --release --locked
```

必须补充业务测试：旧文档 round-trip、图连接约束、原子写失败、任务状态/取消/恢复、模型路由和协议 mock、安全下载负例。依赖安全审计命令在工具链确定后记录，不为清单临时全局安装工具。

初步工程量估算：基线/契约 1–2 人日；平台试验 2–4 人日；核心闭环 5–10 人日；功能对齐 10–20 人日；可靠性与交付 5–10 人日。合计约 23–46 人日，是待阶段 2 校正的工程量区间，不是日历承诺。平台环境、GPUI 媒体能力、密钥互操作、团队 Rust 熟悉度尚未充分验证，不能据此报确定上线日期。
