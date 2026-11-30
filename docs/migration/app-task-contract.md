# 阶段3 app任务接线实施契约

2026-11-30，开阳冻结。依据[任务引擎契约§15](<task-engine-contract.md>)已接T2八方法、现有EditorFlow/WorkerSession与原React界面。**现在只放行A批：后台驱动和权威投影。B批的可见生成/取消/repair入口与关闭预取消另固定，不以A批通过称完整任务UI。** 不加顶栏测试壳，不改core/根清单/锁/vendor，不自行Cargo或启动原生/HTTP进程。

## 1. 推荐与备选

复用现有单CoreApp后台worker与mpsc命令，Editor 50ms tick只请求有限推进；相比在GPUI回调调用core，保证磁盘/任务T锁不阻塞前台；相比新增独立任务线程，避免第二写者/修订缓存分裂。取消与其他业务仍按已受理顺序串行，不引入重排全部编辑命令的优先队列；**至多一个Advance已排队/执行/等回复**即可消除无界tick挡取消的问题。

A批完成时，真实Mock CoreApp＋worker可经私有测试提交/取消/repair并推进和刷新，产品生成按钮仍保持原禁用说明。不能增加用户可见演示按钮、环境故障场景或第二份app任务表。若现有worker不能满足单在途/身份规则，交精确冲突点，不新建执行器绕过。

## 2. 初始化与app私有命令契约

- CoreBackend::initialize的Mock组合根改用已发布CoreApp::new_with_mock_tasks和唯一success_after(Duration::from_millis(500))；Real仍CoreApp::new，不回退、不读真实Keychain。既有模型配置/目录和mockReady资格由core决定，不自动seed配置或改用户路线。
- 仅新增app私有EditorCommand变体，不发布core新API：

```rust
SubmitImageTask {
    node: String,
    batch_index: u32,
    prompt: String,
    model_key: Option<String>,
    size: String,
    reference_image_file_names: Option<Vec<String>>,
},
CancelTask { task_id: String },
RepairTaskRegistration { task_id: String },
RefreshTasks,
AdvanceTasks,
```

- document_id始终取命令受理时WorkerSession的当前id/epoch，并在worker按原门复核。任务task_id还要用get_task核属于该文档；不能凭UI传taskId跨当前文档取消/repair。提交node必须是core已存在image，worker不得顺便造结果节点或提交给generator伪装成功；B批再接原生成工作流。
- model/prompt/size/reference文件名仅为用户用例参数，直接交U9唯一准备工厂；app不生成inputRevision/routeCandidateIndex、参考digest或手造TaskSnapshot。
- AdvanceTasks仍调用全引擎advance，但其**返回投影**只读取命令捕获的当前文档；不把changed列表当完整任务表。命令不能以新的WorkerSession重标旧结果，仍带原request_id/document_id/session_epoch。

## 3. 权威结果与错误处理

在app model中加入私有投影和结果，不把core DTO引入view：

```rust
struct TaskFailureView { code: String, detail: Option<String>, message: String }
struct TaskUpdateView {
    document: Option<DocumentView>,
    tasks: Option<Vec<TaskView>>,
    operation_error: Option<TaskFailureView>,
    document_error: Option<TaskFailureView>,
    tasks_error: Option<TaskFailureView>,
}
// BackendResult::TasksUpdated { update: TaskUpdateView }
```

