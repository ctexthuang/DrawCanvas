# 阶段3 mock 图片任务引擎实施契约

状态：2026-11-30（Asia/Shanghai），M3-P/T1已接收；T2 core经§15主会话固定复验按已证范围接收。app驱动/任务接线与本地mock HTTP尚未实施验收，阶段3未通过。§1–§14保留契约及返工历史。与 [core 契约](<core-contracts.md>) §14.4.1、[UI 契约](<ui-contract.md>)、[评审](<stage3-review.md>) §9.33 一并使用。具体歧义以本文件的收紧裁决为准，天玑同步对应旧段落，不能保留相互冲突的删除/确认措辞。

依据：[天玑原方案](<../../.local-data/stage3-m3a-task-engine-proposal-tianji/proposal.md>)、[限定耐久/取消审查](<../../.local-data/stage3-m3a-durability-review-iz3pzhz8/report.md>)。后者是静态方案审查，未执行任务引擎测试；不将方案反例说成产品已发生回归。M3-P 准备层另有固定副本独立复核，不因本方案冻结直接接收作者192自检。

## 1. 架构与接口

选择 core 显式推进、app 既有后台 worker 驱动。core 不创建线程、不 sleep、不加异步运行时或依赖。相比 core 自建执行器，此方案复用单写者与明确关闭阶段，能够以注入时钟重放取消/迟到结果；相比 submit 同步执行，保留取消窗口。真实网络执行器另行接同一状态机，不在本批实现。

现有公共 DTO/错误上下文形状不变；新增的是六个任务用例方法和两个组合/驱动方法，并非“整个公开面只多两个入口”。实际签名冻结为：

```rust
impl CoreApp {
    pub fn new_with_mock_tasks(config: CoreAppConfig, mock: MockTaskBackend) -> DesktopResult<Self>;
    pub fn submit_image_task(&self, request: SubmitImageTaskRequest) -> DesktopResult<SubmitImageTaskOutcome>;
    pub fn cancel_task(&self, request: CancelTaskRequest) -> DesktopResult<CancelTaskOutcome>;
    pub fn get_task(&self, request: GetTaskRequest) -> DesktopResult<GetTaskOutcome>;
    pub fn list_node_tasks(&self, request: ListNodeTasksRequest) -> DesktopResult<TaskListOutcome>;
    pub fn list_document_tasks(&self, request: ListDocumentTasksRequest) -> DesktopResult<TaskListOutcome>;
    pub fn repair_task_registration(&self, request: RepairTaskRegistrationRequest) -> DesktopResult<RepairTaskRegistrationOutcome>;
    pub fn advance_tasks(&self) -> DesktopResult<Vec<TaskSnapshot>>;
}
impl MockTaskBackend {
    pub fn success_after(delay: std::time::Duration) -> Self;
}
```

`MockTaskBackend` 在 `api` 命名空间公开重导出，字段私有，公开构造只提供成功场景。故障构造仅 crate 私有/测试，不设 UI、配置文件或环境变量场景选择器。`new_with_mock_tasks` 要求 RunMode::Mock，Real 在创建目录前 INVALID_INPUT；初始化复用现有受管根/legacy 隔离，不复制一条较弱路径。CoreAppConfig 与 new 原签名不改，new 默认无任务适配器；mockReady 仍须真实注入＋目录有效＋同模态有效候选，realReady 恒 false。未注入/Real 的 U9 在读取配置/媒体或登记前 UNSUPPORTED_PROVIDER，不回退 mock。

## 2. 准备、资源准入、驱动与时间

生产 U9 只能使用 §9.33 的封闭 prepare 工厂，目标为已存在的 image 结果节点。UI 不传摘要/快照；媒体只读一次，适配器消费同一不可变字节。准备成功后，在登记临界区重新核活动会话/节点，不能持旧 Arc 跨过关闭。

资源常量本批固定，不新增用户设置：

- 每 CoreApp 引擎最多 **4 个 running（包含 pending 结果）**。
- 最多 **16 个驻留请求槽**，包括准备中、queued、running、pending、待 repair 的请求；磁盘终态/已中断恢复元数据不占媒体槽。
- 全引擎媒体工作缓冲预算 **256 MiB**，覆盖准备暂存、queued/running 引用缓冲与 pending 图片结果。单请求参考图有效总量仍45 MiB、单图25 MiB。
- 在读媒体前预留一请求槽和 **70 MiB**（45 MiB有效缓冲＋25 MiB读取/Arc转换暂存）；准备完成后缩减为实际持有字节，释放暂存额度。PNG结果分配前再计入预算。共享同一 Arc 的 clone 只记一次，但新增独立读取/分配必须计入。失败/拒绝释放；取消首次 Before 保原请求资源，取消发布后栅栏结果并释放；终态发布后不保留可再次执行的请求缓冲。
- 槽/字节预算不足，在读取前返回 STORAGE_CONFLICT，无 revision/task_input_changed 上下文，不创建任务；message 是固定脱敏“任务队列容量已满，请稍后重试”。不改为读取后截断，不执行时重新读文件绕过预算。任务表5000记录上限不等于内存请求上限。

advance 每次最多推进4个任务、各最多一个 phase，按 createdAt/taskId 的稳定公平顺序；单次至多一项任务表业务提交及该项有限的确认/标记维护，不在一次调用内扫5000条逐条 fsync。其余工作下次推进。错误不能被吞成空成功；变化列表返回权威快照，UI仍重取U11＋文档。

app 的 on_tick 仅非阻塞投递后台命令，至多一个 advance 在途，合并重复 tick；取消不能排在无界 tick 队列后。worker 负责 advance、U11、U3及修订缓存更新，GPUI线程不得等待T锁或文件I/O。现有阻塞recv循环需明确增加驱动接线，不能假称它已经自动推进。

每个请求准入时固定一条 **180000ms deadline**：执行用注入单调时间，deadlineAt的UTC字符串仅作持久化/展示。排队、repair、查询、重试确认不续时。queued 到期直接按超时终结，不调用适配器；running产出时检查同一deadline。deadline前产出的不可变pending可在之后提交，记录producedAt；提交重试不得重新执行或重开180秒。首次running设置节点generating/startedAt与真实修订/dirty，后续tick不重复递增。

`executionStarted` 按原U12语义表示已授予本任务一次执行许可/已调度，不能据此宣称远端已调用。正常queued在首次推进创建执行槽；repair成功写queued+true后仍由推进创建同一个一次性槽，既不能漏启，也不能每tick重复创建。阶段3无网络/providerTaskId，重启不凭该标志自动重发。

## 3. 任务表与attempt

