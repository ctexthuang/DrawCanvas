# GPUI + Ely 原型试验记录（阶段 2）

- 负责人：摇光（GPUI UI / 画布交互）
- 原型代码：`crates/drawcanvas-app/src/prototype.rs`（入口 `pub fn run()`，由开阳提供的 `main.rs` 调用）
- 固定上游：Ely `927fe68a18e7f3da1ee59d7db631f488ce6ba2ee`（`ely-core` 0.3.0），GPUI `gpui-pre` / `gpui-pre-platform` `=0.3.14`
- 状态（2026-11-27，含 k_c72fc3、补测 k_a98889 与前台切源复验 k_7cf344）：工程侧（格式检查、严格 Clippy、`cargo test` 41 项 + 应用测试目标链接、release 构建）通过；**通过** P1、P3（微信输入法真实组合+候选+上屏）、P4、P5、P6、P7、P8、P9、P10、P11；**部分通过** P2（仅当前深色）；**通过** P3b（Apple 简体拼音：原型前台经系统输入菜单切源后真实组合 `po jun` + 空格提交「破军」，2026-11-27 `k_7cf344`；更早那轮“GPUI 只上字母”是测试条件不足，缺陷判断已撤回）。待办：P2 首帧/浅色。P3b 边界：Apple 候选窗未单独采像素，按键为 HID 合成事件而非人手物理键。**阶段 2 由开阳裁定，仍未放行**。历史：2026-11-26 曾因 `screen_recording=denied` 无法截图，已解除；**任何阶段都不能用日志代替视觉验收**
- 本文件核对依据的边界：Ely 侧用官方归档解包后的可读源码 `.local-data/ely-fixed-source/927fe68a/Ely-GPUI-Components-927fe68a…`（§9.1 行号指向它）；GPUI 侧用 Cargo 按锁文件取到的 `gpui-pre 0.3.14` 真实源码（§9.2 行号指向 `.cargo-cache/registry/src/…/gpui-pre-0.3.14`），不再依赖 0.3.8 缓存；macOS 后端（`gpui-pre-macos`）的行号一律指向**实际参与构建的 vendored 副本** `.cargo-cache/git/checkouts/ely-gpui-components-4ffb27a9f1019825/927fe68/vendor/gpui-pre-macos/src/window.rs`（4353 行，sha256 `9983eb4e…`），构建来源由 `target/release/deps/gpui_macos-c1a36817e5660774.d` 确认

## 1. 范围与不做什么

本原型只验证「现有画布交互能否落在固定 GPUI/Ely 栈上」，不是业务实现：

- 做：最小窗口、中文输入、图片渲染、指针坐标、滚轮缩放锚点、平移、剪贴板回写/回读、文件拖放、原生文件对话框、现有主题 token 映射。
- 不做：媒体播放、真实数据、模型调用、安装包、持久化。
- 依赖与构建由开阳负责（根 `Cargo.toml`、应用清单、`main.rs`）；本文件只记录设计与证据口径。阶段 2 约定不并行运行 Cargo，因此本文件不包含构建输出。

## 2. 依赖口径（与根清单一致）

| 项 | 固定值 | 说明 |
| --- | --- | --- |
| `ely-core` | git `927fe68a…`，`=0.3.0`，features `["fonts", "runtime_shaders"]` | 只用 core，不引入汇总包 `ely-gpui-component`，避免带入画布用不到的垂直组件 |
| `gpui` | package `gpui-pre`，`=0.3.14`，`default-features = false` | 与 Ely 固定的 GPUI 快照一致 |
| `gpui_platform` | package `gpui-pre-platform`，`=0.3.14`，`font-kit` + `runtime_shaders` + `wayland` + `x11` | macOS 无 `font-kit` 不绘制文字；Linux 需后端 |
| 补丁 | 根 `[patch.crates-io]` 固定 `gpui-pre-macos` 到同一提交 | 上游 vendor 补丁不随 Git 依赖自动生效，必须在应用根配置声明 |

原型不使用 `ely-gpui-component`（汇总包），只使用 `ely_core::{Assets, init, forms::{Input, TextInput}, primitives::FocusScope, theme::*}`。

## 3. 试验项与判定

每个编号在代码里都有对应实现；「待测」表示还没跑过真实窗口。

| 编号 | 试验 | 代码位置 | 怎么判（实测时） | 状态 |
| --- | --- | --- | --- | --- |
| P1 | 最小窗口 | `run()` | 1100×760 内容区、标题 `DrawCanvas Native Preview — GPUI spike`、`ely_core::init` 不报错。证据：截图 `.local-data/evidence/P01-initial.png`（1100×792 @2x）+ 日志 `[spike] window opened`；开阳独立复核内容区 1100×760、Retina 2×、标题正确 | **通过**（截图 + 日志 + 独立复核） |
| P2 | 现有主题映射 | `drawcanvas_palette()`、`Theme::set_palette` + `set_mode_now` | 深色下 bg `#1c1e21`、surface `#26292d`、accent `#ff5f77` 已取色确认（开阳独立复核最大通道偏差 2）。**本原型没有浅深切换入口**，浅色只做了代码设置、视觉不判；「首帧无淡入」这张数秒后的截图证明不了，也未验 | **部分通过**（仅当前深色；浅色与首帧淡入待测/不判） |
| P3 | 中文输入（微信输入法） | `TextInput` + 状态栏「文本 N 字符 · 含中文 是/否」 | 真实 IME 全链路：raw 虚拟键 `[35,31,38,32,45]` → 输入框带下划线的 `po'jun`（marked）→ 原生候选首项「破军」→ 空格提交「破军」，状态栏 2 字符、含中文 是；未用 Unicode/AXSetValue 代填。`P03-gpui-3-composing.png` / `P03-gpui-3-committed.png` / `P03-wetype-native-candidate-3477.png` | **通过**（真实组合 + 候选 + 上屏） |
| P3b | 输入法兼容：Apple 简体拼音 | 同一 Ely `TextInput`、同一 raw 键路径 | 原型前台经系统输入菜单选中「简体拼音」（可见 `AXMenuItem` 几何非零、`AXMenuItemMarkChar=✓`）→ raw 键 `[35,31,38,32,45]` → 输入框带组合下划线的 `po jun`（AX value `po jun`、focused=true、状态栏 6 字符/含中文 否）→ 空格 `49` 提交「破军」（状态栏 2 字符/含中文 是）。`apple-timed-composing.png` / `apple-timed-committed.png` | **通过**（注边界：候选窗未单独采像素；按键是 HID 合成事件。更早那轮 helper 后台切源不算证据，缺陷判断已撤回） |
| P4 | 图片渲染 | 内嵌 32×32 PNG（131 字节）+ `gpui::img` | 合成样例在 **100% / 50% / 20%** 下四象限与十字均可辨（`P04-valid-min20.png` 等）；100% 取色 `#ff4040`/`#a041ff`/`#3ee0d0`/`#f0f0f0` 与常量一致，常量已离线校验 CRC/像素。**范围**：不覆盖大图、其他平台；4:3 卡片裁切方形图是原型自身边界 | **通过**（合成样例，100%/50%/20%，已注范围） |
| P5 | 指针坐标 | 画布十字线 + 状态栏「指针 / 世界」，原点由 `on_children_prepainted` 实测 | 全局原点 `(80.5,168.5)` = 窗口 80 + 标题栏 32 + 工具栏 56；拖动 100px 后指针仍 `(0,0)`，世界 `(-80,-70)→(-180,-70)`，与 pan `80→180` 一致（`P05-valid-origin-pan100.png`） | **通过** |
| P6 | 缩放锚点 | `zoom_at()`，`on_scroll` + `ScrollEvent` | 100%→157% 时指针 `(200,160)` 下的世界保持 `(120,90)`（`P06-valid-anchor-in.png`）；20%/250% 边界与封顶一致；line 事件 `-2` 按 18px/line 换算约 106%，与截图相符 | **通过** |
| P7 | 平移 | `on_mouse_down/move/up` + `on_mouse_up_out` | 三种释放都验过：画布内、工具栏上、**窗口外**。窗外释放后三次返回画布（global `(530,430)`/`(590,470)`/`(530,430)`）推导 pan 恒为 `(715,70)`，卡片区域像素首张与第二张完全相等，同点返回全图像素相等。**纠正**：旧报告 `toolbar_release_pointer=(420,11)` 是离开画布前最后一次 canvas-local 读数，不是释放点（真实释放全局 `(500,140)`）。判据是卡片/轴线或推导 pan 不再变化，world 随指针变化正常。**边界**：不声称画布外仍持续平移，也未验 pointer capture | **通过**（注边界） |
| P8 | 剪贴板 | 「剪贴板回环」按钮 | 合成中文写入后回读一致、重复回环成功；采证驱动先在内存保存并在结束后恢复原剪贴板，未输出或落盘原剪贴板内容 | **通过** |
| P9 | 文件拖放 | `on_drop` + `ExternalPaths` | 单文件/双文件稳定帧分别显示「拖入 1 个文件」「拖入 2 个文件」，截图无文件名；`/tmp/gpui-spike.log` 的 drop 行只有数量、无路径。原生选中行数与 URL/legacy 载荷均匹配 1/2。**边界**：该日志无逐行时间戳，不能把日志行精确绑定到最后两次 drop；drop→首个新帧的延迟未量化 | **通过**（1/2 文件，已注边界） |
| P10 | 键盘焦点与 Tab | `FocusScope::new(&focus).root()` + `window.focus` + Ely `Button` | 实测顺序：缩小 → 100% → 放大 → 剪贴板回环 → 选择文件… → 输入框 → 缩小，可循环；Shift-Tab 反向可达（选择文件、剪贴板）；Enter/Space 触发（缩放 90%/81%，焦点环在「缩小」）。**不延伸**：初始焦点是 AX 设置的，只证明遍历与激活，不证明应用启动默认焦点 | **通过**（遍历/反向/按键激活；启动默认焦点未验） |
| P11 | 文件对话框 | `open_file_dialog()`、`App::prompt_for_paths` + `PathPromptOptions` | 功能 + 面板像素齐：同 PID 原生面板（AX frame 与 CGWindow 一致）、合成文件区裁剪显示 `b.txt`/`a.png`、按钮区裁剪显示 `Cancel` 与「选择要加入画布的文件」；取消后关闭，清理确认关联对话框为 0。完整面板 `1760×896` 只在内存、未落盘（隐私边界），裁剪坐标记录在 `P11-native-panel.json` | **通过**（含原生面板像素；完整图仅内存） |

