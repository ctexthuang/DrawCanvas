# D10 模型目录生成与一致性契约（阶段 3 评审稿）

状态：**D10 生成/检查器与三个确定性产物已实现并通过 Node 定向测试（2026-11-27）；Rust 消费接口待与核心契约对齐**。生成、只读 `--check` 均退出 0，Node 测试 23 passed / 0 failed；实测范围及摘要见 §12。未实现 Rust 消费器，未改原版 TypeScript、JavaScript/Rust 清单和锁文件，未运行 Cargo、提交或推送。

依据：[迁移方案](<plan.md>) D10/D12、[核心契约](<core-contracts.md>) §7、§14.1、§14.4.2，以及受版本控制的 [models.ts](<../../src/shared/domain/models.ts>)。生成器/Node 测试/三个产物的实际状态见 §12；Rust 类型与消费接口仍为待对齐的建议，不表示已实现。

## 1. 目标、边界与数据流

单一能力数据源继续是 `src/shared/domain/models.ts`。从它的真实运行值与有限输入域内的纯函数结果生成只读目录，Rust 不再维护另一份手抄模型/尺寸表。生成发生在开发/验收阶段；运行中的 Rust 程序不调用 Node、Git、Vite 或 Electron。

```text
受控 models.ts 字节 + Git 来源证明
        ↓ 类型联合提取、纯代码审查门禁
现有 Node 类型擦除 + 纯模块求值
        ↓ 调用源函数得到派生数据、对照向量
确定性 model-catalog.json + 生成的摘要常量 + 语义测试向量
        ↓ --check 重新生成到内存逐字节比较
Rust 校验并消费只读目录 → 合并用户配置 → 路由解析 → D12 请求投影
```

目录是内置模型模板与尺寸信息，**不是用户的模型配置、可调用性证明或路由设置**。不导入用户 provider、API Key、`secretRef`、旧密文、同步记录或真实数据根；不访问服务商网络。不为迁移修改 `React` 保留分支或原 TypeScript 源。

## 2. 已从本机源码核实的事实

### 2.1 数量、顺序与导出

2026-11-27 对当前原始提交的受控纯模块作只读求值，得到 **51 条内置模型定义、24 个全局图片尺寸值**；这些是本次核验结果，不是生成器中应手写的常量或未来模型配额。

| 内置模板 providerId | image | video | chat | audio | 小计 |
| --- | ---: | ---: | ---: | ---: | ---: |
| `openai` | 7 | 0 | 10 | 0 | 17 |
| `openai-sub2api` | 7 | 0 | 10 | 0 | 17 |
| `volcengine` | 3 | 2 | 3 | 0 | 8 |
| `minimax` | 1 | 3 | 3 | 2 | 9 |
| 合计 | 18 | 5 | 26 | 2 | 51 |

- `ProviderAdapterId` 的联合顺序是 `openai`、`openai-sub2api`、`apimart`、`volcengine`、`minimax`（源码第 3 行）。它是类型，没有同名运行时枚举数组，不能靠 `Object.keys(module)` 得到。
- `ModelKind` 的联合顺序是 `image`、`video`、`chat`、`audio`（第 1 行）。目录和测试保留此顺序。
- `BUILTIN_PROVIDER_MODELS` 的模型组顺序为 OpenAI、OpenAI 中转、火山、MiniMax；`apimart` 的两段样例被注释，**运行时没有 APIMart 内置条目**（第 452–468 行），不能把注释抽成真实模型。
- OpenAI 的 2.5 Flare/Sunburst 别名和各自 `-2026-09-08` 快照由 `flatMap`/`map` 展开；再通过 `createOpenAiProviderModels` 分别生成两个 provider 的定义（第 137–167、254–266 行）。仅抽取字面量对象会漏项或丢失前缀化描述。
- 默认常量只有 `DEFAULT_IMAGE_MODEL_KEY = openai:gpt-image-2`、`DEFAULT_CHAT_MODEL_KEY = openai:gpt-5.6-sol`（第 114–115 行）。**没有导出默认 video/audio key，也没有导出已配置默认路由**。
- 运行时导出 15 项：`BUILTIN_PROVIDER_MODELS`、上述两个默认 key、`IMAGE_GENERATION_SIZES`、`createConfiguredModel`、`createProviderModelKey`、`defaultImageGenerationSizeForModel`、`findBuiltinModelByKey`、`findBuiltinModelsByRemoteId`、`imageGenerationSizeOptionsForModel`、`inferModelKind`、`isImageGenerationSize`、`isImageGenerationSizeSupported`、`normalizeImageGenerationSize`、`primaryModelKey`。生成器应对这个投影所需导出做显式校验，不按“所有 export 自动序列化”处理。
- 当前文件没有 import；类型、数据和被调用函数的必要定义均在本文件。若将来引入依赖，旧生成器必须拒绝并要求评审完整来源闭包，不能无声跟随任意 import。

### 2.2 模型条目不等于适配器协议能力

`models.ts` 只声明每个模型的 `kind` 和图片尺寸元数据，不声明端点、连接测试、视觉输入、参考图上限、视频参数或语音格式。适配器的实际操作能力来自服务实现：

| 适配器 | 图片生成 | 视频生成 | 语音生成 | 本表证据 |
| --- | --- | --- | --- | --- |
| `openai` / `openai-sub2api` | 有分派 | 无分派 | 无分派 | image service 第 69–106 行；video 第 41 行；audio 第 40 行 |
| `apimart` | 有分派 | 有分派 | 有分派 | image 第 87–95 行；video 第 59–66 行；audio 第 40–45 行 |
| `volcengine` | 有分派 | 有分派 | 无分派 | image 第 69–77 行；video 第 67–73 行；audio 第 40 行 |
| `minimax` | 有分派 | 有分派 | 有分派 | image 第 78–86 行；video 第 51–58 行；audio 第 40–45 行 |

这是源码审查索引，**不写成生成器里第二份手工能力数组**。具体服务文件为 [图片](<../../src/main/application/image-generation-service.ts>)、[视频](<../../src/main/application/video-generation-service.ts>)、[音频](<../../src/main/application/audio-generation-service.ts>)；文本/视觉的既有能力矩阵继续见核心契约 §7.2。