任务表使用既有受管 Tasks 目录，schemaVersion=1、严格未知/重复键/非法UTF8/孤立surrogate/深64/20MiB/5000记录边界。坏表INVALID_FILE，不重置，不影响画布打开。所有输入字符串/ID/计数/状态组合也需有界校验，不能只验证JSON结构。

本批选最小单调方案：**每key保留最高attempt代表记录**，不用第二计数文件/新水位schema。只修剪已有同key更高代次代表、已明确确认的旧终态；保留最高代次、所有活动、Unknown、待取消/终态确认记录。没有安全可剪记录则容量不足IO_ERROR，不执行新任务。此选择会使5000个不同key各仅一代表时拒绝新key，必须如实记录，不通过忘掉旧key让attempt回退；后续若需更长历史规模，再评审有界水位/保留策略。

attempt从保留最高代次checked_add，首次1；达到安全上限明确冲突，不回绕、不复用taskId。终态后新提交新UUIDv4/attempt；活动任务相同有效输入与实际模型身份幂等，不同输入STORAGE_CONFLICT/task_input_changed，先取消再提交。容量/准入检查不能让对已存在相同活动任务的幂等查询误建第二任务；若需读取媒体才能判断摘要，则使用临时预算，无法取得时仅拒绝本次，不改旧任务。

## 4. 持久化确认协议

内部写结果必须区分 `NotPublished / PublishedUnknown / Confirmed`，主业务提交与告警标记维护分开，不能用任意IO_ERROR触发统一回滚。

1. 新queued首次DURABLE登记：Before不插入/不执行；After保queued+warning、executionStarted=false，不执行。对应同一记录才能repair/cancel，不能重建第二任务。已确认queued才可调度。
2. 成功/失败/取消/中断恢复的首次候选以warning=true保守发布。首次Synced已确认业务终态；首次After只能确认**当前精确候选**file+dir，或重写仍warning=true的同一候选，禁止在未确认时发布false。
3. 仅至少一次Synced或精确file+dir确认后，才可清该事实告警并维护磁盘false标记。标记维护Before/After不否定已确认的业务终态、不回滚节点、不把任务改回running；磁盘旧true在重启后保守重确认可接受。不能声称两次After后磁盘仍一定是true。
4. 确认绑定taskId/attempt/业务状态与内部版本/候选，先核精确字节/身份，再confirm，不以存在、读成功、普通U11或一次任意写代替。T下从最新内存全表构造候选，携带其他任务的Unknown；写入回执只确认该候选确实覆盖且身份/版本仍匹配的记录，不见Synced就无条件清全表。
5. queued repairRequired永不自动确认后执行，须显式U12或U10。U12保持原记录/attempt/deadline，反复After仍未执行，可再修/取消；成功只授予一次许可。
6. 终态Unknown/启动中断迁移有内部确认维护分支，由首次装载或advance触发；每次最多一次确认尝试，失败按单调时间1s起指数退避至30s，不在一个advance中循环、不在每50ms tick无界fsync。该维护只确认记录，不调用适配器，不将queued repairRequired带入自动执行。

## 5. 取消与关闭

取消候选首次Before：保持原task、执行槽、pending及资源，返回IO_ERROR，不先永久删除pending。首次After：立即建立cancelled+Unknown执行栅栏，隔离/丢弃pending，迟到结果不得写节点或任务；重试取消只确认同一记录，不重新执行。取消业务确认后节点映射failed/已取消；已确认终态的取消幂等返回，不改为取消。U10未确认取消返回IO_ERROR，U11显示告警，不从精简返回假造Synced。

关闭集合包括当前文档queued/running/repairRequired，及所有尚未业务确认的取消记录/取消执行槽，不能只查非终态。已确认的取消不因false标记维护失败变回活动。

选择 **T保持到最终会话移除或返回** 的线性化方式，不新增悬空closing布尔：先在T→sessions map→D下核来请求revision/saving/discard/dirty边界，再释放短map/D处理取消，始终保T；拒绝陈旧close不顺带取消任务。U9最终登记须取得T并重新核活动会话/节点，因此不会在关闭释放T后向已移除会话登记。

取消可能推进文档修订。正常app关闭次序：确认取消→U11/U3刷新→保存新的当前修订→最终close。core防御取消若自身产生新dirty，非discard保留会话并返回明确冲突；worker失败后也须重取权威文档/任务并更新缓存，不能永久使用旧revision。不得省略expectedRevision、悄悄保存/丢弃新dirty或把cancel产生的r+1当请求仍是r。明确discard只允许本次授权范围；最终移除前重核当前revision，跟踪仅本次取消造成的增量，其他并行图修改仍冲突。部分任务取消已确认后，后续失败不回滚这些已确认取消，重试继续检查未确认集合。

## 6. 锁、结果身份与媒体

实际锁序为 `T(task table) → P(per task) → sessions map → D(document)`。map仅短查询/最终移除，不持map做fsync或媒体I/O。禁止D→T/map、P→T；config_gate只准备短读，释放后才进T。T/P串行取消和结果提交，首终态发布可在同一D内做可靠性所需I/O，但不承诺fsync恒短，不为任意文档增加全局媒体锁。

每次执行槽/pending保存完整不可变R4身份：taskId、documentId、nodeId、batchIndex、attempt、inputRevision、providerId、adapterId、modelKey、remoteModelId、executionMode、routeCandidateIndex。提交与当前权威活动任务归属比较，不与记录自身作恒等比较，不因布局/视口修订改变就误判输入变化。媒体锁外准备后，T/P→D内再次核会话/节点仍存在及完整身份，再在同一临界区写节点/首终态。首终态Before且仍持同一D时才回滚进入临界区前的**完整文档/会话元数据**；首写发布或D释放后不再回滚，维护失败不得吃掉新图编辑。revision递增先checked_next。

成功顺序仍媒体→节点→任务终态，阶段3不写历史/不承诺跨文件事务。**已发布最终媒体保留**：媒体write_new After为IO_ERROR+STORAGE_WRITE_FAILED，不绑定节点/不报成功，保完整孤儿供阶段4引用保护GC处理。R4拒绝/首终态Before后的清理也仅限独占未发布temp或内存缓冲；最终名发布后没有引用保护就不删。不得加std::fs::remove_file绝对路径旁路或任意删除API。旧契约“删除刚写未引用媒体”收紧为上述边界，不将完整孤儿说成半截媒体。

## 7. 首次装载与恢复

loaded/本进程首次装载完成，与待确认恢复记录分开。首次任务用例可惰性把磁盘queued/running改interrupted并DURABLE写，U11因此可能有I/O/恢复写，必须在后台worker。失败保interrupted+warning，不自动重发；只维护捕获的重启遗留集合，后续查询不得把本进程新建任务再判作遗留。坏表不自动清空。节点已删除时R4丢弃结果、不写节点/任务，保留running的既有边界可以接受，但最终close仍须取消该孤立任务。