P10 说明：上一版把「Tab 在按钮间移动」写成待测、但按钮只是 `div`，没有实现依据。拿到固定源码后改为真实现：工具栏 5 个动作全部换成 Ely `Button`，`button.rs:347` 在未给 `focus_handle` 时走 `tab_index(0)`，本身就是 Tab 停靠点，`:360` 的 `focus_ring(cx)` 画焦点环，`on_click` 在 Enter/Space 释放时也触发。按钮改由 `cx.entity()` 的实体句柄 `update` 回写状态，与 Ely 文档示例（`ely-gallery/examples/docs/hello.rs`）同构。

启动失败不计 panic：`ely-core` 初始化或建窗失败时打印一行 `[spike] fatal at …` 并以退出码 2 结束（`fail()`），这是「阶段 2 阻塞」证据，不是崩溃。


代码层面的静态自检已通过：`rustfmt --edition 2024 --check` 退出码 0；`grep` 无 `unwrap()/expect(/panic!/unsafe/TODO/FIXME`；`Entity` 已补进 `gpui` 导入列表。这不等于类型检查或运行通过——Ely 固定源码已可读（§9），但工作区依赖解析与编译仍未完成。

### 3.1 逐项操作与判定（采证用，未勾选）

先满足前置，再逐项做；**没做到的不勾**，做不到的记阻塞。

前置：

- [x] 录屏预检 `./docs/migration/spikes/capture_window.sh --check` 输出 `screen_recording=granted`（2026-11-27 11:08 由摇光复核，退出码 0）
- [x] 目标实例：单实例 PID 3372（摇光启动；开阳随后按精确窗口标题确认唯一并复用）；无第二个实例，未激活/移动/缩放窗口
- [x] stdout 落盘：`DRAW_CANVAS_NATIVE_DATA_DIR=.local-data/native-preview ./target/release/drawcanvas-native-preview 2>&1 | tee`（本次重定向到 `/tmp/gpui-spike.log`，含 `[spike] window opened`）
- [x] 截图命名 `P0X-<项>.png`，存 `.local-data/evidence/`（已采 `P01-initial.png`）
- [ ] 交互类项目前**不由其它会话发送输入**：开阳另开单独任务操作键鼠，其它会话只读，避免并发输入互相干扰

判定记录格式（每项都写）：`项 | 操作 | 观察 | 结果（通过/失败/阻塞） | 证据（截图名 + 日志行） | 备注`。

| 项 | 操作（按顺序做） | 通过判据 | 失败也要记什么 |
| --- | --- | --- | --- |
| P1 | 启动 release 实例；等窗口出现；截初始窗口 | 1100×760 窗口、标题 `DrawCanvas Native Preview — GPUI spike`、日志有 `[spike] window opened: 1100x760, ely-core palette mapped` | 窗口尺寸/标题不符；无该日志；有 `[spike] fatal at …` 与退出码 2（按阻塞记，不写 panic） |
| P2 | 看初始窗口的底色、工具栏、文字、卡片边框 | 底色 `#1c1e21`、工具栏 `#26292d`、正文 `#eceeef`、次要文字 `#979ca3`、边框 `#383c41`、卡片边框与原点标记为 `#ff5f77`；首帧无「浅色淡入」痕迹 | 用取色器记下实际值；若整窗是浅色说明 `set_mode_now` 没生效（记失败，不靠猜） |
| P3 | 先点输入框确认有焦点；切到中文输入法打「pojun」，**组合中**截一张；按空格上屏后再截一张；再打一个 emoji 截第三张。**切源必须由原型前台经系统输入菜单完成**（后台 `TISSelectInputSource` 或 helper 读回不算） | 组合中：状态栏字符数 = 拼音长度（约 5）、含中文 否，输入框显示带下划线的拼音；上屏后：2 字符、含中文 是，输入框显示「破军」；emoji 后 +1。三张图缺一不可 | 状态栏在组合中不动（说明 notify 或订阅断了）；上屏后仍是 `pojun`（IME 未生效，属假阳性）；出现 `pojun破军`（提交路径重复）；字符数按字节算（「破军」= 6）；只测粘贴不算 |
| P4 | 看画布卡片；缩到 ~50%、~20% 各截一张 | 卡片显示四色象限（红/紫/青/白）加十字分隔；缩小时仍可辨认、无花屏或拉伸 | 卡片空白、全黑、只有占位框；日志无异常也算失败并记尺寸 |
| P5 | 把指针压到画布左上角「原点 (0,0)」标记边角；再按住左键把画布拖动 100px，指针回到同一屏幕点重复一次 | 指针压在标记边角时状态栏「指针」为 `(0, 0)` ±1px；拖动后同一屏幕点的「世界」坐标按 `(屏幕-平移)/缩放` 变化，且与拖动量一致 | 原点读成 `(0, 56)` 一类固定偏移（说明测量没生效）；世界坐标不随平移变化；十字线跟不上指针 |
| P6 | 指针停在卡片某个角上，记下「世界」；滚轮放大再缩小；继续滚到顶/到底 | 滚轮过程中指针下的世界点基本不动（±1px）；「缩放」到 20% 与 250% 时封顶/封底不再变 | 世界点随缩放漂移（锚点算错）；缩放超出 0.2–2.5；滚轮无反应（`ScrollDelta` 分支错） |
| P7 | 在画布内按住拖动，松开；再把指针拖到工具栏上松开；然后指针带着「未按下」移回画布 | 卡片与两条世界轴一起平移；在画布内松开即停；**在工具栏松开也停**，之后移回画布不继续平移 | 松开后还跟着走（`on_mouse_up_out` 没接上）；拖到工具栏松不开；平移方向与指针相反 |
| P8 | 输入「破军」后点「剪贴板回环」；再点一次（不输入）；如需外部核对用 `pbpaste` | 状态栏「回环成功（2 字符）」；日志 `[spike] clipboard round-trip: 回环成功（2 字符）`；`pbpaste` 内容与输入一致 | 「写入成功但回读为空」记失败（同步读在 macOS 上不可用，需换 `read_from_clipboard_async`）；回读不一致记失败 |
| P9 | 从 Finder 拖 1 个文件进画布；再拖 2 个 | 状态栏「拖入 1 个文件」「拖入 2 个文件」；日志 `[spike] dropped 1 path(s)` / `dropped 2 path(s)`；截图与日志**都不出现文件名或路径** | 截图出现文件名记脱敏失败；日志里出现路径记失败；`on_drop` 不触发记阻塞 |
| P10 | 连按 Tab 走 6 次以上并记顺序；在某个按钮上按 Enter、再按 Space | 连按 Tab 能依次到达 5 个按钮和输入框并循环，每处都有 Ely 焦点环；Enter/Space 触发该按钮（例如焦点在「放大」时缩放变大）；顺序以实测记录，不预设 | 焦点卡住不动、顺序里漏了某个按钮、焦点环不显示、Enter 无反应——逐条记，不合并成「部分通过」 |
| P11 | 点「选择文件…」，选 1 个文件；再点一次后按 Esc 取消；再快速双击按钮 | 出现系统模态框（macOS `NSOpenPanel`）；选文件后状态栏「已选择 1 个文件」、日志 `[spike] file dialog: selected 1 path(s)`；取消后「已取消」+ `cancelled`；快速双击不叠出第二个对话框 | 弹不出框记平台错误（日志 `platform error` + 状态栏原因）；取消后状态不变（说明没拿到取消结果）；叠出两个框记重复点击守卫失效 |

进度（2026-11-27，含 k_c72fc3、k_a98889 补测与 k_7cf344 前台切源复验）：**通过** P1、P3（微信输入法）、**P3b（Apple 简体拼音，前台系统菜单切源）**、P4、P5、P6、P7（含窗外释放）、P8、P9、P10、P11（含原生面板裁剪像素）；**部分通过** P2（仅当前深色）。画布/卡片/坐标轴/状态栏没有 AX 节点，这些项只能靠截图 + 状态栏数字。