推荐本版目录不输出名为 `supportedOperations` 的全协议能力表。Rust 适配器的操作分派/能力接口以及 mock 协议测试负责该判断；`kindsWithBuiltinModels` 只能表示“目录中存在该类模板”。APIMart 的该数组为空，不代表它不支持任何模态；OpenAI 也不能因服务商名称或描述而被当作支持视频/语音。若主会话要求把协议能力也数据化，须先评审服务源的生成接口和来源闭包，不能从模型数量推导。

provider 显示名、默认 base URL 不在本模型源里。首版不拷贝 renderer 里的地址/标签表；provider 配置和 URL 安全校验仍属于应用/适配器契约。

## 3. 两种可行方案与推荐

| 方案 | 本机可用基础 | 优点 | 成本与风险 | 裁决建议 |
| --- | --- | --- | --- | --- |
| A. 受控执行现有纯模块，导出运行值和派生函数结果 | Node 22.23.2 的类型擦除；Vite 8.2.1 公开 `parseSync` 可解析 TS 类型联合和执行前语法门禁 | 与 `.flatMap`/`.map`、模板串、辅助函数、默认值完全同源；不实现 TS 子集解释器；没有新 npm 依赖 | 会执行仓库内代码，须限定受审查源及纯性；Node 类型擦除接口仍有 experimental 诊断，必须锁定工具链并做回归；仅擦除不做类型检查 | **推荐**。作为开发工具运行，不进入原生应用运行时 |
| B. TypeScript AST 静态抽取 + 白名单表达式求值 | 已安装 Vite 8.2.1 的 `parseSync(...,{lang:'ts'})`，可获得 TS AST；也存在 TS 7 的 unstable AST API | 不执行模型源；可严格拒绝未知节点、调用和副作用；类型联合可直接读取 | 本源含函数调用、展开、闭包、模板串、map/flatMap、条件和尺寸派生；要维护有界解释器及函数语义，复杂度更高，漏解释会静默丢能力；AST 形状随依赖升级需回归 | 可行备选。任何不支持语法必须失败，不能跳过节点或退回正则 |

工具链核验的重要差异：本机 `typescript` 实际为 **7.0.2**；包根导出解析到 `lib/version.cjs`，`createSourceFile`、`transpileModule` 都是 `undefined`。不能套用旧版 `import ts from 'typescript'; ts.createSourceFile(...)` 方案。该包的 `typescript/unstable/sync` 和 `typescript/unstable/ast` 可导入，但属于 unstable API，且完整 Program API涉及原生编译器进程，不是首选静态解析依赖。已通过现有直接依赖 Vite 的公开 `parseSync` 成功解析本文件（37 个顶层 AST 节点，无解析错误），无需深导入 pnpm 的某个传递 Babel 包。

现有 [回归脚本](<../../scripts/model-regression.mjs>) 使用 Vite middleware/SSR loader，证明仓库已有纯 TS 模块加载路径；不过目录生成不应启动 Vite server、监听、watcher、加载项目配置或写缓存。采用 A 时优先 Node 原生类型擦除/导入；Vite 仅作无服务器的 TS AST 解析。无需改 `package.json` 脚本即可先用显式命令接入。

对方案 A 的控制要求：

1. 仅接受固定仓库路径、已跟踪且与所声明 Git 版本字节一致的源；拒绝符号链接替代、未授权依赖或工作区脏模型源。
2. 执行前 AST 校验：顶层仅允许本契约支持的类型/常量/纯函数声明；拒绝 import/re-export、动态 import、顶层 await、I/O/进程/网络/时钟/随机数、未知全局与计算出的任意调用。已用到的数组操作、Set、Math、局部函数必须在评审白名单内。
3. 不把任意用户文件、远端 TS 或配置脚本送入求值器；从不把目录生成当作执行不可信代码的服务。AST 检查、子进程限时/最小环境用于减少误操作，**不是恶意 JavaScript 的安全沙箱证明**。
4. 一个命令一次新进程，固定版本；源字节在解析前和投影后复核，期间变化则失败、不发布产物。所有导出先完整验证再写文件，不能边求值边落盘。
5. 不提供自动升级/安装依赖路径。若 Native TS 路径因源语法改变失效，先失败；可评审改用既有 Vite 的无服务器转换，或 B 的静态解释，不静默改工具链。

已额外实测 Node 内存 `SourceTextModule` + 类型擦除能求值该源、得到 51 条定义，且新 context 中 `process`/`fetch` 未提供；**此 API 也有 experimental 诊断，且 VM 不是安全边界，因此不作为必须引入的生产安全机制**。推荐落地时以可审查的纯源、闭合输入及失败门禁为前提。

回滚：保留原始源、保留分支和上一次已验收的目录/生成器配对；任何一致性失败都停止本次目录更新和生成请求，不重新启用旧的 Rust 手抄表。若选择 B，须跑同一套源函数对照向量，证明其结果与 A/原 TS 一致，不能用更少条目“成功导出”。

## 4. 拟议目录与来源证明

### 4.1 文件与归属

以下位置已按 §11 审定实施；生成器、Node 测试及三个产物已创建，Rust 消费器仍待实现：

| 拟议文件 | 归属与用途 |
| --- | --- |
| `scripts/migration/generate-model-catalog.mjs` | 开阳；读取受控模型源、生成/检查所有派生产物；无 Electron 依赖 |
| `scripts/migration/model-catalog-contract.test.mjs` | 开阳；Node 内建 test runner，确定性/来源/篡改/语义负例；所有写入只在隔离测试副本 |
| `crates/drawcanvas-core/data/model-catalog.json` | 自动生成的只读模型目录，计划纳入版本控制，禁止手工编辑 |
| `crates/drawcanvas-core/data/model-catalog.expected.rs` | 自动生成的少量摘要/来源常量，供 `CatalogExpectation` 使用；不含第二份模型能力表 |
| `crates/drawcanvas-core/tests/fixtures/model-catalog-semantics.json` | 自动生成的 TS 语义对照向量，仅测试消费，不作为用户默认配置 |
| `crates/drawcanvas-core/src/model_catalog.rs` | 天玑；受限解析、校验、查询与实际 provider 身份绑定；Rust 清单修改由开阳另行收口 |

