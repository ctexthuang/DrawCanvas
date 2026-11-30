# 阶段 2：宿主 / 存储 / 密钥 / 网络 / 媒体边界试验（天玑）

状态：**部分通过，阶段 2 整体不能判定通过**。宿主文件与隔离目录、原子写、密钥解析语义、URL 策略、媒体容器/编码识别已用合成数据实测；Rust + Ely 原型已在本机构建、启动并完成交互采证（P1/P4/P5/P6/P8/P9/P10、微信与 Apple 拼音、原生文件面板、窗口外释放）。P3b Apple 拼音已通过、旧缺陷判断撤回（§8.4）；P2 首帧/浅色、真实 OS 安全存储、旧 `safeStorage` 互操作、HTTP/TLS/DNS、WebM 原生播放、Windows/Linux 仍未验证，按阻塞记录；平台前提与平台缺口见 §9.1–§9.3。

对应契约：`docs/migration/core-contracts.md` §3、§4.7、§6、§8、§9、§10；阶段裁决见 `plan.md` §5.1 D2/D5/D9/D12/D13。

## 1. 结论摘要

| 试验项 | 结果 | 证据 / 说明 |
| --- | --- | --- |
| 隔离 `nativeRoot` 与目录布局 | **通过（合成数据）** | 显式 `DRAW_CANVAS_NATIVE_DATA_DIR`；fresh root 0700，文件 0600；未读写旧 Electron 目录 |
| 旧根相同/嵌套/符号链接重叠拒绝 | **通过（单元测试）** | 同路径、父子目录、符号链接别名均返回 `STORAGE_CONFLICT` |
| 原子写 + 故障注入 | **通过（合成数据）** | rename 前失败：目标保持旧内容、无 `.tmp` 残留；rename 后目录 sync 失败：目标已替换，错误标记为 `AfterReplace`，耐久性未知 |
| 同进程串行写 | **通过（单元测试）** | 8 线程 × 20 次写同文件，最终文件完整、无临时文件残留 |
| 密钥命名空间 / 脱敏 / 解析语义 | **通过（合成 store）** | 旧密文单独存在时直接 `PROVIDER_NOT_CONFIGURED`，从不触发解密；`Secret` 的 Debug/Display 均为 `[REDACTED]` |
| 旧 Electron `safeStorage` 互操作 | **阻塞，未验证** | 需要 Electron 运行时、合成密文和登录钥匙串；未获授权，不能承诺可解密 |
| 真实 OS 安全存储 | **未实现** | 本阶段零第三方依赖；平台钥匙串选择与依赖评审留到阶段 3 |
| 远端媒体 URL 策略 | **通过（纯策略测试）** | HTTPS/无 userinfo/公网字面量/逐跳重定向/体积上限；DNS 重绑定未覆盖 |
| HTTP/TLS/DNS 实际连接 | **未实现、未验证** | 本阶段不引入 HTTP 依赖；不得据此声称 A8 完成 |
| 媒体容器/编码识别 | **通过（合成样本 + ffprobe 对照）** | MP4/WebM/MP3/WAV/PNG 与 ffprobe 一致 |
| macOS 原生播放 / seek | **部分通过** | MP4(H.264/AAC)、MP4(HEVC)、MP3、WAV 实测可解码/seek/播放；**WebM(VP9/Opus) 失败** |
| GPUI 冒烟独立复核 | **部分通过，阶段 2 不放行** | 格式/严格 Clippy/41 测试/release 构建通过，窗口已启动；P1/P4/P5/P6/P8/P9/P10 在已测范围通过；P3 微信 IME、P3b Apple 拼音（前台切源）、P11 面板、P7 窗外释放已补测；P2 首帧/浅色未验；平台/媒体缺口见 §9.1–§9.3 |
| Windows / Linux | **未验证** | 无对应构建与播放环境；见 §7.3 |

## 2. 环境与试验方法

- macOS `27.2.1`（Darwin arm64），`xcode-select -p` = `/Library/Developer/CommandLineTools`，`rustc/cargo 1.99.0`，`swiftc 6.4.2`，本机 SDK 27.2。
- 本机另有 `ffmpeg 9.0.2` / `ffprobe` / `avconvert`。它们只用于生成和交叉核对合成样本，**不是项目依赖**，未加入工作区清单。
- `drawcanvas-core` 保持零第三方依赖。为遵守“同一时段只由开阳启动工作区 Cargo”的约定，本报告的 Rust 验证使用 `rustc` 直接编译核心包及示例，不生成/修改工作区 `Cargo.lock`，也不与开阳的依赖解析争锁。阶段出口前仍需由工作区统一跑 `cargo fmt/clippy/test`。
- 所有路径使用仓库内隔离目录 `.local-data/`（已 gitignore）；合成媒体放在 `.local-data/spike-media/`，未读取任何真实凭据或用户数据。
- 代码：`crates/drawcanvas-core/src/{layout,atomic,secret,net,media}.rs`，41 个单元测试；示例 `examples/host_check.rs`、`examples/media_probe.rs`；AVFoundation 证据脚本 `docs/migration/spikes/av_media_probe.swift`。

## 3. 数据根、隔离与文件边界

### 3.1 已实现

- `NativeLayout::from_environment()` 只接受显式 `DRAW_CANVAS_NATIVE_DATA_DIR`；未设置时返回 `INVALID_INPUT`，不以“猜默认目录”方式启动。
- 相对环境值按当前工作目录解析；拒绝空路径、相对路径和含 `..` 的最终绝对路径。
- `ensure()` 创建与契约 §3.3 同构的受管目录（另加原生专用 `tasks/`），目录 0700、文件 0600；manifest 仅在缺失时写入固定内容。
- `reject_legacy_overlap()` 对两侧做“最长存在祖先 canonicalize + 余下组件拼接”的比较，覆盖符号链接别名；相同或互为父子返回 `STORAGE_CONFLICT`。
- 本模块不包含旧 userData 路径，不读取/写入 `draw-canvas-data-location.json` 或 `Draw Canvas Data`；旧定位文件导入是阶段 3/4 的显式流程。

### 3.2 实测输出

```text
$ env -u DRAW_CANVAS_NATIVE_DATA_DIR ./.local-data/host_check
error code=INVALID_INPUT message=第 2 阶段必须显式设置 DRAW_CANVAS_NATIVE_DATA_DIR
exit=2

$ DRAW_CANVAS_NATIVE_DATA_DIR=.local-data/native-preview ./.local-data/host_check
root=<repo>/.local-data/native-preview
manifest=<repo>/.local-data/native-preview/draw-canvas-data.json
manifest_bytes={\n  "schemaVersion": 1,\n  "application": "draw-canvas"\n}\n
task_table=<repo>/.local-data/native-preview/tasks/generation-tasks.json
task_table_exists=false
mode[root]=700
mode[settings]=700
mode[tasks]=700
mode[app-settings.json]=600
settings_content={\n  "schemaVersion": 3,\n  "theme": "light"\n}\n
fault_injection_kind_and_replaced=Some((Other, false)) target_unchanged=true
temp_leftovers=[]
serial_last={"write":19}\n
platform_default_root=<home>/Library/Application Support/DrawCanvas Native Preview
legacy_paths_read_or_written=false
```