禁止事项：改系统权限、启动第二个实例、截其他窗口、把日志当视觉证据、勾选没做过的项。

### 3.2 证据复核口径（我这边的验收标准，未勾选）

开阳采证后，我按这张表核对「证据是否支撑结论」。**缺任一条最低证据就不勾**，只写成「部分证据」。

通用要求：

- 证据来自**同一次实例运行**：同一个 PID、同一条 `tee` 日志；不跨会话拼接。
- 同一张截图可以支撑多个观察项：只要注明取样区域（例如「P2 取 P01-initial.png 的工具栏与卡片边框」「P4 取同一图卡片区 x 400..880、y 496..856」）。要求的是「观察项 ↔ 取样区」能对上，不是每项单独拍一张；但不能拿别的项的**结论**冒充（没看到的状态不能说有）。
- 日志按时间顺序给出原始行，我核对标记文本与顺序；`grep` 过的片段不够，需原始 tail。
- 我拿不到的：GUI 的实际像素与 IME 上屏过程；因此截图 + 状态栏数字 + 日志三者要互相印证，单靠日志不判通过。

| 项 | 最低证据 | 我会交叉验的 | 直接判不通过的信号 |
| --- | --- | --- | --- |
| P1 | 初始窗口截图 + `[spike] window opened` 行 | 标题、尺寸与日志一致；采证工具回显的 `owner_pid`/`chosen_window_id` 与参数一致 | 无截图的「窗口已开」；日志有 `fatal` 但截图正常（说明不是同一次运行） |
| P2 | 初始截图（含工具栏、卡片边框、原点标记） | 取色与 doc 里 `#1c1e21`/`#26292d`/`#eceeef`/`#979ca3`/`#383c41`/`#ff5f77` 对得上 | 整窗浅色；卡片边框不是强调色；首帧是浅底深字 |
| P3 | 输入法上屏后的截图（能看到输入框里的中文 + 状态栏） | 状态栏「文本 2 字符 · 含中文 是」；emoji 后 +1 | 只看到拼音；字符数按字节（「破军」= 6）；状态栏不动 |
| P4 | 100% 与 ~20% 两张截图 | 四象限颜色与十字；缩小时无花屏/拉伸 | 空白/纯色占位；图片区域超出卡片边框 |
| P5 | 原点处截图 + 拖动 100px 后再测同点截图 | 指针 `(0,0)`±1；世界坐标变化量 = `Δ屏幕/缩放`；与状态栏缩放一致 | 固定偏移（如 `(0,56)`）；世界坐标不随拖动变化 |
| P6 | 指针停在卡片角的两张截图（放大前后）+ 缩放到底/到顶 | 同一世界点 ±1；20%/250% 封顶 | 世界点随缩放漂移；百分比越过 0.2–2.5 |
| P7 | 三次操作各一张：画布内松开、工具栏松开、移回画布 | 松开后**卡片与两条世界轴是否还跟着指针动**；工具栏松开后再移动指针，卡片/轴线不得再平移（「世界」坐标随指针变化是正常的，不能拿它当判据） | 松开后卡片仍跟着走；拖到工具栏松不开 |
| P8 | 回环后状态栏截图 + `[spike] clipboard round-trip` 行（+可选 `pbpaste` 输出） | 字符数与输入一致；回读内容一致 | 「回读为空」「回读不一致」；日志无该行 |
| P9 | 拖 1 个、拖 2 个两张截图 + `dropped N path(s)` 行 | 截图与日志**都不含文件名**；计数一致 | 截图或日志出现文件名/路径 |
| P10 | 焦点序列记录（文字）+ 至少一张焦点环截图 + 一次 Enter 触发的截图 | Tab 顺序与记录逐拍一致、能循环；Enter 后状态栏数字变化方向正确 | 顺序与你记录不符但未说明；焦点环不显示；Enter 无效果 |
| P11 | 模态框截图 + 选文件后截图 + 取消后截图 + 三行日志 | 状态栏三态（已选择/已取消/平台错误）与 `selected`/`cancelled`/`platform error` 对应 | 取消后状态不变；连点叠出两个框；日志 `channel closed` 却记通过 |

## 4. 现有视觉基线映射

`src/renderer/styles.css` 的 token 直接映射到 Ely `Palette` 的公开字段，通过 `Theme::set_palette` 覆盖，不改 Ely 源码：

| 现有 token | 值 | Ely `Palette` 字段 | 处理 |
| --- | --- | --- | --- |
| `--bg` | `#f4f5f6` / 深色 `#1c1e21` | `bg` | 覆盖 |
| `--surface` | `#fff` / `#26292d` | `surface` | 覆盖 |
| `--surface-soft` | `#f7f8f8` / `#222529` | `sunken` | 近似映射 |
| `--text` | `#17181b` / `#eceeef` | `fg` | 覆盖 |
| `--muted` | `#747981` / `#979ca3` | `fg_muted` | 覆盖 |
| `--line` | `#e4e6e8` / `#383c41` | `border`（次级 `border_strong`） | 覆盖 |
| `--accent` | 默认 `#ff5f77`，可选 5 色 | `accent` / `accent_hover` / `focus` / `on_accent` | 覆盖；切强调色时需重建 Palette 再 `set_palette` |
| 节点 12 色 | `#aaff00` 等 | 不映射 | 属于画布内容色，由画布层常量维护，不进主题 |

结论：**结构上可映射**——`Theme::set_palette(Mode, Option<Palette>, cx)` 接受自定义 `Palette`，字段全部公开；Ely 其余 token（overlay/success/danger/chart 等）保持 Ely 默认。像素级一致性、深色对比度、字体行高仍需实测；现有画布 7–9px 字号不迁移（见 `feature-matrix.md` §9 D 的可用性风险）。

## 5. 怎么采证据（release 构建已通过，交互未测）

构建与运行由开阳统一负责（不并发跑 Cargo）。release 构建已通过，采证用**已构建好的 release 二进制 + 隔离数据目录**，不再触发编译：

```sh
DRAW_CANVAS_NATIVE_DATA_DIR=.local-data/native-preview \
  ./target/release/drawcanvas-native-preview 2>&1 | tee /tmp/gpui-spike.log
```

（`crates/drawcanvas-core/src/layout.rs:76-83`：阶段 2 要求显式设置 `DRAW_CANVAS_NATIVE_DATA_DIR`；原型本身还不写盘，但进程按这个约定启动，避免以后接 core 时误用默认目录。）

期望 stdout 标记：

- `[spike] window opened: 1100x760, ely-core palette mapped`
- `[spike] clipboard round-trip: 回环成功（N 字符）`
- `[spike] dropped 1 path(s)`（只记数量，不含文件名）
- `[spike] file dialog: selected 1 path(s)` / `cancelled` / `platform error` / `channel closed`
- 启动失败（不计 panic）：`[spike] fatal at <stage>: <reason>`，进程退出码 2

截图清单（每项一张，写入本文件第 8 节后再更新状态）：

1. 初始窗口（P1/P2/P4）。
2. 输入法输入「破军」后的状态栏（P3）。
3. 滚轮放大到 ~200%、指针停在卡片角上（P6/P5）。
4. 拖动后卡片位置与轴线（P7）。
5. 剪贴板回环状态（P8）。
6. 从 Finder 拖入文件后的状态栏与 stdout（P9，截图里不要出现文件名）。
7. Tab 焦点环（P10：Tab 走到按钮上、Enter 触发，焦点环可见）。
8. 「选择文件…」弹出系统对话框与选择后的状态栏（P11）。

判定失败时记录：窗口是否出现、panic 文本、日志最后 20 行、macOS 版本与架构。

## 6. 已知风险与待确认

1. **版本漂移（已收口）**：Ely 侧按固定提交真实源码核对（§9.1），GPUI 侧按 Cargo 取到的 `gpui-pre 0.3.14` 真实源码核对（§9.2），且 release 构建已通过。剩余风险只剩行为层面：高刷新率、外接屏、功耗，以及 Linux/Windows 后端在 0.3.14 上的实际行为。
2. **IME 语义（实现已核对，行为待测）**：`forms/text/mod.rs:229` `text()` 返回**含组合串**的全文，`:235` `committed()` 返回「组合开始前」的文本（`composing` 快照）；组合写入走 `forms/text/ime.rs:86` `replace_and_mark_text_in_range`，它更新 `text` 与 `marked` 后调 `restart_blink`（`mod.rs:517`）里的 `cx.notify()`，所以状态栏在组合过程中就会变；上屏走 `ime.rs:57` `unmark_text` → `replace`（`mod.rs:425`）→ `commit`（`:472`）在文本变化时 `cx.emit(InputEvent::Changed)`（`:475`），父级订阅随之刷新。
   失败路径与对应现象：①IME 实际没生效，只是把拼音当普通字符键入 → 上屏后仍是 `pojun`（假阳性）；②组合串没进状态栏 → 组合中字符数不动，说明 notify/订阅断了；③提交路径重复 → 出现 `pojun破军`；④候选窗定位依赖 `ime.rs:127` `bounds_for_range`，它要两端 `bounds_for` 都有布局（`geometry.rs:19` 在 `layout` 为 None 时返回 None），所以首帧前或无布局时可能不弹候选窗；⑤字段没焦点时按键走 key binding，不进入输入框（原型启动只把焦点放进根作用域，P3 必须先点输入框）。P3 的三张截图分别覆盖①与②。