- TaskView逐字段投影core TaskSnapshot：task/document/node/batch/attempt/input_revision、六状态、实际provider/adapter/model/remote identity、execution_mode/route_candidate_index、execution_started/durability_warning/repair_required、error_code/detail及时间；用app既有Rust枚举/基础类型，不重算事实，不把warning解释为已确认。
- 每次Submit/Cancel/Repair/Advance，**无论操作成功或失败**，后台都分别重取U11(list_document_tasks)与U3(get_document_snapshot)，更新WorkerSession的权威revision/dirty/warning/viewport缓存；操作错误保留为operation_error，刷新错误单独保留，不能被成功读取吞掉。RefreshTasks只做这两次查询。
- Some(tasks=[])才表示已确认空列表；None＋tasks_error代表未取到权威表，保旧任务投影但标stale/不可据此假定无活动任务。document同理；刷新失败不能清dirty/warning或假造Synced，也不能把部分取消失败当全部取消。
- Editor匹配真实已登记的request/document/epoch后才采用TaskUpdate；旧会话结果只能释放自己的in-flight计数，不覆盖新文档/清新Advance门。相同epoch内不让较旧任务快照覆盖较新已受理业务结果（复用串行结果顺序和请求水位）。
- 采用文档快照必须保本地仍未提交的文本实体/草稿/IME组合、选择和更新的视口，沿原GraphApplied/ViewportFlow合并规则；任务结果不能整建Editor或把旧persisted viewport覆盖用户新触摸。节点删除/重建由core R4裁决，app不重建旧节点。

## 4. tick合并、清理与公平

- on_tick每50ms仍先排空事件；任务推进建议最小250ms投递间隔，由可注入单调计时测，不sleep前台。当前文档有活动/待确认任务时请求推进；Home非破坏换页保同会话，因此仍可推进。首次Opened后一次RefreshTasks触发重启恢复读取，不自动重提interrupted。
- Editor持单个TaskDriver在途槽(request_id＋document＋session_epoch)，从成功submit开始保持到匹配回复**被消费**；重复tick不新增命令/请求号/flow计数。CoreBackend也防御同一Advance重复入队，拒绝不能返回假新id。只对真实成功受理的请求note_submitted一次。
- 后台poll事件释放单在途门须匹配原request id，不因其他命令失败/旧epoch事件清掉新槽。worker断开/投递拒绝保可重试的错误，不能留下永远in-flight，也不能变成每50ms无界错误/查询循环。
- 取消/repair由显式命令处理，至多排在一个已受理Advance后；原编辑/保存命令次序不重排。GPUI线程不调用U9–U12/U3、阻塞recv、读任务文件或等待T锁。
- 暂无会话/当前Finalizing时不再新投递Advance；已在途的匹配结果按身份回收。Waiting阶段、Home和普通模型切页不能清后台任务或model配置scope。

## 5. 本批验收与保留边界

1. 实际CoreApp/worker使用合成Mock根：提交真实image目标→Running→Pending→Succeeded，取真实文档/任务/媒体；操作失败仍重取U11/U3且保首错误、刷新失败不变成空表；取消/repair归属拒绝。不得受控BackendResult顶替这些worker/core结果。
2. 连续大量tick至多一个Advance排队/在途；匹配响应后下一次可达；取消不被tick洪水延迟；旧epoch回复只清自有门，不覆盖新会话。以受控队列/时钟证明，不用墙钟sleep刷数量。
3. 真实Editor隐藏私有runner（只编译，由开阳运行）验证TasksUpdated不吃行内草稿/真实TextInput合成preedit、不覆盖新视口/选择，Home保同session与任务；请求拒绝不伪造in-flight。保原七链55检查、C1/C2/W1以及原保存/导航/ConfigScope正向。
4. 同本批顺手纠正已知非阻塞提示问题：request_candidate_release_retry目前不管submit拒绝都写“已提交”。让共用回调区分真实受理与拒绝，保原problem/cleanup；不以清提示假成功。此项为静态提示审查，未计本轮动态产品失败，不重开已接无会话入口实现。

可改app的commands/model/core_backend/flow/view及必要新私有task_driver模块/对应文档；不做UI设计，不启用可见生成/取消/repair按钮，不变根Cargo或core。交固定源码＋八资产/许可证、私有测试入口与命令、正确期望/原前缀/依赖SHA和未验项。成员可用既有rlib私有rustc编译/非GUI测试，不自行Cargo/窗口；统一fmt/严格Clippy/workspace test/release与隐藏/可见GUI由开阳执行。

## 6. B批保留任务（本批不实施）

