# 阶段3 B设计裁决与B1a-I私有worker实施卡

2026-11-30，开阳。依据[app任务卡§8](<app-task-contract.md>)、[摇光提案](<../../.local-data/stage3-b-batch-design-h4k9q2i/proposal.md>)及主会话/窄审k_a74f1d源码核对。**选择单worker接法A；只放B1a-I的私有命令/结果/worker与非GUI工装，不放UI/自动提交/关闭改造。** A已接范围不重开；阶段3未通过。

## 1. 推荐方案、备选与实施范围

推荐：在现有单CoreApp worker上新增app私有`UpdateGenerationSettings`、`CreateGenerationBatch`；通过既有GraphOperation建立真实image节点与连线，逐步同步WorkerSession的真实revision/dirty/warning。无需新core接口、线程或第二任务表，减少前台往返。

备选：Editor逐条AddImageResultNode→Connect→Submit；可行但每行多次往返、身份/部分完成状态更多。只保设计回退，不同时实现。新增core“批量图+任务事务”不批准；当前串行多步不冒称原子事务。

后续顺序：B1a-I（本卡）→B1a-II（原生成器入口与单prompt×1–4提交）→B2（节点内状态/取消repair）→B3（关闭预取消）→B1b（原多prompt/storyboard/compositor/50张等范围）。这是实现分批，不是缩小最终原功能。B1a整体原估1.5–2人日，I为其前半；不是交付日期承诺。

## 2. 八项技术裁决

1. **一张结果图一个image节点；本批每节点`batch_index=0`。** 多节点由node_id区分，不会因同为0而幂等成一个任务。0–3是同一节点的图片批次身份维度，**不是重试次数/重试槽**。U9只对Queued/Running同键做相同输入幂等/不同输入冲突；终态后向原节点原键再次提交产生新taskId/attempt+1。`task_store::next_attempt`负责代次，app不自增/改batch绕过冲突。原core“多图不得合并重复提交”的要求由本批多真实节点/多独立任务满足，不把4图写进一个image_file_name。
2. **参考图保业务顺序与唯一准备工厂。** B1a-II按原React文档节点顺序取连接引用，不在摘要层重排/按名称排序；core负责稳定去重/模型上限与校验，不静默截断，不重编码。I不读取媒体、不发送任务。
3. **两条app私有命令及私有结果放行。** core公共八方法、DTO/CoreAppConfig、依赖/锁不变。生成器参数落盘可用既有GraphApplied结果；批次结果必须表达部分事实，不仅一个nodes列表。
4. **部分图操作不能假回滚。** Add成功、Connect失败会留下真实孤立节点；保留它并明确报告，不自动逆操作吞掉其他编辑。只有已完成必要元数据/连接的行才进入ready_rows，孤立节点永不自动Submit。
5. **操作错误不等于节点Failed。** U9的IO_ERROR可能已登记Queued+repair_required；只能从新鲜U11/U3投影区分未登记/登记未确认/活动/终态。读取失败保持旧表、行结果未知并暂停自动重提/复用，不能手写generation_status或假设没有任务。I不提交U9，未来II必须遵守。
6. **关闭顺序不改：停新提交→检查组合并提交/确认文本视口→逐条确认取消→新鲜U11/U3→保存新revision→expectedRevision精确close。** 提案先取消再提交文本的落点不批准。新编辑/组合撤销未Finalizing意图，已确认取消不回滚；Home不取消/不close。
7. **业务取消确认≠物理Retired，也≠warning=false。** U10 After报错时U11已可为Cancelled，不能仅以无Queued/Running判全部确认；记录匹配U10成功回执并要求新鲜查询成功。U10成功但仅marker warning仍可合法确认；不能反向等warning=false。H1私有Canceling/retiring不暴露为U11 Running，UI不猜物理退休、不新增公共状态。core负责Retired资源回收。
8. **Discard也先确认取消；repair-required未执行行也属需取消范围。** 不批准强制关闭、不设墙钟到点假成功；失败/Unknown保窗口并可显式重试，不自动对每任务重试两次。worker可继续原advance推进确认，不能以物理私有清退阻塞公共close。B3本次仍不实施。

## 3. B1a-I输入/结果与失败契约

可按现有Rust命名实现下列语义，全部app私有：

