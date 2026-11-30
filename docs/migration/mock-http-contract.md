# 阶段3 本地 mock HTTP 实施契约

2026-11-30，开阳技术裁决。基于[天玑私有方案](<../../.local-data/stage3-mock-http-design-tianji-r1/report.md>)及主会话只读审查。**冻结以下选择，放行天玑限定实现；方案不是HTTP验收，阶段3未通过。** T2 core基线api4d4f1885/engine59f019a6/store466eaed9，公共八方法/DTO/CoreAppConfig不变，真实provider/TLS/Keychain仍不放行。

## 1. 五项裁决和备选

| 项 | 裁决 | 理由与边界 |
|---|---|---|
| 路线 | A：测试专用transport注入＋原advance/Commit | 复用同一任务表/节点/取消/R4。允许cfg(test)私有字段/构造器；不在产品启服务、建线程或引入运行时。B外部adapter＋结果入口保留为设计备选，但不同时实现，A若不能守预算/取消先交具体阻塞，不擅自改B。 |
| 参考图 | 同批必须覆盖无参考图JSON与有参考图multipart | 阶段3必须证明准备工厂校验的同Arc字节实际发送；至少单图与有序多图，稳定去重/上限沿用准备层。不把参考图永久留后续。 |
| 成功响应 | fixture-local raw image/png | 避免本地协议测试引入base64解码或生产协议扩展；完整有界字节经现有probe、pending与Commit。不称OpenAI/APIMart真协议兼容。 |
| DNS | 接受受控resolver边界作为六类之一 | 明确0 socket、非公网DNS实测；不称六类都走HTTP。其他成功/401/400/超时/断连必须实际socket往返。非法外部URL在resolver前拒绝，resolver故障从明确测试构造入口注入，不放宽URL白名单。 |
| 超时 | 同一注入单调时钟推进＋真实保持连接socket | 证deadline状态机与真实连接组合，不等待墙钟180秒，不伪称墙钟实测。socket短IO期限仅为执行/收尾保护，不重开业务180000ms。 |

A比B多少量私有状态，但能把结果接到已接Commit并守同一事实；B入口易变成手工灌结果，故只作备选。回退为撤下cfg(test) transport改动恢复固定T2，保旧probe/锁/原实现，不修改存储格式/提交历史。

## 2. 必须纠正的方案落点

以下均为**静态方案缺口**，不是HTTP动态失败；只读k_5a956e与主会话核实一致：

1. 原Success(Vec)后再produce_pending_result、拒绝后保transport_result会先持有未预算响应；必须**分配/接收前**预留。
2. cancel删slot后线程/队列仍持参考Arc/响应时，原release_task不能当已物理释放；需要清退所有权与确认，防重复取消准入使真实内存超过账本。
3. 标准JoinHandle::join无超时参数；drop另一个listener句柄不能唤醒所有阻塞accept/read。需要实际可执行的停止/完成通知/有界监督。
4. 原running选择器只看mock.due/deadline；仅改advance_produce会到截止才首次调用transport。需将transport未启动/有完成/到期纳入选择；完成发布和超时必须原子裁决，不能仅先看now已到就丢截止前完成的结果。

## 3. 私有边界与数据所有权

所有新transport类型、构造器和测试字段限定`#[cfg(test)] pub(crate)`或更窄，不公开重导出、不加环境/CLI/UI故障开关。建议放私有cfg(test)模块task_transport，lib只增加cfg(test) mod；允许api/task_engine/task_resources的必要cfg(test)接点，不改任务表格式、ConfirmedFact来源、公共错误/DTO或根依赖。

以以下边界为准；内部类型字段私有并由core封闭工厂产生，不允许测试凭任意字段伪造任务完成：

```rust
#[cfg(test)]
pub(crate) trait ImageTaskTransport: Send + Sync {
    fn start(&self, job: TransportJob) -> Result<(), TransportStartFailure>;
    fn poll(&self, task_id: &str, now_ms: u64) -> TransportPoll;
    fn cancel(&self, task_id: &str);
    fn take_retired(&self) -> Option<TransportRetired>;
}
```