`stat` 复核：`drwx------ 700`（root/settings/tasks）、`-rw------- 600`（`app-settings.json`、manifest）。

### 3.3 结论与限制

- 默认根、阶段 2 显式隔离根、`tasks/` 路径与 D2/D13 一致；`tasks/generation-tasks.json` 不预先创建，留给阶段 3 任务表用例首次写入。
- 首次创建目录为 0700；**若目录已存在，`ensure()` 不会收紧其权限**（`is_dir()` 时提前返回）。用户手动选的已有目录可能仍是 0755，是否强制 chmod 需要产品/安全评审，不能悄悄改用户目录权限。
- manifest 已存在时只做“非目录、≤4 KB”检查，不解析内容；schema 校验属于阶段 3 JSON 层。损坏 manifest 不得导致覆盖或清空，这一点由后续用例补测。
- 符号链接比较只覆盖“存在祖先可 canonicalize”的情形；极端的悬空链接尾部仍按字面比较，阶段 3 需在创建目录后再做一次校验。

## 4. 原子写与并发

实现对齐契约 §9.1：同目录 `.pid-seq-nanos.tmp` → 写入并 flush → 可选 `fsync(file)` → 0600 → `rename` → 可选 `fsync(dir)`；`SerialWriter` 用每路径 `Mutex` 串行化，避免同进程内两个用例交叉覆盖。

失败语义单独建模为 `AtomicWriteError`：

- `BeforeReplace`：rename 之前（创建/写入/flush/fsync(file)/权限/rename）失败，目标仍是旧内容，临时文件按需清理；
- `AfterReplace`：rename 已成功、目录 `fsync` 失败，**新内容已经可见**，只表示“耐久性未确认”；调用方不得按“未提交”处理，也不得声称旧内容仍在。

这个区分是对契约 §9.1 “保存失败可见 + D8 保存状态机”的实现补充；契约原文没有写 rename 后失败的具体语义，本记录不复述为已冻结条款。

测试结果（41 项中的相关项）：

- `replaces_target_and_writes_atomically`：目标替换成功、无 `.tmp` 残留；
- `target_file_mode_is_0600`：Unix mode = 0600；
- `failed_write_keeps_old_target_and_cleans_temp`：写完部分字节后注入失败，`target_replaced() == false`，目标仍为旧内容、临时文件被清理；
- `directory_sync_failure_reports_replaced_target`：rename 后注入目录 sync 失败，`target_replaced() == true`、目标为新内容、无临时文件残留；
- `durable_policy_also_replaces_target`：`fsync_file + fsync_directory` 路径可执行；
- `serial_writer_keeps_concurrent_writes_whole`：8 线程 × 20 次写同文件，最终内容完整、无临时文件。

待裁决：

1. 当前默认 `WritePolicy::LEGACY_COMPATIBLE` **不 fsync**，与旧 Electron 一致；这不能抵御掉电。建议至少对 `settings/model-config.json`、`tasks/generation-tasks.json`、定位文件使用 `DURABLE`，autosave 是否也开启需性能和体验评审。不能半套实现。
2. 硬崩溃可能在目录里留下 `.tmp`；读取方必须忽略，启动时可做有界清理。本阶段只验证了“rename 前失败会清理”，没有做真实掉电/杀进程测试；rename 后失败没有临时文件可清理。
3. 跨进程锁未实现；`I1` 仍由应用单实例保证。阶段 3 需要单实例/数据根锁的实测，不能只靠约定。

## 5. 密钥边界与旧密文互操作

### 5.1 已实现并通过合成测试

- `Secret` 不实现 `Clone`/序列化；`Debug`、`Display` 固定输出 `[REDACTED]`；唯一明文访问器 `expose_for_authorization()`。
- `ProviderCredential` 的 `Debug` 为手写实现：旧 `encryptedApiKey` 只显示 `[REDACTED]`（保留“是否存在”信息），不会把密文打进日志；测试同时断言旧密文不出现。
- `SecretRef` 只接受受限字符集，配置只保存引用；`SecretScope` 命名空间 = 应用身份 / 数据根标识 / `providerId`，与 D13 一致。
- `SecretStore` 是平台适配边界；阶段 2 只有测试用内存 store，不落盘、不加密，明确标注“合成测试专用”。
- `ProviderCredential` 解析规则：
  - 只有旧 `encryptedApiKey`：`has_usable_api_key = false`，直接返回 `PROVIDER_ERROR + PROVIDER_NOT_CONFIGURED`，**store.get 调用次数为 0**；
  - 原生 `secretRef` 缺失/无效：`PROVIDER_NOT_CONFIGURED`；
  - 原生凭据解密失败：`PROVIDER_ERROR + KEY_DECRYPT_FAILED`；
  - 安全存储不可用：`ENCRYPTION_UNAVAILABLE`；
  - 旧字段原样保留，代码路径不可能把它解密或写回。
- 结论：A7a/A7b/A7c 的“边界语义”在合成 store 上通过；“真实平台存储”仍是阶段 3 实现项。

### 5.2 旧 Electron `safeStorage` 互操作：未验证，不承诺

一手事实（`src/main/application/app-state.ts`）：

- 磁盘字段 `encryptedApiKey` 是 `safeStorage.encryptStringAsync(apiKey)` 结果的 base64（`:1856-1861`），不是明文；
- 读取时先走异步 `decryptStringAsync`，v0 旧密文才回退同步 `decryptString`，`shouldReEncrypt` 时写回新密文（`:419-439`）；
- 对外只暴露 `hasApiKey`（`:1699`），renderer/preload 不接触密文/明文。

本阶段**没有**做互操作验证，原因：

1. 需要在隔离的 Electron 配置中生成合成密文，并访问/创建登录钥匙串条目；这会改动系统钥匙串，属于未授权操作；
2. Rust 侧尚无 macOS Security.framework / Windows DPAPI / Linux libsecret 实现，无法完成“解密再比对”闭环；
3. 即使用合成数据验证通过，也不能直接外推到用户真实 Key：签名、钥匙串 ACL、迁移后应用身份、不同 Electron 版本都会影响结果。

后续最小验证方案（需开阳批准、建议在可丢弃的 macOS 用户/测试钥匙串中做）：

1. 用临时 `userData` 启动 Electron，仅对合成串 `TEST_ONLY_<random>` 调用 `encryptStringAsync` 和旧同步 API，导出两份密文；
2. 在 Rust 侧用显式创建的测试钥匙串条目/DPAPI 句柄解密，比对明文；记录 macOS 签名与钥匙串 ACL 行为；
3. 测试后删除密文 fixture、临时钥匙串条目和临时配置；
4. 只有通过才更新“旧密文可用性”结论；否则继续沿用现有回退：旧字段不动，UI 要求重新配置，原生配置只存 `secretRef`。