生成器和产物由同一人更新，Rust 消费器由另一人复核。原版 `scripts/model-regression.mjs`、`src/`、`package.json`、锁文件保持原状；后续新增依赖和根配置另走主会话裁决。最终签名发布前须让生成器、产物和检查入口进入受版本控制的交付，不代表本任务获准提交。

### 4.2 版本与 provenance 字段

| 字段 | 拟议类型/规则 |
| --- | --- |
| `schemaVersion` | 整数 `1`；JSON 形状、字段含义或来源策略不兼容变化时升级，未知值拒绝 |
| `catalogVersion` | `catalog-v1:sha256:<payloadSha256>`；由业务投影内容生成，不依赖日期、应用版本或 HEAD 的无关提交 |
| `provenance.sourcePath` | 固定 `src/shared/domain/models.ts`，仓库相对 POSIX 路径，不能来自命令行任意路径或主目录 |
| `provenance.sourceCommit` | 含该源字节的受控 Git 提交；首版取最近一次修改该固定源的提交，并验证 `commit:path` 的内容，不直接用随原生开发变化的 HEAD |
| `provenance.sourceBlobOid` | 上述提交对应文件的 Git blob ID；本仓库当前为 SHA-1 的 40 位十六进制对象 ID，不能冒称它是裸文件 SHA-256 |
| `provenance.sourceSha256` | 实际参与解析/求值的源文件原始字节 SHA-256，64 位小写十六进制 |
| `provenance.projectionVersion` | 整数 `1`；运行值/派生规则投影改变时显式评审升级；不能用它掩盖原 TS 行为差异 |
| `provenance.generatorPath` / `generatorSha256` | 固定脚本相对路径及本次脚本字节的真实 SHA-256；不含自行嵌入生成脚本的循环摘要 |
| `provenance.toolchain` | 明确本次 Node/TS/Vite 精确版本；批准前基线为 `22.23.2` / `7.0.2` / `8.2.1`，不含可执行文件绝对路径、操作系统用户名 |
| `payloadSha256` | §4.4 所定义业务 `data` 对象的确定性编码摘要；不包含自身、provenance 或 `catalogVersion` |
| `data` | §4.3 定义的业务投影对象 |

当前实测来源（可追溯事实，不是随意填充的示例哈希）：

- `main` 与 `React` 当前均指向 `19d17618d200ba80280f8650e935fc2a72c3f41e`；最近一次修改模型源的提交也是它。
- `git rev-parse 19d17618d200ba80280f8650e935fc2a72c3f41e:src/shared/domain/models.ts` 返回 blob `9dee814846a3984a7cc176f9474d5d1d972f9d84`。
- 当前源原始字节 SHA-256 为 `728b925c611b3d56354b2f02f8ceafa505e54853a85e90a33218adacd1b62304`。
- `git status --short -- src/shared/domain/models.ts package.json pnpm-lock.yaml` 无输出。本文没有伪造尚未生成的 `payloadSha256`、`catalogVersion` 或生成器摘要。

来源验证不依赖远端 `origin` 或网络。读取本地 Git 对象后，以实际内容与工作区字节交叉核验；源有未提交变更时 `--check` 失败，不能声称其来自旧提交。Windows 检出策略若把源转成 CRLF 而与 Git blob 不同，同样明确失败，不自动修改全局 Git 配置；后续由仓库检出策略评审保证受控源字节一致。后续确需修改模型源时，先评审并取得提交授权；本任务不创建提交或改动源。

### 4.3 `data` 的闭合结构

1. `modelKinds: string[]`：从 `ModelKind` 的 TS 字面量联合提取，按联合声明顺序。
2. `adapterIds: string[]`：从 `ProviderAdapterId` 的 TS 字面量联合提取，按联合声明顺序。拒绝无法解释的条件/泛型类型，不能只靠模型中出现过的 provider 反推五类适配器。
3. `imageGenerationAspectRatios: string[]` / `imageGenerationResolutionTiers: string[]`：分别从 `ImageGenerationAspectRatio` / `ImageGenerationResolutionTier` 的 TS 字面量联合提取，保序；当前为 9 个比例与 `standard/2k/4k` 三档。Rust 据此校验映射，不在生成器手写第二份枚举数组。
4. `providers: CatalogProvider[]`：**内置模板分组，不是用户 provider 实例**。按 `adapterIds` 顺序生成 `{ catalogProviderId, adapterId, kindsWithBuiltinModels, builtinModelKeys }`。当前内置模板的 providerId 与 adapterId 同名；生成时验证这种关系，不悄悄猜测未来命名。APIMart 也保留一组，模型 key 和 kinds 数组为空。分组内 key 按 `BUILTIN_PROVIDER_MODELS` 原有相对顺序；kinds 按 `modelKinds` 过滤生成。
5. `imageGenerationSizes: string[]`：原样复制 `IMAGE_GENERATION_SIZES`；含 `auto`，保留声明顺序。`auto` 是尺寸选择值，不是数值宽高。
6. `defaultModelKeys`：只包含 `image`、`chat` 两项，值取两个默认导出；不合成 video/audio 默认，不等于给用户设置默认路由。
7. `models: CatalogModel[]`：按 `BUILTIN_PROVIDER_MODELS` **完整原顺序**复制 `key/providerId/remoteModelId/displayName/kind/description` 与可选 `badge/supportsAutomaticImageSize/imageSizeMappings`。保留缺省与 false 的区别；不存在的 optional 字段省略，禁止写 `undefined`、补虚构值或过滤未知字段后继续成功。所有映射的 `value/aspectRatio/tier` 及其顺序保留。
8. 图片模型额外带 `imageSizing`：`options` 取 `imageGenerationSizeOptionsForModel` 的完整有序 `{value,label}`；`defaultSize` 取 `defaultImageGenerationSizeForModel`；`supportedSizes` 对全局尺寸序列逐项调用 `isImageGenerationSizeSupported` 后过滤，按全局尺寸序列顺序保存，**不把 options 默认项当作有效性证明**；`uiNormalizations` 按全局尺寸顺序记录 `{requestedSize, normalizedSize}`，值取 `normalizeImageGenerationSize`。缺省请求的结果由 `defaultSize` 表达。派生计算使用已核对的模板 key 与 adapterId；无 adapter 参数的同 key 结果也必须对照一致。
9. `unknownImageSizing`：用不与内置 remote ID 冲突的固定合成 key，调用源函数得到未知模型的 options/default/support/normalization 结果；按有 adapter/无 adapter 两种查找模式作测试。当前均只支持 `1024x1024`、不支持 `auto`；这是函数结果，不能在生成器里手写这个能力常量。