- TransportJob由core在T内从原ExecutionSlot封闭产生，携带完整执行身份/PreparedImageTask只读clone/原deadline/同一SharedClock与已预留的ReceiveLease。媒体clone只共享原Arc，不重读或重新编码；不是第二套请求工厂。
- TransportStartFailure必须归还未接收的job/lease所有权；有界队列try_send拒绝/断开不能丢资源或重发。start/poll/cancel/take_retired只做有界内存操作，不能在T内spawn/join/sleep/socket读写/阻塞send；网络线程在测试组合根预启动。
- TransportPoll为Pending、Completed(TransportCompletion)、Expired三类。完成封套绑定原job/lease和完整身份，持同一时钟域的finished_ms与唯一不可变Success(bytes)/Failure(error)；不得由外部任意构造R4或普通Vec直接跨入Commit。文件名继续由core生成。
- TransportRetired只在worker/队列已放弃该job所有请求Arc/临时媒体缓冲、没有未移交响应或再次发布能力后返回。它不代表某个业务事实已确认，不授权清warning；同一job仅回收一次。
- with_io_and_transport精确仍用方案的config/SharedClock/SharedStorage/Arc<dyn ImageTaskTransport>四参数私有构造器；内部使用SyntheticSecretStore，仅RunMode::Mock，复用现有初始化和受管根。不用成功mock替transport伪装调度；配置准备门识别明确注入的测试transport，Real/未注入拒绝边界不变。

## 4. 资源凭证与取消清退

- 仍共享本CoreApp的ResourceLedger，16驻留/4 running（含pending和取消清退中）/256MiB全引擎媒体预算。不能另设独立256MiB网络账本后各算各的。
- 启动网络前在T内为该job预留最多25MiB响应及实际独立媒体暂存（固定读取块也要计入或复用已预留容量），获得不可伪造ReceiveLease。预留失败保原slot/缓冲/排队事实，本次不启动HTTP，不先分配Vec/收包。预留可以保守，转pending时按实际量缩减和转移，不能再双计25MiB。
- multipart按原Arc切片写入网络，不组装完整参考媒体的第二份Vec；如果确需独立拷贝则先计预算。fixture server自身受独立固定上限约束，不能借测试捕获副本混作客户端已守账本证据。
- 响应Vec从worker→完成mailbox→core pending只移动所有权，不clone媒体。错误body最多64KiB；header/状态行及字段计数按协议有界，不把Content-Length当实际已读或按任意声明预分配。
- cancel Before不取消外部job/丢pending；取消首次发布After/Synced后立即建立原取消栅栏，调用非阻塞cancel。可以移除业务执行slot，但把其reservation/lease转到私有清退集合；worker仍持任何媒体期间不得释放预算/驻留/并发名额。**直到Retired确认后**才能真实回收，之后再新准入。短期保守计数允许，低估实际持有量不允许。
- cancel只设位/投有界通知；worker在connect前、发送前、每个IO块后核取消，实际shutdown由T外执行。slot消失后仍须有限回收清退结果，不得靠旧slot再次poll或丢JoinHandle让资源永久悬挂。所有清退容器/完成队列容量有界，含取消中job合计最多4个已启动网络job。
- drain确认不产生业务写、不重执行；每次驱动有界处理，与原四任务/一次确认/一项业务发布预算相容。不变更T1来源保护或以清warning解决资源问题。

## 5. 启动、完成、deadline与R4

- 原Running选择器增加transport分支：未start可选一次启动；有mailbox结果可选一次收取；到原deadline可选一次到期裁决。Pending无数据不能让最老任务反复吃光其他任务预算。保原18＋2＋公平1正向。
- 使用短内存mailbox状态锁或等价原子状态，网络IO绝不持该锁。worker完整有界读取并probe校验后，在**发布完成封套的同一临界区**读同一SharedClock，只有finished_ms < 原deadline且mailbox尚Open才发布Completed；不能先记旧时刻、过期后才入队冒充截止前完成。
- core poll(now)在同一mailbox边界裁决：已发布合法Completed优先取走，即使现在已过deadline也不丢；未完成且到期则封闭Expired，后续任何发布丢弃。cancel已生效优先栅栏Completed，不能复活已取消任务。窗口相等finished_ms==deadline按超时。
- receive许可已在启动前取得，合法完成无需在取回时因临时容量不足而保存未预算Vec；下一phase使用原advance_commit，保媒体→节点→表顺序、最终媒体不unlink、完整R4与节点代次/会话身份核对。迟到结果/删节点同ID重建/close重开继续拒写。
- transport没有持久化重发状态；重启仍只interrupted和确认维护。显式repair仍原taskId/attempt/deadline，不重新发送已启动/已取消请求。

## 6. Wire与六类结果

沿用[协议草案](<../../.local-data/stage3-mock-http-design-tianji-r1/protocol.md>)的fixture-local范围，但以下冻结优先：