平台风险：macOS 依赖 Keychain 条目与访问控制；Windows 可用 Credential Manager 或 DPAPI（用户绑定，跨用户不可用）；Linux libsecret/kwallet 不是必有组件，缺失时必须返回 `ENCRYPTION_UNAVAILABLE`，不能退回明文文件。

## 6. 远端媒体网络边界

已实现的纯策略（`net.rs`）：

- 仅 `https`，拒 userinfo、空 authority、控制字符、超长 URL；
- 主机字面量：拒 localhost/`*.localhost`/`*.local`/`*.lan`/`*.internal`/`*.localdomain`、单标签、私网/回环/链路本地/CGNAT/组播/文档地址等，IPv4/IPv6 均覆盖；
- 重定向最多 4 跳（与 `image-generation-client.ts:14,554` 一致），每一跳重新走完整校验，支持绝对、协议相对、绝对路径、查询串和相对路径；
- 流式体积守卫：Content-Length 预检 + 分块累计，超限映射 `PROVIDER_INVALID_RESPONSE + RESPONSE_TOO_LARGE`；通用 JSON 上限 40 MiB（`image-generation-client.ts:12`）。

测试覆盖：http、userinfo、localhost/私网 IPv4/IPv6、畸形端口、超长 URL、相对/协议相对重定向、重定向到私网、5 跳拒绝、声明与流式超限。全部通过。

补充回归：非标准 IPv4 写法（`127.1`、`0177.0.0.1`、`0x7f.0.0.1`、`1.2.3.999`、`1.2.3`、`1.2.3.4.5`）一律按 `InvalidHost` 拒绝，避免被后续解析器规范化成回环/私网地址；标准 `8.8.8.8`、`1.1.1.1` 与含数字的正常域名（`123.example.com`）仍通过。

**未覆盖的硬缺口**：

- 只做主机名字面量检查，**没有 DNS 解析结果校验**；公网域名可解析到内网（DNS rebinding）。阶段 3 的 HTTP 适配器必须在连接/每次重定向后校验实际 socket 地址，不能只复用本模块。
- 没有实现 HTTP 客户端、TLS 验证、代理、超时；不能声称 A8 或 `PROVIDER_TLS` 已验收。
- 任何情况下不得放宽证书校验；`PROVIDER_TLS` 的分模态降级规则在适配器层实现，本模块不涉及。

## 7. 媒体：容器 / 编码 / 实际播放能力

### 7.1 三层验证方法

1. **容器/编码识别**：`drawcanvas-core::media::probe_file`（纯 Rust，魔数 + 有限 MP4 box / EBML / WAV fmt / MP3 帧头解析）；
2. **客观对照**：`ffprobe` 读取同一合成文件；
3. **平台实际能力**：`docs/migration/spikes/av_media_probe.swift` 用 AVFoundation 做轨道枚举、音频解码 + 中点 seek、视频中点帧解码、1 秒播放。

合成样本由 ffmpeg 生成（表中均为 `{uuid}.{ext}`，符合契约 §4.7）：

```sh
ffmpeg -f lavfi -i testsrc=size=320x240:rate=10 -f lavfi -i sine=frequency=440:sample_rate=44100 \
  -t 2 -c:v libx264 -pix_fmt yuv420p -c:a aac -movflags +faststart <uuid>.mp4
ffmpeg -f lavfi -i testsrc=size=320x240:rate=10 -f lavfi -i sine=frequency=440:sample_rate=48000 \
  -t 2 -c:v libvpx-vp9 -b:v 200k -c:a libopus <uuid>.webm
ffmpeg -f lavfi -i sine=frequency=440:sample_rate=44100 -t 2 -c:a libmp3lame -b:a 128k <uuid>.mp3
ffmpeg -f lavfi -i sine=frequency=440:sample_rate=44100 -t 2 -c:a pcm_s16le <uuid>.wav
ffmpeg -f lavfi -i color=c=red:size=8x8 -frames:v 1 <uuid>.png
ffmpeg -f lavfi -i testsrc=size=320x240:rate=10 -t 2 -c:v libx265 -tag:v hvc1 -movflags +faststart <uuid>.mp4
```

### 7.2 结果矩阵

| 样本 | ffprobe | 核心包 probe | AVFoundation 实测 | 判定 |
| --- | --- | --- | --- | --- |
| MP4 H.264 + AAC | h264 / aac | `mp4`, `H.264 + AAC` | 2 tracks（avc1/aac）；音频解码 + 中点 seek 各 1024 帧；视频中点帧解码 320×240；播放 1 s 后 `currentTime=0.80` | **通过** |
| MP4 HEVC | hevc | `mp4`, `HEVC` | 1 track（hvc1）；视频中点帧解码 320×240；播放 `currentTime=0.99`；无音轨，音频接口报错属预期 | **通过** |
| WebM VP9 + Opus | vp9 / opus | `webm`, `VP9 + Opus` | `playable_status=2` 但 `duration=0`、`tracks=0`；`AVAudioFile` 报错 `1954115647`；`avconvert` 报 `unable to read … .webm` | **原生播放失败** |
| MP3 | mp3 | `mp3`, `MPEG-1 Layer III` | 1 track（`.mp3`）；音频解码 + seek；播放 `currentTime=0.94` | **通过** |
| WAV PCM | pcm_s16le | `wav`, `PCM 16-bit` | 1 track（lpcm）；音频解码 + seek；播放 `currentTime=0.90` | **通过** |
| PNG | png | `png`, 无编码 | 仅作图片格式校验，不做“播放” | 通过 |

核心输出：

```text
file=…11111111….mp4  kind=Video container=mp4  codec=H.264 + AAC  bytes=29854
file=…22222222….webm kind=Video container=webm codec=VP9 + Opus   bytes=32907
file=…33333333….mp3  kind=Audio container=mp3  codec=MPEG-1 Layer III bytes=33061
file=…44444444….wav  kind=Audio container=wav  codec=PCM 16-bit   bytes=176478
file=…66666666….mp4  kind=Video container=mp4  codec=HEVC         bytes=9101
```

AVFoundation 关键输出（已删去绝对路径）：

```text
=== …11111111….mp4 ===
playable_status=2  duration=2.0  tracks=2
track_media=vide codec=avc1
track_media=soun codec=aac
audio_decode_frames=1024 audio_seek_decoded_frames=1024
video_seek_decode=ok size=320x240
playback_current_time=0.803426839

=== …22222222….webm ===
playable_status=2  duration=0.0  tracks=0
audio_file_error=… (com.apple.coreaudio.avfaudio error 1954115647.)

=== …66666666….mp4 ===
playable_status=2  duration=2.0  tracks=1
track_media=vide codec=hvc1
video_seek_decode=ok size=320x240
playback_current_time=0.993444416
```