```rust
UpdateGenerationSettings {
    node: String,
    model_key: Option<Option<String>>, // 不改 / 清除显式值 / 设置
    image_size: Option<String>,
    generation_count: Option<u8>,      // 1..=4
}
CreateGenerationBatch {
    source: String,                   // 当前文档generator
    rows: Vec<GenerationRow>,         // 1..=4，冻结顺序
}
// GenerationRow持reuse_node可选、完整prompt、明确model/size等原意图；
// 展示subtitle按Unicode字符安全截取前80，不改变送入U9的完整prompt。

GenerationBatchCreated {
    document: Option<DocumentView>,   // 最新已成功步骤的权威快照；None不清旧图
    created_node_ids: Vec<String>,    // 实际已建节点（含未连线孤立节点）
    ready_rows: Vec<GenerationReadyRow>, // 仅全部图步骤成功、可供II后续提交的行
    failed_row: Option<usize>,
    operation_error: Option<TaskFailureView>,
    document_error: Option<TaskFailureView>,
}
// GenerationReadyRow至少row_index、node_id、reused；不含伪造任务状态。
```

- 行数据/向量/字符串有界，在任何变更前核当前session/epoch、source存在且为generator、数量/参数形状、原500节点上限；不自动seed模型配置，不换显式模型/尺寸。模型真实资格仍由U9准备层判，I不谎称生成已受理。
- 复用行必须是当前文档中从source已连接的空image；以本次成功读取的U11核所有batch键无Queued/Running/未确认事实。终态确认后允许同节点原键的新attempt；读取失败或旧/stale表不得决定复用。重复reuse_node拒绝，非image/外文档/失去连接拒绝。
- 每次GraphOperation都用前一成功步骤返回的revision；成功后立即同步WorkerSession缓存，再做下一步。用户其它命令仍由同worker串行，不能用最初revision贯穿整批。
- 新行先AddNode(image)，只采用core返回的真实id，再Connect。复用行只改允许的元数据，不删既有边/图片。按原React布局算法与现有app几何尺寸计算位置，不引入临时排版。
- 不在I写queued/generating/TaskSnapshot，不调用Submit/Cancel/Repair/Advance替代建图，不生成结果媒体。原节点生成业务状态仍由U9/advance权威写入。
- 第一处失败停止剩余图操作；已成功行/孤立节点/最新revision全部诚实保留。返回操作错误与快照读取错误分别保留；快照失败不得清缓存dirty/warning或宣称原子回滚。结果私有封套可Box以守严格Clippy。
- BackendEvent保原request_id/document_id/session_epoch；过期会话不能用新身份重标旧结果。I尚无Editor采用分支，私有工装直接核结果与真实CoreApp状态。

## 4. 验收和文件归属

摇光可改commands/model/core_backend及必要私有generation模块/模块声明；view/flow生产源本批保持A固定值，不接按钮/驱动，不改core/根Cargo/锁/vendor，不自行Cargo/GUI/socket。用既有rlib私有rustc编译、跑不启GUI/网络的测试。

交付至少：

1. 实际Mock CoreApp/worker的1行和4行创建，真实image id/顺序/连线/元数据/revision与最新U3一致，任务表没有被伪造/提前提交。
2. 参数修改/清除显式模型与非法数量拒绝、身份/epoch/source/重复reuse拒绝，失败不改无关节点。
3. Add成功Connect受控失败：created包含孤立节点、ready不含该行、failed_row/operation_error诚实、后续行未执行；明确哪条是受控语义故障而非物理磁盘失败。
4. U11读取失败不能拿旧表决定复用；真实已连接终态空结果复用不新建节点，活动/登记未确认结果不复用。
5. 配套U9身份三条（可在私有真实CoreApp用例）：活动同输入幂等、活动改输入冲突、终态同输入新taskId/attempt+1，不能把batch_index当重试。
6. 保A生产前缀/154 app源测/C1C2，统一fmt/严格Clippy/workspace test/release由开阳执行。当前没有新可见GUI或完整B闭环证据。

先在私有proposal写回本卡裁决再按I实现；不等于批准提案原B2/B3细节。高风险回退：只撤下app私有新命令/结果/模块及对应调用，保A固定实现和已有文档/任务格式；部分已建节点不偷偷删除，用户事实保留。

## 5. I批首次交付实际复验：保40，收两处变更前校验（2026-11-30）

主会话固定commands cffc3b82/model462ac629/worker3f2f1d89/generation597d34fd/mod7be53f34/view0cf1b051，168输入稳，fmt/严格Clippy/413/release及全部原回归过。新私有真实CoreApp/worker独立编译和执行原工装40/40。前缀与真实来源保持，1000连线语义部分失败、U11坏表、终态复用和U9新attempt正向不重退。见[完整复验](<../../.local-data/stage3-h2-r4-b1a-i-lead-r1/report.md>)。