- 仅http://127.0.0.1:<实际临时端口>/v1/images/generations或/edits，无userinfo/query/fragment；不允许任意host、代理、TLS或外网。只在显式测试进程监听127.0.0.1:0。沙箱拒绝bind时保原错误停止，不换通道规避。
- generations JSON与edits有序multipart实际wire均必测。model/size/prompt取真实prepared；参考图逐part对同Arc字节和工厂digest验证。Accept统一image/png，成功67字节PNG与现有mock_png一致；raw fixture不声称生产OpenAI格式。每次请求实际Content-Length从将发送的字节/切片checked_sum计算，使用HTTP CRLF。文本样例末尾编辑器LF不自动算body，不能直接把带占位符文件当wire。
- 成功、401→PROVIDER_AUTHENTICATION、400→PROVIDER_REMOTE、原截止→PROVIDER_TIMEOUT、读完请求后断连→PROVIDER_CONNECTION_CLOSED为实际socket路径；refused可补PROVIDER_CONNECTION_REFUSED，DNS单独受控resolver→PROVIDER_DNS/0 socket。保持现有25错误码/6detail，不加模糊替代码。
- fixture断连若要断言parsed_requests=1，必须先完整读/解析请求再关闭；accept后立即close只能证明accepted=1、不能硬写parsed=1。分别记录accepted_connections/parsed_requests/完整请求次数，不重试、不换候选。
- 拒绝redirect且不请求Location，拒绝chunked/冲突或重复Content-Length/负数/溢出/长度不符、错误content-type/魔数、图像>25MiB/错误body>64KiB/超长header与状态行。二进制响应只允许Connection:close，有界读取到声明量并有限检查EOF/多余字节，不能为了等EOF卡取消。
- 日志仅场景编号、method/path模板/status/字节计数/taskId/时长与脱敏code/detail，不打印假token/正文/Authorization/full URL；合成wire捕获只在测试私有证据中，以摘要/计数为主。

## 7. 可执行的生命周期与验收

- worker/server均显式停止标记、有界队列、短accept/read/write/connect期限；用nonblocking listener加可唤醒通知或等价有界循环，不靠drop另一个句柄唤醒阻塞accept。
- 正常收尾先cancel/stop，完成通知或JoinHandle::is_finished已证退出后再join；不能调用无超时join后声称2秒界限。join只在无T/P/map/D锁的测试监督层。整份socket探针另由主会话受监督子进程执行，超过总上限杀并wait回收整个进程；不以超时panic后丢线程作为收尾。
- 天玑可实现并用私有rustc编译/跑**不启socket/原有业务**的受控单测；不自行Cargo、启动listener/HTTP用例或GUI。交完整可运行源码/入口、cfg(test)前缀差异/依赖SHA与未执行项，开阳独占实际socket执行和统一检查。
- 至少有：同Arc JSON/multipart成功；401/400/超时/断连/DNS；上述响应拒绝；预算满启动前拒绝且0请求；取消中的资源保留至Retired、反复取消不超上限；取消Before保原结果；截止前完成后取回成功/截止后发布拒绝/取消后迟到不写；有界退出/重启0重发。每类实际命令/计数/根/退出码分开记录。
- 保原T2 18、另2、公平1，T1四＋十/M1 29/M3-P21，完整workspace fmt/严格Clippy/test/release仍由开阳统一。H1先收封闭lease/mailbox/清退与无网络受控测试；H2为私有loopback fixture/transport和socket链，可同一固定候选交付，但先保证H1正确。新增公共API/依赖需求先交精确阻塞，不自行扩路线。

## 8. H1/H2首轮主会话实跑返工（2026-11-30）

固定api687004b7/engineb03a2e97/resources1d5ed62e/transportd8fdf6ef，主会话core257＋app154＝411源测试/release、原18/另2/公平1/T1四＋十/M1 29/M3-P21/C1C2全部过；fmt1/严格Clippy101，非统一全过。H2真实socket五组分别运行：JSON成功失败、multipart成功失败、401/400组通过、timeout/disconnect/DNS组通过、响应拒绝组在ShortBody失败；不补造合并5。后组未执行后续媒体/魔数/超限，不记过。见[完整固定报告与原日志](<../../.local-data/stage3-h1-app-a-lead-r1/report.md>)。

本次限定收以下原契约缺口，不加新功能、不松正确期望：