### 7.3 解读与平台影响

- 容器/编码识别与 ffprobe 一致，说明**校验层**可用；它不等于能解码，报告和验收必须分开写三层。
- macOS AVFoundation 对 MP4 H.264/AAC、HEVC、MP3、WAV 具备实际播放/seek 能力；**WebM(VP9/Opus) 不可用**。
- **重要假阳性**：WebM 的 `playable` 键加载状态为 2（`AVKeyValueStatus.loaded`），但轨道数 0、时长为 0。UI/适配器不能只看这个状态，必须同时验证轨道、时长、首帧/中间帧解码。
- Windows 预期：Media Foundation 原生覆盖 MP4(H.264/AAC)、MP3、WAV；HEVC 依赖系统 “HEVC Video Extensions”（不一定安装）；VP9/Opus 依赖 Web Media Extensions/系统组件。**未实测，不能标记支持**。
- Linux 预期：GStreamer 插件集合随发行版差异很大（good/bad/libav），MP4/MP3/HEVC/VP9 都可能缺；**未实测，不能标记支持**。
- 结论：若“WebM 可在三平台播放”是硬需求，必须引入经许可证/安全评审的解码依赖或转码方案；仅靠 AVFoundation/Media Foundation 不能兑现。若 P0 只要求 MP4 + 现有音频，macOS 已有可验证路径，但 Windows/Linux 仍需各自实测。
- 需要开阳裁决的选项：
  1. **（推荐 P0）** 原生播放限定 MP4(H.264/AAC；HEVC 按平台能力探测) + MP3/WAV，WebM 保留文件与历史但 UI 明确“当前平台不支持播放”，不承诺三平台；
  2. 引入第三方解码（ffmpeg/libav 或平台扩展）并完成许可证、二进制体积、漏洞与沙箱评审后再承诺 WebM；
  3. 导入/生成时转码为 MP4（有质量与耗时成本，且改变“保真”语义）。
- 契约偏差发现：Electron 的拖放/导入路径允许 `.jpeg`（`src/main/index.ts:518`），但契约 §4.7 的生成文件只写 `{uuid}.png|jpg|webp`。本试验的媒体名校验按契约拒绝 `.jpeg`；如果导入路径必须接受 jpeg，需要先改契约并明确重命名策略，不能由实现偷偷放宽。

### 7.4 探针限制（不是解码器）

- MP4 只读前 64 KiB；小于 16 MiB 的视频读全文件，因此能识别 `moov` 在尾部的样本；更大的非 faststart 文件会得到 `codec=None`，阶段 3 需流式 box 解析。
- WebM 用有界 EBML walk 读取 `DocType`/`CodecID`，不是完整 demuxer；不校验 cluster/CRC。
- `mp4a` 统一报 “AAC”，未解析 `esds` 的 objectTypeIndication；真正的协议适配器需要更精确。
- PNG/JPEG/WebP 只校验魔数与扩展名，不验证完整解码；UI 大图解码需后台任务。
- 媒体文件名严格 UUID v4 + 白名单扩展名；`../`、绝对路径、错误版本/变体均拒绝，测试通过。

## 8. 独立复核 GPUI 冒烟：阻塞

摇光的 `docs/migration/gpui-spike.md` 明确写着“窗口尚未编译、尚未启动，所有待测项必须实测”；开阳的 `docs/migration/dependency-spike.md` 也记录 `Cargo.lock`、`cargo metadata`、fmt/clippy/test/build 均待执行。截至本记录，仓库**没有 `Cargo.lock`**，因此没有可复核的窗口、截图或交互日志。
阶段 2 已因原型源码问题被开阳退回定点修正（`Entity` 导入、panic 路径、焦点/按钮可遍历性、日志脱敏、文件对话框缺口等），本记录不复核未修正版本为通过。

按代码静态复核 `crates/drawcanvas-app/src/prototype.rs`，以下点必须在实测时验证或修正：

1. **拖拽松开丢失**：`on_mouse_up` 挂在画布元素上；指针移出画布后松开可能收不到事件，`dragging` 卡住。正式实现应使用窗口级鼠标捕获/全局 mouse-up。
2. **滚轮方向与步长**：`zoom_at` 的数学锚点正确，但 `ScrollDelta::Pixels/Lines` 的正负方向、`WHEEL_LINE_PX=18` 是否与 React 手感一致，只能实测；不能先写“通过”。
3. **坐标基准**：`CANVAS_TOP=56` 是硬编码，只减了 y；若窗口有边框/工具栏换行/DPI 缩放，世界坐标会偏。正式实现必须读真实元素 bounds。
4. **图片解码线程**：`Image::from_bytes` 在构造函数里同步执行；32×32 无问题，但阶段 3 的大图必须离开 UI 线程。
5. **输入法**：P3 只看上屏后的字符数与是否含 CJK；组合串、候选窗定位、焦点切换未验证。中文输入必须由人实际用 IME 操作，不能用脚本伪造。
6. **文件对话框缺失**：阶段 2 出口要求“文件对话框和拖放有实测”，原型明确把文件对话框排除在外。这是阶段门槛缺口，需要补一个独立试验或调整阶段定义。
7. **API 依据**：摇光说明接口核对基于本机缓存的 GPUI 0.3.8 + Ely 0.3.0 源码，0.3.14 只能靠编译确认；我同意这个限定，不能在编译前采信 `TextInput`/`Theme::set_palette`/拖放签名。
8. **WebM 假阳性教训同样适用于媒体节点**：不要用“playable 标志”或“扩展名”代替轨道/首帧检查。

拿到构建结果后，我计划独立执行：用隔离 `CARGO_TARGET_DIR` 启动窗口 → 保存 stdout → 用 `screencapture` 记录窗口截图 → 逐项核对 P1/P2/P4/P5/P6/P7/P10；P3/P8/P9 需要人工输入、Finder 拖放，不能由我单方面勾选；文件对话框单独补测。未完成前，GPUI 部分继续标 blocked。

### 8.1 窗口采证工具与录屏权限（构建后待采）

工具：`docs/migration/spikes/capture_window.sh` + `window_capture.swift`。

- 只接受目标 PID（可选输出路径）；不接受任意窗口 ID、区域或标题匹配。
- 用 `CGWindowListCopyWindowInfo` 只筛选该 PID 的 layer 0 在屏窗口，选面积最大的一个，再用 `/usr/sbin/screencapture -x -o -l <window id>` 只截该窗口；不激活、不移动、不调整任何窗口。
- `--check` 只调用 `CGPreflightScreenCaptureAccess()`，不触发授权弹窗、不截图、不改系统设置。
- 采集后读取 PNG 签名与 IHDR 宽高，并用 `shasum -a 256` 输出校验值；找不到该 PID 的 layer 0 窗口时直接失败，不猜测。
- 脚本不做 `ps` / `kill -0` / `pgrep` 等进程查询，也不读进程名或命令行；目标 PID 只由调用方提供，窗口归属完全由 `CGWindowListCopyWindowInfo` 的 owner PID 过滤。
- 首次编译把 Swift module cache 放在仓库内 `.local-data/`，避免沙箱写入 `/var/folders`。