## 8. 实施顺序与验收

- M3-P已按主会话固定227源测试、原M1 29与原M3-P 21正确行为探针通过接收，见[实际报告](<../../.local-data/stage3-m3p-fixed-lead-verify-hpmn5eey/report.md>)；不把该准备层接收扩成T1/执行引擎接收。
- M3-T1：任务表严格解析/有界存储、attempt/修剪、候选确认协议、资源准入与故障测试，均为私有模块；同步core契约。先交该层证据，不抢接app/执行或伪造mockReady。
- M3-T2：经T1核验后，接U9–U12、成功型mock/advance、单次执行槽、完整R4、取消/重启/close节点映射和六类结果；公开八方法实际发布后第一时间同步摇光。app命令/推进合并/关闭预取消与权威刷新另卡。
- 开阳独占依赖锁/根配置/统一Cargo与GUI。M3不加网络依赖。**本地mock HTTP协议验证仍属阶段3出口**；外部真实provider/TLS/Keychain不在本批，不能据此将本地协议移阶段4。

必须保留正确行为反例：连续两次After重启不假确认；首Synced后维护失败不回滚；cancel Before保pending、After栅栏及close重试不漏；取消增修订后刷新/保存/关闭可达；U9准备与关闭/删除交错无孤立登记；并发advance/cancel仅一胜者；最多4运行/有限tick/预算分配前拒绝与释放；修剪后attempt仍增/容量不足不丢Unknown；迁移失败后新任务不被误判；A Unknown经B任意写结果不丢；已发布媒体及原引用始终保留。上述均须实际实现后测试，不把静态审查数量计入通过数。

## 9. T1三项实证返工（2026-11-29）

主会话对task_store `b7db2e08f2f44a27e1362221544f709e73dcb949af8358023de8d4e5e8f30704`、task_resources `6b7ed93a3dd564134ce35ae19993d0666220193d754f817db985b74776ff2019`实际运行[四项正确行为探针](<../../.local-data/stage3-m3p-fixed-lead-verify-hpmn5eey/t1_lead_probes.rs>)，1通过/3失败，退出101；[原输出](<../../.local-data/stage3-m3p-fixed-lead-verify-hpmn5eey/t1-lead-tests-v1.stdout.log>)与[失败日志](<../../.local-data/stage3-m3p-fixed-lead-verify-hpmn5eey/t1-lead-tests-v1.stderr.log>)保留。真实FileStorage/ManagedFile，After为实际发布后包装返回，不是断电实验；U9/T2尚未接入，不描述为已上线任务丢失。

1. **T1-R1陈旧候选**：A首次After得到旧Publication；最新完整表加入B并已Synced，再调用旧republish不得删B。只允许精确仍当前的候选重写，或拒绝旧候选并要求从最新完整表重建；串行T锁不能消除同进程顺序旧候选。精确验证/写入仍置于单引擎临界区，不新增跨进程CAS、通用事务或第二份任务表。
2. **T1-R2标记来源封闭**：A确认事实仅授权A的规定warning/version/维护时间变动。marker必须由当前完整表与精确事实生成/验证，不接受调用方夹带B清warning、改业务负载、删记录等未授权差异。即使B业务首次和marker均After，磁盘B仍不得出现未经确认的false；所有其他Unknown保留。拒绝需发生在写入前，不能事后发现。
3. **T1-R3完整负载绑定**：Publication/RecordClaim/ConfirmedFact绑定完整合法业务记录或其不可混淆摘要，不能仅taskId/key/attempt/version/state少数字段。相同stamp但不同合法inputRevision须拒绝；provider/adapter/model/execution/deadline等其他业务字段同样不能借用旧确认。marker仅有明确允许的维护差异，不能成为换业务负载的通道。

保留原第4项正向：从最新完整表重新发布A可以确认A，并保B及其Unknown。原探针正确行为期望不得放宽；若私有API为封闭来源而调整，仅适配构造/调用形状并同时保存原版与差异，不能删除旧场景。补陈旧marker/漏记录/同stamp其他业务字段改变及合法仅A标记的反例与正向，配Before/After原日志。M3-P代码保持不变；T1修后交固定SHA和资源账本既有回归，主会话复验接收后才放T2。UI四项core接口提案仍只读，不在本卡扩大实现。

## 10. T1-R4业务发布候选来源封闭（2026-11-29主会话复验）

task_store修后`2b40d19749e450f9d18e8a6fce19d2e8db5cc99c499507fd46391f58830a55ac`已主会话实跑：231源、原M1 29、原M3-P 21、原T1四项全过；原三项定点修复按固定范围接收。另[新增十项](<../../.local-data/stage3-t1-fix-lead-verify-a711j15t/sources/t1_extra_probes.rs>)8过2失败/退出101，完整[报告](<../../.local-data/stage3-t1-fix-lead-verify-a711j15t/report.md>)与原输出保留，T1整体仍未接收。

剩余同一个入口缺口：publish_business只校claims内行，未封闭整表来源。R4a为A首次Synced、B首次After，合法B warning=false/version+1夹带到只声明A的业务写，再After后磁盘B已false；R4b为A旧表After、最新表加B After，再以旧表业务发布A，磁盘B消失。均为真实隔离FileStorage，无并发/第二进程/无效行；After为实际发布后受控返回，不称物理断电。

本卡只要求：业务候选从最新完整表封闭生成/校验，未声明记录不得被夹改或漏掉，所有其他Unknown与最高代次代表保持。需要清warning必须有该完整事实的精确确认，或拆成marker维护；删除仅允许按既定安全修剪（已确认旧终态且同key更高代表）核准。不接受只校claims、只守republish/marker却可从业务入口重演；非法旧候选可在写前拒绝。仍为单引擎T临界区，不新增通用事务、跨进程CAS或第二表。

保原四项及本轮新增八项正向（陈旧marker拒绝、合法仅A维护Before/After/精确重写、全payload route绑定、资源账本256MiB边界/repair计数、最高attempt保留）。新增两条正确期望不能放宽；若私有构造封闭而需适配调用，仅调形状，保场景/期望与原版。继续只修T1私有层及对应契约，不动已接M3-P/app/依赖，不启T2或UI四项接口。

## 11. T1最终接收与T2实施放行（2026-11-29）

§9–§10保留为修前历史。主会话固定task_store `e501dab1d1869dad28d5c0431c374aef7bf388798645fece566e91caedb776a5`，75输入/六direct依赖稳定；233源测试、原T1四项＋十项、原M1 29、原M3-P 21全部正确通过，未改原断言，见[最终复验](<../../.local-data/stage3-t1-final-lead-veh4s5kz/report.md>)。同一新树统一fmt/严格Clippy/core233＋app152＝385测试/release通过且162保护文件含八份app资产稳定，见[统一报告](<../../.local-data/stage3-ui-r1-t1-integration-lead-p67mj7da/report.md>)。**T1私有内部层按已证范围正式接收，放行T2；不代表任务引擎或阶段3已完成。**