1. **Retired不能在Commit前被永久消费。** 主会话新增[正常成功正确期望探针](<../../.local-data/stage3-h1-app-a-lead-r1/retired_probe.rs>)实际0/1/101：任务Succeeded后resident/running/bytes/retiring仍为1/1/67/1。drain take_retired在尚无retiring时continue丢回执，Commit后无法再释放。保有界待匹配回执或只对已清退身份消费；不得改为取消栅栏后无条件释放。mismatch检查也保原reservation归属，不先remove再丢失。
2. **worker清退确认在实际drop后可见。** H2 handle_item取消/过期分支的item.job/outcome在函数末尾才drop，却先标worker_done/retired_ready。该项静态锁序/析构推导，不计动态失败；在发布Retired资格前显式放弃worker全部媒体所有权，保持核心pending仍由原账本覆盖。
3. **按实际capacity/暂存守预算。** 25MiB许可下1KiB Vec反复extend可扩容超过许可，finish_receive仅按len缩减后pending继续持更大capacity；header/读块也未覆盖。此项静态不计大内存实测。预留/分配/缩减/移交按实际保留容量与独立媒体暂存封闭，不允许超过256MiB或先分配再补账，不clone整multipart媒体。
4. **HTTP保预取字节并核完整消息。** read_until_headers当前同read含body时truncate掉body；实际JSON/multipart都Failed/PROVIDER_CONNECTION_CLOSED，ShortBody误分关闭。保header之后的预读字节交body reader，实际不足/超长/重复或冲突CL/EOF/媒体/上限均按原正确期望；启用已有LongBody场景，组合测试逐场景输出或拆开，不能首失败后未跑也报过。不改期望为接受ConnectionClosed来遮读取丢字节。
5. **短IO保护不等于业务超时。** 当前整媒体write_all遇50ms TimedOut就终结请求；改保偏移的有界写循环，WouldBlock/TimedOut核cancel和原deadline后续写，不重发全请求、不重开180秒。connect前也核cancel/stop。此项静态边界，补受控阻塞接收peer测试；T内仍纯内存取消，trait旧shutdown注释同步。
6. **补原卡计数/时序/参考图证据。** 当前timeout推进clock前未等server parsed，disconnect accept即close，不能据组通过称真实保持连接超时或parsed=1。按已parsed barrier后推进clock，断连场景完整读请求后close；明确accepted/parsed/请求次数。补至少有序多参考图的逐part bytes/digest/字段/checked长度和边界拒绝；非法非loopback仅纯验证0连接，不实际试外网。DNS只作受控resolver。上述均原§6–§7要求，不加真实provider/TLS。
7. **统一质量门。** 修core Clippy四处：api question_mark、engine collapsible_if、TransportPoll大enum、start大Err；私有Box封套可用但不复制媒体、不加全局allow或关-D warnings。资源lease/phase/函数为测试专用者补cfg(test)，生产路径保持无网络/线程和既有行为。同步core状态为“待主会话修后验收”，不把作者257测写成H1/H2接收。

保原六项H1无socket正向/资源拒绝、原18/另2/公平1及所有旧回归；新增Retired正确期望不放宽。天玑可改必要core私有测试接点/同一新私有H2副本及文档，仍不碰app/根依赖/锁/vendor，不自行Cargo/监听/HTTP/GUI。交修后固定SHA及编译/无socket回归；实际socket/统一检查由开阳另固定复验，**H1/H2整体未接收，阶段3不pass**。

## 9. 首修独立复验后的原协议/资源收口（2026-11-30）

新固定api c9bda301/engine cd69a1cd/resources8c90940d/transportde4d6581，主会话166输入稳，fmt/严格Clippy/413源测/release及全部原回归通过。原Retired正确期望原样1/1通过，接收该回执丢失修复；H1整体仍待以下边界。见[完整独立报告](<../../.local-data/stage3-h1-app-a-fix-lead-r1/report.md>)。

H2原工装实际16场景14过/2失败：JSON的windows(6)比较5字节常量恒假；timeout在transport尚未start便等parsed，均工装错误、不返产品。主会话[私有V2](<../../.local-data/stage3-h1-app-a-fix-lead-r1/http-v2/harness.patch>)只改JSON值/字段/长度断言与timeout多一次合法advance，16场景分别独立进程全过。保全部已证范围，不能将旧假失败当待修产品。

限定返以下§6/§8原边界，不扩生产协议：

