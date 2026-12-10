# 阶段3 B1a-II：原生成器入口、单prompt×1–4与逐行提交

> **2026-12-04 续作**：§14 的 root 重入已在独立 smoke 中修复；真实生产 frame/adapter 的 2,065 项布局和状态检查通过后接入应用，同 Entity 的草稿、合成 preedit、选区、焦点与关闭只读往返已测。原 r1 产物未改。完整范围和仍缺 GUI/业务证明见 [当前主版本对齐](main-parity.md)；§14 的“只交私有编译”是历史执行范围，不能覆盖本轮完成事实。II 整体和阶段3仍未通过。

2026-11-30，开阳冻结。前置：[B1a-I卡§7](<app-generation-b1-contract.md>)按真实worker/原40/两版44与统一质量门接收；core目录准确全局只读字段已接。本卡**只放app生成入口接线**，不是阶段3通过，不放B2节点取消/repair、B3关闭预取消或B1b完整多prompt/compositor/50图。最终七页/十二节点/五适配器和原视觉/输入硬门不缩。

## 1. 技术方案、备选和数据流

推荐：复用既有单CoreApp worker、B1a-I两命令、A的SubmitImageTask/RefreshTasks/Advance与权威投影。在app增加有界的**生成意图编排状态**，不是第二任务表：原Generator节点入口→组合/草稿确认→新鲜文档/任务和已确认配置→冻结1–4行→一次CreateGenerationBatch→采用实际部分文档→仅ready行逐个U9→沿A合并U11/U3→原ReadImage显示媒体。

备选：把“建图＋全部U9”打包进一个新的worker复合命令。内部也可实现，但会让已接I建图与U9 Unknown耦合，扩大本批命令/部分结果面；暂不采用。禁止core新批量事务API、第二执行线程、UI直接core/文件/网络、第二任务表/自制TaskSnapshot。

