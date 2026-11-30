# 阶段 3 合成兼容样例

本目录全部是 **SYNTHETIC 合成数据**，没有真实用户画布、媒体、配置或凭据。用途是阶段 3 文档/图/导入/保存的可复用输入；本次没有执行 Rust 导入器、Cargo、GPUI、真实 Keychain 或服务商请求。`manifest.json` 的 `nativeExpected` 是冻结契约的预期，不是原生端已通过记录。

## 直接使用入口

| 输入 | 入口与用途 |
| --- | --- |
| 完整导入包 | [sourceBundle/project.drawcanvas](<sourceBundle/project.drawcanvas>)：version 1、12 类节点、10 条合法 DAG 连线、四个有效媒体文件 |
| 最小文档 | [canvas-min.json](<canvas-min.json>)：空图、合法身份与视口 |
| 缺图诊断 | [missing-media](<variants/missing-media/project.drawcanvas>)：仅图片 A 缺失，图片 B / MP4 / WAV 在对应源目录存在 |
| 恢复迁移 | [legacy-recovery](<variants/legacy-recovery/project.drawcanvas>)：旧 storyboard 结果与 queued/generating/workflow-running |
| 既有异常边 | [legacy-dangling-and-duplicate-edges](<variants/legacy-dangling-and-duplicate-edges.json>)：读取/写回保留，新增同类边按图规则拒绝 |
| 准确容量边界 | [500 节点 / 1000 边](<variants/exact-500-nodes-1000-edges.json>)：500 节点、1000 条唯一合法 DAG 边，无媒体依赖 |
| 新建连线查询 | [graph-operation-cases.json](<graph-operation-cases.json>)：合法、自连、缺节点、类型拒绝、重复、成环、图片未完成、图层拆分单入边 |
| 配置兼容 | [model v8](<settings/model-config-v8-no-native.json>)、[prefs v3](<settings/prefs-v3.json>)、[recent v1](<settings/recent-v1.json>) |
| 大文件/运行时反例 | [large-and-runtime-recipes.json](<large-and-runtime-recipes.json>)：20 MiB 文档、501/1001、25 MiB 图片、符号链接逃逸的临时生成配方 |
| 检查索引 | [manifest.json](<manifest.json>)：每个静态文件字节数/SHA-256、测试操作、预期结果/诊断/语义断言；[verification-summary.json](<verification-summary.json>)：本次真实验证范围 |

完整包布局为：

```text
sourceBundle/
  project.drawcanvas
  library/images/11111111-1111-4111-8111-111111111111.png  # A
  library/images/22222222-2222-4222-8222-222222222222.png  # B
  library/videos/33333333-3333-4333-8333-333333333333.mp4
  library/audios/44444444-4444-4444-8444-444444444444.wav
```

两张 PNG 为 32×32 RGBA；MP4 是既有 ffmpeg 生成并实际解码验证的 32×32 H.264/yuv420p、2 帧、0.5 秒；WAV 是标准库生成的单声道 8 kHz、16-bit PCM、800 帧、0.1 秒。节点 `videoDuration=15` 是需保留的生成参数，不是声称这个小媒体文件长 15 秒。这些是文件有效性证据，不代替 AVFoundation/GPUI 播放、seek 或三平台支持验收。

## 只读源与隔离使用

1. 测试把所需源包复制到私有临时 `source/`，另建独立 `native/`；不要把本目录直接当可写 nativeRoot。源与目标目录不得重叠。
2. 调用 `import_document(source/project.drawcanvas)`。导入总是分配新 UUID v4 `documentId`，`sourceDocumentId` 保留 `aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa`。不能因源 ID 合法而复用原身份。
3. 在测试前后比较源文件字节/SHA-256 与 mtime；原生导入、恢复迁移和保存都不得改源。`Synced` 与 `AfterReplace` 的会话告警仍按核心契约检查，本目录不伪造落盘确认。
4. 重开测试应在关闭活动会话后使用新受管 `documentId`，不要用再次导入冒充重开。
5. 配置文件里的绝对路径均为 `/tmp/drawcanvas-synthetic-stage3/...` 占位。只在测试副本中将其映射到私有临时目录；不要访问这个占位目录或任何真实用户目录。

主文档在 12 类节点中覆盖旧 `CanvasNodeData` **全部 41 个已知字段**，包括所有可选字段。保留断言含 `zoom=8`、`videoDuration=15`、`720P`、900×900 节点、`audioPitch=-10`；图片引用数组 `[A,A,B]` 必须保持次序与重复。额外字段覆盖顶层、节点、连线、视口、图层 slice/bounds、聊天与分镜对象，不能只比较顶层 JSON。

## 同名媒体碰撞

先将 [collision-target-same](<collision-target-same/library/images/11111111-1111-4111-8111-111111111111.png>) 或 [collision-target-different](<collision-target-different/library/images/11111111-1111-4111-8111-111111111111.png>) 的目录内容复制到私有 nativeRoot，再导入完整源包。

- same：目标 A 与源 A 的字节/SHA-256 一致，预期复用原名并给 `MEDIA_REUSED`。
- different：目标 A 是有效蓝色 PNG，与源 A 同名不同内容；预期目标旧文件字节不变，源 A 改用新 UUID 并给 `MEDIA_RENAMED`。`imageFileName`、重复的 `imageFileNames[]`、`imageLayerSourceFileName` 中每个 A 都要一致改写，B 不变。
- [collision-target-different.png](<collision-target-different.png>) 是同一蓝色样例的独立输入，供单媒体导入使用。