天玑现在仅实施§1–§8已经冻结的T2：六任务用例＋mock构造/advance八方法与success-only MockTaskBackend公开重导出、私有引擎/执行槽、真实U9准备与准入/登记、推进、完整R4、取消/repair、启动遗留恢复、close集成与有限确认维护。公共DTO形状不改，实际新增公开面和app需消费的精确签名交付时同步，不抢改app。

仍须满足：4 running/16驻留/256MiB/读取前70MiB；单180000ms deadline；T→P→map→D锁序；cancel Before保pending、After立即栅栏；首终态/marker分离；U9最终重查会话；取消增修订后权威刷新/保存/close；重启不重发；坏表不重置；媒体发布后不unlink。publish_business/republish冲突从最新全表重建，不循环重放旧候选；清warning用精确事实marker。新行的attempt/容量/幂等与首次warning候选由U9保证，不能把私有发布层的来源校验当提交用例已验。

保M1/M3-P/T1全部正向，实际故障注入覆盖六类结果/连续After/维护失败/并发advance-cancel/关闭和删除交错/容量拒绝与资源释放/重启只处理捕获遗留。故障后端保持crate私有或cfg(test)，不设UI/环境场景开关、不加网络依赖、不读取Keychain或收费AI。仅core及对应core-contracts归属，根依赖/锁/Cargo/GUI仍由开阳独占。app驱动合并tick/任务UI等八方法真正发布后另卡；本地mock HTTP仍是阶段3后续硬门，UI四项新core接口保持未放行。

## 12. T2首次交付独立复验返工（2026-11-29）

八方法签名已实际发布并同步摇光，但实现尚未接收，app任务接线暂不放行。主会话固定api `b8748f8409562cc7072dc2b2f91c052e7f875f947279362e80fb45a1c34efe49`、engine `37d68e3215a8256f84cc0507d25c5649288aa023ca3d4c7394d5979d1ae9174c`，统一fmt/严格Clippy/core250＋app154＝404/release全部通过，163输入稳定；原T1四项＋十项、M1 29、M3-P 21全部通过。新正确行为探针三次分别1过6失败、0过3失败、0过1失败，均退出101；共11项不是一次合并运行。见[主会话报告与原源码/日志](<../../.local-data/stage3-t2-ui-fixed-lead-20261129-r1/report.md>)。这些是实际隔离FileStorage与公开图操作受控交错，不是GUI用户丢数据或物理断电实验。

天玑只修T2 core及对应core契约，按以下十项正确期望收口，保全部已通过正向，不放宽原断言：

1. **R1 pending/资源**：首次终态Before必须保原不可变pending、其原媒体发布状态和完整会话快照；重试提交同一结果，不重新Produce，不重复发布已存在最终名。任何移出slot后的错误路径都必须归还slot或按已生效终态释放，禁止资源账本留PendingResult而执行槽消失。分配结果Vec前先获预算，账本拒绝不得先分配或丢slot。已发布媒体继续不unlink。
2. **R2 已确认事实与marker分离**：取消业务Synced随后marker Before，U10重试仍须幂等成功，刷新/保存后close可达。优先在引擎私有状态保存精确已确认事实与待marker责任，warning不作唯一业务确认依据；也可用等价封闭状态机，但不改公共DTO/schema、不靠重发业务确认。首次Synced后的标记维护失败不能把queued/U12/终态变回未知业务事实。
3. **R3 最新整表与公平确认**：A Unknown后B正常写入改变整表，A确认须从最新完整表封闭重建并保B及所有Unknown，不循环确认永不匹配的旧Publication。退避是否到期在选择动作前判断；未到期或本次未确认不能让最老A永久饿死B。每次确认次数仍有限，保1s–30s退避。
4. **R4 重启终态Unknown**：首次加载也要为Cancelled/Succeeded/Failed/Interrupted的warning行重建保守确认/marker责任；不能要求上个CoreApp的进程内receipt。不启动适配器、不重发；未确认取消可恢复确认并完成close，遗留集合仍只捕获一次。
5. **R5 单次业务写预算**：一次advance最多一项任务表业务发布及该项有限维护，最多检查/推进4任务且各最多一phase；其余留下一次。不能把四个Start/Commit的完整表DURABLE写都放同一次。正常4 running与pending计数上限不变。
6. **R6 节点生命周期/完整R4**：pending产出后删除并用同ID重建节点，旧结果不得写新节点。U9最终登记还须核原活动会话/目标image类型与节点生命周期，而非只核同名ID存在；结果提交必须对保存的完整不可变执行身份与当前权威归属逐字段核对。采用私有代次/令牌或等价封闭身份，不新增公共DTO字段，不禁止既有合法图操作，不用布局修订粗暴拒绝全部旧结果。
7. **R7 U12再次After**：磁盘started=true与内存同version强行改false不能共用一张可发布表。区分精确已发布候选与对外repair/执行许可状态，A仍保原taskId/attempt/deadline、repairRequired且不可执行，B独立正常提交/启动/终态仍可发布。不能通过削弱T1未声明行来源校验解决。
8. **R8 已发布running不可内存回退**：queued目标删除后启动，不得running已Synced却只把内存退queued旧version。目标失效要在发布前拒绝，或保已发布权威状态并保持孤立任务可取消；任何After/已发布分支也不能回滚已生效事实。close最终仍能取消该任务。
9. **R9 close精确修订**：删除目标的任务不产生取消节点修订，close(discard,r)期间另一正常图编辑r+1必须冲突并保会话。用本次取消实际产生的修订转换逐步核验，不用active_count作为可吸收增量上限。明确discard授权不覆盖并行新编辑；保存/关闭的expectedRevision门不省略。
10. **R10 准入deadline/单调时间**：资源准入即固定180000ms deadline，准备期间超过deadline后不得再获180秒。执行/确认退避使用可注入单调时钟，生产可复用std::time::Instant；UTC仅持久化展示，不以SystemTime/RFC3339解析充当单调时钟。修复/排队/确认重试不续时，pending截止前产出后可迟交但不重执行。

可分两批交付：先R1–R4/R7的确认与资源状态，再R5/R6/R8–R10的驱动/身份/关闭/时间；每批固定SHA及原正确期望复跑，未复验不算整T2接收。继续保六类结果、并发advance-cancel、准备与close/delete交错、容量拒绝释放、坏表不重置及原M1/M3-P/T1。根依赖/锁、app、Cargo和GUI仍不在天玑修改范围；本地mock HTTP后续卡及四项UI core扩展未放行。本轮旧404构建和无GUI事实不得倒填修后通过。