1. **五条实际正确期望失败**：[新增server变体及探针](<../../.local-data/stage3-h1-app-a-fix-lead-r1/http-extra/extra-server-and-tests.patch>)不改客户端，分别0/1/101。`BOGUS 200 OK`、`image/pngjunk`、`Connection: keep-alive`、缺Connection均实际Succeeded，应拒为PROVIDER_INVALID_RESPONSE；完整header声明100但body0后EOF实际ConnectionClosed，应InvalidResponse。严格status/version/行语法、media token、原Connection:close、完整body长度；header前断连仍ConnectionClosed，不反改原正确期望。同步原字段数/header/状态行与CL负数/溢出边界，不能用任意宽松文本解析遮过。
2. **同时暂存峰值预算（静态）**：H2 header的text副本仍活，body分配时prefetched未drop，另持1KiB块；body.capacity单独≤25MiB不代表同一lease覆盖总和。分配前封闭预留全部同时独立暂存，或复用许可内空间并显式drop不再需要的副本。保最终pending按capacity缩账，不分配后才补账，不clone媒体。
3. **Commit本地drop晚于T解锁（静态）**：advance_commit第二次engine守卫晚于pending/slot声明，4521消费提前回执可归零，但函数返回先解锁再drop本地响应Vec/参考Arc；4365/4372/4388等早退同核。最终释账前结束本地媒体所有权，或持T直到实际drop完成；保错误重试仍回原slot/pending，不让取消栅栏替代外部Retired。
4. **按原卡补证，不扩功能**：§8所需受控阻塞peer/50ms后保offset续写、接收峰值/反复取消物理清退仍无新增实际证据；现有16例不覆盖就明确补私有可执行用例供开阳跑。保0连接启动拒绝、取消Before、deadline仲裁、原18/另2/公平1/T1四＋十/M1 29/M3-P21及Retired反例。

两静态项来自窄读审k_f8afc3及主会话核实，不计新动态失败。原worker先drop再发布清退、预取读取、offset写循环/connect前取消已证修复保持。后续工装采用主会话V2合法前置/字段断言，保新五正确期望。仅core必要私有测试接点/H2/对应文档；不碰app/根依赖/锁/vendor，不自行Cargo/socket/GUI。H1/H2仍未整体接收，阶段3未通过。

## 10. 第三候选实际复验：只余H2短IO工装与分支证据（2026-11-30）

固定api9fe04edb，其余engine/resources/transport不变，166输入稳，fmt/严格Clippy/413/release及原全部回归、Retired原探针1/1全过。Commit五处现在持T先drop本地pending/slot再retire，header/text在body增长前drop、prefetched复用；该修复和前次五条协议反例本轮全部通过，按已证范围接收，不重复返这些点。H1/H2整体出口仍保留。见[主会话报告](<../../.local-data/stage3-h1-r3-b-design-lead-r1/report.md>)。

主会话执行24场景前直接沿用合法JSON字段断言/timeout start前置，并让重复取消在实际start且parsed=1后开始，另保留根/重定位同SHA PNG；[补丁](<../../.local-data/stage3-h1-r3-b-design-lead-r1/harness.patch>)不改客户端。实际24分别22过2失败：断连parsed0/预期1；慢大响应Failed/预期Succeeded。只观察诊断三条分别2过1失败：断连再跑通过，不擦原失败；慢响应server write_all返回WouldBlock却被忽略，client EOF327212/声明590451后正确InvalidResponse；慢请求成功但没有客户端写timeout分支日志，不能说已触发50ms写超时。

天玑只收以下私有fixture/证据，不改已过生产core：

1. **server有界读完整请求。** read_request两处不能对50ms WouldBlock/TimedOut直接.ok()?退出；保header/body偏移，核stop与固定总期限后继续，完整parsed后才能主动Disconnect。保accepted/parsed=1正确断言，不用重跑一次成功掩盖首次不稳定。
2. **server有界写完整响应。** header/body的write_all错误不能忽略；在stop/固定总期限下保偏移续写，完整声明量发送后才close，失败诚实报场景失败。保client慢响应Succeeded正确期望，不改成容忍短body，不放宽client长度核验。
3. **实际短写分支证据。** 150ms不读＋590KB本轮未观察到客户端写超时；加入有界可触发的backpressure/受控IO边界和正数WouldBlock/TimedOut计数，同时核offset不重发、原deadline和cancel。不要以睡眠时长推定OS超时；若为受控IO注入，明确非OS超时，不加生产开关/依赖/unsafe。慢响应亦记录实际read slice分支，不只从延迟推断。
4. 把主会话合法JSON/timeout/重复取消前置真正同步入交付工装，保24全部正确期望、原18/另2/公平1/T1四＋十/M1 29/M3-P21/Retired反例；交固定SHA/完整入口和私有无socket编译回归。成员仍不自行Cargo/socket/GUI。只改H2私有fixture/资源/报告，core/app/根依赖/锁/vendor保持。