当前实测：

```text
$ ./docs/migration/spikes/capture_window.sh --check
screen_recording=denied
check_exit=3
```

2026-11-27 00:05 复查仍为 `denied`（同一只读检查）。因此尚未采证：未调用授权请求，未运行 `screencapture`，未操作任何窗口。release 二进制 `target/release/drawcanvas-native-preview` 已存在，但构建完成与窗口状态仍以开阳的构建结论为准；看到原型进程短暂运行时也没有附着或截图。

解除条件：用户手动给宿主终端/DSH 进程授予“屏幕录制”权限后，重新运行 `--check`；通过后再由开阳确认构建完成，按目标 PID 采证。若无法授权，阶段 2 的窗口视觉证据保持 blocked，不能用代码审查代替。

### 8.2 AX 只读控件检查（PID 3372 / 窗口 4374，2026-11-27）

- 权限：`AXIsProcessTrusted()` → `granted`；未请求授权、未发送输入、未设置焦点、未执行任何 AX action。
- 工具：`docs/migration/spikes/ax_inspect.swift` / `ax_inspect.sh`，只接受 PID + CGWindowID，按标题/包围盒匹配目标窗口后遍历；原始输出：`docs/migration/spikes/ax-3372-4374.log`。
- 初版遍历把 `AXChildren` 用 `[AXUIElement]` 桥接，Swift 6.4 静默返回空数组，只看到 7 个原生节点；改用 `CFArray` 直接读取后复采为 14 个节点。以下为复采结果。

| 深度 | 角色 | 标签 / 标题 | 坐标 x,y | 尺寸 w×h | 备注 |
| --- | --- | --- | --- | --- | --- |
| 0 | `AXWindow` | `DrawCanvas Native Preview — GPUI spike` | 80,80 | 1100×792 | focused，action `AXRaise` |
| 1 | `AXGroup` | — | 80,112 | 1100×760 | 内容容器 |
| 2 | `AXTextField` | 中文输入试验：输入「破军」或 emoji | 378,129.5 | 214×21 | enabled；未读取输入值 |
| 2 | `AXButton` | 缩小 | 791,126 | 52×28 | action `AXPress` |
| 2 | `AXButton` | 100% | 851,126 | 61×28 | action `AXPress` |
| 2 | `AXButton` | 放大 | 920,126 | 52×28 | action `AXPress` |
| 2 | `AXButton` | 剪贴板回环 | 980,126 | 91×28 | action `AXPress` |
| 2 | `AXButton` | 选择文件… | 1079,126 | 88×28 | action `AXPress` |
| 1 | `AXButton` | —（关闭） | 88,88 | 16×16 | 原生标题栏 |
| 1 | `AXButton` | —（最小化） | 111,88 | 16×16 | 原生标题栏 |
| 1 | `AXButton` | —（全屏） | 134,88 | 16×16 | 原生标题栏 |
| 1 | `AXStaticText` | `DrawCanvas Native Preview — GPUI spike` | 162,88 | 273×14 | 窗口标题文本 |

结论：

- 工具栏的文本输入与 5 个原型按钮（缩小/100%/放大/剪贴板回环/选择文件…）有可读的 AX role、标签和屏幕坐标；本轮没有用 AX 触发，因此“可定位”不等于“可用”。
- 画布内容、图片卡片、世界坐标轴、指针十字线、底部状态栏没有出现在 AX 树中；P4/P5/P6/P8/P9 不能靠 AX 证明，仍需截图或人工操作。
- P10 的 Tab 顺序不能由只读检查证明；需要实际按键测试。P11 的“选择文件…”只能说明按钮存在，打开/取消/路径回填都要实际操作。
- 这同时是一个可访问性缺口：自绘画布内容没有 AX 暴露，后续需单独评审（不影响本阶段“只读检查”结论，但不能标记为可访问性通过）。

### 8.3 真实交互报告只读复核（2026-11-27）

对象：`.local-data/evidence/k-c72fc3/report.md` 及其 JSON/AX/截图；本次只读复核，未发送输入、未启动实例、未改权限。

- **P5 坐标**：`global_probe (80.5,168.5)` 对应画布原点（窗口 80,80 + 标题栏 32 + 工具栏 56 = 168）；截图为指针 `(0,0)`、世界 `(-80,-70)`。拖 100px 后仍为指针 `(0,0)`、世界 `(-180,-70)`，与 pan `80→180` 一致。结论成立。
- **P6 缩放**：锚点全局 `(280,328)` 换算到画布 `(200,160)` 与 AX/窗口布局一致；100%→157% 前后世界均为 `(120,90)`；250% 封顶与 20% 封底截图一致；line 事件 `-2` 按 `18px/line × 0.0015` 计算约 106%，与截图一致。结论成立。
- **P7 拖拽**：动作日志确认真实 drag `(500,400)→(500,140)`（工具栏释放）；返回画布后的截图指针 `(420,232)`、世界 `(240,383)`，推导 pan 前后均为 `(180,-151)`，卡片红色 bbox 仅差 1px。结论“松开后不再平移”成立。**但报告里的 `toolbar_release_pointer (420,11)` 不是释放点**，而是离开画布前最后一次 canvas-local 指针读数；实际释放是全局 `(500,140)`。该字段名应改为“last_canvas_pointer_before_release”或删除，避免读者误读。
- **P9 拖放**：Finder 侧 JSON 确认 1/2 个文件的选中行数与 URL/legacy payload 均为 1/2；稳定帧截图状态栏分别为“拖入 1/2 个文件”，截图无文件名；`/tmp/gpui-spike.log` 的 `[spike] dropped` 行只有数量，未出现路径/文件名。应用日志无逐行时间戳，不能把某一行绑定到最终两次 drop，报告对此保留边界是正确的。
- **P10 键盘**：`P10-tab-1..7.json` 的 focused 控件与报告的 `缩小→100%→放大→剪贴板回环→选择文件…→输入框→缩小` 逐拍一致；Shift-Tab 两份 AX 快照分别为选择文件、剪贴板；Enter/Space 截图状态为 90%/81% 且焦点环在“缩小”。结论成立，但“从输入框出发”的初始焦点由 AX 设置，只能证明遍历顺序，不能证明启动默认焦点。
- **仍缺**：P3 真实 IME 组合/候选窗、P11 独立文件面板像素；P2/P4 的部分项。阶段 2 仍不能放行。

（2026-11-27 晚的补测 `k_a98889` 已补微信 IME、P11 像素和 P7 窗外释放；Apple 拼音已在 §8.4 结案为旧测试条件不足，`k_7cf344` 前台切源复验通过；不覆盖本节的日期边界。）

本次复核没有修改报告、原型或证据文件；如摇光要回填，建议只修正 P7 字段名并保留上述边界。