## 13. 原11项通过后的确认事实与repair收口（2026-11-29）

主会话固定api `25580d3623fa747350112c01d565fbbd38cbcac867b259dd103941334f094f0e`、engine `3218993be138f12120d19a60edc85c3930c2892120015994ef94537a1ceb2c95`、store `dbe960dd287352952b0defea5c5764c640bcd1f35643bb5e2579a3a0863d0835`、runtime `ea3dce02592136465d975c0557ae797c38cf6331ab41ce33ecf25311431bf7c9`。统一fmt/严格Clippy/404/release全过，原三份探针逐字不变，本轮实际合并11/11正确通过；T1四＋十、M1 29、M3-P 21、UI C1/C2也全过。原操作链修复按此事实记录，不扩为整个R2/R6或T2接收。新增五项1过4失败、事实绑定两项0过2失败，均101，详见[固定报告与源码/日志](<../../.local-data/stage3-t2-fix-final-lead-20261129-r1/report.md>)。

天玑仅收以下六处，不改公共DTO/签名、根配置/锁、app或T1未声明行来源保护；保原11及全部旧正向：

1. **S1完整事实授权**：repair业务Synced/marker Before之后的取消首次After，不得继承旧repair的business_confirmed=true。新确认只允许继承完整同一事实，而非同taskId。主会话已实证确认调用0次、Cancelled磁盘warning=false。优先区分PendingFact与真正ConfirmedFact，只有业务Synced或精确当前file+dir确认才升级；不让from_warning_record/claimed_facts直接制造可清warning的ConfirmedFact，也不只靠注释要求调用者自觉。连续After/确认失败时false不得先行发布。
2. **S2终态压倒repair投影**：取消/其他终态一旦发布，旧repair_overrides立即失效；U11必须返回权威Cancelled等新事实。U12先核权威仍为Queued待repair且原执行许可未被取消，不得确认取消事实后又mark_repair_node_queued。主会话链已出现U11 Queued、U12返回Cancelled/repaired=true而节点Queued；此路径必须拒绝或幂等，不复活节点。
3. **S3持续marker失败不否定已确认取消**：业务已确认时，第二次/多次marker Before仍须U10幂等成功，保marker维护责任，刷新保存后允许安全close。未确认取消仍IO_ERROR且不假报Synced；不能无条件忽略所有marker/confirm错误来混淆两类事实。
4. **S4repair所有节点回写也核归属**：mark_repair_node_queued与正常/迟到修复回调均核原执行槽节点代次、原会话及当前任务归属。删除后同ID重建image，repair不能给新节点写Queued/batchId或增加revision；只在Start/Commit拒旧令牌不够。保合法登记After→repair→单次执行正向。
5. **S5全调用确认预算**：一次advance最多一次确认尝试及同项有限marker维护，不能四条到期Unknown一次四confirm＋四整表marker。保最多一项业务写/4running/pending和公平；确认未到期或失败不得堵后续可运行任务。该预算不能只统计Start/Commit/Timeout。
6. **S6维护错误可见**：实际到期确认读取/confirm/marker失败不能变成Ok([])。可在本次剩余允许动作中推进B并保首个错误，最终明确返回DesktopError，app另卡按错误重取U11/U3；不新增公开返回DTO、不恢复旧A饿死B。原“确认不饿死后续B”新正向必须保留。

另两条来自本轮只读审查，尚未动态实证，不计六失败：①U9准备暂停期间close并重开同documentId，节点token没有会话代次，需核原活动会话身份而非只按ID重取；②较早四条已失效Queued反复占每次四动作，可能饿死后续正常任务。修复时补正确期望探针；不把静态推导写成已运行失败。将本轮确认布尔跨事实复用与private ConfirmedFact权限一道收口，不能以绕过来源校验/清warning解决。

修后交固定源码及对应core契约，完整复跑原11、原T1/M1/M3-P和本轮5＋2；保本轮原断言与工装身份。根依赖/锁/Cargo/GUI仍由开阳独占，app任务接线与本地mock HTTP另卡未放行，阶段3不pass。

## 14. §13原18＋2通过后的两个窄点（2026-11-29）

主会话固定api `ef966d87cd4cb2ef00528da7c867368e65d6b42affa21d2a17f14a976f50d470`、engine `59f019a63ca7fd31fe5658a381a3698b451a788d630fd8d9a9a2a6058b01aedb`、store `466eaed96de15408be9b592418038c2d643df056c11fa6e850517fa378a51c12`，163输入稳定，fmt/严格Clippy/404/release均过。原五份主会话探针逐字保留，本轮合并18/18过；另经主会话读审/独立运行的作者会话重开与四失效queued边界2/2过。原T1四＋十/M1 29/M3-P21/UI C1/C2均过。见[主会话完整报告](<../../.local-data/stage3-t2-fix2-lead-20261129-r1/report.md>)。六处修正按这些实际路径接收，但以下两个组合尚未关闭，T2整体未接收。

1. **确认预算只禁止再确认，不能结束全部动作选择。** 新[正确期望探针](<../../.local-data/stage3-t2-fix2-lead-20261129-r1/confirmation_budget_fairness.rs>)实际0过1失败/101：两条较早Unknown A1/A2同时到期，A1确认失败后一次确认额度已用，选择器仍返回A2，外层直接break，后续B仍Queued，剩余非确认动作额度未用。保持最多一次确认/一项业务写/四任务与首错误返回，把allow_confirmation或等价预算传入选择器；花完额度后跳过后续确认候选，继续找合法Start/Produce等动作。保原单Unknown＋B的正向和全部18＋2，不增加fsync上限。此样本只证明本次调用停止B，不能说已实证永久饥饿。
2. **repair令牌检查与节点写入同一D临界区。** 现mark_repair_node_queued在取得D前核token；公开图操作只持D并D→token更新代次，可在检查和D之间删除/同ID重建image，新节点空batchId仍可能被写旧Queued。本项为明确源码/锁序推导，未记作动态失败；本轮窄审k_3042d0独立确认。最小修改为取得原会话D后核token/类型/归属并保持D完成写入，遵守D→token短读；禁止持token锁等待D。保正常repair、不改公共DTO/签名或增加通用事务。顺序重建后repair的旧通过不能代替此并发边界。

天玑仅修这两处及必要的对应core契约，交固定SHA、原18/作者两边界/原T1/M1/M3-P及新公平探针结果；若补可控并发测试，写清调度证据与生产前缀，不改正确期望或虚构已跑。根依赖/锁/Cargo、app与GUI仍不动；本地mock HTTP、app任务接线及四项core UI扩展仍另卡。既有通过不反复扩大新功能，修后由开阳再固定复验。