A通过后再冻结：原React生成入口→prompt/模型/尺寸/参考图→先建真实image结果节点与连线→逐batch提交；既有节点内显示真实task状态/取消/repair，不另做全顶栏测试控件。关闭在原NavIntent中先停新提交、提交文本/视口、逐批确认取消→U11/U3刷新→保存新revision→expectedRevision最终close；等待期间新编辑/组合取消未Finalizing意图，已确认取消不回滚。该流程必须保Home非破坏换页、Unknown不关窗、部分取消失败可重试、Finalizing不重入。未接B前不把A或私有测试当产品完整mock闭环。

## 7. A批主会话复验：保70正向，收错误可见/detail与质量门（2026-11-30）

新固定view5e243fc6/worker0f3c3651/commands010306a2/model61005330，主会话411源测试/release及原T2/T1/M1/M3-P/C1C2全过，但fmt1/严格Clippy101。原私有工装实际52检查47真/5假/6前置错误：新Opened初始RefreshTasks未回导致clean close/save正确等在途；W2对post-open会话继续传epoch0；BUSY后在250ms门内立刻要求再提交。主会话仅修私有前置/逻辑时间与真实epoch，保生产前缀/正确期望，新的[UI V2](<../../.local-data/stage3-h1-app-a-lead-r1/ui-v2/>)实际70真/0假/0前置错误。作者69是静态位置计数，不替代实际70。W2真实Mock CoreApp/worker已证queued/running/succeeded/自有取消、失败操作仍U11/U3刷新与跨文档NOT_FOUND，保这些范围正向。

主会话[补充链10](<../../.local-data/stage3-h1-app-a-lead-r1/ui-extra/extra-probe.patch>)实际72检查70真/2假/0前置错误，natural native exit0、wrapper101。只返以下两处产品边界及质量门：

1. **刷新错误必须可见，不得假称刷新完成。** 实际已登记RefreshTasks收到tasks=None/tasks_error=IO_ERROR后旧表确实保留，但status是“任务表已刷新 · 0 条”，visible_notice没有该错误。任务表/文档/操作失败分别保留并在现有状态/问题条诚实可见；只有Some(tasks)才能声称已刷新，None保旧表＋明确stale/未读到。不能清原保存/候选problem、清旧任务表或吞主错误来过测。此为实际Editor受控失败回调，不称真实磁盘故障已诱导。
2. **错误detail原样投影。** 真DesktopError InvalidInput+UnsupportedImageSize经worker task_failure后detail=None，断言失败。使用已公开error.detail()映射既有ErrorDetail::as_str，不加错误码/公共DTO，不只修TaskView里的终态error_detail而漏operation/document/tasks错误。

同时收app三项Clippy：BackendResult::TasksUpdated大enum、TaskDriver可derive Default、BUSY冗余guard，以及commands/worker/view的fmt差异；可Box私有更新封套，不复制媒体、不全局禁lint。后续私有runner从主会话V2合法前置继续，保叶场景与原断言，6.8/7.8仍只作无效终态负测，新增两项正确期望不得删/改成假成功。

只改app A范围与对应文档/私有工装，不新启B批、不加第二线程/任务表、不改core/锁/Cargo/GUI。原70正向按范围接收，但**A批整体未接收**；实际新CoreApp/worker错误刷新故障、可见AX/IME/保存重开与生成入口/关闭预取消仍各守原未验范围。见[主会话完整报告](<../../.local-data/stage3-h1-app-a-lead-r1/report.md>)。

## 8. A批主会话接收及B设计任务（2026-11-30）

新固定view80c3dbfe/worker3b586642/commands847a4362/model7efc7bd2，flow/mod/main与八资产不变。统一fmt/严格Clippy/core259＋app154＝413/release和C1/C2/全部任务原回归通过；166保护输入稳定。主会话独立新编译后实际隐藏原生PID70637，09:13:44.843467–09:13:49.130942 Asia/Shanghai，自然exit0，实际76检查76真/0假/0前置错误。见[完整独立报告](<../../.local-data/stage3-h1-app-a-fix-lead-r1/report.md>)和[原stdout](<../../.local-data/stage3-h1-app-a-fix-lead-r1/ui-run.stdout.log>)。