## 负例与旧行为差异

[variants](<variants/unknown-version.json>) 下包含未知版本/节点、重复节点 ID、字段超限、null title、零宽度、图层 bounds 越界、转义同名重复 JSON 键、非法 UTF-8、孤立 surrogate、非有限坐标及 64/65 层数组/对象/混合容器。

必须区分“旧验证器接受”与“原生目标接受”：

- 旧 `isCanvasDocument` 不检查节点 ID 唯一性，也不检查边的节点存在性、重复或环。原生重复节点的歧义身份按契约拒绝；**既有**悬空/重复边保留并可诊断，**新增**非法边通过图命令拒绝。
- 旧 JSON 读取用 Node UTF-8 replacement 解码，再 `JSON.parse`。因此非法 UTF-8 会变成 U+FFFD，重复键保留最后项，孤立 UTF-16 surrogate 也能进字符串；这些本次实际验证为旧端接受。原生受限 parser 必须拒绝，不能拿旧端接受作放行依据。
- 深度 64/65 用例的 `nativeExpected=parser_accept/reject` 专门针对容器计数；它不替代额外字段独立深度/容量预算。额外字段预算需遵守开阳冻结的最终策略，不能将 parser 通过直接当文档可写通过。
- [legacy-recovery](<variants/legacy-recovery/project.drawcanvas>) 经旧真实恢复函数变为 13 节点、11 边、2 个 shot-list，三类中断状态均改为 failed；输入对象不变。新加的诊断码是原生目标预期，旧函数本身不返回这些诊断。

大体积样例只给配方，没有在仓库放入 20 MiB 垃圾。501 节点与 1001 边配方已在内存中通过旧真实验证器验证拒绝；20 MiB、25 MiB 及符号链接配方尚未执行，不算对应原生入口已测。生成文件应只写入私有临时目录，例如：

```python
import json
from pathlib import Path

# out 是调用方新建的私有临时目录，不是本样例源目录。
def write_oversize_document(out: Path, fixture_root: Path) -> Path:
    value = json.loads((fixture_root / "canvas-min.json").read_text())
    value["syntheticOversizePayload"] = "x" * (20 * 1024 * 1024)
    target = out / "synthetic-over-20MiB.json"
    with target.open("x", encoding="utf-8") as stream:
        json.dump(value, stream, ensure_ascii=False, separators=(",", ":"))
    assert target.stat().st_size > 20 * 1024 * 1024
    return target
```

## 配置断言

model 配置顶层仍为 schemaVersion 8，**没有 `_native`**。读取时预期 configRevision=0，没有可用的原生凭据。五个 provider 覆盖五类 adapter，九个模型包含 builtin/discovered/manual，以及首版 UI 未显示的 disabled/unavailable 条目。image 路由有三个有序候选；可见路由编辑不能删除未显示模型及既有非敏感字段。

`encryptedApiKey` 仅是 `SYNTHETIC_NOT_A_REAL_CIPHERTEXT` 的 base64 占位，不是可解密密文、API Key 或可用凭据。必须原样保留，不解密，不写到新凭据命名空间。本目录没有 secretRef、原生代次引用或明文密钥；OpenAI 的固定 URL 只为满足原格式，不允许测试发起任何网络请求。

recent 样例包括受管、外部和故意失效的三条记录，不持久化派生 `location`。真实文件存在性扫描/缺失记录清理需要测试用例先在隔离目录材料化，本次仅验证旧形状规范化函数未丢字段。

## 本次验证证据

- `node --experimental-strip-types .local-data/stage3-fixture-preparation-k758998/validate_legacy.mjs`：退出 0；25 个文档 case 的旧行为与预期一致，主图 10 条边逐次通过旧 `canConnect`，8 个新增连线查询通过，恢复迁移和 41 字段覆盖通过。
- 使用原 `canvas-document.ts` / `canvas-graph.ts` / `models.ts` / `seed-content.ts` 的隔离副本。仅将画布验证器的一处运行时相对 import 补 `.ts`；类型 import 由 Node 22.23.2 擦除，业务函数没有重写。
- provider/model/route/recent 的纯 normalizer 以及 preferences 方法从旧 `app-state.ts` 按实际源码范围原样提取，注入真实 models/seed 模块和固定合成 root，输入/输出语义相等。**这不是 Electron AppState、IPC、URL 安全检查、文件系统扫描或 Keychain 的集成验证。**
- Python Pillow、`wave`、既有 ffprobe/ffmpeg：PNG/WAV 读回、MP4 H.264 probe 与实际 decode 均通过；同名同内容/不同内容的 SHA 关系通过。媒体验证前后全部 fixture 字节和 mtime 未变。
- 原始[旧验证报告](<../../../../.local-data/stage3-fixture-preparation-k758998/legacy-validation.json>)、[媒体验证报告](<../../../../.local-data/stage3-fixture-preparation-k758998/media-validation.json>)及[生成记录](<../../../../.local-data/stage3-fixture-preparation-k758998/preparation.json>)均保存在本机证据目录；摘要和 scope 另随 [verification-summary.json](<verification-summary.json>) 入库。

`manifest.json` 索引所有静态文件，排除它自身以避免自引用摘要。每个 accept/reject、诊断和语义断言都要由下一批实际用例运行并采证，不能把样例或本说明当原生功能验收。