### 8.4 Apple 拼音：路由追踪、装置缺陷与撤回（只读）

对象：`k_a98889` 的 P3 对照（`.local-data/evidence/k-a98889-20261127T2103/`）与 `k_7cf344` 的前台切源复验（`.local-data/evidence/k-7cf344-20261127T2208/`）。本次只读：未发送输入、未切换输入源、未改原型或依赖源码。

**定性状态（2026-11-27 22:20 更新）**：P3b **已通过**。`k_7cf344` 用原型前台的系统输入菜单选中「简体拼音」（可见 `AXMenuItem`、`AXMenuItemMarkChar=✓`），raw 键 `[35,31,38,32,45]` 得到带组合下划线的 `po jun`（AX value `po jun`、6 字符、含中文否），空格 `49` 提交「破军」（2 字符、含中文是）；截图 `apple-timed-composing.png`（sha256 `4a437b7e…`）/ `apple-timed-committed.png`（`d9807eec…`）。此前“Apple 拼音在 GPUI 中只出字母”的兼容缺陷判断**撤回**：那一轮用 helper 后台 `TISSelectInputSource` 切源、又用 helper 自己的读回当依据，不能证明原型自己的输入上下文已切换。下面保留当时的推断记录，用来说明旧对照为什么不充分；不再作为产品缺陷依据。

**实际构建源码**：`Cargo.lock` 把 `gpui-pre-macos` 补丁到 `927fe68a…`；`cargo metadata` 的 `manifest_path` 落在 `.cargo-cache/git/checkouts/ely-gpui-components-4ffb27a9f1019825/927fe68/vendor/gpui-pre-macos`，不是 `~/.cargo` 下的 checkout。以下行号都指这份副本。

**路由**（`window.rs`）：

- `keyDown:` / `performKeyEquivalent:` → `handle_key_event`（:2906）。先算 `is_composing`（:2946，input handler 有 marked range）。
- `is_ime_printable_key`（:2966–2983）要求：`key_char` 可打印、无 control/function/platform、`is_ime_input_source_active()`（:2879–2904，TIS 当前源 `type == TISTypeKeyboardInputMode` 且非 ASCII-capable）、`query_prefers_ime_for_printable_keys()`（`gpui-pre/src/platform.rs:2381`，无 pending keystroke 且 handler 接受文本；`EntityInputHandler` 默认 true，`input.rs:127/297`）。
- 命中：`[inputContext handleEvent:]`（:2996–3004）；IME 处理或 `doCommandBySelector:` 返回后直接返回（:3006–3011），不会到 :3041 的兜底。
- 未命中：先 GPUI keybinding（:3014–3017）；仍没人处理才 `[inputContext handleEvent:]`（:3041）。普通键盘布局在这里把按键变成 `insertText:` → `insert_text`（:3737）→ `replace_text_in_range` → Ely（`crates/ely-core/src/forms/text/ime.rs:57`）。

**判读**：

- OS 按键把普通字符送进 Ely 的代码路径只有 `insertText:`（组合串走 `set_marked_text`）；`dispatch_input`（`gpui-pre/src/window.rs:6085/6997`）只用于程序化 `dispatch_keystroke` 与多击重放。**据此推断** `pojun` 走的是 `insert_text`（`:3737`），但这是从截图和代码路径反推，原型进程内没有记录实际调用，不能当作已证事实。
- Apple 的组合截图是 `pojun`、无下划线、状态栏 5 字符；Ely 只对 `marked` 画下划线（`crates/ely-core/src/forms/text/element.rs:126`），微信同轮是带下划线的 `po'jun`。**据此推断** Apple 轮没有建立 marked range、没有走 `set_marked_text`（:3759），不是“组合了但没上屏”；同样属于推断，未做原型端 `setMarkedText` 跟踪。
- 空格在 `pojun` 后只是插入空格；按 Apple 拼音的常规行为，若组合会话已建立，空格应当提交候选。**推断**：prototype 当时没有 Apple 拼音的组合会话，有效输入上下文表现为普通键盘布局。但具体是 gate 为 false、`handleEvent:` 没有连到 Apple，还是别的原因，当前不能判定；gate 为 false 时字母走 :3041，gate 为 true 但上下文没有 Apple 会话时 `handleEvent:` 也按普通布局插入字母，两条路都能产生裸字母。
- 微信轮在同一个 prototype 上能组合并提交“破军”，至少证明 GPUI 的输入上下文、`setMarkedText` 接收和 Ely 的 `replace_and_mark_text_in_range` 可用；问题限定在 Apple 拼音的接入，而不是整条 IME 路径。
- **复验结果（`k_7cf344`）**：原型前台、经系统输入菜单切到 Apple 简体拼音后，同一个 prototype 上同样得到带下划线的 `po jun` 和提交「破军」。因此旧轮的裸字母归因于**测试装置切源不充分**，不是 GPUI/Ely 缺陷；当时对“字母必然走 `insertText:`”的推断也不再需要成立。新证据边界：Apple 候选窗未单独采像素；按键是 HID 合成事件，不是人手物理键；未覆盖窗口移动、多屏、长组合串或其他输入法。
- `tis_probe` 实测：`com.apple.inputmethod.SCIM.ITABC` 与 `com.tencent.inputmethod.wetype.pinyin` 都是 `TISTypeKeyboardInputMode`、`asciiCapable=false`。两者在属性上都满足 `is_ime_input_source_active()`；差异不在源类型/ASCII 属性。

**证据缺陷**：

- `P03-IME-control.json` 的 `actual_source` 由 helper 自己的 `TISCopyCurrentKeyboardInputSource()` 读取（`supplement.swift:96/148`），不是 prototype 进程的；它只证明 helper 的切换请求成功。
- AppKit 参考窗口与 `TISSelectInputSource` 在同一个 helper 进程，切换对该进程立即生效；“参考窗口正常”不能当作 GPUI 的对照。
- `runTrial` 的顺序是 `activateTarget()`/点击 → 0.8 s → `TISSelectInputSource`（`supplement.swift:174–176`）。Apple 轮是“激活后切源”；微信轮切换前全局源已是微信（上一轮结尾恢复 `original`）。两轮不是同一实验条件。

这些缺陷解释的是旧轮对照为何无效，不是产品缺陷；`k_7cf344` 改由前台原型自己经系统菜单切源后，P3b 已通过。