链10六项全部通过：刷新失败保旧表/不假报成功/现有提示可见/保存problem与retry优先保留/任务读取成功与文档失败分别诚实显示/真实UnsupportedImageSize detail保留；W2真实Mock CoreApp/worker亦证detail=UNSUPPORTED_IMAGE_SIZE。保原70范围；6.8/7.8仍仅无效终态负测。**app A后台驱动与权威投影按此已证范围接收**，不要求为HTTP返工重开本批。磁盘错误仍Editor受控回调而非真实磁盘读失败；show=false/focus=false、无OS输入/面板/剪贴板，链4保存受控/W2未保存重开，不当可见GUI/AX/真实IME或B闭环通过。

现在只放摇光提交B的设计/拆分，**不放B生产实现**：

1. 先读原React生成入口/对应节点/参数行为，逐项列源码位置；只沿原布局、入口和文案，不加临时演示控件。
2. 设计B1：原入口→prompt/显式模型/尺寸/有序参考图→通过既有graph命令先建立真实image结果节点与连线→每batch逐个SubmitImageTask；任务返回与新文档/节点/批次绑定，失败保已建立事实并诚实提示，不伪造TaskSnapshot或提前标成功。先列现有app命令/core八方法的精确映射和阻塞；不擅增公共接口。
3. 设计B2：在原节点位置展示权威task状态/取消/repair，保detail/warning/Unknown/部分失败和身份归属；不建第二任务表，不把repair等同重新生成。
4. 设计B3：在原NavIntent里停新提交→提交文本/视口→逐个确认取消→U11/U3重取最新revision→保存→expectedRevision最终close。Home仍非破坏换页，等待新编辑/组合撤未Finalizing意图，Finalizing不重入；部分取消失败/Unknown可重试且不关窗，已取消事实不回滚。
5. 比较至少两个可行内部接法，推荐复用现有单worker/命令而非第二执行线程；给每批文件归属、状态转换、失败/回滚、验收和估算。只写私有proposal和必要文档，不改core/app生产源/根依赖/锁/vendor，不自行Cargo/HTTP/GUI；经开阳冻结后再分批实施。

HTTP卡§9另行收口，不把A接收扩为H1/H2或阶段3通过；四项core UI扩展仍未批准。

## 9. B设计裁决与B1a-I接口/worker放行（2026-11-30）

已读[摇光提案](<../../.local-data/stage3-b-batch-design-h4k9q2i/proposal.md>)及保留React生成/prompt/布局源码，并核core U9/U10/close与TaskStore。选单worker私有命令接法A，Editor逐步编排为备选；本轮仅放[独立B1a-I实施卡](<app-generation-b1-contract.md>)，先纠正文档再实施commands/model/core_backend及必要私有generation模块/非GUI测试，view/flow保A固定值，不启按钮/自动提交/关闭改造。

关键裁决：每结果图一个image节点、该节点batch_index=0；0–3不是重试槽，活动同键同输入幂等/变输入冲突，终态原键新taskId/attempt+1。部分Add成功Connect失败保created_nodes但不进ready_rows，逐步同步真实revision，不假原子回滚。U9 IO_ERROR可已有Queued/repair_required，不得据操作错误伪造Failed；U11/U3失败暂停自动重提/复用。B3顺序仍文本视口确认在取消前；无活动行不替代匹配U10成功，U10成功也不必须warning=false；物理Retired不通过U11呈Running，Discard/未执行repair-required均先确认取消，Unknown保窗，拒绝自动每任务重试两次。

B1a-II再接原生成入口和单prompt×1–4，B2/B3/B1b后续另冻，不缩原多prompt/compositor/50张等总范围。提案原错误假设不放行，精确DTO/部分失败/6项验收以新卡为准；静态窄审k_a74f1d不计运行。见[主会话完整报告](<../../.local-data/stage3-h1-r3-b-design-lead-r1/report.md>)。A原76已接范围保持，本轮app源未变仅重跑154/C1C2，未启动新窗口；不得把旧76倒填新组合GUI。

## 10. B1a-I首次实际复验与两处预验证返修（2026-11-30）

