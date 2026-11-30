# 阶段 2 基线与阶段 3 依赖接入证据

状态：固定源码恢复、Cargo 依赖解析与真实应用锁文件已完成；首轮 PNG/API 问题修正后，工作区格式检查、严格 Clippy、完整 Cargo 测试和 release 构建均通过。2026-11-27 本机真实窗口与关键交互已取得证据，微信与 Apple 简体拼音均验证真实组合/中文提交；旧 Apple 缺陷判断已撤回。按调整后的 macOS 本机可行性与跨平台差距出口，阶段 2 已通过；Windows/Linux 原生环境和实测仍是阶段 5 硬门槛，不作完整产品、跨平台或生产安全放行。阶段 3 最小 Rust 依赖接入及四项工作区检查也已完成，接入后的锁文件与特性证据见本文末节；这不代表阶段 3 核心业务闭环已完成。本文由开阳维护；平台宿主试验由天玑记录，GPUI 交互试验由摇光记录。

## 原型选择

- Rust 固定 `1.99.0`，Edition 2024；本机该工具链与 clippy/rustfmt 已安装。
- 最小窗口使用用户指定 Ely 仓库中的 `ely-core =0.3.0`，Git 固定 `927fe68a18e7f3da1ee59d7db631f488ce6ba2ee`。
- `gpui-pre` / `gpui-pre-platform` 固定 `=0.3.14`；显式启用字体和运行时 shader 特性，不要求安装完整 Xcode 来尝试这条构建路径。
- 不引入汇总包、文档、终端和编辑器组件；最小原型不依赖 `pulldown-cmark`。其补丁仅在确需 Markdown 组件时单独评审。
- 应用工作区根配置 `gpui-pre-macos` 的同 Git / 同 rev 补丁，以贴近 Ely 自身验证过的帧调度路径；包发现、补丁是否被实际采用必须由 Cargo 解析结果确认。
- 这是隔离的可逆原型。Ely 官方全部 crate 仍标为 unstable，固定提交不是稳定性保证，原型不替代生产评审。

## 一手依据