原始依据：
- [React生成入口与结果节点](<../../src/renderer/features/canvas/InfiniteCanvas.tsx#L1217-L1338>)；原来的UI先写queued不照搬，任务事实由U9决定。
- [原节点参数和按钮位置](<../../src/renderer/features/canvas/InfiniteCanvas.tsx#L3134-L3210>)；沿现有Generator节点body还原模型/尺寸/数量/参考条和生成入口，不加顶栏演示控件、不重设计布局/产品文案。
- [prompt来源](<../../src/renderer/features/canvas/InfiniteCanvas.tsx#L3878-L3904>)、[参考图顺序](<../../src/renderer/features/canvas/InfiniteCanvas.tsx#L3986-L4019>)；[现有app入口](<../../crates/drawcanvas-app/src/editor/view.rs#L6378-L6435>)当前仍禁用，本批替换这里而非另起入口。

数据存在既有文档字段/任务表/受管媒体；app只保有界意图、请求映射和已确认投影。文件/模型/媒体校验仍在core，IO错误不由UI猜成功。

## 2. 本批输入范围与契约

1. 只从当前文档的Generator节点生成；单个有效prompt×数量1–4。解析沿原规则的文档顺序：连接prompt优先；没有连接有效prompt时才取文档第一个prompt。若连接chat/storyboard/shot-list、多于一个有效prompt或reference-folder等尚未接入来源，**在任何建图前明确拒绝/说明未接范围，不能悄悄选第一项、合并或丢掉来源**。这些是后续B1b未完成项，不对外声称原版生成全对齐。compositor等其它类型本批不启用。
2. 源prompt按原React一次trim确定业务prompt，之后完整冻结；不按80字符展示subtitle截断，不再排序/归一化。空prompt拒绝；有界规则沿I。草稿/组合按§3确认后才解析，不能读旧Scene文本来生成。
3. 参数修改调用已接`UpdateGenerationSettings`：显式模型的“不改/清除/设置”仍区分；只采用匹配GraphApplied后的确认值，不先改本地持久事实。模型选项来自**已确认U13配置**，不是未保存ModelPanel草稿；显式不可用值保留且拒绝，绝不换成默认。跟随默认保`None`交core路由；不把实际provider/model/routeCandidateIndex自行写入计划或任务。
4. 尺寸值不静默改。模型模板的options/default仅作已有目录建议，supported_sizes是该模板支持证明，全局image_generation_sizes只证明文档合法；三者不混用。已有合法尺寸原样保留。若缺尺寸且没有可消费的明确目录默认事实，先要求显式选择，不硬编码/取列表第一项。必要可把已接全局字段加到app私有CatalogSnapshotView，仍从core投影，不在UI解析JSON。U9对当前实际模型的资格判断不可跳过。
5. 参考图只接从image→Generator的有效单张受管图片，按原文档节点顺序取名字；本批不接文件夹参考来源。空/无媒体image不假造参考。UI可用既有ReadImage显示缩略图，不读取本地路径。请求的有序名字交core唯一准备工厂稳定去重/模型上限/媒体校验，app不重编码、不排序、不静默take/truncate；越界显式拒绝，不用普通缩略图展示顺序改实际请求。
6. 复用候选按原文档节点顺序选从source已连接的空image；只有本次成功的U11能判无活动/repair_required/warning。读取失败不当空表。I仍做第二次权威防御核验；未满足条件就不复用，不能把终态Cancelled误当同键重试槽。每图一个真实image节点，该节点`batch_index=0`；终态原键的新taskId/attempt由core分配。
7. UI可用已确认配置判未配置/MockReady，但不能宣称RealReady或seed配置；Real不得回退Mock。本批组合根仍沿A的Mock success_after(500ms)，无产品环境故障场景开关、固定成功按钮或真实provider/Keychain调用。

## 3. 生成意图、草稿与防重复

只增加app私有有界状态，例如Idle→WaitingText→Refreshing→Creating→Submitting(row)→Finished/Paused；具体Rust名字可调整，语义必须保持：

- 第一次用户动作受理时立即占用意图门，覆盖等待草稿、刷新、建图、逐行提交全过程；不等150ms动画或首条响应才防重。本批采用**至多一个生成编排意图**（1–4行、不是running任务上限）；已完成编排但core任务仍运行时，可再按原入口发起独立新意图，不把运行中任务当编排门。
- 意图绑定唯一intent_id、原document_id、**flow的会话epoch**、source id；不要把只用于对话框的document_epoch和worker session_epoch混用。每个已受理请求记录其phase/row_index/真实node id；只有backend.submit成功才登记请求/flow计数。投递拒绝不造id、不写queued、不提前宣称已创建异步任务。
- 有IME组合时直接拒绝本次生成，保preedit/实体，不提交、不建图；不得先生成再尝试补提交。普通脏prompt调用现有文本提交并等匹配成功；文本提交失败、等待中新编辑或开始新组合时停止该未建图意图，草稿保留，旧确认不能复活它。配置输入/未应用表单沿既有保护门，不偷偷保存或使用未确认草稿。
- 文本/已提交图操作未确认时不冻结旧文档计划；通过既有RefreshTasks取新鲜U11/U3，匹配结果成功后再核source/prompt/边/参数并冻结行计划。需要U13/目录时复用ConfigScope/现有ModelPanel确认快照，不另造app配置写者；失败保旧投影并暂停，不自动查询洪水。
- 从冻结起，每行用同一完整业务prompt、显式model选项、exact size、有序references；后续UI编辑不能原地改已冻结行。若刷新期间输入/配置修订变化，取消本次准备或重新经明确校验，不混用旧文本与新参数。已受理任务保原输入不回滚。
- 至多一条U9处于本编排的排队/等待回复；消费匹配结果后才投下一行，A的Advance仍保持原250ms单在途门。禁止on_tick无界补投U9/重建同批。Unknown/失败不自动把旧行归回Ready重放。

## 4. 部分结果、U9和投影采用

1. `GenerationBatchCreated`在既有flow.route_event通过身份/请求匹配后才进入新采用分支；替换I的空臂。先合并Some(document)的实际节点/边/revision/dirty/warning，保持本地新视口/文本实体/草稿/选择规则，不重建整个Editor、不清保存problem。实际图变更沿既有scheduler记账，不能建了节点却仍显示clean/不触发保存。
2. created_node_ids只是实际创建事实；**只允许ready_rows的真实node_id进入U9**，核row_index属于冻结计划、无重复。Add成功Connect失败的孤立节点保留但永不提交；有失败时保failed_row及operation_error/document_error，不能称整批成功/原子回滚。已完成ready行可按冻结顺序继续，未完成行不补建/重放；若document读失败则先暂停所有新U9，不以旧图继续。
3. 每ready行提交已接`SubmitImageTask { node, batch_index:0, prompt, model_key, size, reference_image_file_names }`，不直接写generation_status/batch字段。U9结果仍是A的TasksUpdated，操作成败后U11/U3都采用权威刷新；U9成功只是受理，不是生成成功。
4. 一旦operation_error、tasks_error或document_error出现，停止投递本意图剩余U9并保已受理/未投/未知行事实。**IO_ERROR可能已存在Queued+repair_required**，不能把节点画成Failed、当作未登记或自动重试。恢复需用户明确动作与新鲜权威查询，B2 repair尚未接入就如实保持未解决，不暗自repair/换batch/重提。
5. A的TaskView、错误code/detail/warning和Some([])/None-stale规则不变；只有真实终态快照决定成功/失败/取消。Succeeded后沿既有U3的文件名和ReadImage显示真实受管图片，不显示fixture占位图冒充媒体。任务表读取失败保旧表并显示原错误。
6. 老请求/老意图/旧会话回复只回收自己的已登记在途记录，不能覆盖新文档/清新意图门/驱动下一U9。当前会话中已停止意图的建图回复仍合并真实部分事实，但**不继续提交**；新会话不采用旧图。不能因响应过期删除已建用户节点。
7. 原生成后选择结果节点的行为可沿既有选择门实现；若期间用户已改变选择，旧批次回复不抢走新选择。不得以清文本/选择/模型草稿来解决状态合并。

## 5. 导航边界：只停新提交，不偷做B3

- New/Open/导入替换/OS close等破坏性导航意图一经受理，就停止本意图**尚未投递**的建图/U9；重复生成也被挡。已受理命令不假撤销，其flow在途仍等匹配结果并保真实部分事实，不能抢先清计数让close越过它。
- 导航取消后不自动复活旧冻结计划或重放Unknown；需重新核验并由用户明确发起。当前Finalizing继续拒绝任何新可变命令，不清已受理NavIntent。
- **Home是非破坏换页**：保同Core/Editor/session/任务和生成意图，已受理编排可按原身份继续；不取消任务、不close、不清模型配置scope/草稿。普通模型切页沿既有组合保护，不当破坏导航重置意图。
- 本批不加取消/repair按钮、不改B3的文本视口→U10确认→U11/U3→保存→精确close顺序。尚未有B3时，如close遇活动任务，保现有core BUSY/错误和窗口，不强关/自动discard、不把本卡“停新提交”等同“已取消所有任务”。B2/B3另卡实施，产品完整闭环仍未验。

## 6. 验收、文件归属与实施顺序

摇光可改app view/flow/commands/model/scene/generation及必要私有generation_driver、mod.rs仅声明该私有模块、现有ModelPanel只读消费/私有投影；维持UI→app命令→单worker/core边界。不得改core公共方法/根依赖/锁/vendor，不新增配置/任务落盘格式，不做其它页重设计。若既有消费面确实不足，先给精确阻塞，不绕层。

顺序：先写纯编排/解析正确期望和冻结request映射→接原body参数持久化与真实按钮共同回调→替换批次空臂/沿A提交投影→编译隐藏/可见工装交开阳。成员可私有rustc/不启GUI或网络的测试；GPUI隐藏runner只编译不运行，统一Cargo、任何窗口/AX/系统输入均由开阳执行。

至少交以下实证，不以静态check位置数冒充运行数：

1. **实际Mock CoreApp/worker**：配置真实合成Mock模型→一个已确认prompt/Generator→1行和4行真实建图与U9→Queued/Running/Succeeded及真实媒体，U11/U3一致；每节点batch0，原40/L1–L4、U9身份与部分事实保持。私有seed只布置测试，不进生产初始化。
2. **实际Editor共同回调**：原Generator按钮及键盘入口调用同一路径；有草稿先提交确认，有preedit零建图/零U9，失败保草稿；重复点击/Enter/Space只一个意图，未受理请求零假在途。GPUI可用既有show=false私有runner编译，运行由开阳完成。
3. **请求身份/暂停链**：旧epoch/旧意图/重复终态不投新U9；拒绝提交/部分建图/孤立结果不假成功；U9 Unknown＋U11已Queued/repairRequired不自动重放，U11/U3失败保旧投影和未投行。受控回调须单请求单终态、合法初始Opened刷新/epoch/250ms门前置。
4. **参数/来源**：实际已配置模型与默认None/清显式模型、数量1–4、exact size、两个参考顺序/字节经core准备；无配置/显式不可用/空prompt/多prompt或未接来源在建图前诚实拒绝，不偷偷缩水。原参数确认落盘可在真实worker保存重开验证；这不冒称完整OS关闭闭环。
5. **导航/保留**：Home保同session与任务/输入/意图；破坏导航停未投行，当前部分图事实仍保留，取消导航不自动重放；现有关闭未知/保存失败/Finalizing/候选清理/ConfigScope正向不退。任务快照保文本实体/新视口/选择/原problem。
6. **视觉与实际输入由开阳另验**：原节点内位置/模型尺寸数量/参考条/按钮、三档视口、颜色/小地图不遮挡，真实鼠标/Tab/Enter/Space/AX、OS IME提交保存重开。隐藏/CLI/编译通过不等于可见UI或原生IME通过；不能用旧A76/旧窗口倒填。

## 7. 风险、回退与估算

- 主要风险：草稿晚确认导致旧prompt；重复创建/跨epoch续投；U9 Unknown被当失败重试；配置未确认/默认路由变化；partial ready与created混用；导航先close丢待确认事实。应对分别是前置确认/冻结身份、有界单意图、只用U11/U3、只消费确认配置、区分ready、导航停新且保在途。
- 回退：只禁用本批原入口接线/撤私有编排，退回已接I/A；不删除已建节点/边/任务/媒体，不改用户磁盘格式，不自动取消或重提已受理任务。部分结果按真实事实保留。
- 沿既有B1a总估1.5–2人日，II包含异步接线和验证，遇输入/AX平台阻塞单独记账；不是交付日期承诺。B2/B3/B1b与完整七页后续范围不缩。

**本卡放行仅代表可开始II实现；不代表II已接收或阶段3通过。无提交/推送/正式Release、真实旧根/Keychain或付费调用授权。**

## 8. II首次实际复验：保46/合法9，按五组定点返修（2026-11-30）

主会话固定view b12bfc9b/worker d54bf6e6/flow64cf08fb/generation2aeb83e6/model f06b4593/model_panel3827a65a；169保护输入稳、fmt/严格Clippy/core259＋app158＝417/release及原18/另2/公平1/T1四＋十/M1 29/M3-P21/C1C2全过。真实Mock CoreApp/worker46/46过；I/A已接范围保持，不回退core。[完整独立报告](<../../.local-data/stage3-b1a-ii-lead-r1/report.md>)。

作者原隐藏工装没登记Opened请求，实际仅前两项0真2假后panic/native-6；这是工装前置错误，不返产品。主会话只补合法Opened登记/epoch与初始Refresh回包，原9正确期望不变，新隐藏实际9/9过。注意这组仍按作者意图seed配置，**不能据此称生产配置读取已跑通**。以后从[合法前置补丁](<../../.local-data/stage3-b1a-ii-lead-r1/ui-valid-prerequisites.patch>)继续，不重演假失败，也不扩大show=false合成preedit为OS IME。

[补充正确期望](<../../.local-data/stage3-b1a-ii-lead-r1/lead_extra.rs>)在原9后实际17项10真7假，native0/wrapper101，只按以下五组收口；保所有正向/原叶，不松正确期望：

1. **配置读必须进入自己的app owner路径，pending/failed旧Some不能授权。** R1/R1b：生产request_generation_config真实投递的匹配Loaded被错误导入文档flow而Unknown，无法采用，WaitingConfig永久等。request_generation_config不进文档flow是正确边界，不能为过测伪造文档在途；应复用既有ConfigScope/明确根owner和匹配请求登记，配置事件不走document flow，仍保非自有/旧owner拒绝，不全局跳过身份校验。成功/失败只消费自己的槽一次；字段来源仍确认U13/目录，不用seed或未保存ModelPanel草稿替代。R2另测生产note_failed helper留下旧Some/失败flag后仍可建批：这是**防御状态测试，不是物理U13故障已诱导**。ready必须同时核无pending、无failed、本次成功读资格；保旧投影供展示，不以Some当成功。补不seed的自有两Loaded→新鲜U11/U3→建批正向，以及合法Failed→旧投影保留/零建图→明确重读成功恢复。
2. **匹配终态Failed结束/暂停自己的生成意图，不永久卡门。** R6：已登记CreateGenerationBatch请求收到匹配NOT_FOUND Failed后，flow已消费但intent.batch_request仍Some，Creating永等。对匹配phase/request/document/epoch收口并保原code/message与已建事实，清自有等待门；不自动重投，允许后续用户明确新意图。不能只靠label清当前/其他请求，也不能在旧/重复终态中清新门。补实际worker可产生的参数/节点上限/source消失等Failed，至少合法受控单终态→意图结束/未投行不提交/显式恢复链，不称物理磁盘故障。
3. **已准入破坏导航未Finalizing时，也拒绝任何新生成。** R3：begin_nav(New)成功的Preparing状态仍可begin_generation→Refresh，违背停新提交。入口和tick/回调续投共同遵守准入后的破坏导航门，保NavIntent/已登记请求与部分事实；取消导航不自动重放。Home仍非破坏，原9中的Home保意图必须继续过。关闭准入失败/首次discard arm就提前停编排是只读静态提醒，未计新动态失败；处理时不扩B3预取消、不以强关/清在途修复。
4. **fallback按首document prompt，不是首非空。** R4直接执行生产helper：首prompt空、无连接有效prompt、后来未连接prompt非空，应沿原React拒绝，不能find_map跳过首项生成别的内容。保有连接有效prompt优先、多prompt/未接来源拒绝、有界完整业务文本。
5. **停止意图后的迟到部分错误仍须可见。** R5a已过：同会话匹配部分回复合并孤立节点且零U9。R5b失败：owner已停时operation_error被通用“已合并”状态吞掉。保created/ready/failed_row、operation_error/document_error原code/detail/message与新revision，不撤图、不续投，不称整批成功。旧保存problem继续优先保留，新错误在既有状态/提示诚实可见，不能清旧problem来过测。

补充说明：生产I首错即停，ready为连续前缀；本轮未做稀疏ready封套注入，不把该纯文字建议当真实worker失败。建图遇error后停止全部未投ready是允许的保守取舍，只要不伪造其已受理/失败、不丢部分事实。

两参考图经**app命令→core准备**的顺序/字节实证仍缺，按原§6补；若只有摘要/间接证明须标级别，不用纯helper＋旧H2替代。确无既有观测面先交精确阻塞，不擅改core。配置失败至少跑合法错误回调与恢复，不以“仅防御代码”代替本次要求。

只修现有II app/必要私有helper和工装，原节点布局与I/A/46/合法9保持；不改core/根依赖/锁/vendor、不自行Cargo/socket/窗口，GPUI runner仅编译交开阳运行。天玑只读审查不计执行；主会话补充隐藏已结束。**本节为§9.54历史返修状态，当前以§9–10为准。**

## 9. 五组业务收口与参考分层证据（§9.55，2026-11-30）

主会话固定view a489159f/generation8d7f5361，仅这两个生产文件相对§9.54变化，worker d54bf6e6/flow/core/原React/根锁不动。169稳，fmt/严格Clippy/core259＋app161＝420/release及原回归全过，真实worker46/46。原正确期望17/17；独立不seed配置成功→旧Some pending/Failed保留但零建图→明确重读恢复、重复/错document Failed保新门、导航停止/取消不复活，共原17＋C1–C15实际32/32。作者22中两处文案/累计计数假失败已隔离，纠正后主会话独立新编译执行22/22。[完整报告](<../../.local-data/stage3-b1a-ii-fix-lead-r1/report.md>)。

两参考按级别接收：L1实际Editor共同回调→SubmitImageTask载荷名称/数量/文档顺序（边数组反序）通过；L2命令→生产同一execute→真实core准备层，公开input_revision差分AB/BA/AAB/empty实际10/10；L3本轮core源测既有字节/read-once/同Arc/顺序原叶通过。**这是载荷＋摘要＋core字节组合证据，不是单条端到端原始字节断言。** app既有公共面只有摘要、Mock无记录钩子，单条字节端到端仍未测/现有接缝阻塞；不扩core API、不用旧H2代替。配置错误为合法受控回包，不称物理I/O；R2原分类保持。

新release b1cb25c5已由开阳实际可见启动：PID3128/CG5727，68命令/16PNG；原节点真实鼠标/ASCII按键gui/CmdEnter落盘、连线、点击和Space各一mock任务Succeeded/真实媒体；AX按钮/文本框、ShiftTab/Enter数量picker及count2确认、Home继续编辑、三档内容1440×920/1200×820/1080×720有证。未切输入源，无OS IME/关闭重开证明；媒体是合法1×1 mock，不当可辨媒体视觉验收。已SIGTERM/-15收尾，不能称OS关闭。[GUI报告](<../../.local-data/stage3-b1a-ii-gui-lead-r1/report.md>)。

**五组业务返修按已测范围收口，I/A/HTTP保持；II整体UI尚未接收、阶段3未通过。** B2/B3/B1b仍未放行。下一步只按§10修原节点缩放与确认投影，不退回已过业务门。

## 10. 新GUI定点UI修复卡：同坐标缩放与确认模型展示

依据新GUI13/16：zoom约0.623时node rect缩小，body固定字号/间距/控件尺寸导致subtitle裁切与exact size折行；已确认模型可用并成功生成，旧subtitle仍写“模型未配置”。不是新需求/新视觉设计，按原React还原。

1. **统一world→screen缩放。** [原worldStyle](<../../src/renderer/features/canvas/InfiniteCanvas.tsx#L536-L540>)和[整棵节点树](<../../src/renderer/features/canvas/InfiniteCanvas.tsx#L2369-L2429>)同一scale；[原CSS](<../../src/renderer/styles.css#L344-L395>)与threshold0.75为准。推荐沿现有overlay架构集中一份缩放度量，把节点header/body字体、行高、padding/gap、图标/按钮/字段/输入框布局同z缩放；不可只缩外rect。低于0.75按原语义隐藏规则处理，不自行隐藏生成参数/改字段。实体/草稿/preedit不得因zoom重建或提交，端口/连线/resize命中与AX框须和实际画面同坐标。浮动工具栏、模型picker等screen overlay保持原有屏幕坐标策略，不跟node二次缩放。
2. 备选是整棵节点子树一个可验证的统一变换，可减少遗漏，但固定GPUI版本的布局/输入/AX与IME定位一致性需先给实际已有API依据与私有验证；不能假定CSS式transform存在或改vendor/依赖。当前先采用推荐显式缩放，小规模私有metrics/helper即可，不新画布框架。
3. **已确认模型展示不误导。** Generator当前模型信息消费确认U13/默认路由/显式模型状态，不能把旧磁盘subtitle的初始化占位当当前资格；保用户文本/原标题和原React措辞，不写回配置/改路由、不从未保存草稿取值，不造RealReady。旧无配置/pending/failed快照也诚实显示，仍不得授权建批。
4. 验收：私有纯度量/合成布局至少zoom1、0.75、0.623、0.5及原三档；真实TextInput实体/草稿/preedit跨zoom保持、已有边/viewport及AX实际框无错位；匹配确认配置/默认None/显式不可用/失败旧投影分别正确展示；保420、worker46、原17/32/纠正22/L2原10与原回归。GPUI私有runner只编译，实际窗口仍归开阳，不把计算断言当视觉。
5. 只动app view/必要私有渲染度量/既有输入样式/scene投影与工装，不动业务编排/命令/core/根锁/vendor/磁盘形状。若框架现有面不足，给精确阻塞，不清实体/输入绕过。回退只撤渲染度量/确认展示改动，保已建图/任务/媒体，不退已接五组修复。估0.5–1人日为技术估算，不是日期承诺；真实IME/关闭重开、非空参考条/删除、B2/B3/B1b和最终范围不撤。

## 11. §10候选独立复验后的四组定点修复（§9.56）

固定view e33a8ccb，169稳、422/四质量/全部原回归/worker46/隐藏32与22/参考摘要10全部通过；既有五组业务、I/A/core/H1H2不返。新纯度量实际0/3（三项属两个根因）；新路由差分7项5真2假；新可见PID6521/CG5825实际60命令11图，单候选默认展示与Generator低倍参数改善，但Input字号/外框不连续缩放且底部裁切。只按以下范围修，不重开其它已接分支。[完整报告](<../../.local-data/stage3-b1a-ii-ui-fix-lead-r1/report.md>)、[新GUI](<../../.local-data/stage3-b1a-ii-ui-gui-lead-r1/report.md>)。

1. **signed度量与合法文档zoom**：px(-6)不许夹成+0.01；偏移/坐标保符号，零保持零，正尺寸如需下限在正尺寸消费点单列，不能通用max污染left/right。NodeMetrics使用同一已验证viewport.zoom，保文档合法0.05–10.0（UI操作0.2–2.5不等文档范围）；不私改为0.1–4.0、不写回归一化。保本轮三个正确期望（负偏移/端口公式/合法极值）并增加完整循环覆盖；真实端口布局、边框、绘线与hit位置再由开阳新窗口核，不把公式测试当AX像素证明。
2. **原TextInput连续frame**：固定Ely Input确实重设三级字号，但TextInput实体公开Render继承window.text_style/line_height，不是框架无解。推荐app私有frame绕过Input的离散外框，复用同一TextInput entity，以GPUI现有text_size/line_height、padding/可用高度按同z布置；保role/label/track_focus/键鼠/EntityInputHandler/preedit/selection/caret与原focus行为，不能复制输入引擎/清实体/全局改Theme字体。仅换Sm不接收；修后至少真实布局不出现AX field114px高却被低倍node裁切。备选保Input仅适用于屏幕固定表单，不适用于本world节点；不改vendor/根依赖。先私有编译/隐藏输入实体与合成preedit跨zoom身份测试，真实caret/选择/AX/系统IME仍开阳另验。
3. **默认模型None与尺寸资格**：真实合法默认顺序gpt-image-1.5→doubao、exact2048x2048，core正确取候选1/原尺寸，而app只看首模板误拒。app不得把默认候选第一项当所有默认请求的资格上限或宣称实际winner；冻结request仍model_key=None，最终provider/model/route_candidate_index只由core决定。默认预检按已确认路由有序候选与DTO资格/当前exact size判可行性（至少有一个满足者即可），不执行网络、不复制core任务/收费回退策略。参数options/default建议、全局合法值、模板supported资格继续分开；保当前exact值，不静默换尺寸，不把模板并集当全局表。若缺尺寸且没有明确可消费默认事实，沿原卡要求显式选择，不自动取第一列表项。默认展示可沿原“跟随默认”而不预报某一候选是已选模型；U11实际结果才是任务事实。
4. **显式provider/model资格与展示**：显式key必须保留，不换默认。确认U13中model enabled/image/available以及所属provider存在/enabled都要核；任一不满足，在建图前明确拒绝、零新batch/U9，label/picker不误报可用。Mock不要求hasApiKey=true，不用真实密钥判断替代run mode。空默认路由/未读取/失败旧投影保持诚实展示与原pending/failed授权门。

原路由工装L3.3必须转真（默认2048成功资格、request仍None、实际core候选1），L4.1必须转真（provider禁用显式预检拒绝），保其core正确Queued/拒绝正向与exact尺寸；本报告中的L3路由编号不等参考证据L3字节层。补显式模型disabled、provider缺失、默认换序/无候选支持尺寸、空路由、合法第一候选正常等正确期望；至少一个真实Editor共同回调按确认配置走到新鲜U11/U3/建批，并确认显式禁用在建图前拒绝。不可将helper Ok称任务受理，不把受控Editor链称可见GUI全测。

只批准app view/私有度量和输入frame/必要generation解析资格helper、对应私有工装改动；相对§10仅为上述默认/显式资格收口允许定点修改generation，不改变intent/flow/worker命令/任务算法/公共core API/磁盘形状。保422/原回归/46/32/22/参考10与原正确期望，不启B2/B3/B1b。十jobs/两隐藏/GUI已收，GUI-15不是OS关闭；II整体与阶段3未通过。原估0.5–1人日的UI修复外，资格负测收口约0.25–0.5人日为风险估算，不是排期承诺。本节为§9.56历史返修状态，最新以§12为准。

## 12. §11独立复验：保度量/资格，定点收多行bounds、端口裁剪和picker诚实（§9.57）

新固定view0aea5750/generation9896864c，仅这两生产文件变；169保护项稳定，fmt/严格Clippy/core259＋app166＝425/release/原回归全过。主会话新编译执行worker46、原独立隐藏32、纠正作者22、扩展隐藏46（原32＋Q1–Q12/I1–I2）、参考摘要10均过；原三纯度量3/3完整循环过、原七路由7/7＋2观察过，真实默认None/exact2048/core候选1与显式provider禁用拒绝保持。扩展实际Editor自有配置回调→新鲜U11/U3/唯一batch及负向零batch/U9通过，同Entity/draft/selection/cursor/合成preedit创建frame保持；未实际布局的身份测试不当caret几何证明。[独立报告](<../../.local-data/stage3-b1a-ii-11-lead-r1/report.md>)。

新release7daafe28、PID10738/CG5971，实际151工具命令/24成功原PNG；短输入100→83.5→61.88→100，AX238×102→198×84→145.5×66→238×102、焦点/内容保持，上一轮短输入114高不再复现。三档内容1440×920/1200×820/1080×720有证。只读当前微信输入法pinyin身份，真实ni'hao预编辑→空格上屏“你好”→CmdEnter落盘，gui预编辑跨缩放保持；未切输入源，候选窗定位/精确原生选区/其它输入法/关闭重开仍未验。62%真实连线＋原生成按钮一次Mock Succeeded/媒体落盘。GUI已SIGTERM/-15监督收尾，非OS关闭；扩展零文本计数标签另经主会话改为直接匹配命令枚举并新编新跑R2 46/46，原计数不作证；12jobs/四个隐藏全收。[新GUI报告](<../../.local-data/stage3-b1a-ii-11-gui-lead-r1/report.md>)。

**signed/文档zoom与默认/显式资格修复按已证范围收口，不返core/I/A/H1H2/原五组；II整体和阶段3仍不通过。只返以下三组：**

1. **多行输入真实bounds与末行caret，禁止仅父框裁剪。** 新窗口原生逐键实际8行/16字符（七行1＋末行12）准确落盘；100% AX field[637,565,238,136]、61.88%[650.5,575.5,145.5,88]，focused=true但只见前约五行，末行12/caret被父frame剪掉。连续font/line-height本身正确，保同一TextInput entity；要让输入布局/内部scroll/caret使用受可用高度约束的真实bounds，不只min_h(0)+overflow_hidden，不以缩小可编辑文本/清实体/离散Input/重写输入引擎绕过。使用固定GPUI/Ely公开接缝；若缺API先交精确源码阻塞和最小私有验证，不改vendor/全局Theme/锁。至少短/6/8/>12行、prompt/note与缩小节点，zoom1/0.75/0.623/0.5，末行caret/选区/AX不能在父mask外，旧草稿/合成和OS预编辑保持。真实布局/OS新窗口仍由开阳运行。
2. **端口保完整外伸圆形，内body可裁而外端口不能被card mask剪半。** 纯signed/中心公式3/3保留；可见100/62%端口仍只见内半圆，与card overflow_hidden和负inset一致，原React外伸不被该mask裁。保持本轮真实中心拖动能连线的正向，不虚构“无法连线”。只在app局部渲染层分离必要body clip与外端口，保边框/绘线/resize/hit同一world→screen；不改scene/core几何或磁盘坐标、不随意改端口契约补偿。
3. **已配置但disabled的当前显式模型picker不得说“未在配置”。** 确定静态分支：model_choices过滤enabled=false，view当前显式fallback只查选项是否存在，便写“未在配置”；按钮label已能正确说“模型已禁用”。保留对确认U13的查找与model_block_reason，区分模型禁用/provider禁用或缺失/真正模型不存在；不改显式key、不换默认、不松建图前拒绝。补当前禁用/缺失/pending旧投影/正常picker正确期望；此发现未做可见禁用配置操作，不能称GUI已复现。

默认多候选size picker只列首合格模板、首模板无default而后模板有default的一致性、低倍header字号/图标/空参考占位为静态还原提醒，不计新动态失败；先核原React/当前契约，不擅自用建议并集替代全局表或另改候选政策。未测精确候选窗/切源、参考条/可辨媒体、保存OS关闭重开/十二类仍保硬门。

只放app输入frame/必要局部公开布局接缝、端口clip渲染及确认picker展示/helper/私有工装，必要输入设置变动先说明原实体状态保持办法；不改intent/flow/worker/命令/core API/任务算法/根依赖锁/vendor/磁盘。保425/原回归/worker46/独立32/纠正22/扩展Q-I/参考10/原三度量/七路由及当前源中文上屏正向，不启B2/B3/B1b。备选/回退仅撤本轮未过渲染小改，保已接资格和既有图/任务/媒体；无安全公开接缝时明确blocked，不清实体或改框架。技术风险估0.25–0.5人日收输入/裁剪与负测，不是排期承诺。本节为§9.57返修记录，最新以§13为准。

## 13. §12候选复验：默认prompt仍裁，先私有验证运行期真实bounds接缝（§9.58）

主会话固定view87de14d6/generation9896864c，仅view变；169稳、425/四质量/全部原回归/worker46/原32＋Q-I扩展46/原三度量3/路由7/参考10全部新编新跑过，纠正作者22本轮未单跑，不倒填。新releasebdd8d593、PID16144/CG6189，111命令10成功原图；原生prompt八行/16字符/末行12准确输入并保存，100% AX238×112与footer按钮区域重叠、末行caret被裁，62% footer隐藏后末行可见。真正note默认5行/AX238×80内部滚动到八行末行23/caret可见，100/62%外端口完整圆可见；picker禁用/缺失fallback源码与源测分支按有限范围收口，不称可见配置全测。GUI的resize尝试未建立节点宽高改变，不把文件名当成功或虚构鼠标resize产品失败。十jobs/一隐藏全收、GUI SIGTERM/-15非OS关闭。[独立报告](<../../.local-data/stage3-b1a-ii-12-lead-r1/report.md>)、[新GUI](<../../.local-data/stage3-b1a-ii-12-gui-lead-r1/report.md>)。

根因：创建式只扣45+2+16+14，默认prompt199得7×16=112，漏zoom≥0.75的footer22+gap4和face/frame固定px边框；选中默认prompt实际内容区约92px。相同节点已绑定直接return，高度改变不重算是静态确定事实，本窗口没有动态resize成功证据。**创建期少给几行和只固定cached外View盒都不能收口运行期输入bounds；输入整体/II/阶段3仍未通过。**

**当前只放摇光私有原型与编译工装，不再直接改生产输入：**

1. 推荐公开路线见[源码接缝说明](<../../.local-data/stage3-b1a-ii-12-lead-r1/input-layout-seam.md>)：app私有View adapter持原TextInput entity并返回原Entity ID；调用原Render::render保原角色/label/focus/全部键鼠actions/TextElement/EntityInputHandler，再用公开AnyElement::downcast_mut取得固定根**Stateful<Div>**，给原根当前真实可用高度与单行单列minmax(0,1fr) grid/stretch，把known height传给唯一原TextElement。不是把AnyView假定成Styled，不复制输入引擎、不同时渲染第二份同Entity。
2. 此路线只经公开源码核实，尚未编译/布局。它耦合固定Ely根类型，私有探针严格核downcast；失败明确blocked，不静默回退裁剪。不得改vendor/依赖锁/全局Theme，不能改core或另加公共API。cached(style)单独只定外盒，不是已解方案。
3. 先做最小私有真实布局工装，布局帧后用公开TextInput::bounds/caret_bounds/bounds_for_range核**内部输入框、末行caret及选区**在frame实际内容区；不能只测rows/父div/公式。prompt扣footer22+gap4，note不扣；face选中2px/未选中1px与frame1px按screen像素单列，zoom小数/阈值隐藏不可漏。
4. 短/6/8/16行、节点小→大/大→小、选中边框变化、zoom1/0.75/0.623/0.5及往返，至少两次实际布局间改变高度，保持**同一Entity**、草稿/合成preedit、selection/cursor、label/focus；不能销毁重建再假称动态保持。可用区不足一完整行时先交非破坏处理方案，保输入实体/草稿/文档几何，不擅提高文档最小尺寸/归一化或清内容。
5. 私有源从本轮fixed复制，主体前缀、入口/原始断言、依赖/资产SHA和误差边界可追溯；成员只rustc编译、不自行运行任何隐藏/可见窗口或Cargo/socket。开阳统一执行布局后再裁决是否批准最小生产接线，原生AX/键鼠/IME另用新窗口验，不用当前旧窗口倒填。

备选：若公开adapter不能保原输入语义，交精确源码/编译或布局失败与最小上游运行期约束API提案，另评审；本卡**未批准**修改Ely/vendor/锁。回退只撤私有adapter或未过布局，保signed/合法zoom/默认显式资格、端口/picker有限接收和已有图/任务/媒体，不静默退回错误裁剪冒称完成。

保425/原回归/worker46/原三度量/七路由/参考组合与原五组/I/A/core/H1H2；B2/B3/B1b仍未放，原视觉、参考条、候选窗/输入源切换、取消repair/保存OS关闭重开、十二类及跨平台硬门不缩。原型复杂度与实际bounds风险未定，不新增排期承诺。本节为首次私有卡，最新执行与返修以§14为准。

## 14. 首次原样运行被工装重入借用阻塞，修调度并补完整私有门（§9.59）

生产仍view87de14d6/generation9896864c，无新生产候选。作者28个source文件原样冻结，169项live、11公开布局API源、四extern/八资产前后稳定。开阳独立rustc PID28252 exit0/1.773257s（私有入口allow如实保留），新binary005fb8b1；首次hidden PID28267于14:57:12.372229–14:57:13.608214 Asia/Shanghai因根InputProbe重复借用SIGABRT/-6。原probe在handle.update持有根时调用window.draw，draw再渲染同根；stderr确认为cannot update InputProbe while it is already being updated。实际输出检查0、passed0、false0、summary缺失，没有可核bounds/caret/selection/downcast几何。不是七项失败/通过，也不能判adapter无解。两自有PID已wait/reap，无可见GUI、OS输入/AX/socket/Cargo。[独立报告](<../../.local-data/stage3-b1a-ii-input-layout-lead-r1/report.md>)、[静态审查](<../../.local-data/stage3-b1a-ii-input-layout-review-lead-r1/static-review.md>)。

**当前只放摇光新版本私有source与rustc编译；原r1源/日志/产物全部保留，不覆写，不改生产输入。**

1. **先修工装调度，不换adapter路线。** 将设置root props、释放全部Entity借用、真实window.draw/clear、读取已布局结果拆为独立作用域。固定公开AppContext::update_window允许仅借用Window，不必用WindowHandle::update长持root；可在其closure中短暂更新root，结束借用后再draw。不能持root/input的read/update跨draw，也不能递归draw。所有Result明确处理；初始化/调度失败、断言false、缺summary/检查数不足必须可由状态/监督器判失败，不能仅cx.quit自然0算成功。
2. **保原最小序列与正确期望。** 同一TextInput跑92→60→24→92，原七项不靠删测/松期望伪过；追加输入自身TextInput::bounds非None、宽高与实际内容区一致，末行caret和非空selection框在正确非零window坐标内容区。先要求非空selection得到非空boxes，不能依赖空Vec的all真。空selection末行caret与非空选区分两组；caret_bounds是几何，不自动证明caret_on或实际绘制/OS可见光标。每帧记录Entity ID/text/selection/cursor/label/focus及实际bounds/caret/boxes；label需先建立非空前置。
3. **生产接线前仍须完整私有门。** 短/6/8/16行，prompt/note，节点大小往返、宽度/选中边框变化、zoom1/0.75/0.623/0.5及往返，至少两次真实布局间改变高度；引用冻结生产node_card/node_text_body或在私有副本做最小接线并记录差异，核真实frame内容区，而非只有0起点的固定盒。prompt扣footer22+gap4；body8/frame6与header45/strip2按world缩放，face选中2px/未选中1px和frame1px按screen固定边框单列，保生产11/16字号行高缩放。公式只能辅助，须读取实际布局bounds，不以预计高度替代。
4. **同实体草稿/合成状态必须有动态前置。** 通过原EntityInputHandler公开入口建立合成preedit，明确不是系统IME；保committed/display text/marked range/edits composing、selection/cursor/label/focus跨真实帧变化，无销毁重建，无第二份同Entity输入树，不复制引擎/事件代码。系统IME/AX/键鼠仍由后续新可见窗口另验。不足一完整行按实际line-height识别，先交非破坏blocked/受限编辑方案，保Entity/草稿/文档几何，不直接跳过几何并算通过、不提高文档最小尺寸、不清内容。
5. 新版本保原r1完整来源和差异，SHA/入口/资产/依赖可追溯；成员只编译不运行，开阳用新根独立编译并执行，先收完hidden再开可见GUI。可先交仅修调度的最小smoke与完整矩阵两个独立入口/明确范围；smoke过不等完整私有门过，二者都不自动批准生产。

备选仍为实际adapter布局失败或语义受损后，提交精确失败及最小上游运行期约束API提案，另评审；当前工装重入不是改Ely/vendor/锁的理由。回退仅撤私有候选，不撤已接core/I/A/H1H2/默认显式资格/原五组、端口与picker有限接收。§9.58生产425/四质量/原回归等本轮未重跑，只保原身份范围，不新增GUI或完整闭环通过。B2/B3/B1b未放，II/阶段3未通过，不新增排期承诺。