3. **拖放**：`on_drop` 是 `InteractiveElement` 的泛型监听，payload 推断为 `ExternalPaths`；从 Finder 拖入目录、多选文件、沙箱权限都待测。
4. **剪贴板**：`App::read_from_clipboard` 是同步接口；若平台异步返回空，需要改用 `read_from_clipboard_async`，状态栏会显示「写入成功但回读为空」。
5. **图片**：`Image::from_bytes` 同步构造、渲染管线内解码；高 DPI、大图、透明通道待测。
6. **坐标基准**：已改为实测——画布 `div` 上挂 `on_children_prepainted`，第一个子元素是透明满尺寸测量层，回调拿到的子 bounds 就是画布矩形（`div.rs` 用 `window.layout_bounds` 算，窗口坐标）；原点变化才写回状态，避免 prepaint 循环。剩余风险两条：首帧 prepaint 之前原点还是 (0,0)（`local_at` 注释已注明）；若将来把画布塞进滚动容器，`window.element_offset()` 会参与坐标，需要重新核对。画布左上角「原点 (0,0)」标记仍是门禁：指针压在标记边角时状态栏必须是 `(0, 0)` ±1px。
7. **主题**：只覆盖 7 个 token；Ely 的圆角/间距/字体尺度与现有 CSS 不完全等价，切强调色需要重建整个 Palette，不是改一个字段。
8. **键盘遍历**：按钮已换成 Ely `Button`（默认 `tab_index(0)`，`focus_ring` 画焦点环），启动时 `window.focus` 进根作用域；但「Tab 顺序/循环 + Enter/Space 是否触发 + 与 IME 组合态是否打架」都要实测，P10 仍标待测，不能凭源码写通过。
9. **文件对话框**：走 GPUI 自带的 `App::prompt_for_paths`（macOS 为 `NSOpenPanel`，异步返回），不新增第三方依赖；0.3.14 签名已在 §9.2 核对（`app.rs:2139`），与原型一致。仍待实测的是行为：模态框能否弹出、取消是否回到「已取消」、快速双击是否叠框；上游注释说明 Linux 打开失败会返回错误，届时状态栏显示「系统无法打开对话框」，不能当成通过。
10. **拖出画布后释放**：`on_mouse_up_out` 是 capture 阶段监听，条件是「这个 hitbox 没被 hover」，而 `dispatch_mouse_event`（`window.rs:6457`）会把 capture 传给所有监听者，所以拖到工具栏/状态栏松开时它能兜住，拖动状态不会卡住。两个边界：拖到**窗口外**松开是否收到事件取决于平台是否把 mouseUp 投递回来（macOS 通常投给收到 mouseDown 的窗口，Linux/Windows 待实测）；拖动过程中鼠标移出画布后 `on_mouse_move`（bubble + hover）就不再喂坐标，所以画布外的连续平移会停住——0.3.14 有 `Window::capture_pointer(HitboxId)` 可以解决，但公开的 ui 监听器拿不到 `HitboxId`（`Hitbox` 只出现在内部监听签名里），要自绘 Element 才能接，本期不引入。

## 7. 与阶段 2 出口的对应

- 覆盖：最小窗口、中文输入、图片、指针/缩放（含原点坐标门禁）、剪贴板、拖放、文件对话框、主题映射。键盘遍历（P10）由 Ely `Button` 实现，属于待测项，不作为「收窄项」绕过。
- 已过（工程侧）：工作区格式检查、严格 Clippy、`cargo test`（41 项核心测试 + 应用测试目标链接）、release 构建。
- 已过（实测）：**P1**、**P3 微信输入法**（真实组合 + 原生候选 + 上屏）、**P3b Apple 简体拼音**（前台系统输入菜单切源 + 组合 `po jun` + 提交「破军」）、**P4**（合成样例 100%/50%/20%）、**P5**、**P6**、**P7**（画布内/工具栏/窗外三种释放）、**P8**、**P9**（1/2 文件、日志无文件名）、**P10**（遍历/反向/Enter-Space）、**P11**（功能 + 原生面板裁剪像素）。每项都注了观察范围与证据路径（§9.4–§9.7）。
- 部分通过：P2（仅当前深色；首帧与浅色未验）。
- P3b 边界（通过但不延伸）：候选窗未单独采像素；按键为 HID 合成事件而非人手物理键；不覆盖多屏、移动窗口、长组合串或全部输入法。更早那轮“GPUI 只上字母、失败点在 Ely 之前”的判断已撤回，原因是 helper 后台切源不能证明原型自身上下文已切换（§9.6 → §9.7）。
- 仍待实测：P2 的浅色与首帧淡入（本原型无切换入口，浅色只做了代码层设置，视觉不判）。
- 阻塞项（已解除）：2026-11-26 录屏权限为 `denied`（`capture_window.sh --check` 退出码 3），当天无法截图；2026-11-27 用户手动授权后转为 `granted`，首次采证已完成。历史记录保留但不再作为当前阻塞。**不能用 stdout 日志代替视觉验收**。
- 协作约束：交互采证由单独任务在唯一实例（PID 3372）上操作键鼠，其它会话只读，避免并发输入。
- 出口判定：第 3 节的「待测」以及「部分通过」里未验的部分，都要变成「通过」并附截图/日志；视觉项缺证据即保持未通过。任一项失败按阻塞记录，不伪造通过。启动失败以 `[spike] fatal at …` + 退出码 2 记录，不写成 panic。

## 8. 核心接口可消费性复核（独立）

### 8.1 Ely / GPUI（Ely 固定提交 + GPUI 0.3.14 真实源码，不是凭记忆）

| 接口 | 结论 | 依据 |
| --- | --- | --- |
| `ely_core::Assets` + `ely_core::init(cx)` | 可用；`init` 返回 `anyhow::Result`，缺字体/资源会失败，必须 `expect`/上报 | 固定提交 `crates/ely-core/src/lib.rs` |
| `primitive::FocusScope::new(&handle).root()` | 可用；提供 Tab/Shift-Tab 根作用域 | `crates/ely-core/src/primitives/focus.rs` |
| `forms::TextInput` + `forms::Input` | 可用；`TextInput::new(&mut Window, &mut Context<Self>)`、`text()`（含组合串）、`committed()`（组合前）、`placeholder()`；IME 由 `EntityInputHandler` 实现（`replace_and_mark_text_in_range` / `unmark_text`） | `forms/text/mod.rs:119/229/235`、`forms/text/ime.rs:53/57/86/127`、`forms/input.rs:41` |
| `theme::{Theme, Mode, Palette, ActiveTheme}` | 可用；`Palette` 字段公开、`Theme::set_palette` 可覆盖单模式调色板 | `crates/ely-core/src/theme/{mod,palette}.rs` |
| `gpui::img(ImageSource::Image(Arc<Image>))` | 可用；`Image::from_bytes(ImageFormat::Png, Vec<u8>)` | `gpui-pre 0.3.14` `platform.rs:3539`；100% 渲染已在截图确认（§9.4 P4） |
| `InteractiveElement::{on_mouse_down,on_mouse_move,on_mouse_up,on_scroll_wheel,on_drop}` | 可用；回调签名 `Fn(&Event, &mut Window, &mut App)` | `elements/div.rs` 的 trait 方法 |
| `App::{write_to_clipboard,read_from_clipboard}`、`ClipboardItem` | 可用；字符串条目可回读（另有 `read_from_clipboard_async`，web 等异步平台同步读会一直为空） | `gpui-pre 0.3.14` `app.rs:1938/1949/1972`、`platform.rs:3194/3235/3246` |
| `App::prompt_for_paths(PathPromptOptions) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>>` | 可用；原生文件对话框，异步返回，取消为 `None`，Linux 可能返回错误 | `gpui-pre 0.3.14` `app.rs:2139`、`platform.rs:3025` |
| `Context::spawn` + `WeakEntity::update` + `Task` | 可用；`spawn` 的 async 闭包拿到 `WeakEntity` 与 `&mut AsyncApp`，`Task` 被丢弃即取消，所以对话框任务存进结构体字段 | `gpui-pre 0.3.14` `app/context.rs:225`、`app/entity_map.rs:577`（`Entity::update`）/`:883`（`WeakEntity::update`） |
| `gpui::{Entity, Task, PathPromptOptions}` 根导出 | 可用；`Entity` 经 `pub use app::*`、`Task` 经 `pub use executor::*` 导出 | `gpui.rs:102`、`gpui.rs:112` |
| `ScrollEvent`/`ScrollDelta`、`MouseDown/Move/UpEvent` | 字段与换算方式确认；`ScrollWheelEvent`/`on_scroll_wheel` 在 0.3.14 已弃用，原型改用 `ScrollEvent`/`on_scroll` | `gpui-pre 0.3.14` `interactive.rs:522/542/575`、`elements/div.rs:390/401` |