不输出 `enabled/available/source/hasApiKey/connectionStatus/baseUrl/secretRef` 或配置中的 provider UUID。`createConfiguredModel` 当前会将 enabled、available 设为 true，但它是显式配置动作的纯 helper，不能因此在启动时自动启用所有内置模型。配置导入、discovered/manual 模型和用户自定义名称仍按核心契约读取/合并。

### 4.4 确定性编码、摘要与 `--check`

- 对 `data` 递归按 UTF-16 code unit 顺序排序**对象键**；数组保持业务顺序；只允许普通 JSON 值。源字符串保持原文，不 trim、NFC/NFD 或翻译，不按模型名重新排序。
- 业务摘要编码命名为 `catalog-json-v1`：对该排序后的 `data` 使用无缩进 `JSON.stringify`，UTF-8、无 BOM、无尾换行；当前字段只有字符串、布尔、数组、对象及有界整数。拒绝 NaN/Infinity、BigInt、函数、symbol、getter、稀疏数组、循环引用和非普通对象。**这不是 D12 的 JCS 实现，也不能替代 RFC 8785 数字规范化**。
- `payloadSha256` 对上述字节计算；`catalogVersion` 由其构造。完整目录使用同一对象键规则、2 空格缩进、LF、一处尾换行；不写生成时间、随机 ID、绝对路径、mtime 或当前分支名。thin Rust 常量与测试向量也采用固定格式及 LF。
- 模型、尺寸映射、选项、路由相关测试输入/结果一律保序；对象键排序不能变成数组排序或集合化。源码注释变更会改变 sourceSha256/provenance，却不必改变业务内容寻址的 catalogVersion；无关原生提交不应使模型目录变化。catalogVersion 只标识本次 data 投影，不声称覆盖任意字符串输入上的全部 TS 函数行为；函数源与语义向量仍须随 sourceSha256 一起审查。
- `--check` 在内存完成相同解析/投影/序列化，比较已存在的三个产物全部字节；**不写目录、不修复文件、不建临时文件、不启动 server/watcher、不刷新缓存、不访问网络**。缺文件、字节不同、脏源、来源对象不匹配、缺导出或不支持语法均非零退出；只输出错误类别和仓库相对路径，不输出配置或秘密。
- 拟议退出码：0 完全一致；1 产物缺失/过期/篡改；2 来源、纯性、schema 或投影错误；3 工具链/依赖前提不满足。不得靠“忽略 provenance 再比较”掩盖不一致。
- 普通生成也先在内存完成全部校验，成功后才按固定受管路径原子替换产物；不能向原版 `src` 写回。多文件替换本身不是单个文件系统事务，失败时必须非零，旧/新混合将被下一次 `--check` 阻止发布；不能把一次成功写入误称整组成功。

## 5. 函数语义不可被目录丢掉

| 源函数/行为 | 必须保留的语义 | 生成/对照方式 |
| --- | --- | --- |
| `createProviderModelKey` | `${providerId}:${remoteModelId}`，保持 remote ID 原文和大小写 | 真实模型逐项等式校验；Rust 用同一规则；合成 provider ID 测试 |
| `findBuiltinModelByKey` | 无 adapter 时 exact key；有 adapter 时按第一个 `:` 后完整 remote ID + adapter 查模板，而不是拿自定义 providerId 当 adapter | 每条模型做 exact、自定义 provider 前缀、正确/错误 adapter、无冒号、空前缀、未知 remote 测试；返回定义可能仍带模板 key，不能直接替代运行时 key |
| `findBuiltinModelsByRemoteId` | 同 remote 的不同 provider 都返回，保留原数组次序 | 所有真实 remote ID 生成结果序列；OpenAI 与中转的同名项不能去重 |
| `inferModelKind` | lower-case 后按 audio → video → image → chat 的正则顺序推断；这是启发式，不是协议支持证明 | 所有真实 remote ID + 合成重叠词 `image-video-voice`、`image-video`、无匹配 ID、大小写变体生成 TS 期望；Rust 若移植该算法须逐项对照，不能只看现有模型的显式 kind |
| 图片 options/default/support | `auto` 可以是第一选项，但默认仍是首个具体 mapping；未知和非 image 的 options 回退与 support 判断不同 | 图片条目的完整 `imageSizing`；所有真实模型、未知 key 对全局 24 尺寸做 support 对照；非 image 单独生成向量 |
| `normalizeImageGenerationSize` | 支持则原值；否则先同宽高比，再按 `abs(log(candidate/source))` 最小值取首个候选；缺省/auto 不支持时走具体默认 | 对每条模型与未知 key 枚举所有全局尺寸 + 缺省；图片表物化 `uiNormalizations`，避免 Rust 重算浮点 tie-break 漂移；同映射重排必须触发检查 |
| `createConfiguredModel` | 默认 source=builtin，enabled/available=true；显式 source 可为 discovered/manual | 合成向量核对；配置用例显式调用，不把其默认标志写进内置目录 |
| `primaryModelKey` | 取指定 kind 路由的第一个 key；无路由返回缺省 | 合成路由向量，包括空路由和保序；实际路由不从目录生成 |
| `isImageGenerationSize` | 仅接受全局表内字符串，不接受数字/非字符串 | 全局表全覆盖及无效输入向量；Rust 受限解析使用该列表 |