27个本轮HTTP测试进程（24＋诊断3）及编译子进程均已wait，无超时/遗留服务。H1/H2整体验收仍未通过，不把两fixture失败误报core回退；阶段3继续未过。

## 11. H1/H2主会话固定执行副本接收（2026-11-30）

作者r4 fixture a6b3d7cc、20,008,148字节PNG c13b9961已固定；server短读/短写保offset/stop与5秒总期限，不再忽略错误。主会话168输入稳，fmt/严格Clippy/413/release及原全部回归全过，core仍api9fe04edb。实际24测试分别独立监督进程全部exit0/无超时/全wait。慢响应PID85974实际read_timeouts=1、Succeeded/资源全0；慢请求PID85977实际write_timeouts=2、write_bytes=20008951且恰好等于一个完整请求，20MiB参考内容一次、无重发。断连parsed=1/五协议/取消清退等保原正确期望。见[完整报告](<../../.local-data/stage3-h2-r4-b1a-i-lead-r1/report.md>)。

**接收测试专用H1/H2扩展，范围以主会话[固定执行fixture](<../../.local-data/stage3-h2-r4-b1a-i-lead-r1/mock_http_fixture_retained.rs>)SHA `aefe2d408d7effdb69b2fa23f7c618368166380e915018103785cd3b45d23a72`及24场景实际记录为准。** 不是真实provider/TLS/Keychain/公网DNS/墙钟180秒或生产网络线程通过；阶段3仍未过。

作者r4仍漏同步旧JSON/timeout/repeated-cancel合法前置，write超时正数断言还误放普通双小图multipart。主会话执行前仅用[明确补丁](<../../.local-data/stage3-h2-r4-b1a-i-lead-r1/http-harness.patch>)纠正JSON真实字段/长度、两个start barrier、正数write断言移到slow peer，并加真实计数/精确写字节观测，另保根/重定位同SHA PNG；client/server IO实现不改，正确期望不松。原baseline说明字符串过时已用[旁注](<../../.local-data/stage3-h2-r4-b1a-i-lead-r1/http-baseline-metadata-correction.json>)纠正，不能称作者原run.sh 24已过。

天玑下一步**只把上述工装修正同步自己的私有fixture/入口并交SHA**，保客户端/server已过实现、24例、同图/资源边界；不改core/app/根依赖/锁，不扩功能、不自行Cargo/socket/GUI。同步不是新产品返工；若变更超出补丁，另核差异。B1a-I的两处预验证另卡，不撤销HTTP本轮已证接收。

## 12. 作者r6同步收口与实际复跑（2026-11-30）

r5 `8c555628`实际源码仍误放写超时断言且漏两个advance，不按其报告称同步完成；主会话仅静态识别后要求纠正，未执行r5、不计其动态失败。r6 `e511501e3586eea8fe2cf27b5fcef1aa88897ea1ac8db68d639534b4b3bd6ed1`经[差异核对](<../../.local-data/stage3-b1a-i-fix-lead-r1/http-r6-vs-accepted.patch>)确认已正确落在slow peer并补合法start。client/server IO不变，JSON/计数断言仅格式/名称等价。主会话只保合成根/重定位同SHA PNG，不再改断言/前置；执行fixture `882e93f8afd58eefc5e8a2406a0b2a9f46bfed47913f04630ff55c85d9ffc994`。

新独立编译0/2.593416s，24例各独立监督进程全部exit0、无超时、全wait。慢响应PID90621实际read timeout1；慢请求PID90623实际write timeout4，WRITE_BYTES=20,008,951恰等一个完整请求、20MiB参考一次无重发。Succeeded/资源全0/server write_failures0及原协议/取消场景保持。见[完整独立报告](<../../.local-data/stage3-b1a-i-fix-lead-r1/report.md>)与[HTTP实际记录](<../../.local-data/stage3-b1a-i-fix-lead-r1/http-checks.json>)。

**作者工装同步任务收口，测试专用H1/H2接收保持**；未执行作者原run.sh/清根，不扩大到真实provider/TLS/Keychain/公网DNS/墙钟180秒或产品UI。B1a-I全局目录投影另卡，不因其返工重开已过client/server。