## 15. T2 core主会话接收（2026-11-30）

固定api `4d4f18854bf31381910cf4e2b4c3943179ddb008033c3adda9409a41ec45f3bb`，engine59f019a6/store466eaed9/runtime ea3dce02未变。主会话独立统一fmt/严格Clippy/core250＋app154＝404/release全部exit0，163输入含八资产逐命令稳定；原T2五份叶探针正确期望不变，18/18、另两条边界2/2、新双Unknown确认预算公平1/1分别通过；原T1四＋十/M1 29/M3-P21/UI C1/C2均过，见[完整报告与原命令/日志](<../../.local-data/stage3-t2-ui-fix3-lead-r1/report.md>)。

源码确认一次确认额度传入选择器，耗尽后只跳Confirm仍可启动B并末尾返回首错误；repair取得D后核token/类型/归属，持同D写Queued，锁序D→token。后者以明确源码/锁序修复接收，未伪造新增动态并发测试。**T2 core按这些已证范围接收**；§1八方法与success-only构造可作为下一批app接线的稳定基线，公共DTO形状不变。语义Before/After不是物理断电，源测试/探针不是可见GUI或真实网络证明。源码已证正向不再无理由返工。

app worker合并tick、任务投影/取消/repair和close预取消→U11/U3刷新→保存→精确revision最终close仍需独立实施卡；先收UI卡§11清理重试路径，暂不在本轮UI返工顺带接任务。root依赖/锁/Cargo/采证窗口仍由开阳独占，真实provider/TLS/Keychain、视频恢复和四项core UI扩展仍未放行。

## 16. 本地mock HTTP协议方案卡（天玑，仅私有设计）

T2接收后现在放行**私有可审方案与协议样例**，不直接改共享core或新增依赖。交新的.local-data独立目录；不得覆盖旧证据，不启动服务或Cargo/GUI。目标仍是阶段3真实本地HTTP请求/响应与错误映射，不把当前MockScenario枚举当网络验收。

至少比较两种可落地路线：①复用当前显式advance/不可变PreparedImageTask，给测试组合边界注入本地transport；②单独协议adapter/fixture驱动，再以同一状态机接收结果。逐项给现有源码落点、成本、如何保证实际走wire/同字节发送与响应校验；拒绝只测自造状态枚举/解析器而没有真实HTTP字节往返，也不为测试写通用生产HTTP栈。推荐方案须说明替代路线、回退办法和预计改动文件，开阳冻结后再实现。

协议方案必须覆盖：

- 只绑定127.0.0.1临时端口的合成fixture，不外网、不读真实Keychain、不收费；监听权限若受沙箱拒绝按原拒绝停并报，不换通道绕过。server只在显式测试进程运行，不在产品启动时监听、不加环境故障选择器。
- 给具体method/path/header/body、响应状态/content-type/长度/PNG字节与请求计数；只用合成假token，生产日志不带密钥/正文/完整URL。参考媒体使用准备工厂持有的同Arc字节，不重读真实文件或让app造摘要。
- 成功PNG、401鉴权、参数拒绝、截止超时、断连/网络、DNS分别如何产生真实可核证据。loopback IP本身不会DNS解析，不能用HTTP错误冒充DNS；若采用受控resolver，明确其仅为resolver边界而非公网DNS实测。六类结果不要把同一路径不同标签算六条wire验证。
- redirect、非loopback/非法URL、超长或错误content-length/chunk边界、错误媒体类型/魔数与超限响应按既有边界拒绝；若首批不支持chunked/redirect则明确拒绝，无外部下载。不可用Content-Length声明代替实际有界读取。
- 保180000ms单调deadline不续时、16槽/4running/256MiB/分配前预算和完整R4。网络不得在T/P/map/D/config锁内阻塞；迟到结果继续通过原取消栅栏/节点代次；不把阻塞transport直接放进advance后让cancel卡住。设计执行/完成分离与取消途径，说明测试线程/进程生命周期和有界join，不能在core暗加运行时/线程。
- 保任务表、ConfirmedFact、repair、cancel/close/restart无重发等T2全部正向；公共DTO/CoreAppConfig/已发布八签名优先不变。若确需新增窄测试注入边界，先列精确签名、可见性和生产不可达保证，不自行发布。

同一交付同步core-contracts中与T2已接实现冲突的状态说明，仅纠正文档口径；不借此改领域/存储实现。验收为方案/样例完整可审，**不算HTTP已实现或阶段3通过**。

## 17. 本地HTTP五项裁决与实施放行（2026-11-30）

作者[方案/协议/落点与15样例](<../../.local-data/stage3-mock-http-design-tianji-r1/report.md>)已由主会话读审，core文档状态纠正按范围接收；没有实现或socket执行。选A测试专用transport＋原advance/Commit；同批JSON和multipart/有序参考图；raw image/png成功；DNS仅受控resolver边界、0 socket；超时用同一注入单调clock＋真实socket组合而非墙钟180秒。B保设计备选，不同时实现或擅自切换。

原方案先Vec后预算、取消后线程持Arc却释账、无超时join/drop listener的收尾，以及选择器漏transport启动/先判截止再取完成五个边界尚未实现；窄审k_5a956e和主会话源码核实一致，均静态不计实测失败。现在按[本地HTTP实施契约](<mock-http-contract.md>)放行天玑：接收前封闭ReceiveLease；取消栅栏立即生效但资源Retired清退确认后才释放；同一mailbox完成/截止仲裁与选择器启动/完成入口；实际有界线程/监督进程收尾。不能用旧Success(Vec)签名或未预算transport_result绕过。

允许仅必要cfg(test)私有接点、api/task_engine/task_resources及新私有测试模块/工装/对应core文档；八公共签名、DTO/CoreAppConfig、任务表/ConfirmedFact、原T2生产mock行为、根依赖/锁不变。不在产品启动监听、建网络线程或设故障环境开关。天玑可rustc编译及跑不启socket的受控原回归，HTTP监听/实际socket用例/Cargo/GUI仍由开阳独占。先H1 lease/mailbox/清退，再H2私有fixture与实际wire；可一份固定候选交付，必须保原18/另2/公平1、T1四＋十/M1 29/M3-P21。实施卡的完整正确期望与边界优先于原方案。

app另由摇光按[app任务A卡](<app-task-contract.md>)接后台单在途驱动/权威投影，不改core；生成入口/关闭预取消B批另卡。本地HTTP、可见任务闭环与原版UI硬门仍在阶段3，**不因方案冻结而通过阶段**。

## 18. H1/H2实际复验状态（2026-11-30）