核对来源（本轮已更新）：`ely-core 0.3.0` 侧现在是**固定提交解包后的真实源码** `.local-data/ely-fixed-source/927fe68a/Ely-GPUI-Components-927fe68a…`（开阳下载的官方归档，8 516 310 字节、2409 个成员、gzip/tar 校验通过），逐条带行号见 §9。GPUI 侧已换成 Cargo 按锁文件取到的 `gpui-pre 0.3.14` 真实源码（§9.2），Ely 对 gpui 的调用方式（`cx.spawn(async move |this, cx| …)`、`cx.prompt_for_paths`）与原型一致；签名问题已由格式检查、严格 Clippy、`cargo test` 和 release 构建验证，不再靠推测。

### 8.2 `drawcanvas-core`（天玑的宿主边界）

当前 `drawcanvas-core` 已可用标准库单独构建（无第三方依赖），对 UI 暴露的接口是：

- `DesktopError { code(), detail(), message(), log_line() }`：UI 可以只按 `code`/`detail` 分支，不解析文案，符合 `core-contracts.md` §6。
- `NativeLayout::{from_environment, root, tasks_directory, manifest_path}` 与 `reject_legacy_overlap`：启动时解析一次，UI 不自己拼路径。
- `atomic::{write_atomic, SerialWriter}`：串行 + 临时文件替换，UI 不直接写 JSON。
- `media::{validate_media_file_name, ensure_media_size, probe_file, probe_bytes}`：媒体校验是同步文件 IO，UI 线程不得直接调用，需在阶段 3 放到后台任务。
- `net::{validate_media_url, resolve_redirect, validate_redirect_chain}`、`secret::{Secret, SecretRef, SecretStore, ProviderCredential}`：`Secret` 的 `Debug`/`Display` 均输出 `[REDACTED]`，唯一明文访问器是 `expose_for_authorization()`；UI 只能拿到 `SecretRef`。

结论：**边界可以被 UI 消费**，但 stage-2 的 core 还没有文档/节点/任务类型（阶段 3 才有），所以本原型不依赖 core，只依赖 Ely/GPUI；阶段 3 接 core 时，UI 只能通过应用用例调用，不能直接触碰 `Secret` 明文或文件路径。

## 9. 上游源码逐条核对（2026-11-26）

### 9.1 Ely `927fe68a`（`ely-core 0.3.0`）

来源：开阳下载的官方归档解包到 `.local-data/ely-fixed-source/927fe68a/Ely-GPUI-Components-927fe68a18e7f3da1ee59d7db631f488ce6ba2ee`（`crates/ely-core` 的 `version = "0.3.0"`）。下表的行号都指向这个目录，核对方式只有读源码，没有运行 Cargo。

| # | 原型用到的接口 | 固定源码结论 | 真实差异与处理 |
| --- | --- | --- | --- |
| 1 | `ely_core::{Assets, init}` | `lib.rs:42` 重导出 `Assets`/`Before`；`:50` `pub fn init(cx: &mut App) -> anyhow::Result<()>` | `init` 会校验三件事：资产源必须带全 Ely 的文件、字体注册成功、debug 构建下文本系统要能看到 `IBM Plex Sans`（否则报错提示打开 `platform` / `font-kit`）。我们的 features（`fonts` + `runtime_shaders`，后者含 `platform`）和 `gpui_platform` 的 `font-kit` 满足；失败走 `fail()` 打出原因，不 panic |
| 2 | `primitives::FocusScope` | `primitives/focus.rs:64` `new(&FocusHandle)`、`:98` `root()`、`:353` `tab_stop(id, enabled, window, cx)`；`lib.rs:83-90` 的 `setup` 在 `FOCUS_CONTEXT` 上绑定 tab / shift-tab（以及 f6）→ `FocusNext` / `FocusPrev` | 与原型用法一致。补充：`root()` 会把 key context 设成 Ely 的焦点上下文，所以「Tab 能走」依赖根作用域存在，原型一直有 |
| 3 | `forms::TextInput` / `forms::Input` | `forms/text/mod.rs:119` `new(&mut Window, &mut Context<Self>)`、`:176` `placeholder(impl Into<SharedString>)`、`:229` `text() -> &str`、`:235` `committed() -> &str`；`forms/input.rs:41` `Input::new(&Entity<TextInput>)` | 四个调用点逐个对上，没有签名差异。`TextInput::new` 需要 `&mut Window`，所以它在 `cx.new` 闭包里借外层 `window`，成立 |
| 4 | `theme::{ActiveTheme, Theme, Mode, Palette}` | `theme/mod.rs:81` `ActiveTheme::theme`、`:129` `is_dark`、`:134` `set_mode`、`:141` `set_mode_now`、`:165` `set_palette(mode, Option<Palette>, cx)`；`theme/palette.rs:113` `Palette` 字段、`:231` `light(bool)`、`:303` `dark(bool)` | **发现真实差异**：`set_palette` 和 `set_mode` 都是**淡入**（`fade_to_target`），建窗之前调用会把首帧留在淡入半途。已改为 `set_palette` ×2 之后用 `set_mode_now(Mode::Dark, cx)` 立即落地 |
| 5 | 视觉 token 映射 | `theme/palette.rs:113` 起的 `mixable!` 列出全部颜色字段，原型映射的 11 个字段（`bg`/`surface`/`sunken`/`border`/`border_strong`/`fg`/`fg_muted`/`accent`/`accent_hover`/`on_accent`/`focus`）全部存在且是 `pub`，类型 `Hsla`，`rgb(x).into()` 与源码里的 `c(hex)` 同路 | 结构可映射这条成立；像素一致仍待实测 |
| 6 | 工具栏按钮 | `buttons/button.rs:170` `Button::new(id, label)`、`:256` `on_click(Fn(&ClickEvent, &mut Window, &mut App))`、`:347` 未给 `focus_handle` 时 `tab_index(0)`、`:360` `focus_ring(cx)`；文档写明 Enter/Space 释放也触发 | **据此改实现**：5 个 `div` + `on_mouse_down` 全部换成 Ely `Button`，P10 从「收窄」变成真 Tab 停靠 + 键盘激活 |
| 7 | 文件对话框 | GPUI 侧 `App::prompt_for_paths(PathPromptOptions)`；Ely 另有两层封装：`forms/path.rs:17` `choose(what, PathPromptOptions, &mut Window, &mut App, then)`、`forms/files.rs:66` `browse(what, multiple, kinds, …, then)` | **实测前的已知限制**：`choose` 只在成功时调 `then`，取消/空选/平台错误都是 `log::info/error` 后直接 return（`path.rs:28-46`），UI 拿不到「已取消」。为遵守「不许静默失败」，原型继续用底层 `prompt_for_paths` 自己出状态；等 Ely 提供带结果的回调再换。另：`choose` 用 `window.spawn(cx, async move |cx| …)`，与原型需要的用法一致（已由 release 构建验证） |
| 8 | 异步实体更新 | `forms/text/mod.rs:523` `cx.spawn(async move |input, cx| { … input.update(cx, |…| …) })`；`feedback/toast.rs:92` `_timer: Option<Task<()>>`、`:152` 赋值；`buttons/tests.rs` 里 `cx.entity()` + `view.update(cx, …)` 的写法 | 与原型 `open_file_dialog` 的 `cx.spawn` + `WeakEntity::update`（返回 `Result`，要 `let _ =`）同构；字段按 Ely 习惯改名 `_dialog_task`。`Context::spawn`、`WeakEntity::update`、`Task` 的用法与固定源码一致（已由 release 构建验证） |
| 9 | 启动骨架 | `ely-gallery/examples/docs/hello.rs`：`gpui_platform::application().with_assets(Assets).run(|cx: &mut App| …)` → `init(cx)` → `cx.open_window(WindowOptions::default(), |window, cx| cx.new(…))` → `cx.activate(true)`；并在 `cx.new` 里 `window.focus(&focus, cx)` | 与原型骨架一致；差异只有示例用 `.expect`，我们按审查意见改成 `fail()`。另补上启动时 `window.focus`，否则 Tab 要先点一下画布才进根作用域 |

### 9.2 GPUI 0.3.14 实际源码（`.cargo-cache/registry/src/…/gpui-pre-0.3.14`）

来源：开阳按锁文件取到的 crates.io 源码包，`Cargo.toml` 里 `version = "0.3.14"`、`[lib] name = "gpui"`。以下行号都指向这个目录。

