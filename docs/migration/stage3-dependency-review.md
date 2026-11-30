# 阶段 3 Rust 依赖、JCS 与 macOS 凭据边界审查

审查日期：2026-11-27，Asia/Shanghai。负责人：开阳的独立技术审查任务 `k_54029d`。

结论：**有条件推荐 `serde_json_canonicalizer =0.4.1`，不批准把它直接暴露为通用 `Serialize → inputRevision` 的校验器。** 必须先补数值与受限解析边界，再做固定向量回归。`security-framework =3.7.0` 的安全 API 可满足 macOS 适配器，但阶段 3 mock 不需要真实 Keychain；建议先用合成 store 完成闭环，真实适配器是否本阶段接入由开阳裁决。`serde_jcs =0.4.0` 是真实可行的备选，错误边界更严格，但版本较新、比主选多一个传递包。

本任务未运行 Cargo、未修改工作区清单/锁文件/业务代码、未操作 `.cargo-cache`、GUI、登录钥匙串、真实数据或密钥。只在隔离证据目录下载官方源包、做静态审查和无 Keychain 调用的合成程序实验，并写本文件。没有运行第三方测试中读写钥匙串的用例。

## 1. 证据与方法

契约依据：[核心契约 §14.2/§14.5](<core-contracts.md>)、[凭据边界](<../../crates/drawcanvas-core/src/secret.rs>)、[现有 Node 向量脚本](<spikes/jcs_vectors.cjs>)。

本次原始证据集中在新目录 `.local-data/stage3-dependency-review-20261127T143314Z/`：

- [原锁文件快照与选定包](<../../.local-data/stage3-dependency-review-20261127T143314Z/lock-before.json>)：671 包，SHA-256 `40210660d2583d5e44ea392699d731b718a7bef94f3e3bde0e1b5bf36fad4801`。
- [11 个源包的官方响应、大小与完整 SHA-256](<../../.local-data/stage3-dependency-review-20261127T143314Z/source-verification.json>)；[备选新增 serde-transcode 的单独核验](<../../.local-data/stage3-dependency-review-20261127T143314Z/serde-transcode-review.json>)。合计 12 包 checksum 全部匹配后才解包。
- [版本/发布时间/撤回状态汇总](<../../.local-data/stage3-dependency-review-20261127T143314Z/release-summary.json>)；各包完整 crates.io catalog、精确 version metadata、dependencies 响应均保留在该证据目录。
- [OSV 33 个精确版本请求](<../../.local-data/stage3-dependency-review-20261127T143314Z/osv-query.json>)、[原始响应](<../../.local-data/stage3-dependency-review-20261127T143314Z/osv-response.json>)、[覆盖范围与结果](<../../.local-data/stage3-dependency-review-20261127T143314Z/osv-summary.json>)；另有 [serde-transcode 精确版本响应](<../../.local-data/stage3-dependency-review-20261127T143314Z/serde-transcode-osv.json>)。
- [原有解析特性与锁文件复核](<../../.local-data/stage3-dependency-review-20261127T143314Z/features-and-scope.json>)；[合成探针源码](<../../.local-data/stage3-dependency-review-20261127T143314Z/probe.rs>)；[主选启用 float_roundtrip 的实验](<../../.local-data/stage3-dependency-review-20261127T143314Z/probe-float-roundtrip-fixed-execution.json>)；[备选同条件实验](<../../.local-data/stage3-dependency-review-20261127T143314Z/probe-alternative-execution.json>)。
- [Node oracle 非法输入实验](<../../.local-data/stage3-dependency-review-20261127T143314Z/oracle-boundaries.json>)。

官方源包从精确 version metadata 的 `dl_path` 下载，经官方 `static.crates.io` 重定向，先比 SHA-256，再检查 tar 路径、类型和单文件上限，最后解包到本任务目录；不执行源包构建脚本。首次批量请求报告 checksum 不符，未解包；[单包诊断](<../../.local-data/stage3-dependency-review-20261127T143314Z/download-diagnostic.json>)和明确二进制响应重取后全部匹配。首次失败保留在 [原批量记录](<../../.local-data/stage3-dependency-review-20261127T143314Z/fetch-summary.json>)，不把它作为持续供应链异常或沙箱拒绝。首次失败响应本体未保留，不能确定原因。