允许view的唯一窄例外：[空匹配臂及注释](<../../.local-data/stage3-h2-r4-b1a-i-lead-r1/view-one-arm.patch>)仅为新私有结果的穷尽编译，事件仍经统一flow身份/在途回收，两新命令没有UI构造/入口。无需为逐字节A view另起消息通道；不把空臂当B1a-II采用逻辑。flow/main/资产仍不改。

主会话[补充V2正确期望](<../../.local-data/stage3-h2-r4-b1a-i-lead-r1/b-extra-v2/extra-probe.patch>)实际42检查40真2假，只返：

1. **UpdateGenerationSettings必须先核目标为当前文档Generator。** 实际给image写count=2未拒绝，revision1356→1357。先取当前权威U3，节点缺失NOT_FOUND，非Generator INVALID_INPUT，不调用通用UpdateNode先改后验；补类型拒绝且节点完整内容/revision不变。原设置持久化/清除/参数拒绝保留。
2. **整批先校验所有行全局尺寸成员资格。** 实际两行后行为not-a-size，前行已造成revision1360→1362、节点343→344才报错。用既有core目录读取/当前目录事实，在任何图操作前验证全批；目录不可读就诚实失败，不复制第二套静态尺寸表、不静默换尺寸，不把本批扩成U9模型/路由/媒体资格校验。确无可消费接口先交具体阻塞，不擅增core公共API。补后行非法尺寸整批拒绝/零新增/原revision内容不变；正常运行时Connect语义失败仍保原部分事实，不一概假回滚。

补充初版私有代码误用NodeView.node_type/DocumentView.revision导致编译失败，主会话已修成type_key/session.revision；不计产品失败。L2仅在原40结束后释放三条合成fixture边，使前行能正常成功，避免与1000边上限混淆；原40断言未改。

只改现有app worker/必要私有校验helper及对应非GUI工装，保原40及L1/L2正确期望、公共接口与A正向；不重开view/flow/UI，不接II/B2/B3，不自行Cargo/窗口/HTTP，不改core/锁/vendor。**B1a-I整体未接收**。

## 6. 预验证返修复验：保42，准确暴露全局尺寸目录（2026-11-30）

主会话固定worker `572475afffa507ad95bdc9b9fe2ac314c61f57e2d78d09ff7c7a2388be3511b5`，其它生产源/根锁不变，168输入稳，fmt/严格Clippy/413/release及原回归通过。独立原40/40、上轮正确期望42/42、作者新42/42都过；目标Generator校验、后行not-a-size整批零变更按已证范围接收。仍不整体接收I：新增正确期望44为43真1假，worker以模板支持尺寸并集误拒全局合法`1152x2048`，同值core GraphOperation::AddNode成功且保原尺寸。见[完整独立复验](<../../.local-data/stage3-b1a-i-fix-lead-r1/report.md>)、[L3/L4实际记录](<../../.local-data/stage3-b1a-i-fix-lead-r1/b-global-size/b-checks.json>)。

### 6.1 选型与最小接口加法

已核现有`get_model_catalog`仅有每模板image_sizing；其supported_sizes并集23项，全局imageGenerationSizes24项，差1152x2048。core验证只承诺前者为后者子集，不能以并集替代全局表；options/default也只是建议，不能当资格证明。现有公共读取面未准确暴露全局集合。

推荐：**只扩现有只读`ModelCatalogSnapshot`一个字段**，不新增方法：

```rust
pub image_generation_sizes: Vec<String>, // serde camelCase: imageGenerationSizes
```

- 有效目录：直接从同一已校验`ModelCatalog::image_generation_sizes()`按原序clone；既有catalog identity/status、adapters/models内容及顺序保持，不在app解析JSON或复制静态表。
- 无效目录：保原`catalog.valid=false/error`，新字段与adapters/models均为空；不回退任何表。字段存在不表示某个实际模型支持这些尺寸。
- 查询仍只读/无文件创建/无配置写入/无凭据/无网络；文档校验、U9按选定模型真实资格校验不变，D10产物/版本与磁盘格式不变。
- 备选：新增core只读`validate_image_sizes`用例，由core精确验证有界批次；可行但新增方法和失败封套没有必要，故不选。禁止模板并集、硬补1152x2048、options并集、第二静态表或在app直接include/解析core目录JSON。