新app六文件固定、168输入稳，fmt/严格Clippy/413/release/全部原回归过。主会话真实Mock CoreApp/worker原40/40；补充正确期望42为40真2假：生成设置可改image，后行非法全局尺寸在前行已变更后才拒绝。只按[B1卡§5](<app-generation-b1-contract.md>)修当前U3目标Generator核验和全批尺寸目录成员预验证，不加新core接口、不扩U9资格或媒体准备。保40正向/部分事实/U11坏表/U9身份和两正确期望；B1a-I整体未接收，不启II/B2/B3。

批准view新结果的单一空匹配＋注释为I的类型穷尽编译例外，事件仍经统一flow身份与回收，两新命令尚无UI入口；不要求换通道或退回A view SHA，不把它当II采用逻辑。原A范围保持，本轮未跑隐藏/可见窗口；[完整独立报告](<../../.local-data/stage3-h2-r4-b1a-i-lead-r1/report.md>)。H1/H2另按主会话固定副本24/24接收测试专用范围，作者仅同步私有工装前置/断言位置；不等于阶段3通过。

## 11. I预验证42过；只收准确全局目录投影（2026-11-30）

worker572475af、其余app/core/根锁不变，168稳、fmt/严格Clippy/413/release及原回归过。独立原40/主会话42/作者42全过，L1目标Generator/完整节点和revision不变、L2后行not-a-size变更前拒绝范围接收。新补测44为43真1假：模板supported_sizes并集23项误拒全局24项中的1152x2048，而同值core AddNode成功。仅按[B1卡§6](<app-generation-b1-contract.md>)批准core现有get_model_catalog结果增加准确全局image_generation_sizes只读字段→app消费，不以模板支持资格替代文档全局合法性、不扩U9/模型/媒体准备。core先发布新私有rlib/契约/SHA，app随后接入；任务八方法/CoreAppConfig/磁盘格式/依赖锁不变。

I整体仍未接收，II/B2/B3不启，view/flow/UI继续固定；原A保持，新GUI/AX/真实IME/保存关闭重开未验。HTTP r6已实际24/24同步收口，不扩大真实provider范围。[完整独立报告](<../../.local-data/stage3-b1a-i-fix-lead-r1/report.md>)；阶段3未通过。

## 12. B1a-I接收与原生成入口II实施（2026-11-30）

§9.53固定core api254e2d20/worker74af1546，其它生产源/根锁/原React/资产不变；168输入稳、fmt/严格Clippy/413/release及全部原回归/新Retired1/1过。主会话独立重编固定core生产rlib，原40/主会话42/主会话44/作者44均分别通过，L3合法1152x2048真实建图且原尺寸、不提前任务，L1/L2/部分事实/U11/U9保持。按[B1卡§7](<app-generation-b1-contract.md>)接收I的worker接口与准确目录投影；[完整报告](<../../.local-data/stage3-b1a-i-catalog-final-lead-r1/report.md>)。

现在仅按[独立II卡](<app-generation-b1a-ii-contract.md>)放摇光接原Generator body模型/尺寸/数量/有序image参考/单prompt×1–4，共同点击/键盘回调先确认草稿/拒IME，再新鲜U11/U3/配置→冻结有界单意图→建图→只ready逐条U9→沿A权威合并。重复点击/旧epoch/Unknown不重放；破坏导航停未投，Home保同session继续；不偷做B3取消/close或扩core API。UI参数/状态沿原React，不加临时顶栏。

I没有新可见/隐藏窗口证据；app invalid目录防御/外文档reuse跨会话/物理I/O仍按报告未验标记，旧A76不倒填新树。HTTP r6原24/24复用未重跑；II未接收，B2/B3/B1b仍另卡，阶段3未通过。

## 13. II首次复验：保46与合法隐藏9，返五组边界（2026-11-30）