| # | 原型用到的接口 | 0.3.14 结论 | 与原型的关系 |
| --- | --- | --- | --- |
| 1 | 文件对话框 | `app.rs:2139` `prompt_for_paths(&self, PathPromptOptions) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>>`；`platform.rs:3025` `PathPromptOptions { files, directories, multiple, prompt }` | 签名与原型一致（与 0.3.8 原文也一致，仅作对照记录、不是依据），`open_file_dialog` 不用改；取消 `Ok(None)`、平台失败 `Ok(Err)`、通道断开 `Err(_)` 三态都已在状态栏区分 |
| 2 | 剪贴板 | `app.rs:1938` `read_from_clipboard(&self) -> Option<ClipboardItem>`、`:1949` `read_from_clipboard_async`、`:1972` `write_to_clipboard(&self, ClipboardItem)`；`platform.rs:3194` `ClipboardItem { pub entries: Vec<ClipboardEntry> }`、`:3235` `ClipboardEntry::String(ClipboardString)`、`:3246` `new_string(String)`、`ClipboardString.text: pub String` | 原型写法与源码一致。注意 `read_from_clipboard_async` 的文档说「web 等异步平台同步读会一直返回 `None`」，桌面 macOS 若回读为空要按 §6.4 换成异步版本 |
| 3 | 异步实体更新 | `app/context.rs:225` `Context::spawn(&self, AsyncFn) -> Task<R>`；`app/entity_map.rs:577` `Entity::update -> R`、`:883` `WeakEntity::update -> Result<R>`；`Task` 丢弃即取消 | 与原型一致：强实体 `update` 直接返回 `R`（按钮回调用这个），弱实体返回 `Result`（对话框任务里用 `let _ =`） |
| 4 | 真实 bounds | `div.rs:1918` `on_children_prepainted(Fn(Vec<Bounds<Pixels>>, &mut Window, &mut App))`；prepaint 用 `window.layout_bounds(child_layout_id)` 取子元素 bounds（窗口坐标）；`geometry.rs:720` `Bounds` 是 `Copy + Default + PartialEq` | 原型据此改成实测：透明满尺寸测量层 + 首个子元素索引 0；只在值变化时 `notify`，避免 prepaint 循环 |
| 5 | 拖出后释放 | `elements/div.rs:283` `Interactivity::on_mouse_up_out(button, listener)`、`:1017` 同名 fluent 方法；条件为 capture 阶段且 `!hitbox.is_hovered(window)`；`window.rs:6457` `dispatch_mouse_event` 在 capture 阶段遍历**全部**监听者 | 原型给画布加了 `on_mouse_up_out`，拖到工具栏/状态栏松开也能结束拖动。指针移出画布后的连续平移会停（bubble 的 `on_mouse_move` 需要 hover）；`window.rs:3785` 有 `capture_pointer(HitboxId)`，但公开 ui 监听器拿不到 `HitboxId`，本期不接 |
| 6 | 滚轮 | `interactive.rs:522` `ScrollEvent { position, delta, modifiers, touch_phase, source }`、`:542` `ScrollWheelEvent` 是 `#[deprecated]` 别名；`div.rs:390` `on_scroll(Fn(&ScrollEvent, …))`、`:401` `on_scroll_wheel` 已弃用 | 原型已换成 `ScrollEvent` + `on_scroll`，消掉 3 条弃用告警；`ScrollDelta::{Pixels(Point<Pixels>), Lines(Point<f32>)}` 两态都处理 |
| 7 | 图片 | `Image::from_bytes(ImageFormat, Vec<u8>)`、`ImageSource::Image(Arc<Image>)`、`img(..)` | 沿用；PNG 常量本身已离线解码校验（见 §3 P4） |

### 9.3 工程侧实测（开阳独立复核，2026-11-26）

| 项 | 结果 | 备注 |
| --- | --- | --- |
| 工作区格式检查 | 通过 | — |
| 严格 Clippy | 通过，无告警 | 废弃的 `on_scroll_wheel` 已消除 |
| `cargo test` | 通过：41 项核心测试无失败，应用测试目标链接成功 | — |
| release 构建 | 通过 | 产物 `target/release/drawcanvas-native-preview` |
| 启动 | 隔离实例运行并输出建窗成功日志 | `ely_core::init` 与 `open_window` 均 Ok；视觉未采证 |
| 截图采证 | 当时 **blocked**：`screen_recording=denied`（退出码 3） | 历史项：用户 2026-11-27 手动授权后转 `granted`，首次采证已完成（§9.4） |

### 9.4 首次窗口采证（摇光执行，2026-11-27 11:08；开阳已独立复核）

条件：本机录屏预检 `screen_recording=granted`（退出码 0）；`target/release/drawcanvas-native-preview`，隔离数据目录 `DRAW_CANVAS_NATIVE_DATA_DIR=.local-data/native-preview`；单实例 PID 3372，stdout 落 `/tmp/gpui-spike.log`；采证用 `capture_window.sh <pid> <out>`，只截该 PID 的 layer 0 窗口。

| 项 | 原始证据 | 观察值 | 判定 |
| --- | --- | --- | --- |
| P1 | 截图 `.local-data/evidence/P01-initial.png`（2200×1584，sha256 `48b3fbc6…7614dd`）；日志 `[spike] window opened: 1100x760, ely-core palette mapped` | `capture_window.sh` 报告 `window_name=DrawCanvas Native Preview — GPUI spike`、`bounds=80,80,1100,792`（含 32pt 标题栏），截图 2200×1584 = 1100×792 @2x | 证据齐，待开阳复核后勾选 |
| P2 | 同一截图取色 | 画布 `#1c1e21` = `--bg`；工具栏/状态栏 `#26292d` = `--surface`；强调色像素 3797 个，原点标记首像素即 `#ff5f77` = `--accent`（卡片边框因抗锯齿为 `#fe5f76`） | 深色映射成立；**浅色无切换入口，不判**。「首帧无淡入」这张 4 秒后的截图也证明不了，按未验记录 |
| P4 | 同一截图卡片区域（设备坐标 x 400..880、y 496..856）| 四象限实测 `#ff4040` / `#a041ff` / `#3ee0d0` / `#f0f0f0`，与常量里写入的 `(255,64,64)` / `(160,64,255)` / `(64,224,208)` / `(240,240,240)` 一致（后两者差 1–2 是色彩管理取整）；1px 十字在缩放后呈抗锯齿混色 | 图片渲染成立，待复核 |
| P3/P5–P11 | 尚无 | 状态栏初始为 `缩放 100% · 指针 (0, 0) · 世界 (-80, -70)`，这是初值，不是指针实测 | 仍待交互采证 |

说明：截图坐标换算已核对——内容区从标题栏下 32pt 开始，工具栏 56pt，画布原点标记的强调色像素从设备坐标 (0,176) 起，即内容区 y=88 = 32+56，与布局一致。

开阳独立复核（同日）：内容区 1100×760、Retina 2×、标题正确；深色背景与四色图片正常，取色最大通道偏差 2。据此 **P1 更新为通过**，P2 只确认「当前深色」、P4 只确认「100% 图片渲染」。

天玑 AX 只读遍历（PID 3372 / 窗口 4374，未发送输入）：`AXWindow`（80,80，1100×792，focused）+ `AXGroup`（80,112，1100×760）+ 1 个 `AXTextField`（378,129.5，214×21）+ 5 个 `AXButton`（缩小/100%/放大/剪贴板回环/选择文件…，均在 y=126、高 28，暴露 `AXPress`），共 14 个节点。两个用途：一是佐证布局（内容区起点 112 = 80+32，工具栏控件 y=126 在 56pt 工具栏内）；二是暴露**可访问性缺口**——画布、图片卡片、坐标轴、十字线、状态栏都没有 AX 节点，因此 P4/P5/P6/P8/P9 不能靠 AX 证明，P10 的 Tab 顺序仍须实际按键。这个缺口记为阶段 3 起的独立评审项，不当作「可访问性通过」。

### 9.5 交互采证验收结论（k_c72fc3，2026-11-27）

来源：独立输入任务 `k_c72fc3` 的原始证据目录 `.local-data/evidence/k-c72fc3/`（`report.md`、`report.json`、`actions.jsonl`、70 张 PNG、AX JSON）与开阳的[验收复核](<.local-data/evidence/k-c72fc3/lead-review.md>)，以及 `/tmp/gpui-spike.log`。我只做文档回填，未发送输入、未新增截图。

| 项 | 采到的观察值 | 状态 |
| --- | --- | --- |
| P1 | 标题、PID 3372、窗口 4374、1100×792 外框、1100×760 内容区、Retina 2× | 通过 |
| P2 | 当前深色已验证；最早启动首帧、浅色未验 | 部分通过 |
| P3 | 「破军😀」3 字符、含中文是（原生 Unicode 插入）；Apple Pinyin 自动注入只得到 `pojun`，真实拼音组合未验 | 部分通过 |
| P4 | 合成样例 100%/50%/20% 四象限与十字均可辨（20% 也成立）；不覆盖大图与其他平台 | 通过（注范围） |
| P5 | 全局原点 `(80.5,168.5)`；拖 100px 后指针 `(0,0)`、世界 `(-80,-70)→(-180,-70)`、pan `80→180` | 通过 |
| P6 | 100%→157% 锚点世界 `(120,90)` 不变；20%/250% 封顶；line `-2` ≈ 106% | 通过 |
| P7 | 真实拖动全局 `(500,400)→(500,140)`，回到画布时 pan 均为 `(180,-151)`、卡片 bbox 差 1px | 部分通过（窗外释放未验） |
| P8 | 合成中文回环一致、重复回环成功；驱动在内存保存并恢复原剪贴板，未落盘 | 通过 |
| P9 | 单/双文件稳定帧 1/2，无文件名；原生选中行与 URL/legacy 载荷匹配；日志无逐行时间戳，drop→首帧延迟未量化 | 通过（注边界） |
| P10 | Tab 顺序 缩小→100%→放大→剪贴板回环→选择文件…→输入框→缩小，可循环；Shift-Tab 反向；Enter 90%、Space 81%，焦点环正确；初始焦点由 AX 设置 | 通过（不证明启动默认焦点） |
| P11 | 同 PID AX 面板归属、选 1 个合成文件、Esc 取消、双击防重入；缺 `NSOpenPanel` 自身像素 | 部分通过 |