这是对先前“不改core公共DTO”的**唯一明确例外**，只批准现有目录结果的加法；任务公共八方法、CoreAppConfig、配置/任务/文档落盘形状与依赖/锁完全不变。四项最近列表/rename/export/core历史扩展仍未批准。

### 6.2 任务顺序和文件归属

1. 天玑先在core `api.rs`实现上面字段/两个返回分支及精确测试，必要仅改目录测试，不动app/根配置/锁/生产transport/server；用私有rustc编译/非GUI非socket测试。交源码SHA、直接依赖SHA、私有新rlib的明确路径/SHA及字段契约，不覆盖原target产物，不自行Cargo。
2. 摇光在该契约发布后消费**准确的image_generation_sizes**替换worker模板并集，全批成员预验证仍先于任何图操作；保valid/空目录拒绝、不静默改值、不扩U9模型/路由/媒体准备。若沿用旧rlib编译会缺字段，必须显式使用新私有rlib和SHA，不以旧编译假证明接线。仅worker/必要私有helper和工装变更，view/flow/按钮不动。
3. 两端都交付后，开阳重新固定源码/直接依赖，统一Cargo并独立复跑原40、L1/L2、L3/L4及原回归。成员不自行socket/GUI或Cargo；I未全过不启II/B2/B3。

### 6.3 必须保留的正确期望与回退

- core新字段精确等于同目录全局原序，含1152x2048；不能仅断言非空/某个常用尺寸存在。invalid目录新字段为空且status错误不丢；查询仍不创建设置文件。
- app原40、作者42与主会话42全部保留；L1完整节点/修订不变、缺目标NOT_FOUND、L2后行not-a-size零图变更保持。
- L3合法1152x2048建真实image/连线且值不变，任务表仍空；L4同值core建图正向保留。该通过只证全局文档合法性，不声称真实模型已接受此尺寸。
- Add成功Connect运行时上限失败仍保孤立节点/created-ready分离；新字段不得让所有运行时失败伪装整批回滚。
- 回退只撤本字段及对应app消费，保持生成UI未启用；保已接目标类型/其它正确逻辑和已有用户节点，不删除部分创建事实、不变磁盘格式。

估算：core字段/定点测试与app消费各为小范围修改，依赖core发布后接app；不增加外部依赖或新服务，不把估算当交付日期。**本节是§9.52返修时状态；最新接收以§7为准，阶段3未通过。**

## 7. B1a-I最终独立接收与II放行边界（2026-11-30）

core api `254e2d2033a7df4263f13e83d1bb5fd49ffbcd95751668866bf5568c63b700ff`，worker `74af15468d068f36837707e3f233e38f47fd99b2be862e1eece8f6b14934bcd4`，只为准确全局只读字段/消费；其它core/app/根锁/原React/资产不变。主会话168输入稳，fmt/严格Clippy/413/release、原18/另2/公平1/T1四＋十/M1 29/M3-P21/C1C2全过；原Retired另新编译执行1/1通过。见[最终独立报告](<../../.local-data/stage3-b1a-i-catalog-final-lead-r1/report.md>)。

主会话没有只依赖作者rlib：从固定core源码和六直接依赖新编译生产rlib `1d3865c25831c165f7c37807618b43f80afae56ab05632aa3fc100d6da2465ee`，四套实际Mock CoreApp/worker工装均显式链接它。原40/40、原主会话42/42、原主会话44/44、作者新44/44分别全部通过。L1类型拒绝/节点与revision不变、L2非法后行整批零变更、L3全局合法1152x2048成功真实image/连线/原尺寸且无提前任务、L4同值core建图正向均保持；原部分创建/U11坏表/U9身份不退。重复覆盖不合并宣称170个独立场景。

**B1a-I参数持久化＋真实结果节点/连线/复用/部分事实worker接口及准确目录投影，按上述实际范围接收。** app invalid/空目录防御未动态构造，core invalid投影已测；外文档reuse跨会话及物理Add/Connect I/O未单独实测，保未验标记，不要求伪造故障。生产view仍仅新结果空臂，按钮禁用；无本轮隐藏/可见GUI，旧A76不倒填。

现在只放[独立B1a-II实施卡](<app-generation-b1a-ii-contract.md>)：原Generator节点入口/参数/有序image参考/单prompt×1–4、草稿确认/IME拒绝、单意图防重/身份、只ready逐行U9与权威投影。不得擅自同时实施B2/B3/B1b或新增core API/根依赖；完整生成取消关闭保存重开/原视觉输入硬门仍未过。HTTP r6固定24/24接收复用，未在本轮重跑。**II仅放行实现未接收，阶段3未通过。**