合成实验使用本机 rustc、已存在的 serde 1.0.229 编译产物，以及本次校验后的 ryu-js/规范化器源包，在证据目录直接编译，不占工作区 Cargo 锁。最初手工编译 serde_json 缺少其构建脚本设置的 `fast_arithmetic="64"` 导致失败；读其构建脚本后补同等标志成功。完整失败记录见 [首次 float_roundtrip 编译](<../../.local-data/stage3-dependency-review-20261127T143314Z/probe-float-roundtrip-execution.json>)。这不是产品构建失败，也不代替最终 Cargo 集成和跨平台验证。

## 2. 精确版本、维护与许可

以下“当前最新”只表示本次 crates.io 官方目录响应中的稳定非撤回版本；不代表长期支持承诺，也不是自动升级指令。所有列出的候选精确版本均 `yanked=false`。

| 包 | 审查版本 / 发布日期 UTC | MSRV 声明 | 许可 | 判定 |
| --- | --- | --- | --- | --- |
| serde_json_canonicalizer | 0.4.1 / 2026-10-13 | 未声明；本机 1.99 探针可编译 | MIT | 当前最新；有条件主选。0.4.0 已撤回，不能退到它 |
| serde_jcs | 0.4.0 / 2026-11-22 | 1.85 | MIT OR Apache-2.0 | 当前最新；仅发布约 5 天，0.3.0 在 11-19 发布；备选须跑同一向量集 |
| ryu-js | 1.0.4 / 2026-11-22 | 1.71 | Apache-2.0 OR BSL-1.0 | 两候选都允许解析到此版；这是本次实审版本，不把 Cargo 的宽范围当固定版本 |
| security-framework | 3.7.0 / 2026-02-20 | 1.85 | MIT OR Apache-2.0 | 官方当前最新；没有查到比 3.7.0 更新的稳定版本 |
| security-framework-sys | 2.17.0 / 2026-02-20 | 1.70 | MIT OR Apache-2.0 | 3.7.0 要求 ^2.17，当前最新 |
| keyring | 4.2.0 / 2026-08-29 | 1.88 | MIT OR Apache-2.0 | 当前 API 已是拆分 store 的 4.x；仅比较，阶段 3 不建议新增 |
| serde | 1.0.229 / 2026-07-18 | 1.56 | MIT OR Apache-2.0 | 已锁，官方 metadata/source checksum 与锁一致 |
| serde_json | 1.0.154 / 2026-10-11 | 1.71 | MIT OR Apache-2.0 | 已锁；必须保证正确的浮点解析特性 |
| sha2 | 0.10.9 / 2025-04-30 | 清单未声明 | MIT OR Apache-2.0 | 已锁；当前最新 0.11.2（11-25），不为本任务擅自升大次版本 |
| uuid | 1.29.3 / 2026-11-17 | 1.89 | MIT OR Apache-2.0 | 已锁；只需 std+v4/rng |
| getrandom | 0.4.3 / 2026-06-17 | 1.85 | MIT OR Apache-2.0 | uuid 的桌面随机源已在锁中 |

`serde_json_canonicalizer` README 称 `serde_jcs` “seems abandoned”，这是该项目作者的比较性文字，**不能作为当前维护状态事实**：官方目录明确显示 serde_jcs 在 2026-11 有新版本。两个小型 JCS 包均没有本次能确认的正式 LTS/支持期，选择需以固定源码与边界测试为主，下载量不能替代审查。

所有源包中的许可证文件均已定位；主选 MIT 及 security-framework MIT 条款已直接读取。ryu-js 源包带 Apache 与 Boost 文本，可选择符合发布流程的一种许可并保留所需 NOTICE/许可；不能漏掉它或误写成 MIT。未发现这组新增包需要把 DrawCanvas 整体改成开源许可。现有完整跨平台树的旧许可缺口不因此自动消失。

官方 metadata 来源：