**P7 字段纠正**：原报告 `toolbar_release_pointer=(420,11)` 是离开画布前最后一次 canvas-local 读数，不是释放点；实际释放点是全局 `(500,140)`。释放后的判据是卡片/轴线或推导 pan 不再变化——指针回到画布时「世界」随指针变化是正确行为。

**范围边界**：全部结论只覆盖本机 macOS arm64；不含 Windows/Linux、安装包、正式业务画布、真实 AI、旧数据迁移、全应用可访问性。画布/轴线/卡片/状态栏无 AX 节点，仍列为可访问性评审项。

**补测交接**：唯一输入任务 `k_a98889` 负责原生文件面板像素、真实 IME（必要时用仅含合成内容的 AppKit `NSTextView` 对照）、安全条件下的整窗外释放；其它会话只读、不并发输入；输入源必须恢复；不为首帧/浅色重启或改原型。

### 9.6 补测结果与 IME 接收路径核对（k_a98889，2026-11-27）

来源：`.local-data/evidence/k-a98889-20261127T2103/`（`report.md`、`P03-IME-control.json`、`P03-*.png`、`P07-outside-*.json`、`P11-native-panel.json`、`P11-cleanup.json`、`application-stdout-markers.json`）。我只读这些证据并回填，未发送输入。

| 项 | 观察值 | 状态 |
| --- | --- | --- |
| P3 微信输入法 | raw 虚拟键 `[35,31,38,32,45]` → 输入框带下划线 `po'jun` → 原生候选首项「破军」（CGWindow 3477，frame 与输入框对齐、下方 7.5pt）→ 空格提交「破军」，状态栏 2 字符、含中文是。输入源 `com.tencent.inputmethod.wetype.pinyin` | 通过 |
| P3b Apple 简体拼音 | 同一 raw 键路径在 GPUI 里只得到裸 `pojun`、无组合下划线，空格后 `pojun `；同轮 AppKit `NSTextView` 对照窗口显示 marked `po jun`、提交「破军」，`setMarkedText` 回调 5 次。**缺口**：`actual_source` 由 helper 自己读回，对照窗口也在同一 helper 进程内，切源不是由前台原型自身完成的 | 该轮测试条件待确认 → **§9.7 前台切源复验已通过** |
| P7 窗外释放 | 窗外释放后三次返回画布，推导 pan 恒为 `(715,70)`；卡片区域首二张像素完全相等，同点返回全图像素相等 | 通过（注边界） |
| P11 原生面板 | 裁剪像素：`P11-native-fixture-files.png`（`b.txt`/`a.png`）、`P11-native-panel-buttons.png`（`Cancel`/「选择要加入画布的文件」）；完整面板 `1760×896` 只在内存未落盘；取消后清理确认关联对话框 0 | 通过（完整图仅内存） |

#### 接收路径核对（读实际构建源码 + 输入框 marked 状态）

依据：`target/release/deps/gpui_macos-c1a36817e5660774.d` 指到**实际参与构建的** `.cargo-cache/git/checkouts/ely-gpui-components-4ffb27a9f1019825/927fe68/vendor/gpui-pre-macos/src/window.rs`（4353 行，sha256 `9983eb4e671844678138d87155488baf822f367e1696e4b401c84c92902d66bf`）。下面行号都指这一份；`~/.cargo/git/checkouts/gpui-pre-macos-25143a35d905aa28/b3e25d5` 那份（3995 行，与构建副本差 358 行）**不是构建输入**，此前按它写的行号全部作废。同一份文件在归档解包副本 `.local-data/ely-fixed-source/927fe68a/…/vendor/gpui-pre-macos/src/window.rs` 里 sha256 完全相同（`9983eb4e…`），两份行号通用。

macOS 后端把 `NSTextInputClient` 全量接上并转给 input handler：`setMarkedText:selectedRange:replacementRange:` → `replace_and_mark_text_in_range`（`window.rs:3759`，调用在 `:3777`）、`insertText:replacementRange:` → `replace_text_in_range`（`:3737`，调用在 `:3754`）、`unmarkText` → `unmark_text`（`:3781`）、`markedRange`/`hasMarkedText` → `input_handler.marked_text_range()`（`:3677`/`:3670`）、`firstRectForCharacterRange:actualRange:` → `bounds_for_range`（`:3693`，调用在 `:3701`）、`attributedSubstringForProposedRange:actualRange:`（`:3785`）、`doCommandBySelector:`（`:3817`，注册在 `:254`）；协议与 selector 注册段在 `:213-250`。

Ely 侧（同一 `927fe68` 副本，行号已按它复核）：`forms/text/ime.rs:86` `replace_and_mark_text_in_range` 写入 `text` 与 `marked` 并通知重绘；`:54` `marked_text_range` 回读该区间；`:57` `unmark_text` 提交组合串；`forms/text/element.rs:126-128` 把 `marked` 区间**画成下划线**。Ely `TextInput` 没有覆盖 `accepts_text_input`（该目录 grep 无命中），故 `prefers_ime_for_printable_keys` 取默认 `true`。所以：

- 微信试验里输入框出现带下划线的 `po'jun`，说明 `setMarkedText` 确实到达 Ely 的 `replace_and_mark_text_in_range`；随后提交「破军」说明 `unmark_text`/`replace` 链路正常。**Ely 的接收路径被真实走通，这一点是实测。**
- Apple 试验里输入框是裸 `pojun`、没有任何下划线，只能说明**当时 Ely 的 `marked` 为空、组合文本没有进入文本元素**。它区分不了两种情形：输入源没有作用于原型自己的输入上下文（装置问题），或源已生效但组合回调没有到达。由于没有原型侧回调跟踪，此前「失败点在 Ely 之前」的判定**已撤回**。§9.7 已用前台原型自身切源复验：Apple 拼音同样能产生组合下划线并提交中文，因此那轮裸字母归因于**测试装置切源不足**，不是 GPUI/Ely 缺陷。

只读排除两个上游门（行号按上面同一份源码）：①`window.rs:2879` `is_ime_input_source_active()`（使用点在 `:2975`）读 TIS 类型与 ASCII 能力——`tis_probe` 读回 Apple 拼音 `TISTypeKeyboardInputMode`、`asciiCapable=false`，微信拼音同为 input mode、`asciiCapable=false`，两者都会让该门为真；②`prefers_ime_for_printable_keys` 走 `accepts_text_input`（`gpui-pre 0.3.14` `input.rs:297-300`），Ely 没有覆盖（默认 `true`，`input.rs:127-129`），两边同真。注意 `tis_probe` 读的是探针进程当时的输入源，同样不能代表原型当时的上下文。

因此仍开着的候选（都是候选，不是结论）：`inputContext handleEvent:`（`window.rs:2996/3000`、`:3041/3045`、`:3155/3157`）、`doCommandBySelector:`（`:3817`）、`firstRectForCharacterRange:actualRange:`（`:3693`）、`attributedSubstringForProposedRange:actualRange:`（`:3785`），以及 `is_held` + `key_char` 的兜底插入（`:3019-3024`）。这些交给天玑的后端追踪；在拿到原型侧回调跟踪、并用前台原型自身切源 + 物理键复验之前，P3b 记为「切源测试条件待确认」，**不写成兼容缺陷，也不打 vendor 补丁**。

### 9.7 Apple 拼音前台切源复验（k_7cf344，2026-11-27）

来源：`.local-data/evidence/k-7cf344-20261127T2208/`（`report.md`、`report.json`、`screenshots-manifest.json`、`11-composing-probe.json`、`13-committed-probe.json`、`05-system-Apple-menu.json`、`14-Apple-menu-before-restore.json`、`15/16/17/18-*`、`19/20-*`、`apple-timed-*.png`）。我只读这些证据，并用 `sips -c 90 560 --cropOffset 78 555` + `-Z 1680` 自己裁了输入框、用 `-c 120 1500 --cropOffset 1450 30` 裁了状态栏再放大看；未发送输入、未切输入源。

| 时点 | 观察值 | 证据 |
| --- | --- | --- |
| 组合中 | 输入框显示**带组合下划线**的 `po jun`（裁图放大后下划线横跨整串）；AX `AXTextField` value `po jun`、focused=true；状态栏「文本 6 字符 · 含中文 否」 | `apple-timed-composing.png`（sha256 `4a437b7e47e4fc94…`）、`11-composing-probe.json` |
| 空格提交后 | 输入框「破军」+ 光标；AX value `破军`、focused=true；状态栏「文本 2 字符 · 含中文 是」 | `apple-timed-committed.png`（sha256 `d9807eeca87781b3…`）、`13-committed-probe.json` |

判据为什么这次成立：