1. [Ely 根清单](https://github.com/ELY-Open-Source/Ely-GPUI-Components/blob/927fe68a18e7f3da1ee59d7db631f488ce6ba2ee/Cargo.toml)：GPUI 精确版本与根补丁。
2. [ely-core 清单](https://github.com/ELY-Open-Source/Ely-GPUI-Components/blob/927fe68a18e7f3da1ee59d7db631f488ce6ba2ee/crates/ely-core/Cargo.toml)：默认只开 fonts，需显式传递 runtime_shaders。
3. [ely-core 入口](https://github.com/ELY-Open-Source/Ely-GPUI-Components/blob/927fe68a18e7f3da1ee59d7db631f488ce6ba2ee/crates/ely-core/src/lib.rs)：Assets、init、字体和平台检查。
4. [macOS vendor 帧调度补丁](https://github.com/ELY-Open-Source/Ely-GPUI-Components/commit/ba55f2f3fbfa23c32f9604d0cea69351138e4e5e)：CVDisplayLink 与帧诊断；不是 CLT 编译补丁。
5. [Cargo Git 包发现规则](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#specifying-dependencies-from-git-repositories)与[工作区根补丁规则](https://doc.rust-lang.org/cargo/reference/overriding-dependencies.html#the-patch-section)。
6. [GPUI 0.3.14 元数据](https://crates.io/api/v1/crates/gpui-pre/0.3.14)：Apache-2.0、未 yanked、对应 Zed 快照。未 yanked 不代表无漏洞。
7. [Ely 官方稳定性台账](https://github.com/ELY-Open-Source/Ely-GPUI-Components/blob/927fe68a18e7f3da1ee59d7db631f488ce6ba2ee/tasks/stability.md)：全部 unstable。

专项调研发现汇总入口重导出 `ely_core::secondary`，固定提交的 core 入口没有此模块；尚未通过汇总包编译复现，因此仅记为源码疑点，不记为已确认编译失败。选择 core 同时减少与当前窗口试验无关的依赖。

## 隔离与协作

- 工作区包含 `crates/drawcanvas-core` 与 `crates/drawcanvas-app`；根配置和应用清单由开阳维护。
- Cargo 下载/索引使用仓库内 `.cargo-cache/`，编译输出为 `target/`，原型数据为 `.local-data/native-preview/`；均加入忽略列表，应用 `Cargo.lock` 应纳入版本控制。
- 原型不读取旧定位文件、旧密文或真实画布；不调用真实 AI 供应商。
- 同一时段只由开阳启动工作区 Cargo 解析/构建；两位成员先写各自试验模块，避免共享锁文件和缓存争用。

## 阶段 2 构建与安全检查记录（历史基线）

- 原版 typecheck/build/model regression：已在阶段 1 通过；本阶段没有改原版源码。
- `cargo metadata` 首轮：libgit2 与 Git CLI 两条网络拉取路径均未完成固定提交获取，浅取出现 `Operation too slow`；当时 `ls-remote` 可返回固定 HEAD，但 `cat-file -t <rev>` 找不到本地对象。该首轮失败不再代表目前缓存状态。
- 精确 Git 恢复：使用官方 GitHub commit API 的签名 payload/signature 与完整归档重建，仅在提交 SHA-1 等于固定 rev、根 tree SHA-1 等于官方 `edce25fd5779965bfa9ad28af503919061bfd624` 后写入隔离缓存；2,143 个文件、266 个 tree、2,371 个去重对象。按真实 depth-1 快照设置 shallow 边界，不修改提交的 parent 或签名字节。GitHub 声称签名 verified，本机未另做 PGP 验签。开阳独立执行 `cat-file -t`、根 tree 查询及 `git fsck --full --strict --no-reflogs --no-dangling <rev>` 均成功；恢复证据为 `.local-data/ely-git-recovery-evidence.json`。
- 本轮使用恢复后的隔离 `CARGO_HOME` 执行 `cargo metadata --format-version 1 --filter-platform aarch64-apple-darwin` 已退出 0，结果 `.local-data/cargo-metadata-resolved.json` 已独立解析验证，包含 375 个本机目标包/解析节点与 2 个工作区成员；锁文件覆盖其他目标和可选依赖，不能将本机 375 包许可元数据覆盖外推为整个锁文件已审完。
- 独立补取的 GPUI `.crate` 在 4,407,780 / 5,446,689 字节处超时，curl 退出 28，残缺文件不使用、不通过更改预期校验和放行。随后 Cargo 已成功取得真实 `gpui-pre 0.3.14` 并按 registry 校验，源码位于 `.cargo-cache/registry/src/index.crates.io-1949cf8c6b5b557f/gpui-pre-0.3.14`。
- 固定提交的 GitHub 官方 codeload HTTPS 归档已完整取得：8,516,310 字节，SHA-256 `136fadb354ffe8c1c5b69ce58b239ad5560e62febf5111b7eacd55bf3ad718bd`，2,409 个 tar 成员；gzip CRC / tar 全量读取、路径与文件类型检查通过。受管作业退出码 0，证据见 `.local-data/ely-archive-evidence.json`，源码位于 `.local-data/ely-fixed-source/927fe68a/Ely-GPUI-Components-927fe68a18e7f3da1ee59d7db631f488ce6ba2ee`。先前 2,065,745 字节残缺归档不使用。
- 根清单仍使用原 Git pin；缓存恢复没有改成本地 path 或本机旧版 0.3.8 GPUI / 0.1.1 Ely。固定归档内根清单、`ely-core` 与 macOS vendor 包确认版本为 GPUI `=0.3.14` / core `0.3.0`；上游 AGENTS 仍写 `0.3.12`，属于文档滞后，实际接入以固定清单与 Cargo 解析为准。上游 `docs/adr/0064-gpui-pre-0-3-14.md` 明确升级到 0.3.14，并列出 Path 类型与 IntoElement 的破坏性变化；当前原型不直接使用 Path 绘制 API，仍需实际类型检查。
- features / 重复版本：已从真实 metadata 独立断言 Ely 为 `fonts/platform/runtime_shaders`，平台含 `font-kit/runtime_shaders/wayland/x11`，macOS 与 apple 后端实际启用 `runtime_shaders`；所有 `gpui-pre*` 包仅 `0.3.14`。本机存在 22 组其他多版本依赖（如 objc2、png、syn、toml）；这不等于 GPUI 类型重复或已确认漏洞。随后以 `--locked --offline --target aarch64-apple-darwin` 执行 Cargo tree，duplicates 与 features 两项均退出 0，证据分别保存于 `.local-data/cargo-tree-native-duplicates.txt`、`.local-data/cargo-tree-native-features.txt`。
- 阶段 2 的 `Cargo.lock` 基线：当时由真实 Cargo 生成，格式 v4，共 671 包（2 工作区、667 registry、2 Git），SHA-256 为 `40210660d2583d5e44ea392699d731b718a7bef94f3e3bde0e1b5bf36fad4801`。独立 TOML 解析确认 `ely-core 0.3.0` 与 `gpui-pre-macos 0.3.14` 均来自固定 Git rev；GPUI registry 校验和与官方元数据 `ab22c23c1304a0b3f34f64568f59a4ce2abbfab3727273a90c66b37924d31089` 一致。该锁未手工修改、当时尚未提交；阶段 3 接入后变为 673 包，不能再把本行当作接入后的锁状态。
- 开阳独立执行 `rustc --edition 2024 -D warnings --test crates/drawcanvas-core/src/lib.rs` 并在隔离 TMPDIR 下运行：41 passed / 0 failed；覆盖凭据 Debug 脱敏、非标准 IPv4 拒绝、rename 后目录同步失败提交状态。
- 核心独立 Clippy 复核：天玑定点修正 `media.rs` 的 collapsible-if / question-mark、`net.rs` 的 char-pattern，以及 `host_check` 两处 needless-borrow；开阳使用 `clippy-driver --edition=2024 -W clippy::all -D warnings` 对 lib、tests、`host_check`、`media_probe` 分别检查通过，没有新增 allow。随后同一产物在仓库隔离 TMPDIR 中运行，41 passed / 0 failed。这不替代工作区 all-targets Clippy。
- `cargo fmt --all -- --check` 与 `cargo clippy --workspace --all-targets --locked -- -D warnings`：首轮修正后均退出 0，后者耗时 0.44s，无编译或弃用告警。覆盖当前真实 bounds、Ely Button、首帧主题、文件对话框和拖出释放实现；这仍不证明交互行为正确。
- 新 PNG 独立验证：从当前 Rust 常量反解为 131 字节，IHDR/IDAT/IEND 的 CRC 均正确，Pillow 完整解码为 32×32 RGBA，SHA-256 `f8cc4c102c6bc7795d3eef7b4c0a0d51561e68d104514d97ab987b209ef50127`。原型画布原点改用真实 bounds，补 on_mouse_up_out 和拖动标志自愈；画布外连续平移仍是明确限制，不冒充完整指针捕获。
- 首次 `CARGO_BUILD_JOBS=4 cargo check --workspace --all-targets --locked`：退出 101；已检查到固定 GPUI/Ely 与本项目应用代码。应用 `prototype.rs` 的 PNG 常量声明为 132 字节，实有 134 字节；独立 PNG 检查进一步发现 IDAT CRC 不匹配、Pillow 像素解码失败（broken data stream），必须重建有效合成样本，不能只改数组长度。另有 `ScrollWheelEvent/on_scroll_wheel` 三条弃用告警，需换 0.3.14 `ScrollEvent/on_scroll`。已退回摇光定点修正。
- `cargo test --workspace --locked`：退出 0，耗时 33.16s；核心 41 passed / 0 failed，应用测试目标 0 tests、核心 doc-tests 0 tests。测试使用仓库内隔离 TMPDIR；应用测试目标成功链接，但没有窗口/IME 自动测试，不能凭 0 tests 认定 GUI 通过。
- `cargo build --release --locked`：退出 0，耗时 1m22s，在现有 CLT + runtime_shaders 路径生成 `target/release/drawcanvas-native-preview`；未安装完整 Xcode、未更改全局开发目录。这是本机 macOS arm64 原型构建证据，不是其他平台或打包/签名通过。
- 使用 `DRAW_CANVAS_NATIVE_DATA_DIR` 指向仓库 `.local-data/native-preview/` 发起 release 原型启动；不读取旧应用根、不调用真实 AI。窗口截图和 P1–P11 实测状态另按真实运行证据更新。
- 首次启动历史：当时受管 release 进程为 PID 9547，输出 `[spike] window opened: 1100x760, ely-core palette mapped`；该作业随后失效，不是当前采证实例。当前三轮采证复用唯一 PID 3372 / CGWindow 4374。macOS 的 TIS 缓存/重复标识警告不单独用于判定 IME 成功或失败。
- GUI 窗口、中文输入法与渲染：2026-11-27 录屏/辅助功能实测 granted；已取得目标窗口、微信与 Apple 真实 IME、图片缩放、指针/平移、剪贴板、真实 OS 单/双文件拖放、Tab/Enter/Space、原生文件面板的实际证据。先前录屏 denied 是已解除的历史阻塞。三轮报告分别位于 `.local-data/evidence/k-c72fc3/`、`k-a98889-20261127T2103/`、`k-7cf344-20261127T2208/`，结论与边界见 `plan.md` §6.1、`gpui-spike.md` 与 `platform-spikes.md`。不以事件发送或建窗日志替代行为观察。
- 阶段 2 审查时本机未发现 `cargo-audit` / `cargo-deny` 可执行文件，未额外安装。当时已用 Python 标准库对该基线锁文件全部 667 个 registry 精确版本执行 OSV 查询，覆盖与结果已独立复核，见下节；本项不是 cargo-audit 扫描，也不覆盖 Git/vendor 补丁源代码安全。
- Windows/Linux：当前无本项目对应环境构建证据。上游 CI 只作为前提资料，不代替本项目实测。

## 依赖安全与许可审查（2026-11-26）

证据：`.local-data/dependency-security-review.json`，脚本 `.local-data/dependency-security-review.py`。阶段 2 查询时间为 2026-11-26 北京时间 20:52；使用 [OSV querybatch](https://api.osv.dev/v1/querybatch) 分 14 批查询 crates.io 精确版本，再读取命中公告详情。667/667 包查询成功、7/7 详情成功、失败 0。开阳独立核对查询集合与阶段 2 基线锁文件完全一致、无分页遗漏、全部命中均为 `informational=unmaintained`；另直接读取 RustSec 的 chrono 与 paste 公告复核分类。**阶段 2 审查时**锁文件 SHA-256 在该次审查前后相同：`40210660d2583d5e44ea392699d731b718a7bef94f3e3bde0e1b5bf36fad4801`；该值不是阶段 3 接入后的锁摘要。

| 精确依赖 | 公告 | 阶段 2 macOS metadata 中存在 | 阶段 2 macOS features tree 启用 |
| --- | --- | --- | --- |
| chrono 0.4.45 | [RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html) | 是 | 是 |
| paste 1.0.15 | [RUSTSEC-2024-0436](https://rustsec.org/advisories/RUSTSEC-2024-0436.html) | 是 | 否 |
| rustybuzz 0.20.1 | [RUSTSEC-2026-0206](https://rustsec.org/advisories/RUSTSEC-2026-0206.html) | 是 | 是 |
| ttf-parser 0.25.1 | [RUSTSEC-2026-0192](https://rustsec.org/advisories/RUSTSEC-2026-0192.html) | 是 | 是 |
| zbus_names 4.3.5 | [RUSTSEC-2026-0371](https://rustsec.org/advisories/RUSTSEC-2026-0371.html) | 否 | 否 |
| zvariant 5.15.1 | [RUSTSEC-2026-0370](https://rustsec.org/advisories/RUSTSEC-2026-0370.html) | 否 | 否 |
| zvariant_derive 5.15.1 | [RUSTSEC-2026-0372](https://rustsec.org/advisories/RUSTSEC-2026-0372.html) | 否 | 否 |

七条都是未维护信息公告，无撤回标记、无公告列明的已修复版本；该次阶段 2 查询没有匹配到非信息类安全缺陷公告。这不证明没有漏洞，也不能把七条信息公告描述成七个已确认可利用漏洞。进一步对照阶段 2 的实际 `cargo tree -e features --target aarch64-apple-darwin`，当时启用的未维护依赖是 chrono、rustybuzz、ttf-parser 三项；paste/rav1e/ravif 虽出现在基线锁文件或 metadata 中，当时特性路径没有启用。features tree 的成员关系仍不等于具体调用可达性分析；图外的三项 D-Bus 依赖要在 Linux 交付前重新评估，未来改变图片特性时也须重查 paste 链。阶段 3 增量接入不撤销这些维护告警。

技术处置（阶段 2 裁决与持续边界）：继续合成数据、无真实 AI 的隔离验证；不凭信息公告直接改包名、升级不兼容主版本或切换用户指定的 UI 栈。正式交付前应评审上游维护路线：chrono 的 jiff/time 迁移、字体链的 harfrust/skrifa 兼容、AVIF/rav1e 特性与 paste 依赖必要性，以及 Linux D-Bus 链向 zbus 6 的迁移。依赖调整必须在隔离范围重新构建/回归，保留阶段 2 已审查锁文件及 React 基线作为回退依据；阶段 3 已批准并完成的最小增量另见末节。该次结果不是正式生产安全放行。

阶段 2 许可覆盖：当时本机 metadata 375 个包的许可元数据均非空，其中 371 个 registry 包的本地清单可读；该基线全平台另 296 个 registry 包尚无本地源码，未声称其许可文本已审完。`cbindgen 0.28.0` 的 MPL-2.0 用于构建工具，运行该工具不自动要求整个应用采用 MPL；`option-ext 0.2.0` 为普通依赖，分发时需保留对应许可并提供 MPL 覆盖代码及修改的源码获取方式，不自动要求独立的 DrawCanvas 源码开源。Ely MIT、GPUI Apache-2.0 与实际打包图标/字体/语言表的声明仍须在最终安装包中保留。

Git/vendor 边界：registry 查询不覆盖固定 Git 内容；macOS vendor 的已发布包差异审查已完成，见下节。这不是对整个 Ely/GPUI 上游的完整安全审计。当前已补真实窗口视觉与交互证据；依赖审查与 GUI 采证分别验收，不因其中一项通过而自动宣布整个阶段或完整迁移完成。

## macOS vendor 差异复核

证据：`.local-data/macos-vendor-review.json`、`.local-data/macos-vendor-published-comparison.json`、`.local-data/macos-vendor-published.diff`。基线为 [crates.io 官方 gpui-pre-macos 0.3.14 元数据](https://crates.io/api/v1/crates/gpui-pre-macos/0.3.14)，源码包为 135,716 字节，SHA-256 `23eeb64494000782e17b0ae0ec2c402ba7d76e5918a6af4759e60094fc8d6dcf`。开阳独立核验归档大小/校验和，并把 16 个发布文件与实际 Cargo checkout 中的 vendor 逐个比较：无新增或删除，Cargo 清单与许可相同，只有 `src/display_link.rs` 和 `src/window.rs` 不同。

完整差异的行为是：窗口初始化将 `metal_frames` 固定为 None，选择既有 CVDisplayLink 路径，替代依据可用性选择 CAMetalDisplayLink；另外记录固定的帧调度消息与耗时。差异本身没有新增网络、文件访问或 unsafe 块。该结论只覆盖补丁差异，不保证未改动的原生后端没有缺陷。

维持同一固定补丁用于隔离原型；帧节奏、高刷新率、外接显示器和功耗仍待实测。优先评估上游兼容的维护迁移；确无可兼容方案时，才评审小范围 vendor 修复及明确的长期维护责任，两条路线都尚未实施。候选调整须与已审查锁文件/补丁基线隔离验证，保留 React 与旧数据根作为应用回退；**阶段 2 vendor 差异复核时**锁文件哈希未改变。阶段 3 最小依赖接入已产生下节记录的新锁摘要，不能再将历史“未改变”外推到后续接入；不作正式发布放行。

## 阶段 3 最小 Rust 依赖接入（2026-11-27 23:33，已完成）

本节记录任务 `k_884426` 当次完成的接入事实，保留前述阶段 2 的 671 包基线及带日期审查结果。证据为[接入报告](<../../.local-data/stage3-dependency-integration-k884426-20261127T1528Z/report.md>)、[命令与退出码](<../../.local-data/stage3-dependency-integration-k884426-20261127T1528Z/checks.json>)、[锁文件与特性断言](<../../.local-data/stage3-dependency-integration-k884426-20261127T1528Z/lock-and-features.json>)及[审计关联与目标树差异](<../../.local-data/stage3-dependency-integration-k884426-20261127T1528Z/audit-correlation.json>)。本次仅接入已批准依赖并验证既有工作区，不是阶段 3 业务功能验收。

### 锁文件与修改范围

当次只修改[根清单](<../../Cargo.toml>)、[core 清单](<../../crates/drawcanvas-core/Cargo.toml>)及由真实 Cargo 更新的[锁文件](<../../Cargo.lock>)；未修改 Rust 业务源码、原版 TS、JS 清单/锁或 D10 工具/产物。core 继承根精确版本：`serde =1.0.229`（derive）、`serde_json =1.0.154`（float_roundtrip）、`serde_json_canonicalizer =0.4.1`、`sha2 =0.10.9`（默认 std）、`uuid =1.29.3`（default-features=false、std+v4）。未添加 security-framework、security-framework-sys、keyring 或备选 serde_jcs；未编写 JCS 业务 wrapper。Ely/GPUI 的 Git、版本、features 及 macOS patch 保持原值。

| 项 | 阶段 2 基线 → 阶段 3 接入后 |
| --- | --- |
| 包总数 | 671 → **673** |
| registry / Git / workspace | 667 / 2 / 2 → **669 / 2 / 2** |
| 旧锁 SHA-256 | `40210660d2583d5e44ea392699d731b718a7bef94f3e3bde0e1b5bf36fad4801` |
| 接入后锁 SHA-256 | `6f05bc8ccc6315d741fc6e665f6a1bda2c748ae1fc04f8b18f77cc2c0c5d7de6` |
| 新增锁包 | **serde_json_canonicalizer 0.4.1、ryu-js 1.0.4** |
| 旧包升级、降级、删除 | 无 |
| 旧包 checksum 变化 | 无 |
| 旧锁条目结构变化 | 仅 drawcanvas-core 增加上述五条直接依赖 |

新增两包的 Cargo 下载归档与已审查官方源包 checksum 一致：canonicalizer 为 `87f7bb64f8c7e9f783fdfe883b5fe93a90bee1597c63705baa91842c5f698620`，ryu-js 为 `1f232fd0249f55adbe7f15bee58bbbd3d40708000b84e6482066d2ba599e08a9`。仅执行一次必要的非 `--locked` metadata 解析，22.361 s、退出 0；其后 tree/clippy/test/release 均使用 `--locked`，并设置离线环境，各命令前后锁摘要一致。原始锁副本为[接入前](<../../.local-data/stage3-dependency-integration-k884426-20261127T1528Z/Cargo.lock.before>)与[接入后](<../../.local-data/stage3-dependency-integration-k884426-20261127T1528Z/Cargo.lock.after>)。

### 已验证的特性与目标树边界

- macOS 过滤 metadata 为 385 packages / 385 resolve nodes，含两个正确工作区成员；所有 gpui-pre* 仍为 0.3.14，ely-core/macOS patch 仍来自固定 Git 提交 `927fe68a18e7f3da1ee59d7db631f488ce6ba2ee`。**metadata 节点/特性并集不能直接当作本机目标的真实编译边。**
- `serde_json` 的 metadata 与 core feature tree **均确认 float_roundtrip 已实际开启**；原先 preserve_order/raw_value/indexmap 等其他成员请求的特性仍在并集中，未被关闭。该特性不代替数值、重复键、深度和体积校验；JCS 输入仍须经过已验证请求快照边界，详见[阶段 3 依赖审查](<stage3-dependency-review.md>)。
- core 对 uuid 只请求 std+v4（v4→rng→getrandom 0.4.3），不表示整个工作区只剩这些特性。macOS 工作区反向 feature tree 可见 GPUI 请求的 default/serde，目标树为 default/rng/serde/std/v4；metadata 中额外的 js/v5/sha1 不据此冒称本目标实际编译路径。特性是加法，不能用 core 的 default-features=false 声称删除其他成员的请求。原始[core 树](<../../.local-data/stage3-dependency-integration-k884426-20261127T1528Z/tree-core.stdout.log>)与[uuid 反向树](<../../.local-data/stage3-dependency-integration-k884426-20261127T1528Z/tree-uuid-features.stdout.log>)可分别核对。
- sha2 现在进入 core 目标树（default+std）。按[目标 workspace feature tree](<../../.local-data/stage3-dependency-integration-k884426-20261127T1528Z/tree-workspace.stdout.log>)与审计关联记录，新增出现 **9 个精确包版本**：两个新锁包，以及原锁已有的 block-buffer 0.10.4、cpufeatures 0.2.17、crypto-common 0.1.7、digest 0.10.7、generic-array 0.14.7、sha2 0.10.9、typenum 1.20.1。subtle 2.6.1 出现在 metadata，但不在该实际目标树的新增集合，不能称为本次新增启用/编译。目标树成员关系也不等于具体业务调用可达性证明。

### 工作区检查结果

本机 Cargo/rustc 1.99.0、aarch64-apple-darwin；CARGO_HOME 为仓库隔离缓存，并发 4，TMPDIR 在本次证据目录内。下表全部来自已有命令记录，**本次文档回填未重新运行构建**。

| 命令 | 退出码 | 耗时 |
| --- | ---: | ---: |
| `cargo fmt --all -- --check` | 0 | 0.084 s |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | 0 | 7.938 s |
| `cargo test --workspace --locked` | 0 | 15.007 s |
| `cargo build --release --locked` | 0 | 32.881 s |

核心 **41 passed / 0 failed**；应用目标与 doc-tests 均为 0 tests，严格 Clippy 无告警。四条带 `--locked --offline --target aarch64-apple-darwin` 的 tree 命令也均退出 0。依赖接入和既有测试通过，不代表 parser/validator、JCS 固定向量业务集成或核心画布闭环已验收。该次未启动、关闭或操作 GUI，不能把旧运行实例冒称已运行新 release 构建。

### 增量审计覆盖与未放行项

新增包许可与精确审查版本一致：canonicalizer 为 MIT，ryu-js 为 Apache-2.0 OR BSL-1.0；新增进入目标树的旧包已核对本地许可元数据，generic-array 为 MIT，其余上述 SHA 链为 MIT OR Apache-2.0。

接入后 **669 个 registry 精确版本**均能关联到阶段 2 的 667 版本查询或阶段 3 的 33 版本增量查询，无未覆盖精确版本；这是**两次带日期审查结果的关联，不是本次重新做了 669 包全锁 OSV 复扫**。两个新锁包在增量查询中无命中，目标树新增出现的七个旧锁版本在原全量查询中无公告。原有 unmaintained 告警与 Git/vendor 的差异审查边界继续有效，不因增量接入而撤销，也不声明全项目无漏洞或生产安全通过。

真实 Keychain、供应商网络、Windows/Linux 构建及旧数据迁移不因本节依赖构建通过而获验收；JCS 的非有限数、大整数、重复键等边界仍需未来业务实现和固定向量验证。完整跨平台许可覆盖和正式发布审查仍按既有门槛执行。