固定api687004b7/engineb03a2e97/resources1d5ed62e/transportd8fdf6ef，166输入稳定；411源测试/release和原18/另2/公平1、T1四＋十/M1 29/M3-P21/C1C2全过，fmt1/严格Clippy101不通过。实际socket五组分别2组过/3组失败，JSON/multipart成功都Failed，ShortBody误分连接关闭；组合中未执行后续分支不记过。新增正常完成Retired正确期望0/1/101，任务Succeeded仍留1驻留/1running/67字节/1retiring。见[主会话报告](<../../.local-data/stage3-h1-app-a-lead-r1/report.md>)。

T2原接收与H1已证正向保持；**H1/H2不接收**。天玑仅按[HTTP卡§8](<mock-http-contract.md>)收清退回执生命周期/容量、真实消息读取/短IO/计数时序与core四项Clippy/cfg口径。析构/Vec容量/短写为静态边界，不计新增动态失败；补原卡正确证据，不扩新功能。app A另卡保合法前置70真，但补链两实证错误与app质量门仍未过。阶段3继续未通过，不接B或四项core UI扩展。

## 19. H1首修复验与app A接收（2026-11-30）

新固定api c9bda301/engine cd69a1cd/resources8c90940d/transportde4d6581，主会话fmt/严格Clippy/413源测/release及原18/另2/公平1/T1四＋十/M1 29/M3-P21/C1C2全过，166输入稳。原Retired反例原样1/1过，回执丢失修复按此接收。HTTP作者16场景先14过2工装错；只修JSON不同长度切片断言与timeout多一次advance合法启动后，主会话V2的16场景各独立进程全过。见[完整报告](<../../.local-data/stage3-h1-app-a-fix-lead-r1/report.md>)。

H1/H2仍不整体接收：主会话新增五个原协议正确期望均失败（非法status/media/非close连接被接受、完整header后0字节短body错类）；静态峰值暂存总和仍未被lease覆盖，Commit重取T后本地pending/slot可能在释账和T解锁后才drop。仅按[HTTP卡§9](<mock-http-contract.md>)收这些原边界及原短IO/反复清退缺证，静态不计额外动态失败，保已过全部正向/公共八方法/DTO/CoreAppConfig/依赖与锁。

app A已主会话隐藏76/76＋统一质量门接收后台驱动/投影范围，非生成/关闭预取消完整闭环；摇光只先按[app卡§8](<app-task-contract.md>)交B设计，不改生产源。阶段3未通过，四项core UI扩展仍不放行。

## 20. 第三候选资源修复/实际HTTP与B身份裁决（2026-11-30）

api9fe04edb、其余engine/resources/transport不变，166稳、fmt/严格Clippy/413/release/全部原回归/Retired1/1过。Commit本地pending/slot持T先drop后释账修复、前次五协议反例按已证范围接收。实际H2合法前置24场景22过2失败；只观察诊断确认server忽略50ms write_all WouldBlock导致响应327212/590451截断，client正确拒绝；server read_request短超时直接退出使断连parsed计数不稳定。慢peer成功未观察到客户端write超时分支，不能报已证。仅按[HTTP卡§10](<mock-http-contract.md>)返fixture短读/短写与实际分支计数，core无需为测试壳失败回退，H1/H2整体仍未接收。见[报告](<../../.local-data/stage3-h1-r3-b-design-lead-r1/report.md>)。

B只放[私有命令/worker B1a-I卡](<app-generation-b1-contract.md>)，不扩core。单图单结果节点可用batch_index=0，节点身份区分多图；0–3不是重试槽，终态再提交由core next_attempt新taskId。U9操作错误不等于未登记/节点Failed，U10 After业务Cancelled不等于已确认、marker warning也不必阻断合法U10成功；物理退休不是公共Running。B3仍原顺序，Home非破坏。阶段3未通过，A原接收和四项core UI扩展未批边界保持。

## 21. H1/H2固定实测接收与B1a-I局部返修（2026-11-30）

core api9fe04edb/engine/resources/transport不变，168输入稳、fmt/严格Clippy/413/release及全部原回归全过。主会话合法前置/正确断言固定副本H2实际24场景各自exit0，真实慢write超时2次/单请求20,008,951字节无重发、慢read超时1次/完整大响应/预算归零、断连parsed1与取消清退均过。**H1/H2测试专用范围按[HTTP卡§11](<mock-http-contract.md>)及固定fixture aefe2d40接收**；作者原a6b3d7cc工装尚须同步JSON/start/断言位置，不把原run.sh说成已全过，不再重改生产core。DNS/clock/真实provider边界不扩。见[报告](<../../.local-data/stage3-h2-r4-b1a-i-lead-r1/report.md>)。

B1a-I真实worker原40过、补充42为40真2假，仅按[B1卡§5](<app-generation-b1-contract.md>)修设置目标类型及全批全局尺寸前置，不改core公共八方法/DTO/锁。view空匹配编译例外允许，原A保持，B1a-II仍不启。阶段3未过。

## 22. HTTP同步收口及I全局尺寸投影例外（2026-11-30）

主会话worker572475af，168稳、fmt/严格Clippy/413/release及原T2/T1/M1/M3-P/C1C2全过；core生产本轮未变。原40/主会话42/作者42均通过。新增全局合法尺寸补测44为43真1假：app模板支持并集漏1152x2048，同值core建图成功。只按[B1卡§6](<app-generation-b1-contract.md>)批准现有get_model_catalog快照新增准确image_generation_sizes只读字段，core先发布、app消费；这是唯一DTO加法例外，不改任务八方法/CoreAppConfig/资源账本/磁盘格式/锁，不扩U9资格。I整体仍未接收，II/B2/B3不启。

HTTP作者r5同步报告与源码不符已纠正，r6 e511501e经主会话不改断言/前置地独立24/24复验，真实write超时4次、精确单请求20,008,951字节，read超时1次，资源归零。按[HTTP卡§12](<mock-http-contract.md>)收口同步，不重开client/server、不扩真实provider/TLS/Keychain。原Retired独立叶因core未变引用§9.50记录，不补造新执行；[完整报告](<../../.local-data/stage3-b1a-i-fix-lead-r1/report.md>)。阶段3未过。

## 23. I准确目录接收与II任务编排约束（2026-11-30）

§9.53 api254e2d20/worker74af1546，目录结果唯一只读加法与消费经主会话168稳、四质量/413、全部原回归与原Retired新编译执行1/1过。独立新core rlib供原40/主会话42/两版44全过，准确全局尺寸1152x2048不误拒、原值保留且I不提前提交任务；[最终报告](<../../.local-data/stage3-b1a-i-catalog-final-lead-r1/report.md>)。按[B1卡§7](<app-generation-b1-contract.md>)接I；任务八方法/引擎/资源/落盘/锁未变，HTTP24接收复用而非本轮新执行。