§9.54固定view b12bfc9b/worker d54bf6e6，169保护输入稳、fmt/严格Clippy/core259＋app158＝417/release/全部原回归过，真实Mock CoreApp/worker46/46过。原隐藏漏Opened登记，0真2假后panic-6属工装错误；只补合法请求登记/epoch与初始Refresh，原9/9过，但其seed配置不能证明生产配置可达。[完整报告](<../../.local-data/stage3-b1a-ii-lead-r1/report.md>)。

新增合法补充17为10真7假，按[II卡§8](<app-generation-b1a-ii-contract.md>)只修：自有配置读被误导文档flow丢弃＋pending/failed旧Some不授权、匹配批次Failed结束意图不锁死、已准入破坏导航拒新生成/Home保留、fallback首prompt语义、停止意图迟到部分错误可见。R2是直接note_failed防御状态、R4是生产helper，其余为真实Editor合法受控回包/共同回调，不称物理磁盘或OS输入故障；R1/R1b同一根因不重复计。

I/A已接和worker46/原9正向保持；本节为§9.54历史返修状态，当前以§14为准。

## 14. II业务返修收口与新GUI有限观察（§9.55）

view a489159f/generation8d7f5361仅两生产文件变，169稳，四质量/420/原回归/真实worker46过；原17/独立不seed成功失败恢复＋身份导航32/纠正作者22实际全过，五组业务按受控回包范围收口。两参考L1真实入口载荷、L2命令→同一execute→真实core准备层摘要差分10/10与本轮core字节原叶组合接收；单条端到端原始字节无现成面仍未测，不扩API，不以旧H2替代。[完整报告](<../../.local-data/stage3-b1a-ii-fix-lead-r1/report.md>)。

[新可见GUI](<../../.local-data/stage3-b1a-ii-gui-lead-r1/report.md>)PID3128/CG5727、68命令/16图，实际ASCII按键gui/CmdEnter落盘、连线、鼠标与Space两独立mock任务Succeeded/真实媒体，参数AX与ShiftTab/Enter数量picker/count2、确认模型picker、Home继续编辑/三档有证。配置为合成根事先合法U14布置，不称GUI配置编辑；两1×1输出不当可辨媒体验收。OS IME/保存OS关闭重开/参考条/完整参数仍未验。已SIGTERM/-15收尾，不称自然关闭。

II整体UI未收：本节为§9.55历史状态，当前以§15为准。

## 15. §10 UI候选复验：保业务正向，四组定点修（§9.56）

view e33a8ccb仅一生产文件变，169稳、422/四质量/原回归/worker46/隐藏32与22/参考摘要10全部过。新纯度量0/3（负offset被夹正、合法文档zoom另夹两个根因），新路由差分7项5真2假：默认双候选exact2048 core按候选1正确Queued而app按首模板误拒；显式provider禁用时app helper错误Ok，core正确PROVIDER_NOT_CONFIGURED，不把helper当受理。[报告](<../../.local-data/stage3-b1a-ii-ui-fix-lead-r1/report.md>)。

新可见PID6521/CG5825实际60命令/11图，原入口两mock任务成功/真实媒体、gui落盘/三档有证；低倍Generator改善，但TextInput仍大字/固定高度底部裁切，55→101→55焦点/三字符保持不等IME/实体代次已验。固定Ely同TextInput有公开连续font/line-height继承路径，不改vendor。GUI-15已收，非OS关闭；十jobs/两隐藏已收。

只按[II卡§11](<app-generation-b1a-ii-contract.md>)修signed与文档zoom、同实体局部frame、默认None有序候选尺寸资格及展示、显式provider/model禁用门；除该资格helper外不改意图/flow/worker，不改core/根锁、不启B2/B3/B1b。保原五组/I/A/参考组合接收，真实OS IME/关闭保存重开与II整体/阶段3仍未通过。本节为§9.56历史，最新以§16为准。

## 16. §11资格/度量收口与多行输入剩余窄点（§9.57）