尤其不能混淆以下实测结果（不是猜测）：

- `openai:gpt-image-2` 的 options 第一项是 `{value:'auto',label:'自动 · auto'}`，默认尺寸却是 `1024x1024`。
- 它不支持 `720x1280`；**UI helper** `normalizeImageGenerationSize(...,'720x1280')` 返回 `2160x3840`。生成请求显式给出不支持尺寸时必须按 D10/D12 与核心契约返回错误，不得静默调用该 helper 改请求尺寸。
- `findBuiltinModelByKey('synthetic:gpt-image-2','openai')` 返回 OpenAI 模板，模板 key 是 `openai:gpt-image-2`；同 key 以 `minimax` 查询无匹配。用户 provider 的运行时 key 必须重新绑定到实际 provider ID，不能拿模板 key 直接创建任务。
- `openai:gpt-image-2.5` 没有内置条目；真实的是 flare/sunburst 及快照。不能按描述或相似名字补造 alias。
- 对 chat 模型，图片 options helper 可能仍返回方形回退选项，但 `isImageGenerationSizeSupported(...,'1024x1024')` 为 false；UI 或请求入口必须先校验模型 kind。

语义向量是从原函数自动求值产生的期望，不是又一份人手整理表。它们检测 Rust 移植是否偏离，不能代替对原源的审查；任一向量变化都要解释源/投影改变。`inferModelKind` 等无限字符串域无法靠有限样例完全证明，仍需按源算法审查 Rust 实现。

## 6. 真实字段结构样例

下列是当前源码/纯求值结果的**身份与尺寸字段片段**，为说明结构而省略完整目录、其他 50 个模型及其余派生数组；不是可直接用于构建的完整产物，也不表示这些 provider 已配置或可联网：

```json
{
  "schemaVersion": 1,
  "data": {
    "providers": [
      {
        "catalogProviderId": "openai",
        "adapterId": "openai",
        "kindsWithBuiltinModels": ["image", "chat"]
      },
      {
        "catalogProviderId": "apimart",
        "adapterId": "apimart",
        "kindsWithBuiltinModels": [],
        "builtinModelKeys": []
      }
    ],
    "defaultModelKeys": {
      "image": "openai:gpt-image-2",
      "chat": "openai:gpt-5.6-sol"
    },
    "models": [
      {
        "key": "openai:gpt-image-2",
        "providerId": "openai",
        "remoteModelId": "gpt-image-2",
        "displayName": "GPT Image 2",
        "kind": "image",
        "description": "OpenAI · 默认图像生成模型",
        "badge": "推荐",
        "supportsAutomaticImageSize": true,
        "imageSizeMappings": [
          { "value": "1024x1024", "aspectRatio": "1:1", "tier": "standard" },
          { "value": "1536x1024", "aspectRatio": "3:2", "tier": "standard" },
          { "value": "1024x1536", "aspectRatio": "2:3", "tier": "standard" },
          { "value": "2048x2048", "aspectRatio": "1:1", "tier": "2k" },
          { "value": "2048x1152", "aspectRatio": "16:9", "tier": "2k" },
          { "value": "3840x2160", "aspectRatio": "16:9", "tier": "4k" },
          { "value": "2160x3840", "aspectRatio": "9:16", "tier": "4k" }
        ]
      }
    ]
  }
}
```

对应源码：`models.ts:1-3,114-115,127-135,159-167,254-266,452-469`。provider 分组字段是对源运行值/类型的拟议投影；模型字段和七条映射来自真实定义，没有填造凭据、端点或可用状态。

## 7. Rust 最小消费与错误边界

以下是类型形状建议，不是本轮新增代码；serde/sha2 等依赖由主会话按核心契约 §14.5 评审，本任务不自行引入：

```rust
struct ModelCatalog {
    schema_version: u32,
    catalog_version: String,
    provenance: CatalogProvenance,
    payload_sha256: String,
    data: CatalogData,
}
struct CatalogData {
    model_kinds: Vec<ModelKind>,
    adapter_ids: Vec<ProviderAdapterId>,
    image_generation_aspect_ratios: Vec<String>,
    image_generation_resolution_tiers: Vec<String>,
    providers: Vec<CatalogProvider>,
    image_generation_sizes: Vec<String>,
    default_model_keys: DefaultModelKeys,
    models: Vec<CatalogModel>,
    unknown_image_sizing: ImageSizing,
}
struct CatalogProvider {
    catalog_provider_id: String,
    adapter_id: ProviderAdapterId,
    kinds_with_builtin_models: Vec<ModelKind>,
    builtin_model_keys: Vec<String>,
}
struct CatalogModel {
    key: String,
    provider_id: String, // 这里只是模板 provider ID
    remote_model_id: String,
    display_name: String,
    kind: ModelKind,
    description: String,
    badge: Option<String>,
    supports_automatic_image_size: Option<bool>,
    image_size_mappings: Option<Vec<ImageSizeMapping>>,
    image_sizing: Option<ImageSizing>,
}
struct ImageSizing {
    options: Vec<ImageSizeOption>,
    default_size: String,
    supported_sizes: Vec<String>,
    ui_normalizations: Vec<UiSizeNormalization>,
}
struct CatalogExpectation {
    source_commit: &'static str,
    source_sha256: &'static str,
    catalog_version: &'static str,
    file_sha256: &'static str,
}
```

JSON 用 camelCase 映射；各结构封闭字段，必填字段缺失/重复字段/未知 enum 均拒绝，不静默丢弃新能力。`CatalogProvenance` 按 §4.2 逐字段校验；`DefaultModelKeys` 首版仅 image/chat。`ImageSizeMapping` 为 value/aspectRatio/tier，`ImageSizeOption` 为 value/label，`UiSizeNormalization` 为 requestedSize/normalizedSize。kind/adapter enum 优先复用核心契约最终批准类型，不在 UI 和 core 各造一套。

启动校验建议：