- [canonicalizer 0.4.1](https://crates.io/api/v1/crates/serde_json_canonicalizer/0.4.1)、[serde_jcs 0.4.0](https://crates.io/api/v1/crates/serde_jcs/0.4.0)、[ryu-js 1.0.4](https://crates.io/api/v1/crates/ryu-js/1.0.4)。
- [security-framework 3.7.0](https://crates.io/api/v1/crates/security-framework/3.7.0)、[sys 2.17.0](https://crates.io/api/v1/crates/security-framework-sys/2.17.0)、[keyring 4.2.0](https://crates.io/api/v1/crates/keyring/4.2.0)。
- [serde](https://crates.io/api/v1/crates/serde/1.0.229)、[serde_json](https://crates.io/api/v1/crates/serde_json/1.0.154)、[sha2](https://crates.io/api/v1/crates/sha2/0.10.9)、[uuid](https://crates.io/api/v1/crates/uuid/1.29.3)、[getrandom](https://crates.io/api/v1/crates/getrandom/0.4.3)。

## 3. 增量包与特性：不能只数直接依赖

以现有锁文件可复用版本为前提，且最终 Cargo 不额外提升传递版本：

| 方案 | 新增 registry 包名 | 现有包/特性变化 |
| --- | --- | --- |
| 主选 JCS | serde_json_canonicalizer 0.4.1、ryu-js 1.0.4 | serde ^1.0、serde_json ^1.0，后者必须增加 float_roundtrip；二者现有精确版本满足范围 |
| 备选 JCS | serde_jcs 0.4.0、ryu-js 1.0.4、serde-transcode 1.2.0 | serde ^1.0.166；serde_json ^1.0.105 的 std+float_roundtrip。比主选多一个包，不能写成同样两个 |
| 可选 macOS Keychain | security-framework 3.7.0、security-framework-sys 2.17.0 | 可复用 bitflags 2.13.2、core-foundation 0.10.1、core-foundation-sys 0.8.7、libc 0.2.191 |
| 主选 JCS + Keychain | 合计 4 个新包名 | 不包含开发依赖；是否有新版本节点须看最终锁文件 diff |

security-framework 的 `log` 是可选依赖，`env_logger/hex/tempfile/time/x509-parser` 是其开发依赖，消费普通库不应因此新增这些测试依赖。推荐 macOS target 专属、`default-features=false`，只使用通用密码 API；默认的 alpn/session-tickets 与此用途无关。若选择 `use_protected_keychain` 则需要明确 `OSX_10_15` 特性及相应分发身份/entitlement 验证，不能无声切换存储后端。

直接依赖建议（仅供根配置负责人评审，本任务没有写入）：

```toml
serde = { version = "=1.0.229", features = ["derive"] }
serde_json = { version = "=1.0.154", features = ["float_roundtrip"] }
serde_json_canonicalizer = "=0.4.1"
sha2 = "=0.10.9"
uuid = { version = "=1.29.3", default-features = false, features = ["std", "v4"] }
# 可选，放在 macOS target 专属依赖：
security-framework = { version = "=3.7.0", default-features = false }
```

ryu-js 为传递依赖，本次审查的是 1.0.4，最终应以锁文件固定；不是建议在业务层调用 ryu-js。`sha2` 的默认 std 足够，不加 asm、OID 等非需求特性。`uuid` 不需要为核心 ID 增加 serde、js、v5、fast-rng；`v4 → rng → getrandom`。复用旧锁版本不等于这些包已经在当前 macOS 构建路径启用。

读取既有阶段 2 Cargo metadata 的实测结果：serde 具有 derive/rc/std 等；serde_json 有 preserve_order/raw_value/std，**没有 float_roundtrip**；uuid 已被其他包启用 js/serde/v5；sha2 未出现在这份 macOS resolve 节点中。因此：

- 新包的最小 features 不会减去其他成员已经启用的 features（特性是加法）。不能宣称改 core 的设置就让整个应用变成“仅 v4”。
- 启用 sha2 可能激活先前未编译的 digest/crypto-common/block-buffer/generic-array 等旧锁节点；需在集成后审核新增实际活动链。
- preserve_order 不妨碍 JCS，因为两个 JCS 候选都会自行排序；不能依赖 serde_json Map 的遍历顺序代替 UTF-16 排序。
- raw_value 已在特性并集中存在；不必为 JCS 再新增它，但 JCS 输入边界必须只接校验后的 Value。主选拒绝 raw fragment，不能传 RawValue 绕过受限解析。

keyring 4.2.0 的 default `v1` 在 macOS 接 apple-native-keyring-store，在 Windows 接 windows-native-keyring-store，在 Linux 接 zbus-secret-service-keyring-store；不可声称 macOS 运行时必然拉入 Linux D-Bus。其 target/optional/store 组合与 3.x 不同，完整跨平台传递图本轮未闭合审计，当前不进入阶段 3。

## 4. JCS 源码与实测结论

规范依据：[RFC 8785 正文，§3.1、§3.2.2、§3.2.3、附录 B/D](https://www.rfc-editor.org/rfc/rfc8785.txt)。

### 4.1 主选 0.4.1 确实做了什么

已读校验源包的 [JCS 实现](<../../.local-data/stage3-dependency-review-20261127T143314Z/sources/serde_json_canonicalizer-0.4.1/src/jcs.rs>) 与 [公开 API](<../../.local-data/stage3-dependency-review-20261127T143314Z/sources/serde_json_canonicalizer-0.4.1/src/util.rs>)：

- 对象键先解析转义、再 `encode_utf16()` 为 `Vec<u16>`，按其排序（20–54 行），不是 Rust UTF-8 字符串序；对象缓存在 BTreeSet 并递归输出，数组保持顺序。
- 所有整型经 `as f64`，有限浮点经 `ryu_js::Buffer::format_finite`（133/178/205 行等）；`-0.0 → 0`。这符合 binary64 的序列化方向，但不会拒绝整数精度损失。
- 字符串输出合法 UTF-8；控制字符使用小写十六进制与规定的短转义（262–298 行），不做 NFC/NFD 归一化。
- 流式 map 序列化发现重复键会报错（442–447 行）；raw fragment 报错（455–462 行）。
- `to_vec(&S)` / `to_string(&S)` / `to_writer(&S, &mut W)` 与 serde 1.0.229、serde_json 1.0.154 可编译调用。建议使用 `to_vec`；to_string 的内部 `from_utf8_unchecked` 属依赖自身，不要求调用方写 unsafe，也不受调用方 crate 的 unsafe_code=forbid 递归禁止。
- `pipe(&str)` 自己先反序列化为 Value，其注释明确警告重复键可能被静默处理，**不能用作外部不可信输入入口**。

### 4.2 已复现的边界差异

下表来自同一合成探针，serde_json 1.0.154 + float_roundtrip；备选也使用相同 serde/JSON/ryu-js 版本：

| 输入 / 路径 | canonicalizer 0.4.1 | serde_jcs 0.4.0 | 业务要求 |
| --- | --- | --- | --- |
| RFC UTF-16 键序 | 正确 | 正确 | 硬编码检查顺序/字节 |
| RFC 数组数字样例 | `[333333333.3333333,1e+30,4.5,0.002,1e-27]` | 同主选 | 必须启用 float_roundtrip |
| -0.0 | `0` | `0` | 接受 |
| u64 9007199254740993 | `9007199254740992` | 报 integer outside safe range | 哈希快照整数应在进入 Value 前拒绝精度损失 |
| 顶层 NaN | 报错 | 报错 | 拒绝 |
| 数组内 NaN / Infinity | **`[null]`** | 报 invalid float value | 不得静默变 null |
| 自定义 Serialize 流重复输出 a | 报 duplicate object key | 报 duplicate object key | 拒绝 |
| 已先解析 `{"a":1,"a":2}` 为 Value | `{"a":2}` | `{"a":2}` | 必须在解析层先拒绝重复键 |
| 原文孤立高/低代理、1e400 | serde_json 解析报错 | 同主选 | 保留错误，不做替换字符/普通 JSON 回退 |
| 先 `serde_json::to_value(NaN)` | 已变成 null | 已变成 null | 两个库都无法从 null 恢复原错误 |

主选嵌套 NaN 原因已交叉读源码：它的 JcsSerializer 把 SerializeSeq/Map 等关联序列化器委托给 serde_json；其子元素走 serde_json Serializer，后者先把非有限值写为 null，未到主选 `write_f64` 的有限检查。备选的 JcsValue/JcsSerializer 对子元素递归包裹，因此该实验能拒绝嵌套 NaN。**本次不能把“库声称符合 RFC”当作不可信 typed 值的完整输入验证。**

首次复用旧 serde_json 编译产物时，数字样例第一项得到 `333333333.33333325`；重编官方相同版本、启用 float_roundtrip 后得到 RFC 要求的 `333333333.3333333`。该特性影响的是输入解析，不能在错误 Value 已生成后仅靠 JCS 输出端修复。

### 4.3 必须在库外落实的边界

1. **外部原始 JSON → 受限 parser → 类型校验 → 已验证请求快照 → JCS Value → canonical bytes → SHA-256。** parser 在每层 map 读取“已解码键”时用集合判重，涵盖 `a` 与 `\u0061`，不等 Value/BTreeMap 覆盖后再检查；递归深度 ≤64、输入字节先限额。文档使用 INVALID_FILE，请求使用 INVALID_INPUT。
2. 类型校验必须在 `to_value` / `json!` 之前检查 f32/f64 `.is_finite()`；参数缺省归一化只在应用投影层做。`null` 不是非法浮点的占位符，不得当作合法缺省继续提交。
3. 哈希快照中的“语义整数”推荐限制 `|n| ≤ 9007199254740991`；确需大数先评审改成版本化字符串字段。RFC 本身允许部分 >2^53 的可表示 double，不能宣称 RFC 一概禁止大于2^53；这是应用防混淆策略。该策略不能未经评审扩展为所有旧文档额外字段的全局拒绝，以免破坏 D3 保留。
4. 规范化输出 ≤1 MiB、深度 ≤64；库自身没有这两个策略限制。输出 writer 限长不能完全避免对象缓冲的内存放大，需先限制快照输入大小/字段数/深度，再对规范化输出限长。
5. 仅对成功完成的完整输出求哈希；to_writer 可能在失败前写出一部分，禁止对部分 bytes 求摘要或保存任务。不得回退普通 JSON。

### 4.4 主选与备选的技术建议

**主选仍可用，但加前提**：本期契约指定校验后的 serde_json::Value，业务数字范围又很窄；在上述 validator 与 parser 到位后，主选较小的依赖面和较长的本版本观察期仍有价值。不能把 `to_string<T: Serialize>` 直接包装成任何类型都可调用的应用公开摘要函数。

**备选安全边界更强**：serde_jcs 0.4.0 能在本轮同条件实验拒绝嵌套非有限值和精度损失整数，不应仅凭主选 README 的旧“abandoned”评价否定它。若期望库自身对 typed Serialize 提供更强防线，可以改选它；代价是新增 serde-transcode 1.2.0、较新版本观察期、不同大整数策略，必须跑完整向量及错误回归。serde-transcode 本轮直接编译出现一个旧 serde_if_integer128 弃用宏告警，不是运行错误；不能为了它在项目代码添加全局 allow。

两个方案都不能恢复在 Value 解析时已丢失的重复键或 NaN 原因；切库不替代 parser/validator。禁止自写生产 canonicalizer 作为临时绕过。

## 5. 固定向量与 oracle 的验收要求

[现有 jcs_vectors.cjs](<spikes/jcs_vectors.cjs>) 用 Object.keys.sort() 与 JSON.stringify：对当前合成的合法 JSON 子集可作为独立字节/哈希样例 oracle，不能称完整 JCS 验证器。已用其同一算法做边界实验：NaN/Infinity→null；`{x:undefined}` 输出非法 JSON `{"x":undefined}`；`[undefined]` 输出 `[]`；孤立代理项被 stringify 成转义而不报错；先 JSON.parse 的重复键已覆盖；超大整数已舍入。它不负责字段缺省归一化、原始重复键拒绝或深度/体积限制。

根变更后至少加入以下硬编码 Rust 测试，不依赖运行 Node 生成“期望值”：

- V0 的 RFC 原文解析、精确 canonical UTF-8 bytes、固定 SHA-256；V1–V5 及 V2r 同时检查 bytes/hash/inputRevision，不只看前缀。本次只做了排序、数字、错误边界探针，未声称整个 V0–V5 已集成通过。
- RFC §3.2.3 七键排序，另加对象嵌在数组内、空键、转义键、前缀键；数组换序保留、对象打乱键序不改摘要。
- RFC 附录 B 全部有限 IEEE754 bit patterns：±0、最小 subnormal ±5e-324、最大有限值、1e-6/1e21 指数边界邻值、round-to-even 样例；NaN/±Infinity 必须在顶层、数组、对象、Option、嵌套结构都失败。
- 原文非法 UTF-8、孤立高/低代理必须失败；合法代理对/emoji、控制 U+0000..001F、引号/斜杠/反斜杠、U+2028/U+2029、NFC/NFD 两串分别检查，不归一化。
- 重复键含嵌套和转义等价键，必须在 Value 前失败；缺省 media→[] 等只按契约投影，不能靠规范化器猜缺省。
- integer safe-range 边界及 2^53+1 的策略测试；深度64/65、输出正好1MiB/超1字节、writer 中途错误，均无任务创建/部分摘要。
- `inputRevision` 不包含位置、状态、密钥；参考媒体顺序、内容哈希变化必须改变请求摘要。模型目录生成的一致性另验，不能靠本次依赖审查替代。

## 6. macOS Keychain 安全 API 与双资源提交

已读校验源包的 [passwords API](<../../.local-data/stage3-dependency-review-20261127T143314Z/sources/security-framework-3.7.0/src/passwords.rs>)、[PasswordOptions](<../../.local-data/stage3-dependency-review-20261127T143314Z/sources/security-framework-3.7.0/src/passwords_options.rs>)、[SecAccessControl](<../../.local-data/stage3-dependency-review-20261127T143314Z/sources/security-framework-3.7.0/src/access_control.rs>)。

可在禁止业务 unsafe 的项目中调用：

- `PasswordOptions::new_generic_password(service, account)`、`set_access_synchronized(Some(false))`；读取使用 `generic_password(options) -> Result<Vec<u8>>`。
- `set_generic_password_options(secret_bytes, options)` 创建/更新；删除用 `delete_generic_password_options(options)`。
- `Error::code()` 对 OSStatus 分类，统一转现有 SecretStoreError/ENCRYPTION_UNAVAILABLE 等错误。不能把密钥、CFData、查询字典、旧密文或原始请求日志写进错误信息。

安全封装内部确有 unsafe FFI，这与项目自己 `unsafe_code=forbid` 不冲突；**不建议直接引入 sys 并在业务层手写 FFI**。服务和账户都是普通字符串，足以承载 D13：

```text
service = com.ctexthuang.drawcanvas.native-preview/provider-credentials/v1
account = <canonical-nativeRoot-id>/<validated-providerId>/<credential-generation-uuid>
secretRef = 一个可验证、可解码且长度≤300的非敏感引用
```

root 标识使用已校验 canonical root 的稳定标识，避免直接暴露真实路径；providerId 使用既有有界组件约束。service/account 是 Keychain 元数据，**名称隔离不是 OS 访问控制**：签名、访问权限、重签/升级/不同运行路径的访问行为仍需实测。不能据此承诺与旧 Electron safeStorage 自动互通或“只有本应用能读”。旧 encryptedApiKey 保留且不解密。

所有 get/set/delete 采用一致的 `set_access_synchronized(Some(false))`，避免 None 的“任一 store”语义使读取/删除触及云同步项。不要默认为 API key 开云同步。若需要控制锁屏可用性，使用可返回错误的 `SecAccessControl::create_with_protection` 再 `set_access_control`；避免 `set_access_control_options` 内部 unwrap 路径。传统 keychain 与 data-protection keychain 的规则不完全相同，未实测前不承诺指定 protection 在所有部署环境都生效。不要为了后台任务自动开启生物识别/用户在场弹窗。

**重要：同一个 service/account 的 set 是 upsert。** 源码先 SecItemAdd，重复时 SecItemUpdate。若先覆盖旧 secret，再写配置失败，简单“删除新项回滚”会丢掉旧密钥。因此推荐代次化两阶段方案：

1. 单写者下生成新 credential-generation account，写新 secret，不改旧项；持久化只含非敏感 secretRef 的新配置。
2. 配置 `BeforeReplace` 失败：旧配置/旧项仍有效，删除本次新项；删除失败记录脱敏的待清理引用，保留孤儿，不退明文。
3. 配置目标已替换（含 `AfterReplace`）：新引用已可见，**不能删除新项或谎称旧配置未变**。按 core 原子写的 target_replaced/修订号语义返回耐久性结果；旧项清理延后。
4. 配置确认后清理旧代次；崩溃或清理失败会留下新/旧孤儿。只清理本应用/本根/本provider、确认未被配置引用且超过保守窗口的代次；不全盘枚举/清理用户 Keychain，不靠每次启动暴力删除。
5. clear 先原子移除配置引用，再删除精确旧项，缺项视幂等成功；失败保留待清理事实，不能让配置指向已先删除的项。

需要在 adapter/use-case 契约明确 put 是创建新代次还是覆盖；目前 SecretStore 的 `put(scope, secret)` 接口本身不保证上述事务语义。配置和 Keychain 是两个资源，不承诺跨资源原子事务。锁屏、拒绝授权、Keychain 不可用、无项、权限/签名变化应失败闭合；不得自动回退明文或尝试读取旧 safeStorage 密钥。返回 Vec/String 的明文内存不会自动 zeroize，当前 Secret 也没有；真实密钥接入前单独评审内存擦除与拷贝寿命，不把“落盘安全”写成“内存已擦除”。

**阶段成本建议**：阶段 3 的图片任务是本地 mock，契约已允许合成 secret/store；真实 Keychain 不是跑通本阶段闭环的必要条件。优先用合成 store 故障注入验证以上顺序；真实 adapter 未启用时返回 ENCRYPTION_UNAVAILABLE、UI 不假报保存成功。若开阳选择现在接 macOS，只能在签名/命名空间、双资源失败与清理策略确定后接入，且本次只做 API 审查，未获得任何真实 Keychain 运行证据。Windows/Linux 仍保持 unavailable，keyring 的统一接口不构成已验证支持。

## 7. OSV 结果与接入前门槛

本次通过 [OSV querybatch API](https://api.osv.dev/v1/querybatch) 查询 33 个精确 package/version，返回数量正确、无 next_page_token、无失败、没有公告命中；备选 serde-transcode 1.2.0 单独查询也无命中。包含两 JCS 候选、ryu-js、security-framework/sys、keyring，以及选定的 serde/JSON/sha2/uuid 和既有基础依赖。**这不是 cargo-audit，不是完整 671 包复扫，也不是 keyring 全 store 闭包审计，更不是没有漏洞的保证。** 原有阶段 2 的 unmaintained 公告与实际活动链判定继续有效。

改根配置前需要的决策/修订：

1. 确认主选只能接受受限 parser/validator 生成的快照；补 NaN 在 Value 前拒绝和整数精度策略。若需要公共 typed Serialize 接口，重新比较备选后再决定，不能忽略本次 `[null]` 复现。
2. 确认是否接真实 macOS store；建议阶段 3 暂缓。若接入，先确认 secretRef 代次、AfterReplace、孤儿清理与 clear 顺序；不能只选 crate 就开始写真实钥匙串。
3. 由根负责人修改依赖并生成锁文件；对比实际新增包、版本、checksum、license、yanked 与 features，确认 ryu-js/sys 的锁定版本确实等于本次审查版本。若不是，复审差异。
4. 以新的 macOS metadata/features 检查 float_roundtrip 已实际启用、Hash/UUID 新活动链及平台 target 限定；不要以清单写了 default-features=false 就宣称全树特性被关闭。
5. 先跑上述硬编码向量/失败测试，再统一 fmt、严格 Clippy、workspace test、release。依赖探针成功不等于产品已集成。不得在测试中默认调用登录钥匙串或输出密钥。

当前只对候选给出条件性技术推荐；根清单、最终锁文件和真实凭据接入的批准仍由开阳裁决。本审查不改变需求、阶段范围和已冻结工具链。