**外部佐证（不是本机复现）**：macOS 27.0 的独立测量显示，后台进程用 `TISSelectInputSource` 切到 Google 日语后，菜单栏已显示切换，但前台 app（TextEdit）仍输入英文字母；同条件微信输入法 9/9 成功、Google 1/16，作者归因为输入法未连接到焦点 app，且公开 API 读不到该连接状态（[Qiita](https://qiita.com/shunmei_cho/items/02a88bd3658fd34c9172)）。本机 macOS 27.2.1（26B131）。该证据只说明“out-of-process 切源后的字母输入不能直接归因于被输入 app”。

**结论**：P3b 通过（注边界）。旧轮“只出字母”是测试装置问题：跨进程 `TISSelectInputSource` 不能证明原型的输入上下文已切换，helper 读回也不是原型侧状态；改成前台原型经系统输入菜单切源后，Apple 拼音的组合与提交都正常，与微信拼音一致。因此不记 GPUI/Ely 兼容缺陷、不修改 vendor、不需要回调插桩。新的 IME 采证前提见 §9.1：必须由前台原型自己切源，不能用后台 TIS 切换 + helper 读回代替。

## 9. 阶段 2 出口状态

| 出口条件 | 状态 |
| --- | --- |
| 上游版本/许可证/工具链固定 | 已固定：`Cargo.lock` 锁定 `927fe68a`；许可/安全审查见 `dependency-spike.md` |
| Rust + Ely 最小窗口本机可构建运行 | 已通过：release 构建、隔离实例 PID 3372 建窗；工程侧记录见 `gpui-spike.md` §9.3/§9.5 |
| 中文输入、图片、缩放/坐标、文件对话框、拖放实测 | 部分：微信 IME 组合/候选/上屏、P3b Apple 拼音（前台切源，组合 `po jun` + 提交「破军」）、P4 100/50/20%、P5/P6/P7/P9/P10、P11 原生面板已测；P2 首帧/浅色未验 |
| 视频/音频经验证的原生方案或明确阻塞 | **部分**：macOS MP4(H.264/AAC、HEVC)/MP3/WAV 已验证；WebM 明确阻塞；Windows/Linux 未验证 |
| Windows/Linux 构建前提与验证环境 | **未验证** |

因此阶段 2 仍不能整体通过：Windows/Linux 环境与跨平台媒体未验证，P2 首帧/浅色未验；P3b Apple 拼音的旧缺陷判断已撤回并通过。是否带这些边界进入阶段 3 由开阳裁定。

### 9.1 平台前提（macOS 本机，收口）

| 前提 | 本机事实（证据） | 结论 |
| --- | --- | --- |
| 主机 / 系统 | macOS 27.2.1（26B131），arm64；`sw_vers` | 本机原型可用 |
| 编译工具链 | 只有 Apple Command Line Tools（`xcode-select -p` = `/Library/Developer/CommandLineTools`），无 `/Applications/Xcode.app`；SDK 27.2 | `cargo build --release --locked` 退出 0（1m22s）；签名/公证/Instruments 等完整 Xcode 交付链**未验证** |
| Rust | `rust-toolchain.toml`：1.99.0、minimal、clippy/rustfmt；`rustup target list --installed` 只有 `aarch64-apple-darwin` | 本机目标可构建；无其他平台 target |
| 上游 / 补丁 | `Cargo.lock` 固定 `927fe68a`；构建副本 `.cargo-cache/.../927fe68/vendor/gpui-pre-macos`（4353 行、sha256 `9983eb4e…`）；macOS vendor 差异仅 CVDisplayLink 固定 + 帧日志，无新增网络/文件/unsafe（`dependency-spike.md`） | 可追溯；帧节奏、高刷新、外接显示器、功耗仍待实测 |
| 构建 / 运行 | release 二进制；隔离实例 PID 3372 / 窗口 4374；P1 1100×792 @2x；`gpui-spike.md` §9.3 | 最小窗口可运行 |
| 图形 | Metal + `runtime_shaders`；未测外接屏、高刷新率、多 GPU、功耗 | 本机正常；边界未测 |
| 权限 | 采证工具需要屏幕录制 + 辅助功能（用户已手动授权）；原型建窗不依赖它们 | 产品运行不依赖这两项采证权限；未做“无权限启动”对照 |
| IME | Apple 简体拼音与微信输入法都有真实组合 + 中文提交；**切源必须由前台 app 自己完成**；本轮用系统输入菜单验证通过，系统快捷键路线未单独验证；后台 `TISSelectInputSource` + helper 读回不算证据（§8.4） | 通过；Apple 候选窗未单独采像素，按键是 HID 合成事件，未覆盖移动/多屏/长串/其他输入法 |
| 文件对话框 | 原生 `NSOpenPanel`（CGWindow 4542）：选择 1/2、取消、快速双击防重入、文件区/按钮区像素（P11） | 通过 |
| 存储 / 密钥 | 显式 `DRAW_CANVAS_NATIVE_DATA_DIR`；目录 0700、文件 0600；原子写；OS 钥匙串未实现；旧 `safeStorage` 互操作未验证 | 边界通过；真实钥匙串与旧密文仍是阶段 3 前置 |
| 分发 | 裸 release 二进制；无 `.app` bundle、签名、公证、安装包 | 原型可用；交付链未开始 |
| 网络 | 只有 URL 策略（HTTPS/无 userinfo/公网字面量/逐跳重定向 ≤4/体积上限）；无 HTTP 客户端；DNS 重绑定、TLS 未覆盖 | 阶段 3 前置，不能据此声称 A8 完成 |

### 9.2 媒体：本机实测与阻塞

| 格式 | AVFoundation 实测（合成 2 s 样本；视频 320×240） | 判定 |
| --- | --- | --- |
| MP4 H.264 + AAC | 2 tracks（avc1/aac）；音频解码 + 中点 seek 各 1024 帧；视频中点帧 320×240；播放 `currentTime=0.80` | 通过 |
| MP4 HEVC | 1 track（hvc1）；视频中点帧 320×240；播放 `0.99`；无音轨，音频报错属预期 | 通过 |
| MP3 | 1 track；音频解码 + seek；播放 `0.94` | 通过 |
| WAV PCM | 1 track（lpcm）；解码 + seek；播放 `0.90` | 通过 |
| WebM VP9 + Opus | `playable_status=2` 但 `duration=0`、`tracks=0`；`AVAudioFile` 报错 `1954115647`；`avconvert` 报 `unable to read` | **原生播放失败（明确阻塞）** |
| PNG | 仅格式/魔数校验，不做播放 | 图片链路通过，不等于大图解码通过 |

阻塞与限制：

- **WebM 必须明确定位**：不引入解码库、不自动转码（当前决定）。三选一仍待裁决（§7.3）：P0 限定 MP4+H.264/AAC（HEVC 按平台探测）+MP3/WAV、WebM 标“当前平台不支持”；或引入解码依赖并过许可证/安全/体积评审；或导入时转码。
- **假阳性**：WebM 的 `playable_status=2`（`AVKeyValueStatus.loaded`）不代表可解码；适配器不能只看这个状态，必须同时验轨道、时长、首帧/中点帧。
- 只验证了短小合成样本；大文件、非 faststart 尾部 `moov`、HDR、旋转、可变帧率、长时长、硬件解码、音画同步都未测。
- **Windows/Linux 均为未实测**：Media Foundation / GStreamer 的覆盖只是预期，不能标记支持；HEVC/VP9 还依赖系统组件。
- 契约偏差仍在：导入路径允许 `.jpeg`，契约只写 `{uuid}.png|jpg|webp`，需先改契约再放宽实现。

### 9.3 Windows / Linux 环境缺口

- 本机没有 Windows/Linux 主机或 VM；`rustup target list --installed` 只有 `aarch64-apple-darwin`；没有 MSVC/MinGW、Linux sysroot、X11/Wayland 开发头文件。
- `Cargo.lock` 有 `gpui-pre-windows` / `gpui-pre-linux` 0.3.14（含 checksum），但本机 registry 缓存里没有这两个包的源码（`gpui-pre-linux`/`gpui-pre-windows` 均未解出），从未编译。
- 平台依赖可见（来自锁文件）：Windows 侧 `windows 0.62.2`、`accesskit_windows`、`raw-window-handle`、`image` 等（Win32）；Linux 侧 `x11rb`、`wayland-*`、`xkbcommon`、`zed-xim`、`accesskit_unix`、`gpui-pre-wgpu`、`oo7`/`ashpd` 等。
- 每平台待验证：工具链 + SDK、窗口/渲染后端与驱动、字体、DPI/缩放、IME（Windows TSF；Linux IBus/Fcitx/XIM）、原生文件对话框、媒体（Media Foundation / GStreamer）、无障碍、签名/打包。
- Linux 交付前还要重评 `oo7`/`ashpd` 等 D-Bus 依赖的许可与安全（`dependency-spike.md` 的图外项）；Windows 侧 `windows` crate 的版本/分发声明也要复核。
- 结论：阶段 2 的“Windows/Linux 各自构建前提和验证环境明确”只能算**缺口已列清**，没有环境、没有构建、没有实测，不能算满足。

## 10. 复现命令

```sh
# 核心包单测（零依赖，不占用工作区 Cargo 锁）
rustc --edition 2024 --test crates/drawcanvas-core/src/lib.rs -o .local-data/core-tests
./.local-data/core-tests

# 宿主边界实测
rustc --edition 2024 --crate-type lib --crate-name drawcanvas_core \
  crates/drawcanvas-core/src/lib.rs -o .local-data/libdrawcanvas_core.rlib
rustc --edition 2024 --extern drawcanvas_core=.local-data/libdrawcanvas_core.rlib \
  crates/drawcanvas-core/examples/host_check.rs -o .local-data/host_check
DRAW_CANVAS_NATIVE_DATA_DIR=.local-data/native-preview ./.local-data/host_check

# 媒体识别
rustc --edition 2024 --extern drawcanvas_core=.local-data/libdrawcanvas_core.rlib \
  crates/drawcanvas-core/examples/media_probe.rs -o .local-data/media_probe
./.local-data/media_probe .local-data/spike-media/*

# AVFoundation 实际能力（仅 macOS；本机沙箱需要把 module cache 放进仓库内）
swiftc -swift-version 5 -module-cache-path "$PWD/.local-data/swift-module-cache" \
  docs/migration/spikes/av_media_probe.swift -o .local-data/av_media_probe \
  -framework AVFoundation -framework CoreMedia
./.local-data/av_media_probe .local-data/spike-media/*.mp4 \
  .local-data/spike-media/*.webm .local-data/spike-media/*.mp3 .local-data/spike-media/*.wav
```

## 11. 待裁决 / 下一步

1. **媒体架构**：按 §7.3 在“限定 MP4+音频 / 引入解码依赖 / 转码”中裁决；WebM 在 macOS 不能标记可用（本机矩阵见 §9.2）。
2. **fsync**：关键 JSON（model-config、任务表、定位文件）是否启用 `DURABLE`；需要一次性能与故障注入评审。
3. **真实密钥存储**：阶段 3 选择平台实现（Keychain / DPAPI 或 Credential Manager / libsecret）与依赖；旧 `safeStorage` 互操作单独验证，验证前保持“旧密文只读、要求重配”的语义。
4. **文件对话框**：P11 已补同 PID 原生面板的文件区/按钮区像素，选择 1/2、取消与快速双击防重入沿用旧证据；是否满足阶段出口由开阳在验收记录裁决。
5. **Windows/Linux**：需要对应环境（或明确阻塞）；缺口清单见 §9.3，包括构建、字体、IME、媒体编解码；不能用上游 CI 代替本项目实测。
6. **GPUI 复核**：原型已构建、启动并完成部分采证；窗口/交互与 IME 只读复核见 §8.1–§8.4 和 `gpui-spike.md`。后续继续只做独立复核，不替摇光勾选未实测项。

## 12. 证据索引

- 代码：`crates/drawcanvas-core/src/lib.rs`、`layout.rs`、`atomic.rs`、`secret.rs`、`net.rs`、`media.rs`；示例 `examples/host_check.rs`、`examples/media_probe.rs`。
- 外部脚本：`docs/migration/spikes/av_media_probe.swift`；TIS 属性探针 `docs/migration/spikes/tis_probe.c`（`clang -O2 docs/migration/spikes/tis_probe.c -framework Carbon -framework CoreFoundation -o .local-data/tis_probe && ./.local-data/tis_probe`，输出见 §8.4）。
- 输入路由复核：§8.4（旧轮“走 `insertText:` / 原型未采用该输入源”的推断已由 `k_7cf344` 前台切源复验撤回，P3b 通过）；原始对照 `.local-data/evidence/k-a98889-20261127T2103/`（`P03-IME-control.json`、`supplement.swift`）与 `.local-data/evidence/k-7cf344-20261127T2208/`（`report.md`、`apple-timed-composing.png`、`apple-timed-committed.png`、`11/13/16/19-*.json`）。
- 平台/媒体收口：§9.1 平台前提、§9.2 本机媒体矩阵、§9.3 Windows/Linux 缺口；媒体三层证据见 §7.1–§7.4。
- 测试：41 passed / 0 failed（`./.local-data/core-tests`，耗时约 0.04–0.07 s）；新增回归 `rejects_ambiguous_nonstandard_ipv4_forms`、`directory_sync_failure_reports_replaced_target`，并扩展 `legacy_ciphertext_alone_is_not_a_credential` 的 Debug 脱敏断言。
- Clippy：`clippy-driver --edition 2024 -W clippy::all -D warnings` 对 lib、tests、`host_check`、`media_probe` 全部退出码 0；修正了 `media.rs` 的 collapsible-if / question-mark 与 `net.rs` 的 char-pattern 三处告警，未加 `allow`。工作区 `cargo clippy --all-targets` 仍以开阳的构建记录为准。
- 格式化：`rustfmt --edition 2024 --check crates/drawcanvas-core/src/lib.rs` 退出码 0。
- 工作区状态：`?? Cargo.lock`、`?? Cargo.toml`、`?? crates/`、`?? docs/`、`?? rust-toolchain.toml`、`M .gitignore`（根配置由开阳维护；我未改 `plan.md`、`feature-matrix.md`、原版源码）。
- 未提交、未推送。