1. 只读编译时嵌入的受管 JSON；不把用户任意目录中的同名文件当权威目录。体积建议 ≤1 MiB、深度 ≤32、models ≤1000、providers ≤50、每个尺寸/映射/选项数组 ≤64；先限字节再解析。
2. 验证 schema、版本格式、来源固定路径、完整摘要、提交/对象 ID 格式与构建期待值。运行时不查 Git；expected 常量由开发/CI 在已通过 `--check` 的构建中生成。
3. 全局 key 唯一；`key == providerId + ':' + remoteModelId`；模板 provider 存在且 adapter 已知；默认 key 指向正确 kind；分组 key 与完整模型数组一致；尺寸/mapping/tier/ratio 合法且引用闭合；图片派生表与核验的原函数结果一致，不能假定 options/default 自动等于 supported 集合。非 image 不得被 UI 当作图片能力。
4. 运行时首选核对完整 JSON 文件字节的 SHA-256 与 `CatalogExpectation.file_sha256`，并核对 `catalogVersion`、sourceCommit、sourceSha256 与对应 expected 常量；任一不一致拒绝使用。业务 `payloadSha256` 的重算由生成/检查入口负责，运行时不必另造一套通用 JSON 编码器：完整文件字节匹配已包含 payload 和 provenance 的完整性。若以后要求运行时独立重算业务摘要，须评审 `catalog-json-v1` 的跨语言字节向量，不能擅自拿普通 serde 输出代替。
5. 目录元数据/摘要存在于本体内只能发现损坏，**不能自证可信**。thin expected 常量与 JSON 同改仍需 `--check` 对受控 TS 重新生成校验；Git 评审与最终二进制签名是另一个信任层。不得把内部 hash 称为防恶意修改的签名。

错误遵守核心契约 §14.4.2：目录缺失、版本不支持、来源/摘要不匹配、定义不合法 → `PROVIDER_ERROR` + `MODEL_NOT_CONFIGURED`，内部附固定诊断类别，不回传原文或绝对路径。允许用户继续打开/编辑已有画布，禁止生成；不能清空用户模型配置或回退到内置手写表。单个请求的 kind/size 不合法按 `INVALID_INPUT`（尺寸 detail `UNSUPPORTED_IMAGE_SIZE`）；无原生凭据仍走既有 provider 错误，不因目录存在而绕过鉴权。

## 8. 与 D12 的身份和输入摘要关联

沿用核心契约 §7.1 和当前 §14.1 **评审稿**的身份字段，不另定命名：

| 字段 | 数据来源及约束 |
| --- | --- |
| `providerId` | 实际已配置 provider 实例的 ID，可能是 UUID，也可能是保留的旧内置 ID；不是一律取目录模板 provider ID |
| `adapterId` | 该配置 provider 的协议适配器类别；既有五种 ID 原样保留 |
| `remoteModelId` | 实际模型配置的远端模型 ID，大小写、快照后缀与内容原样；目录只补可匹配的模板能力 |
| `modelKey` | 运行时 `${providerId}:${remoteModelId}`；不能沿用查找函数返回的模板 key |

解析例：用户实例的 ID 若为合成的 `fixture-provider`，adapter 为 `openai`，选择 `gpt-image-2`，则 D12 使用 `fixture-provider:gpt-image-2`，而不是 `openai:gpt-image-2`。这是合成身份示例，不是目录中真实 provider 配置。目录查询按 adapter + remote ID 找能力后，继续保留实际实例身份。

- 先解析具体候选并检查 kind/enabled/available、provider、尺寸、凭据，再按冻结的 D12 投影记录真实请求。显式不支持尺寸直接失败；默认路由跳过不兼容候选，不下调尺寸。
- `catalogVersion`、显示名、badge、描述和源提交属于审查/显示元信息，**不进入 `input-v1`**；否则改一个展示文本就会改变请求身份。只把解析后的实际标识和实际参数交给 D12。它们若因目录更新而改变，输入快照自然改变。
- `uiNormalizations` 只供 UI 选项联动或明确确认前的建议，不得在任务提交后偷偷改有效参数；D12 的“归一化后实际发送值”不能被解读为允许静默变更显式请求尺寸。
- catalog 的 `catalog-json-v1` 与 D12 RFC 8785 JCS 是两份不同用途的编码约定；输入摘要必须继续用通过固定向量的 JCS 实现，不能复用普通 JSON.stringify。
- 当前 D12 投影/用例仍是天玑的评审稿。最终类型名称、UI 调用形状与默认路由重试时的逐候选摘要时机须随核心契约冻结；本文只提出消费约束，不抢先定义第二个 `ResolvedModel` 公共接口。

## 9. 一致性与负例验收设计

以下前三条生成/检查/Node 测试入口已实现并实测通过（§12）；后列原版回归命令是后续集成建议，本任务未重复运行：

```sh
# 显式生成（写入固定的三个受管产物，不改 src 或清单）
node --experimental-strip-types scripts/migration/generate-model-catalog.mjs

# 本地与 CI 硬门禁：仅内存重算、只读比较
node --experimental-strip-types scripts/migration/generate-model-catalog.mjs --check

# 隔离副本中的确定性、来源和篡改负例；会写测试临时目录，区别于 --check
node --experimental-strip-types --test scripts/migration/model-catalog-contract.test.mjs

# 沿用原版检查，确认模型源与保留行为未受影响
pnpm typecheck
node scripts/model-regression.mjs
```

Rust 接入后的测试命令由主会话统一编排，例如 `cargo test -p drawcanvas-core --locked model_catalog`；本任务未运行 Cargo，也没有新增或更改锁文件。