- 切源由**原型前台**经 `com.apple.TextInputMenuAgent`（PID 20356）的可见菜单完成：`05-system-Apple-menu.json` 中「简体拼音」为 `AXMenuItem`、frame `(2680,60,319,24)`、`AXMenuItemMarkChar=✓`，状态项同为「简体拼音」，另有「简体中文」模式条目；选择动作 `03-system-choose-Apple.json` 是原生 `AXPress`（返回 0），`prototype_frontmost=true`。
- 组合下划线是关键判据：Ely 只有 `marked` 非空才画下划线（`forms/text/element.rs:126-128`），出现下划线说明这次 `setMarkedText` 确实到达 `replace_and_mark_text_in_range`（`ime.rs:86`）——与微信轮同一条接收链路。
- 不是 Unicode 注入/粘贴/`AXSetValue`：raw 键码 `[35,31,38,32,45]`、提交键 `49`，事件源 `hidSystemState`、投递 `.cghidEventTap`。
- 6 张 PNG 里 4 张同哈希 `43797a4ab3549fbc…`（早前样本，画面仍是旧「破军」，`composing_value` 与 `committed_value` 相同），报告自标为无效证据、未充数；只有两张 `apple-timed-*` 哈希不同。我本地 `shasum -a 256` 复算与清单一致。
- 输入源已恢复：结束经同一前台菜单选回「微信输入法」（`15-system-restore-WeType.json`）、菜单可见 `✓`（`16-…`）、`AXCancel` 后 selected=false（`17-…`）、helper 辅助读回 `com.tencent.inputmethod.wetype.pinyin`（`18-…`）；`19/20-…` 确认原型仍在前台、只有原主窗口、无关联文件面板。

边界：

- Apple **候选窗没有单独采像素**；只验证了组合与空格提交。微信候选窗像素来自上一任务，不能挪来冒充本轮。
- 按键是 HID 合成事件，不是人手物理键；不覆盖多屏、移动窗口、长组合串、全部输入法或物理键矩阵。
- 只确认本机、当前固定 GPUI/Ely 版本下的这条路径；不据此宣布阶段 2 或完整迁移完成。

结论：**P3b 记为通过（注边界）**。更早那轮「GPUI 只上字母、失败点在 Ely 之前」的判断撤回，归因为**测试装置切源不充分**——helper 后台 `TISSelectInputSource` 加 helper 读回不能证明目标输入上下文已切换；本轮用前台系统菜单切源后，Apple 拼音与微信拼音都走通了 Ely 的 `replace_and_mark_text_in_range`。

## 10. 变更记录

- 2026-11-26：初稿；写入 `prototype.rs`（窗口/中文输入/图片/坐标缩放/剪贴板/拖放/主题映射），按固定提交核对 Ely/GPUI 接口，复核 `drawcanvas-core` 当前可消费性。窗口与全部交互项标「待测」。
- 2026-11-26（源码审查退回项定点修正）：补 `Entity` 导入；`expect` panic 改为 `fail()`（`[spike] fatal at …` + 退出码 2）；拖放日志只记数量；新增原生文件对话框（P11）；新增画布原点标记作为坐标门禁（P5）；P10 收窄为「`TextInput` 可聚焦」，删除没有实现依据的按钮 Tab 遍历说法。仍未编译，全部实测项保持「待测」。
- 2026-11-26（固定源码到手后核对）：按解包后的 `927fe68a` 逐条核对输入框、焦点、主题、按钮、文件对话框、异步更新和启动骨架，结论见 §9。据此改了三处实现：按钮换成 Ely `Button`（P10 真实现）、主题首帧改用 `set_mode_now`、启动时 `window.focus`。仍是「待测」，没有运行 Cargo。
- 2026-11-26（首次类型检查失败项）：PNG 常量 132 字节声明与实际不符且 IDAT CRC 损坏、像素无法解码，已换成重新生成的 131 字节样本，并做了 CRC、IDAT 解压长度（4128 字节）、四边形与十字臂抽样像素、`sips`/`file(1)` 四层校验；`ScrollWheelEvent`/`on_scroll_wheel` 换成 `ScrollEvent`/`on_scroll`；坐标改为 `on_children_prepainted` 实测画布 bounds（去掉 56px 硬编码）；新增 `on_mouse_up_out` 结束拖出画布后的拖动。仍全部「待测」，没有运行 Cargo。
- 2026-11-26（工程侧通过后）：状态改为「格式/Clippy/测试/release 构建通过；窗口已启动、交互待测」；采证命令换成带 `DRAW_CANVAS_NATIVE_DATA_DIR` 的 release 二进制；P1 拆成「日志通过 / 视觉待证」；P10 改为按实测 Tab 顺序记录、不预设按钮在输入框前；新增 §9.3 工程侧实测表，并把录屏权限列为本轮视觉证据的唯一阻塞。
- 2026-11-27：按要求补 §3.1「逐项操作与判定」清单（P1–P11 各写操作、通过判据、失败记录项，全部未勾选），并把 P2 判定改成与实现一致——本原型没有浅深切换入口，浅色只做了代码层设置、视觉不判。未做任何采证，不勾通过。
- 2026-11-27：补 §3.2「证据复核口径」——每项最低证据、交叉核对点、直接判不通过的信号；仍不勾任何通过，未改代码。
- 2026-11-27：录屏权限转为 granted 后，我自己启动单实例（PID 3372）并采到初始窗口截图；按 §3.2 口径只记证据与观察值，**不勾选通过**，等开阳复核。P1/P2（深色部分）/P4 证据齐；P3、P5–P11 仍待交互。
- 2026-11-27（开阳复核后）：P1 记为通过（截图+日志+独立复核）；P2/P4 记为部分通过并写明「只确认到哪一步」；§3.1 前置条件按实际勾选，并补「其它会话不得发送输入」；§9.4 补开阳取色复核与天玑 AX 只读结果（含画布无 AX 节点的可访问性缺口）。
- 2026-11-27（清理残留矛盾）：文件开头、§7、§9.3 的录屏 `denied` 全部标为历史（已解除）；§6 版本漂移与文件对话框、§8.1 的接口表改为 0.3.14 真实源码依据；删除 §3.2 的 `ps` 核验要求，改用采证工具回显的 `owner_pid`/`window_id`；§3.2 允许同一截图支撑多个观察项（须注明取样区）；P7 判据改为观察卡片/轴线是否继续平移，不再拿会天然变化的「世界」坐标当判据。只改文档，未发送输入。
- 2026-11-27（IME 核对，只读）：确认 `text()` 含组合串、`committed()` 不含，组合期经 `restart_blink` 触发 notify、上屏经 `commit` 发 `InputEvent::Changed`；把 P3 判定改成「组合中 + 上屏后 + emoji」三张证据，并写明纯 ASCII/粘贴是假阳性；§6.2 补五条失败路径与对应现象。未改代码、未发送输入。
- 2026-11-27（回填验收结论）：按开阳复核把 P4 更新为合成样例 100%/50%/20% 通过、P5/P6/P8/P9/P10 记为通过并注范围；P7 写清释放点纠正（`(420,11)` 非释放点，真实释放全局 `(500,140)`），只确认画布内与工具栏释放；P10 不延伸为启动默认焦点通过；P2/P3/P7/P11 保持部分通过，P3 真实 IME 与 P11 面板像素仍缺。新增 §9.5 采证结论表与补测交接。只改文档。
- 2026-11-27（回填补测）：P3 微信输入法记为通过（真实组合/候选/上屏）；新增 P3b Apple 简体拼音条目（GPUI 裸 `pojun`、helper 内 AppKit 对照显示 marked）；P7 补窗外释放并记为通过（注边界）；P11 补原生面板裁剪像素并记为通过（完整面板仅内存）。新增 §9.6：补测数值 + 输入框 marked 状态与接收路径核对。未改代码、未发送输入。
- 2026-11-27（状态汇总收口）：文件开头、§3.1 进度、§7 出口对应同步为「通过 P1/P3/P4–P11、部分 P2、P3b 单列」。
- 2026-11-27（P3b 降级 + 源码依据重核，只改文档）：P3b 由「未通过/兼容问题」改为**切源测试条件待确认**——`actual_source` 与 AppKit 对照都在 helper 进程内，不能证明原型自身上下文已切换，也没有原型侧回调跟踪，故撤回上一轮的「失败点在 Ely 之前」判定；同时按实际构建副本重核 §9.6 全部行号：构建实际用的是 `.cargo-cache/git/checkouts/ely-gpui-components-4ffb27a9f1019825/927fe68/vendor/gpui-pre-macos/src/window.rs`（4353 行，来源由 `target/release/deps/gpui_macos-c1a36817e5660774.d` 确认），此前引用的 `b3e25d5`（3995 行，非构建输入）依据作废，行号整体更正为 `213-250`/`3670`/`3677`/`3693`/`3737`/`3759`/`3781`/`3785`/`3817`/`2879`/`2975`/`2996`/`3041`/`3155`/`3019-3024`；Ely 侧 `ime.rs:54/57/65/86`、`element.rs:126-128` 复核一致。未改代码、未发送输入。`git status --short` 不变。
- 2026-11-27（P3b 回填为通过）：按 `k_7cf344` 前台切源复验，P3b 由「测试条件待确认」改为**通过（注边界）**——组合态 `po jun` 带下划线、AX value `po jun`/6 字符/含中文否，空格提交「破军」/2 字符/含中文是；输入源经前台系统菜单切到 Apple 简体拼音（可见 `✓`）并已恢复微信输入法。文件开头、§3.1 操作项与进度、§3 表 P3b 行、§7 出口对应同步；新增 §9.7 记录判据、无效样本与边界；§9.6 的 Apple 条目加指向，保留旧测试条件不足的说明。我自己 `sips` 裁剪输入框/状态栏放大复核，未发送输入、未切输入源、未改代码。