只按[II卡](<app-generation-b1a-ii-contract.md>)放app单意图原入口→只ready逐个U9；Unknown/U11/U3失败停止未投，不改TaskSnapshot/假Failed/重放。破坏导航仅停未投并保已受理事实；Home不取消，B2/B3取消repair/预取消close未放，不以无活动行替代U10确认。无新core方法/配置字段/环境故障开关/真实provider；II未接收，阶段3未过。

## 24. II首轮入口编排返修，不回退已接引擎（2026-11-30）

§9.54 core不变，169稳、417/四质量/全部原回归过；实际worker46/46（I原40/L1–L4＋逐行U9 1/4节点成功媒体）保持。原隐藏工装前置漏登记已隔离，合法9/9；补充Editor/状态/helper正确期望17为10真7假，只按[II卡§8](<app-generation-b1a-ii-contract.md>)返app配置事件owner路由/失败资格、匹配批次Failed不死锁、导航准入后拒新、首prompt fallback及迟到部分错误。操作错误/Unknown不代表节点Failed，已有U9/资源/取消语义未变，不返core。

补app→core两参考顺序/字节证据或精确现有观测阻塞，不为工装新增生产API。本节为§9.54历史记录，当前以§25为准。

## 25. II五组业务与参考组合证明收口，任务取消边界不扩（§9.55）

core/worker/八方法/锁/落盘不变，仅app view/generation修五组。169稳、420/四质量/原回归/worker46，原17/独立32/纠正22全过；配置正负恢复为合法受控Editor回包，不称物理U13故障。L1入口载荷＋L2实际命令→同一execute→core摘要差分10/10＋本轮core字节/read-once原叶组合证明接收，不冒称单条端到端原始字节或worker_loop调度已测，不增API。HTTP24/Retired1沿原实际范围复用未新跑。[报告](<../../.local-data/stage3-b1a-ii-fix-lead-r1/report.md>)。

新可见PID3128实际两条mock任务由鼠标/Space分别发起，权威Succeeded/batch0/真实媒体并落盘，不能替代取消/repair/预取消关闭。本节为§9.55历史记录，当前以§26为准。

## 26. 默认候选资格差分不返core，引擎接收边界保持（§9.56）

core/worker/任务八方法不变，view e33a8ccb的169稳/422/四质量/原回归/worker46/隐藏32与22/参考10通过。新真实配置/图/U9差分7项5真2假：core对默认gpt-image-1.5→doubao/exact2048正确选择候选1、Queued/size原样，app首模板预检却误拒；显式provider禁用时app预检误放、core正确拒绝PROVIDER_NOT_CONFIGURED，未造Queued。这里是提交前按候选/输入资格选择，不是网络失败后降级，不改显式不替换/鉴权不降级规则。[实际报告](<../../.local-data/stage3-b1a-ii-ui-fix-lead-r1/report.md>)。

只按[II卡§11](<app-generation-b1a-ii-contract.md>)定点改app资格/展示与UI度量/输入frame，默认request仍None、真实provider/model/index仍以core为准，不增API/第二路由权威/任务表。原H1H2/Retired复用已接未新跑。新GUI PID6521两mock成功但Input裁切未收，GUI-15不是OS关闭；B2取消repair/B3预取消close/B1b未放，阶段3未过。本节为§9.56历史，最新以§27为准。

## 27. app默认/显式资格已收口，不返已接任务引擎（§9.57）

core/worker/八方法/根锁/落盘未变；app view0aea5750/generation9896864c经主会话169稳、425/四质量/原回归/worker46/独立32/纠正22/扩展R2 46/参考10全过，原三度量3/3、七路由7/7。真实U14/U13/图/U9默认None/exact2048取core候选1且尺寸原样，app预检不再误拒；禁用显式provider时app建图前拒绝，core原PROVIDER_NOT_CONFIGURED正向保持。扩展Editor同回调配置确认→新鲜U11/U3/唯一batch与负向零batch/U9过，不把helper当任务受理，不把受控错误当物理I/O。[独立报告](<../../.local-data/stage3-b1a-ii-11-lead-r1/report.md>)。

新GUI PID10738/CG5971实际当前系统中文上屏保存、62%真实连线与一次Mock任务Succeeded/媒体落盘；原生多行输入末行caret仍被父frame裁、端口外半圆裁、disabled picker静态误标只按[II卡§12](<app-generation-b1a-ii-contract.md>)返app渲染/展示。默认/显式资格、I/A/原五组/H1H2继续接收，参考仍组合级别/HTTP24和Retired1未新跑，不扩API或任务事实。12jobs/四隐藏全收，GUI SIGTERM/-15不当OS关闭；B2取消repair/B3预取消close/B1b仍未放，完整关闭重开/阶段3未过。本节为§9.57历史，当前以§28为准。

## 28. 输入高度问题不返任务层，转私有渲染接缝证明（§9.58）

core/worker/八方法/根锁/磁盘不变，仅view87de14d6变；169稳、425/四质量/原回归/真实worker46/原32＋Q-I扩展46/度量3/路由7/参考10新跑全过。HTTP24/Retired1及参考组合范围不扩。默认note八行内部滚动、端口完整外圆与picker禁用分支按有限范围接收，默认prompt新GUI100%仍因漏footer预算裁末行caret；不是任务故障，不返已接core/I/A/H1H2/默认显式资格。[报告](<../../.local-data/stage3-b1a-ii-12-lead-r1/report.md>)。

只按[II卡§13](<app-generation-b1a-ii-contract.md>)先做原TextInput同Entity/原Render根运行期限高＋grid的私有布局原型，源码接缝不是已跑证明，不改vendor/锁或加core API。新GUI16144/6189的111命令10图已SIGTERM/-15收尾，十jobs/一隐藏已收；本轮未新跑生成/IME/关闭重开，不倒填旧窗口。B2/B3/B1b未放，完整取消repair/保存关闭重开/阶段3未过。本节为§9.58历史，最新以§29为准。

## 29. 私有输入工装重入不返任务层（§9.59）

生产core/worker/flow/generation/view/根锁与§9.58相同；169保护项/11布局API源/四extern稳定。首次私有原型独立编译0，hidden因持根Entity跨draw而SIGABRT/-6，实际检查输出0/summary缺失，尚无adapter几何结论；两PID已收，无socket/可见GUI。[报告](<../../.local-data/stage3-b1a-ii-input-layout-lead-r1/report.md>)。

只按[II卡§14](<app-generation-b1a-ii-contract.md>)返私有布局工装调度与测量门，不改任务事实/API/磁盘或vendor/锁，原core/I/A/H1H2/资格不返。§9.58生产425/质量/原回归及HTTP/参考/Retired仅保原范围，本轮未重跑。B2/B3/B1b未放，完整取消repair/保存关闭重开/阶段3未过。