| 检查 | 最低用例与通过判据 |
| --- | --- |
| 字节确定性 | 同源两次内存生成逐字节相同；不同时区、locale、CWD、mtime 和无关 Git HEAD 提交不改变产物；Node/TS/Vite 版本不满足冻结值时明确拒绝 |
| 完整性 | 模型顺序、分组顺序、两套 OpenAI 展开、快照后缀、全部映射/optional 字段与 TS 运行值一致；APIMart 注释不入库，但 adapter 列表不漏它；不合成 video/audio 默认或用户 route |
| 来源拒绝 | 在隔离源副本改模型 ID、能力、注释或 helper 行为而不改变已声明提交，`--check` 非零且不写任何产物；伪造 sourceCommit/blob/path/hash、替换 symlink 同样拒绝 |
| 更新检测 | 在隔离 Git 测试仓库生成合法新源提交，旧产物检查必须失败；重新生成后必须通过。这里只是测试仓库，不提交共享真实工作区 |
| 产物篡改 | 删一条模型、换顺序、改自动尺寸布尔、换首映射、删默认、插入重复 key、修改 payload/hash/expected 常量或仅改空白；`--check` 一律非零；改 JSON 和内部 hash 仍不能骗过源重算 |
| 丢字段/语法 | 源增加新的导出能力字段、未知 AST 节点、import、getter、未知函数调用或无法解释的类型联合，必须失败，不能只导出旧白名单字段并报成功 |
| 尺寸差分 | 所有内置模型 × 全局 24 尺寸 + 缺省，覆盖支持/不支持/auto/默认/同宽高比/最近比率/并列保序；含已知非 image、未知模型和自定义 provider 前缀 |
| 查找/推断 | exact vs adapter 查找、错 adapter、同 remote 多 provider 顺序、无冒号、大小写与正则优先级；模板 key 不覆盖运行时 key |
| 请求边界 | 显式 `720x1280` 不因 UI 归一化表而改成 `2160x3840` 发请求；无模型、无路由、无凭据失败可判；APIMart 无 builtin 不等于拒绝已发现模型 |
| 只读/离线 | 在隔离副本前后比较文件列表、字节、mtime，缺文件也不创建；`--check` 不产生缓存/临时文件；测试 harness 对所有网络客户端设拒绝，并在可用的禁网环境复验；不由纯单元测试声称 OS 级隔离已验证 |
| Rust 消费 | 嵌入目录/expected 校验与生成向量相符；错误 schema、hash、重复键、超大 JSON、未知枚举均闭合失败，不清配置；catalog 版本/文案变化不被擅自加入 D12 哈希 |

`--check` 校验“受控源 → 生成产物”；Rust 语义测试校验“产物/TS 向量 → Rust 查询行为”；原版回归脚本校验“现有配置/路由/协议 mock”。三者不能互相替代，也不能拿原型 GUI 通过当目录一致性证据。

## 10. 方案审查时的核验与未执行项（历史，实施结果见 §12）

已执行（均未写业务源或产物）：

- 读取迁移方案、核心契约所需段落、完整模型源、相关服务/路由和现有回归脚本；加载仓库规范及相关架构/编码参考。
- 核实 Node `v22.23.2`，现有 TypeScript `7.0.2`、Vite `8.2.1`；包根 API 不提供旧的 `createSourceFile`/`transpileModule`，unstable 子路径可导入。
- 原生 TS 只读模块导入成功；真实运行值为 51 模型、24 尺寸；导出/数量/默认/能力分布由运行值核验。
- 用 Vite 公开 TS parser 提取 ModelKind、ProviderAdapterId、ImageGenerationAspectRatio、ImageGenerationResolutionTier 四项字面量类型联合，解析无错误；额外用 Node 内存模块试验复核纯求值及 context 中没有提供 process/fetch，保留 experimental 和非沙箱边界。
- 本地 Git HEAD、React、最近模型源提交/源 blob 核验成功；源文件真实 SHA-256 和相关原版文件干净状态已记录。

方案审查时尚未执行：生成器、目录/expected/语义向量产出、`--check` 与负例测试；这些现已完成，详见 §12。Rust 消费实现或任何 Cargo 命令仍未执行；没有改依赖、提交、切分支、网络 AI、GUI 或旧真实数据。

## 11. 开阳审定的三项与实施边界（2026-11-27）

1. **输出格式与文件归属：批准** schemaVersion=1、内容寻址 catalogVersion、JSON + 仅摘要的生成 Rust 常量 + TS 语义向量三个产物。按 §4.1 的文件归属实施，不生成第二份手写能力表；完整文件摘要是构建完整性检查，不称为签名。
2. **能力边界：批准**首版仅生成模型种类/图片尺寸等本源可证明数据，全协议操作能力交给适配器及其测试。五种 adapter 必须保留 APIMart，即使它没有内置模型；不得由条目数量推断协议能力。显式请求不支持尺寸时拒绝，不采用 UI normalization 改写请求。
3. **执行路线：批准方案 A**，使用现有 Node22.23.2 / TS7.0.2 / Vite8.2.1，仅开发阶段生成，无新 npm 依赖；运行中的 Rust 不依赖这些工具。天玑将运行时身份重绑定、目录错误与尺寸拒绝合入核心契约；D12 逐候选摘要与任务生命周期仍待整体冻结。可先实现生成/检查器和三个产物，不据此批准核心/UI业务编码或 Cargo 依赖变化。

开阳已独立运行当前纯模块，确认 51 模型/24 尺寸、Vite parseSync 可用、默认图片 key 与尺寸，并确认 gpt-image-2 对 720x1280 的 support=false、UI normalization=2160x3840 的区别。生成器读取的受控源字节应先与声明的本地 Git blob 对齐，再对这些已核验字节做类型擦除/求值；不要因再次按可变文件路径导入而把另一份字节当本轮来源。现有白名单/超时/最小环境是工程门禁，不是恶意 JS 的安全沙箱。

通过后估计：生成/检查及完整负例约 1–2 人日，Rust 最小消费及差分对照约 0.5–1 人日，取决于核心 JSON/哈希依赖是否已冻结；这是工程量估计，不是排期承诺。优先完成源一致性与错误闭合，再接 UI；任一新来源或语法超出约定先回到评审。

## 12. 生成器实施与实测记录（2026-11-27）

已创建 `scripts/migration/generate-model-catalog.mjs`、`scripts/migration/model-catalog-contract.test.mjs` 和 §4.1 的三个产物。生成器没有私有代码 helper，因此 provenance 的 `generatorSha256` 覆盖完整生成实现；Node 内置库及精确 Node/TS/Vite 版本为工具链前提，测试代码不参与生产投影。