view0aea5750/generation9896864c两生产文件变，169稳，425/四质量/原回归/worker46/隐藏32与纠正22/扩展R2 46/参考10全部过。原三度量3/3、七路由7/7＋2观察过；默认None/exact2048真实core候选1不改尺寸、显式provider/model禁用app建图前拒绝。扩展Q1–Q12实际Editor自有Loaded→新鲜U11/U3/唯一batch与负向零batch/U9正向接收；I1/I2同Entity/草稿/selection/cursor/合成preedit创建frame保持不当布局。R1误用文本计数label已由主会话改成匹配枚举新编新跑R2，原计数不作证。[独立报告](<../../.local-data/stage3-b1a-ii-11-lead-r1/report.md>)。

新release7daafe28/PID10738/CG5971，151命令24成功原图；短输入100/83.5/61.88%字号行高与AX框连续变化、焦点/内容保持、三档有证。当前微信输入法原生ni'hao→空格上屏你好→CmdEnter落盘，不是Unicode注入冒充；未切源/未验候选窗位置和完整关闭重开。62%真实建边与一次Mock Succeeded/媒体保存正向保留。新原生8行/16字符/末行12准确落盘，但AX100%136高、62%88高仍超可见父frame，末行caret剪掉；端口外半圆被card裁与disabled模型picker误标未在配置另按[II卡§12](<app-generation-b1a-ii-contract.md>)定点收。后者为静态分支，未称可见禁用配置已测。[新GUI报告](<../../.local-data/stage3-b1a-ii-11-gui-lead-r1/report.md>)。

只返app局部输入bounds/端口clip/确认picker诚实，signed/资格/原五组/I/A/core/H1H2不返，B2/B3/B1b不启。12jobs/四隐藏全收，GUI-15不是OS关闭；II整体/阶段3未过，完整保存关闭重开/候选窗/参考条/原视觉等硬门不缩。本节为§9.57历史，当前以§17为准。

## 17. 默认prompt输入未收，先私有运行期bounds验证（§9.58）

view87de14d6仅一生产文件变，generation9896864c/core/worker/根锁不动；169稳、425/四质量/原回归/worker46/原32＋Q-I扩展46/度量3/路由7/参考10新编新跑全过，纠正作者22本轮未单跑。默认note100%八行AX80px内滚动末行23与端口完整外圆100/62%、picker禁用/缺失源码源测分支按有限范围接收，不扩大GUI配置/连线结论。[独立报告](<../../.local-data/stage3-b1a-ii-12-lead-r1/report.md>)。

新GUI16144/6189实际111命令10图，默认prompt100%八行AX112px与footer重叠，末行caret仍裁；62%footer隐藏后正常。resize尝试未建立尺寸变化，不当动态缩小已测或产品失败。创建期预算漏footer/gap/固定px边框、同节点不更新rows的静态事实保持，只按[II卡§13](<app-generation-b1a-ii-contract.md>)先交保同Entity/原Render根的公开运行期限高＋grid私有原型与编译工装，由开阳跑实际bounds/caret布局，未过前不再直接改生产输入，不改vendor/锁。十jobs/一隐藏/GUI-15已收，非OS关闭；原五组/I/A/core/H1H2/资格不返，B2/B3/B1b不启，II/阶段3与完整闭环硬门不缩。本节为§9.58历史，最新以§18为准。

## 18. 私有原型工装调度失败，生产继续冻结（§9.59）

view87de14d6/generation9896864c及core/worker/锁不动；169项与11公开API源/四extern/作者和固定私有源前后稳定。新独立rustc0，原样hidden因InputProbe根借用跨draw而SIGABRT/-6，检查输出0/summary缺失，没有布局数值；不是adapter已失败，更不是原七项通过。[报告](<../../.local-data/stage3-b1a-ii-input-layout-lead-r1/report.md>)。

仅按[II卡§14](<app-generation-b1a-ii-contract.md>)修私有调度、退出/计数与真实内部bounds/空selection caret/非空选区及frame/zoom/preedit矩阵；原r1保留，成员只编译，开阳执行后再裁决生产。两PID已收，无可见GUI/OS输入/AX/socket，本轮未重跑生产425/质量/业务组，不倒填。原五组/I/A/core/H1H2/资格及端口/picker有限范围不返，B2/B3/B1b不启，II整体/阶段3仍未过。