### 12.1 实际实现

- 固定源先按本地 Git 最近源提交、blob、index mode/OID 与原始工作区字节核验；拒绝脏源、暂存未提交源、非 Git 来源及源/产物符号链接。无关 HEAD 提交不改变 sourceCommit。
- Vite 公开 `parseSync` 提取四个联合并做失败闭合语法/导出/类型字段/调用/全局门禁；未知 import、getter、动态/副作用语法、新字段或导出面不静默通过。Node `stripTypeScriptTypes` 只擦除同一份已验证字节，再以内存 data URL 求值；不会按可变路径重读另一份模块。
- 求值在相同脚本的独立 worker 进程中完成，15 s 超时、受限输出及最小运行环境；发布前重新核对源与生成器字节。worker、AST 检查和 data URL **不是恶意 JavaScript 安全沙箱**。只接受已跟踪、审查过的纯仓库源。
- 所有模型/尺寸/派生选项从真实源导出和函数计算，保留 51 模型、24 尺寸、五 adapter（含 APIMart 空分组）以及原数组次序、optional missing 与 false 的差别。不生成全协议 supportedOperations、用户 provider 实例、凭据或可用状态。
- `--check` 离线，在内存重算并对全部三个文件作逐字节比较；只输出固定错误类别和相对路径。普通生成先全部校验、再逐文件同目录临时写入并 rename；三文件不构成跨文件事务，失败后必须重新 `--check` 才能验收。

### 12.2 运行结果

```sh
node --experimental-strip-types scripts/migration/generate-model-catalog.mjs
# exit 0: model-catalog generate: OK
node --experimental-strip-types scripts/migration/generate-model-catalog.mjs --check
# exit 0: model-catalog check: OK
node --experimental-strip-types --test scripts/migration/model-catalog-contract.test.mjs
# exit 0: tests 23, pass 23, fail 0; 14 top-level tests including 9 negative subtests; 13.08 s
```

真实源保持 `19d17618d200ba80280f8650e935fc2a72c3f41e` / blob `9dee814846a3984a7cc176f9474d5d1d972f9d84` / SHA-256 `728b925c611b3d56354b2f02f8ceafa505e54853a85e90a33218adacd1b62304`。provenance 工具链为 Node `22.23.2`、TypeScript `7.0.2`、Vite `8.2.1`；生成器 SHA-256 为 `20514bcbb2570688f4f63a8fec8a66d791599d3a227c320c0f35bdf98b30938f`。

- payloadSha256：`550bae9209e6676e124ac32b367f74188cb9e1e22eb64311d4655b3422ebb742`。
- catalogVersion：`catalog-v1:sha256:550bae9209e6676e124ac32b367f74188cb9e1e22eb64311d4655b3422ebb742`。

| 产物 | 字节 | 原始文件 SHA-256 |
| --- | ---: | --- |
| `crates/drawcanvas-core/data/model-catalog.json` | 110001 | `65b0944dca2c3e65bc716339437b34c434740ebc1f0535843c230774277cac61` |
| `crates/drawcanvas-core/data/model-catalog.expected.rs` | 1007 | `2e1eb940b9c913854c1edbf24d890eb0da4a8384fe847eef2ffe9e6f9b742e79` |
| `crates/drawcanvas-core/tests/fixtures/model-catalog-semantics.json` | 489317 | `d6edd20e5df8cb40086eb9981f9fdb68e1f8b961d0ea56bbfae2b2a79e69ef37` |

### 12.3 覆盖与消费交接

23 项实质测试覆盖：对象键 UTF-16 排序/非 JSON 值拒绝，51/24/5 源语义，已知图片/非图片/未知模型，支持与 UI normalization 的区别，模型与映射顺序、optional false、精确与 adapter 查找、remote 多 provider 次序、推断优先级、配置 helper 与路由首项；三文件篡改/缺失、伪造 provenance 与内部 hash、脏/暂存/非 Git/符号链接源、合法新源提交后过期及再生成、未知字段/语法/import/getter/global/call/union、依赖版本失败；不同 CWD/TZ/locale、源 mtime、无关 HEAD 的确定性和 `--check` 前后文件列表/字节/mtime 不变。源码负例和提交仅在隔离临时 Git fixture 中执行，未在共享真实仓库提交或改全局 Git 配置。

禁网测试在主进程及 worker 都对常见 http/https/net/tls/dns/dgram/fetch/WebSocket 入口设置拒绝并成功完成 `--check`；这是被测代码路径的离线证据，**未声称 OS 级禁网沙箱已验证**。Node 类型擦除仍为 experimental API；固定版本更改需重新评审。未重跑全量 Rust/JavaScript 构建，不据此称 Rust 消费器通过。

Rust 消费：嵌入 JSON 后以 `MODEL_CATALOG_FILE_SHA256` 核对完整字节，再核对 `MODEL_CATALOG_SCHEMA_VERSION`、`MODEL_CATALOG_VERSION`、`MODEL_CATALOG_SOURCE_COMMIT`、`MODEL_CATALOG_SOURCE_SHA256`；其余常量为 `MODEL_CATALOG_SOURCE_BLOB_OID`、`MODEL_CATALOG_GENERATOR_SHA256`、`MODEL_CATALOG_PAYLOAD_SHA256`、`MODEL_CATALOG_SEMANTICS_SHA256`。expected 文件只有上述摘要/来源常量，没有第二份能力表。

语义 fixture 的字段为 `schemaVersion/catalogVersion/sourceSha256`，以及 `providerModelKeyCases/lookupCases/remoteLookupCases/inferKindCases/configuredModelCases/primaryModelKeyCases/missingRouteCases/isImageGenerationSizeCases/imageSizingCases`。共 1230 个查找用例、108 组尺寸对照、71 组 kind 推断；各组期望都由 TS 函数求值。查找/primary 的无返回值编码为 `expectedKey:null`；缺省 normalization 单列 `missingNormalizedSize`，不在普通 requestedSize 中塞 undefined。

