# 仓库检查

仓库治理入口使用 Python 3.11+ 标准库和 Git，不安装依赖、不访问网络、不修改文件或暂存区。Shell 入口适用于 macOS / Linux；其他环境可以直接运行 Python 入口。显式生成命令 `--write-workflow` 单独用于更新下述生成文件，不属于只读检查。Rust / Flutter 入口会使用构建缓存并在缓存缺失时下载锁定依赖，不能套用治理入口的无网络说明。

```bash
./scripts/check-repo.sh
./scripts/check-docs.sh
./scripts/check-text-files.sh
python3 -B scripts/check-repo.py

# PR：工作树为合并候选，提交范围为真实 head 相对 base 的共同祖先。
./scripts/check-repo.sh --base-ref BASE_SHA --head-ref HEAD_SHA
```

`--base-ref` 与 `--head-ref` 必须指向本地已有 commit，检查器不会 fetch。未给 head 时使用 `HEAD`；单独给 head 是错误。默认无 ref 模式可检查没有初始提交的工作区，不宣称已检查提交历史。

## 覆盖范围

| 入口 | 实际检查 |
| --- | --- |
| `check-text-files` | Git 已跟踪和未忽略的未跟踪文件，UTF-8、无 BOM、LF、末尾换行、尾随空白、JSON / Issue JSON-compatible YAML 解析、重复键、生成 workflow 与来源逐字一致 |
| `check-docs` | 上述文本检查，加 Markdown 本地链接 / 锚点、代码围栏、表格列数、根协作入口一致，以及 HTML 架构图的单根树、节点状态、上下游引用与仓库依据链接 |
| `check-repo` | 上述检查，加必需资产、版本格式、远端目标 / Ruleset / workflow / Issue 配置契约、强制跟踪忽略产物的拒绝、无门禁语言实现阻断、实际 Git diff 空白与可选 PR 提交范围；运行检查器自身的负向回归 |
| `check-core` | Rust fmt、锁定 workspace all-features test（账务、并发、进程恢复、密码向量与 bootstrap）、all-targets clippy、C header 的 clang 语法检查；不执行移动设备构建 |
| `check-mobile` | 锁定 pub、Dart format、fatal-infos analyze、Flutter test；实际加载宿主 Rust / SQLCipher，另验证 UI 错误 / 取消 / 晚结果与平台字节缓冲区；不验证真实系统认证 |

Markdown 允许非空行末的两个空格作硬换行；其他尾随空格仍报错。文件链接必须位于仓库并指向会进入 Git 的材料，避免链接只在维护者机器上存在。代码围栏里的命令和占位路径不作真实文档链接。外部 URL 不联网检查。

workflow 的单一手工来源为 [.github/workflow-sources/pr-check.json](../.github/workflow-sources/pr-check.json)，正式规则直接检查其 JSON 对象；[pr-check.yml](../.github/workflows/pr-check.yml) 为生成的常规 YAML，供 GitHub 读取。修改来源后显式生成，再运行检查：

```bash
python3 -B scripts/check-repo.py --write-workflow
./scripts/check-repo.sh
```

生成器只将 JSON 中的对象、数组、字符串、布尔、整数和 null 输出为 YAML，不解析用户提供的 YAML。所有检查入口逐字比较生成结果，手改生成文件、漏生成或多加 YAML 条目都会失败；改变正式来源即使重新生成，也必须继续通过原有触发、权限和聚合契约。这样可使用标准库完整验证来源及交付文件，无需用宽松正则猜 YAML 配置。

Issue 表单继续使用 JSON-compatible YAML，按 JSON 完整解析。其他任意 YAML 不宣称通过语法校验；新增自由编辑的 YAML 配置时，先选择正式解析依赖并更新检查器、CI 与回归。

仓库治理检查器不作秘密扫描、法律审查、账务核算或业务测试。业务结果由上面的实际语言入口验证。未跟踪的忽略目录不扫描；已跟踪文件不会因 `.gitignore` 而跳过，强制跟踪的忽略产物会报错。未知二进制文件不按 UTF-8 处理，已知文本扩展名中的 NUL / 非 UTF-8 仍失败。正式材料单文件超过 5 MiB 时失败，较大资产需先说明来源和实际交付用途再调整规则。

## 自动化契约与扩展

`PR Checks` 在合并候选执行 `check-repo`，提交检查不把 GitHub 合成 merge commit 当作用户提交。真实 merge commit 根据父提交数量豁免 Conventional Commits；单父提交即使以 `Merge` 开头也不能绕过检查。PR 范围拒绝已知 AI 的 `Co-authored-by` 署名。

`Repo Hygiene` 在 PR 上先执行 `bash .radish-assets/check.sh --range "$RADISH_ASSET_BASE" "$RADISH_ASSET_HEAD"`。两个环境变量分别取自 PR 的 base SHA 和 head SHA。[资产检查脚本](../.radish-assets/check.sh)按提交检查，同一路径的内容若与任一父提交相同，沿用父提交的检查结果。合并时新产生的内容仍须检查。治理校验固定这一步的位置、事件条件和调用，完整仓库检查在 PR 与手动触发时均执行。

workflow 在独立 runner 并行运行 `Repo Hygiene`、`Core Quality` 和 `Mobile Quality`。`Core Quality` 使用 `rust-toolchain.toml` 对应的 Rust 执行 `check-core`，`Mobile Quality` 使用同版 Rust 与 [setup-flutter-ci.py](setup-flutter-ci.py) 固定的 Flutter revision 执行 `check-mobile`。设置脚本只接受 GitHub Actions 环境，在 RUNNER_TEMP 准备 SDK。`Candidate Quality` 必须 `always()` 等待三项，只接受三项全部 `success`。检查器验证组件与聚合、权限、凭据、Action pin 和触发契约。负向回归实际执行聚合脚本，覆盖任一组件失败、取消、跳过或缺失。

[`Cargo.toml`](../Cargo.toml) 在 Cargo `test` profile 中优化 `argon2` 和实例化缓冲区泛型清零的 `radishledger-core`。`check-core` 继续执行同一套真实密码向量、归档认证和进程恢复测试，使用原 KDF 参数及 debug 断言。

新增 workflow 必须同步审阅清单，避免额外 push / tag 触发或重复 required context 绕开声明的 CI 策略。

Action 使用 [actions/checkout v7.0.1](https://github.com/actions/checkout/releases/tag/v7.0.1) 的[完整 commit](https://github.com/actions/checkout/commit/3d3c42e5aac5ba805825da76410c181273ba90b1)。选择记录用于复核引用，不宣称已在远端运行；升级时审阅来源、权限和实际 PR 行为。

Rust / Dart 仅允许已接入真实检查的 `crates/ledger-core`、`crates/ledger-mobile` 和 `apps/m0_probe`；另有明确排除 workspace 的 `third-party/openssl-sys` 与 `third-party/openssl-src` 完整上游副本，由原包哈希 / 最小差异检查覆盖并经 Linux core-quality 实际编译；未知语言工程或 Go 实现仍会阻断。检查器同时核对必需 manifests / lockfile / 工具链和根版本镜像，语言组件不能增加跳过条件或改成返回成功的脚本。新增实际模块或语言时同步更新 workflow、检查器契约、说明和回归；更复杂的恢复、协议、数据库、平台与安全验证按[开发规范](../docs/development/README.md)执行。

## 移动构建、生成与证据

[build-mobile-core.py](build-mobile-core.py) 由 Dart build hook 调用，以真实目标编译同一个 Rust release code asset；不会安装工具、制造空库或回退宿主。Android clang / ar / ranlib 与 Apple SDK 显式传递。移动构建与实际 `flutter drive` 验证命令见[实验说明](../docs/development/mobile-core-prototype.md)，模拟器和真机证据分别记录。

[generate-mobile-bridge.py](generate-mobile-bridge.py) 使用项目内固定 FRB / cargo-expand，从 `crate::api` 生成 Rust / Dart binding，检查工具版本并关闭自动依赖升级。它会写生成代码，只在 API 改动后显式执行。

[collect-native-notices.py](collect-native-notices.py) 从本机锁定缓存收集两端 arm64 与验证宿主的 native 许可，并保留固定 Rust 标准库的官方许可集；`--check` 只读比较。它不联网，缓存缺失明确失败；重新生成需复核 [THIRD_PARTY_NOTICES](../THIRD_PARTY_NOTICES.md)。本地 openssl-sys / openssl-src 仅接受根 patch 指定的精确路径，保留包装与嵌套许可及补丁标记（包括构建期 Text::Template）；其他未知本地依赖不静默略过。普通 CI 没有宣称完整供应链扫描。

sqlcipher-src 的包装许可、嵌套 SQLCipher / libtomcrypt 许可与 SQLite header 首段声明分别收集；缺失、空文件或声明格式漂移均拒绝生成。[许可回归](tests/test_native_notices.py)使用临时合成包验证完整收集和拒绝路径，由 `check-repo` 的测试发现入口执行，不接触真实缓存。

SQLCipher 升级另需跨版本检查：在依赖修改前，从已知旧锁定版本构建 `m0-bootstrap-worker`，单独复制到本批忽略证据目录，并记录 Git / Cargo.lock / binary 指纹；不能把升级后重建的 worker 当作旧基线。完成升级后，显式执行：

```bash
M0_PREVIOUS_BOOTSTRAP_WORKER=/absolute/path/to/saved/baseline-worker \
  cargo test --release --locked -p radishledger-core --test bootstrap_process \
  previous_sqlcipher_preserves_closed_and_interrupted_vaults -- --ignored --nocapture
```

该用例核对旧 worker 为 SQLCipher 4.14.0、新 worker 为 4.19.0，验证正常关闭与强杀后待恢复 WAL；旧版仅读取后者副本，原文件由新版首次打开。A11 独立预期、错材料不改写、完整事实 / 身份、原意图重放与清理均断言。随机秘密仅经内存和管道传递，合成目录由测试清理；不接收用户账库。默认 ignored 是对外部旧二进制前置条件的明确要求，`check-core` 不将其计为通过；单独执行缺少旧 worker 时失败。此结果不承诺新写库回退兼容，也不代替移动设备运行。

OpenSSL 升级另用 `M0_PREVIOUS_OPENSSL_WORKER` 和 `previous_openssl_preserves_closed_and_interrupted_vaults`，其他 cargo 参数与上例相同。旧 worker 必须是 SQLCipher 4.19.0 + OpenSSL 3.6.3，候选为 SQLCipher 4.19.0 + OpenSSL 4.0.3；测试保存前后的 provider 运行日志及二进制指纹，不能以 Apple CommonCrypto 冒充（该用例在 Apple 明确拒绝执行）。两个用例复用同一 A11 保真 / 恢复流程，但外部 worker 来源必须分别证明。

[openssl_vectors.c](tests/openssl_vectors.c) 是独立公开密码向量和 RAND / SQLCipher 初始化失败传播验证，当前由迁移批次显式执行，不纳入普通 macOS CommonCrypto 检查。用目标 C 编译器加 `-std=c11 -Wall -Wextra -Werror -DSQLITE_HAS_CODEC`，显式传入同批 Cargo 输出的 OpenSSL / SQLCipher include、`libsqlcipher.a` 和 `libcrypto.a`，Linux 另加 `-ldl -pthread -lm`，Android 另加 `-ldl -lm -llog`；不得以系统 `-lcrypto` 代替。执行参数依次为 `vectors` 或 `provider-failure`、精确版本字符串、尚不存在的合成数据库路径。两个模式必须分别启动进程，版本 / 向量 / 预期失败不符返回非零，成功时只删除指定数据库。失败应先检查精确路径、保留诊断，再按归属清理，不全局覆盖 OpenSSL 配置。实际完成范围及历史阻塞见[OpenSSL 专题](../docs/development/mobile-core-prototype.md#32-openssl-修补方案评审与验证计划)。

[openssl_armcap_probe.c](tests/openssl_armcap_probe.c) 将实际 OpenSSL armcap.c 的 `getauxval` 改名为诊断替身（编译参数 `-Dgetauxval=probe_getauxval`），直接编译原始 / 候选源码，并显式传入同批生成的 OpenSSL include、源包 include 与 crypto 目录。按目标使用 `-Wall -Wextra -Werror`，分别以 `TEST_CAPS=00/01/10/11` 启动进程；无效输入退出 2。独立期望表要求无 SVE 时不能启用 SVE2，检查其他密码加速位及向量长度探测次数。上游 4.0.3 的 01 组合预期失败，候选四组预期通过。该替身仅属于单元诊断；普通 provider / pager / App 测试不得携带 TEST_CAPS 或 OPENSSL_armcap 能力覆盖。可审阅补丁及其前后指纹见[ARM 修复专题](../docs/development/mobile-core-prototype.md#arm-能力修复的隔离验证与正式接入方案)。主工作区已选择含此补丁的完整源包，来源 / 精确文本例外与撤除条件见[源码说明](../third-party/openssl-src-patch.md)。

M0-B 运行报告和合成截图写入 `local-evidence/m0-b/`，M0-C 写入 `local-evidence/m0-c/`；由各集成 driver 或设备控制器保存，构建产物和缓存保持忽略。bootstrap UI driver 必须指定 `M0C_EVIDENCE_SUBDIR`、`M0C_EVIDENCE_SESSION`、`M0C_UI_PLATFORM` 和 `M0C_UI_DEVICE`；session 同时传入 App 的 dart-define。resilience driver 支持 `M0B_EVIDENCE_SUBDIR`；证据子目录只接受单个英文字母 / 数字 / 下划线 / 连字符名称，以保留历史批次。bootstrap UI 使用 `--keep-app-running` 防止 Flutter drive 默认卸载 App，结束按批次归属精确清理并恢复安装基线。同一 Flutter 工作目录的构建、测试与模式切换按实验说明串行执行。没有私人账单或私人参考衍生材料，不能改成截取用户已有设备 / 容器。

错误逐项报告并返回非零；检查器没有历史预算或默认成功模式。`--only` 用于定向本地检查，PR workflow 必须使用完整入口。


### M0-B 故障与跨进程恢复

`check-core.sh` 包含共享 SQLCipher 并发和独立子进程 SIGKILL 恢复检查；`check-mobile.sh` 包含实际两种 bridge 的有界压力、panic / ABI 错误及句柄归还检查。模拟器还需分别运行 `resilience_test.dart` 与 `check-mobile-recovery.py`，步骤、固定合成材料和清理边界见[移动核心实验](../docs/development/mobile-core-prototype.md#6-压力故障并发与强杀恢复实验)。该 Python 入口只控制明确指定的现有模拟器内本项目 App，不启动 / 新建设备；它需要可用 adb / simctl 权限，真实结果保存于忽略目录。普通宿主检查不能替代移动端证据。


### M0-C bootstrap 与独立解锁

[check-mobile-bootstrap.py](check-mobile-bootstrap.py) 经 App 私有 FIFO 传递有界秘密字节，复用 [mobile_probe_device.py](mobile_probe_device.py) 的现有模拟器控制；该共享模块同时供 M0-B 恢复入口使用。两种 bridge 验证创建确认、独立材料跨 PID 解锁、错误输入保全、六处中断、A11 非空 WAL 强杀 / 原意图重放及精确清理；每端共 16 组恢复和 48 组封装文件故障。`--output-dir` 可保留独立批次，不能离开项目 M0-C 证据目录或覆盖仍登记 ownedRuns 的报告。系统认证能力不足会单独记录未执行，不降低保护；核心 local-wrap 不作为系统认证证据。入口、安装模式、UI 验证与失败残留处理见[移动核心实验第 7 节](../docs/development/mobile-core-prototype.md#77-已接入的复现入口与证据边界)。本入口只操作合成数据，不接受真实账库。

[observe-bootstrap-ui-background.py](observe-bootstrap-ui-background.py) 仅由 bootstrap UI driver 调用，核对本批 session / selection / owner / PID 后切换明确模拟器中的本项目 App 到后台，再返回前台。iOS 仅启动 Settings，Android 仅发送 HOME，不改变认证 / 调试信任设置。App 独立断言生命周期、输入清除及同库事实，driver 回收监控进程并拒绝未完成或未清理报告；本次入口不执行系统保护项失效 / 重建。`test_bootstrap_ui_background.py` 用无设备替身验证请求归属拒绝和中断后的前台恢复，由仓库检查自动发现。完整命令、保留原安装和失败收尾见[UI 复现入口](../docs/development/mobile-core-prototype.md#77-已接入的复现入口与证据边界)。

`check-core.sh` 同时执行 A11 非空候选 / 删除 / outbox 跨进程恢复、原意图重放、四类封装文件发布故障，以及实际 DB / WAL / 回滚日志检查；`check-mobile.sh` 的 `bootstrap_native_test.dart` 经宿主两种 bridge 验证非空账务和发布错误。故障注入、发布结果未定及宿主 / 设备证据边界见[文件故障专题](../docs/development/mobile-core-prototype.md#78-非空账务与文件发布故障)。这不等于真实磁盘损坏、断电或系统认证已验收。

`bootstrap_experiment_test.dart` 经两种真实 bridge / 核心验证人工实验管理：精确项缺失后的 A11 独立恢复、重建、全部候选清理登记、失败 / 取消重试、核心目录删除后的继续清理与无关对象保留；平台系统保护为内存替身。`bootstrap_widget_test.dart` 覆盖确认、后台取消等待、清理失败后重开页及清理成功后切换 bridge，宿主页面重建不算设备重启。正常测试发现入口包含这两份测试；操作和登记边界见[人工实验流程](../docs/development/mobile-core-prototype.md#713-人工实验页的精确失效清理与候选切换)。

[collect-bootstrap-evidence.py](collect-bootstrap-evidence.py) 只离线重组人工页显式输出的本批合成分片，不启动 adb / simctl、不安装或连接设备。输入 / 输出限本仓库 `local-evidence/m0-c`，已保存的普通 UTF-8 输入上限 2 MiB、报告上限 96 KiB；缺片、冲突、身份不符或输出已存在均拒绝，错误不回显输入内容。它不执行 B / C 验收，也不把任意日志清洗为可公开材料。字段来源、批次开关、精确命令和局限见[有界非秘密报告](../docs/development/mobile-core-prototype.md#714-人工实验的有界非秘密报告)。

`bootstrap_lock_review_test.dart` 经 thin / FRB 的真实 Rust / SQLCipher 验证同库非秘密基线、错材料保全、重新独立解锁 / 系统适配、取消后复核与清理重试；系统认证和文件观测是显式替身。`bootstrap_lock_review_widget_test.dart` 覆盖后台输入清除、窗口继续 / 取消、重新解锁失败、摘要不符、晚结果抑制、重开页缺失基线和窄屏两倍字号。两份测试纳入正常 Flutter 发现入口；[同库复核契约](../docs/development/mobile-core-prototype.md#716-解锁后-a11-前后复核)区分文件保护观测和账务比较，不能据宿主结果宣布真机验收。

`bootstrap_evidence_test.dart` 测试报告字段排除、记录边界、默认禁止输出、停止等待 / 晚成功、失败重试、同库复核投影 / 96 KiB 上限及 Dart → Python 实际往返，后者使用 PATH 中已有 Python 标准库。`scripts/tests/test_bootstrap_evidence.py` 的重组 / 路径 / 文件边界回归由仓库检查自动发现；两组均不读取真实设备日志。共用分片函数维持原 App 文件报告的格式，并由宿主测试核对。

Unix 宿主的 `check-core.sh` 还执行 `store::pager_tests`：独占子进程中的测试 VFS 在实际 WAL 提交、DELETE 提交和 checkpoint 的写入 / 同步位置注入故障，SIGKILL 后由未注入的普通入口恢复并重试；另观察 TEMP 表、排序 / 索引、物化查询、语句回滚、VACUUM、super-journal 和 SHM。MEMORY 策略与 FILE 正向对照分别断言，匿名临时文件在关闭前扫描。可通过 `M0_PAGER_EVIDENCE_DIR` 保存忽略目录内的有界 JSON 证据；子进程入口标记 ignored，由两个父测试实际调度，不能作为未运行或单独通过的业务测试计数。完整判据、清理和适用边界见[DB pager 与临时文件](../docs/development/mobile-core-prototype.md#79-db-pager-故障与临时文件边界)。


`build-mobile-core.py --pager-tests` 用既有目标配置生成独立的 `cfg(test)` 原生核心可执行文件，不改变 App code asset。新增 [check-mobile-pager.py](check-mobile-pager.py) 复用已有模拟器 / App 定位能力，先核对实际目标、默认 VFS 与全部编译选项，再运行相同 pager / 临时文件 harness，并要求所有子进程配置一致。Android `TEMP_STORE=3` 强制内存，FILE 请求仍须不落盘；iOS `TEMP_STORE=2` 执行真实 FILE 临时文件对照，两端另有独立明文扫描对照。配置、运行与精确清理见[移动原生复验](../docs/development/mobile-core-prototype.md#710-移动模拟器原生-pager-复验)；不自动启动设备、安装 App、改变锁屏或证明 Flutter / 生产安全域 / 真机行为。

[check-mobile-app-files.py](check-mobile-app-files.py) 控制已安装专用入口的现有模拟器 App，不自行构建 / 安装或启动设备。正常 App 进程运行两 bridge × MEMORY / FILE，独立复核路径、UID、权限、Android release / SELinux / shell 拒绝及 iOS 备份排除；`--interrupt-once` 实际停止后要求新 PID 清理登记并重新完成。iOS Simulator 缺少文件保护属性记录未验证，不默认成功。专用入口、诊断传输和精确恢复步骤见 [App 文件复验](../docs/development/mobile-core-prototype.md#711-app-进程安全域与文件路径复验)。`check-mobile.sh` 的 `file_boundary_test.dart` 验证宿主真实双 bridge 以及弱保护、调试进程和越界路径拒绝；不代替移动证据。

[check-ios-file-protection.sh](check-ios-file-protection.sh) 用现有 macOS / Xcode Swift 工具链编译实际 iOS 文件采样器；运行 `sh scripts/check-ios-file-protection.sh` 验证 DB / WAL / SHM 合成内容保留、身份 / 链接拒绝、同库缺失与零长度 sidecar 的独立覆盖、独立对照实际 pwrite / fsync / 回读、已有对照不覆盖与描述符关闭，以及注入状态下的超时、取消、短写 / 同步失败和错误分类。该独立定向检查不连接设备或模拟硬件保护，临时目录与编译缓存退出时清理；可选 App 入口、45 秒窗口及证据边界见[有界锁屏观测](../docs/development/mobile-core-prototype.md#715-ios-有界锁屏访问观测)。


### M0-D 同步事务数据库实验

[`check-sync-db.py`](check-sync-db.py) 是显式运行的 PostgreSQL 合成事务实验，使用 [`sync_db_probe.py`](sync_db_probe.py) 的独立 psql 连接和锁屏障，以及 [`sync-db-probe.sql`](sync-db-probe.sql) 的候选事务。运行 `python3 -B scripts/check-sync-db.py` 复用已缓存 PostgreSQL 17.10 镜像，不 pull、不安装驱动、不发布宿主端口；按 image ID 创建本批容器，2 CPU / 512 MiB，结束核对归属后删除容器及匿名数据卷。它不随 check-repo / check-core / check-mobile 自动启动，也不将未执行算通过。

用例核对完整状态、真实锁等待、CAS / 幂等、事务中断 / PostgreSQL 强杀恢复、sequence 漏读反例、固定分页、冻结竞争及有界控制登记。连接中断不能冒充真实 HTTP 服务或双端同步；allowed 控制位、符号 jsonb、实验上限都不是生产契约。版本、源码指纹、屏障 / 进程与清理结果写入新的 `local-evidence/m0-d/<session>/report.json`。精确边界、运行 / 中断清理方式与尚未覆盖的案例见 [D-DB 复现说明](../docs/validation/sync-cases.md#51-d-db-独立-postgresql-实验)。

### M0-E CSV 预览、持久批次与受限撤销

`check-core.sh` 自动执行预览与持久批次测试；定向入口为 `CARGO_NET_OFFLINE=true cargo test --locked -p radishledger-core csv_import::tests --jobs 4`，无需新依赖 / Docker / 设备。手写材料验证严格有界解析、字段与既有引用映射、文件内来源冲突、取消和存储错误；真实 SQLCipher 只读快照及双连接归档竞争覆盖预览一致性。A01 候选投影与原库内容 / outbox 分别核对。profile、预算与剩余边界见 [E-CSV 说明](../docs/validation/portability-cases.md#51-e-csv-输入预览候选)。

持久任务与批次定向复现 `CARGO_NET_OFFLINE=true cargo test --locked -p radishledger-core csv_ --jobs 4`，合并预览、`store::csv_store::tests` 与 `store::csv_undo_store::tests`。新建隔离 v2 SQLCipher 库验证固定身份、备注 / 来源 / 进度 / 意图同事务、历史去重、取消 / 重开和真实 SQL 拒绝；父测试实际在五个写入点强杀专属子进程并用普通入口恢复。随机合成 key 经 stdin 管道、单子进程等待上限 20 秒、Drop 回收进程，tempfile 清理独占目录；不需要后台服务或设备。本入口的实现范围及未覆盖的移动 / 同步 / 导出见 [持久批次说明](../docs/validation/portability-cases.md#52-e-csv-持久任务与原子发布候选)。

受限撤销定向复现 `CARGO_NET_OFFLINE=true cargo test --locked -p radishledger-core csv_undo --jobs 4`，仍由 `check-core.sh` 自动发现。独占新建 v3 库保留 v2 导入布局，验证不可变确认集合、原修订 / 候选重检、正常删除与意图 / 进度同事务、取消 / 恢复、SQL 拒绝、重复撤销及来源防复活。真实 SQLCipher 双连接与 A01 独立投影覆盖 E07 的备注竞争；父测试在已完成一批后，于下一批五点分别强杀子进程，普通入口恢复并沿原删除身份重试。目录 / 密钥 / 20 秒单 worker 等待和清理方式沿用上项；无新依赖、设备或服务。旧 v1 / v2 不自动升级，完整 E07 的新建引用分支仍缺证据，详见[受限撤销候选](../docs/validation/portability-cases.md#53-e-csv-受限撤销候选)。

普通账簿 `2 → 3` 的宿主验收使用 `cargo test --locked --offline -p radishledger-core csv_undo_upgrade --jobs 4`。覆盖匹配备份、同序号暂停变化导致的陈旧备份拒绝、原 CSV 保全、提交前后强杀及旧任务续跑。测试使用专属临时 SQLCipher 库与匿名管道的合成解锁材料，也随 `check-core.sh` 运行。[宿主升级验收](../docs/validation/portability-cases.md#530-普通账簿-2--3-受控升级宿主验收)

普通撤销预览沿用 `csv_undo` 定向复现。新版覆盖只读分页、账务序号或导入行进度变化拒绝旧游标，以及普通薄桥接中的旧布局、原身份和导入目标校验。Android 系统选择器、归档回读和强停后任务重开单独在内部 release 验收。[移动流程](../docs/development/mobile-core-prototype.md#819-android-普通账簿受控升级与撤销预览)

撤销批次继续使用 `csv_undo` 定向复现，覆盖陈旧逐行确认、真实归档预算拒绝后回滚登记、状态变化和后续批次，以及预算不足时直接取回原回执。另用 `cargo test --locked --offline -p radishledger-core v3_ --jobs 4` 复核原导入与撤销历史的归档和独立暂存。[Android 批次及宿主独立恢复](../docs/validation/portability-cases.md#532-android-普通账簿撤销批次与独立恢复)

### M0-E 一致逻辑快照

`CARGO_NET_OFFLINE=true cargo test --locked -p radishledger-core snapshot_store --jobs 4` 验证 E-SNAPSHOT 只读宿主候选，仍由 `check-core.sh` 自动发现。只使用 tempfile 独占合成 SQLCipher 库和内存编码，不启动服务 / 设备、下载依赖或访问系统项。A04 在七个读取边界并发恢复，A11 保全修订 / 候选 / 删除 / 原意图，A06 和全部原账务案例对照独立 JSON；v2 / v3 核对未完成导入与撤销身份，另测预算、取消、关系损坏、未知 schema / 表 / 列与明示排除内容。候选不是认证归档或恢复入口，完整范围及剩余证据见 [E-SNAPSHOT](../docs/validation/portability-cases.md#54-e-snapshot-最小一致逻辑快照候选)。

### M0-E 认证容器评审材料

`python3.14 -B scripts/check-archive-review.py`（Python 3.11+ 标准库）只读公开合成材料，独立检查 `0.1` 的固定偏移、长度、SHA、AAD、11 个预检调度与 R01–R24 映射，以及 `0.2`、`0.3` 的版本、清单、长度和向量指纹。真实 KDF / AEAD 与业务验证由 Cargo 执行。见[旧版材料](../docs/validation/archive-container-review-inputs.json)和[恢复后归档向量](../docs/validation/archive-restored-review-vector.json)。

`CARGO_NET_OFFLINE=true cargo test --locked -p radishledger-core archive_container --jobs 4` 定向运行内存 seal / open：独立完整密文、预检、认证分层、非法认证载荷、资源、取消、原库保全及 A11 / v2 / v3 保真。也由 `check-core.sh` 自动发现。固定 64 MiB KDF 共用执行名额，测试显式串行昂贵部分；整个定向批次约两分钟，并非单次 KDF 或设备耗时结论。使用 tempfile 合成库，结束自动回收；无端口、长期进程、移动安装、文件恢复或系统密钥项。范围与未覆盖证据见[宿主实验](../docs/validation/portability-cases.md#56-e-container-宿主内存封装与有界解封)。

独立公开向量复现入口为 `python3.14 -B scripts/archive-vector-oracle.py --work-dir "$PWD/local-evidence/m0-e/container-oracle-new"`，输出目录必须不存在。需要已安装 Go 1.26+（本批 1.26.3）及固定缓存 `~/go/pkg/mod/golang.org/x/crypto@v0.50.0`、`x/sys@v0.43.0`，缺失即停止；不自动安装 / 下载。Go 使用原模块 Argon2id / XChaCha 和标准库 HKDF，独立从 baseInput 重建字节，不消费 Rust encoder / framingExpected。The Go Authors 的 BSD-3-Clause 来源与许可指纹在材料 provenance 中；脚本未复制第三方源码进仓库，也未引入产品 Go 依赖。

脚本只接受仓库公开合成 fixture，显式禁用 GOPROXY / GOSUMDB、工具链自动获取和遥测，build 限两路 / 120 秒、oracle 限 20 秒，无端口或后台任务。`main.go` / `go.mod` / 二进制 / 专属 cache / 输出与 provenance 保留在排他忽略目录；结束后无运行资源，材料可按本批精确目录另行清理。模块指纹只覆盖 `.go` 源文件及 LICENSE，不代表汇编、编译器或完整供应链已审计。复现后的 `outputs.json` 应逐项匹配 `cryptoExpected`（除 provenance）；原材料 SHA 记录生成时的版本 1 输入，版本 2 加入输出后文件自身 SHA 随之变化，不能误称原文件指纹等于现版本。

在向量命令添加 `--restored` 并使用新的排他目录，可从[公开双段输入](../docs/validation/archive-restored-review-input.json)复现 `0.2` 向量。独立 Go 入口和既有密码 helper 共用相同的离线工具与模块；复现比对已登记向量的 `output`。源码指纹覆盖生成的 `main.go`、一个 NUL 分隔字节及 `restored.go` 的拼接。Cargo 的 `archive_container::restored` 与 `restored_snapshot_checks_csv_history` 定向用例分别覆盖独立向量、版本 / 预算与真实恢复库封装；暂存和跨代恢复另验。

同一入口添加 `--restored-csv` 可复现 [三代 CSV 向量](../docs/validation/archive-restored-csv-review-vector.json)。Go 从[公开输入](../docs/validation/archive-restored-csv-review-input.json)的有序 JSON 去除布局空白，独立累计各段清单，再生成完整密文。宿主定向命令为 `cargo test --locked --offline -p radishledger-core --lib restored_archive_csv`，覆盖三版兼容、归属与资源上限。[分层验收](../docs/validation/portability-cases.md#519-恢复账簿-csv-历史的兼容与跨代样例)

### M0-E 受保护暂存恢复

`CARGO_NET_OFFLINE=true cargo test --locked -p radishledger-core restore_stage::tests --jobs 4` 覆盖独立新 DB Key 的 SQLCipher 暂存、A11 / A06 / A04 与 v2 / v3 历史保真、重开 / 取消 / SQL 拒绝、归属 / 文件 / 预算与显式放弃。也由 `check-core.sh` 执行，无新依赖或迁移用户库。详细契约和未覆盖范围见[暂存宿主候选](../docs/validation/portability-cases.md#57-e-restore-受保护暂存宿主候选)。

Unix 父测试实际调度 11 个准备点和 7 个放弃 / 清理点的子进程 SIGKILL。只向自己创建的 worker 匿名 stdin 传随机合成暂存钥。单 worker 最多等 20 秒，由父测试 Drop 回收；tempfile 回收本批合成文件。ignored worker 是内部入口，计数以父测试为准。完整批次包含多次 64 MiB KDF 并共用测试串行锁，整批耗时与单次 KDF 或真机性能分别衡量。

暂存 schema 1001 是内部未发布候选，原 schema 1–3 沿用原打开方式。Task / Ticket 保留在内存和合成定位材料，新钥尚无平台保存。覆盖首次未建库继续、已建库后缺库 / 零长度替换拒绝、v1 owner 兼容、旧 discard 撤除后继续清理及清理无归属时停止。结果限于宿主暂存，活动切换、旧队列运行、空白设备恢复和生产备份保存需另验。

### M0-E 活动条件发布宿主实验

`CARGO_NET_OFFLINE=true cargo test --locked -p radishledger-core restore_stage::restore_selection::tests --jobs 4` 使用两套真实 SQLCipher 合成库、独占 0700 目录、固定文件锁和原子替换。覆盖旧库变化与晚写、发布失败、取消、未定恢复、候选不可解锁及选择损坏。父测试只向自己启动的 worker 经 stdin 传合成钥，等待窗口 20 秒，结束回收 worker 和本批 tempfile。也由 `check-core.sh` 在 Unix 测试构建中执行。实际证据及生产前置见 [E18 / E19 宿主验收](../docs/validation/portability-cases.md#58-e18-与-e19-活动条件发布宿主验收候选)。

### M0-E 暂存物化宿主实验

`CARGO_NET_OFFLINE=true cargo test --locked -p radishledger-core restore_materialization --jobs 4 -- --skip restored_snapshot_tests --skip restore_roundtrip_tests` 使用实际认证归档和 schema 1001 暂存生成独立 SQLCipher 候选。覆盖原事实及历史保真、CSV 查重、原任务重试、条件选择、新本地写入与精确清理。Unix 父测试在四个物化边界调度实际 SIGKILL，合成钥仅经匿名 stdin，单 worker 等待上限 20 秒，结束回收本批 worker 和 tempfile。也由 `check-core.sh` 执行。原 Store 及快照入口拒绝测试专用布局。见[宿主验收](../docs/validation/portability-cases.md#59-暂存物化宿主验收候选)。

### M0-E 恢复库只读一致捕获

`CARGO_NET_OFFLINE=true cargo test --locked -p radishledger-core restored_snapshot --jobs 4` 使用 Unix 测试专用 SQLCipher schema 1003，从实际已选恢复库取得内存快照。覆盖双连接并发、新旧观察序号、A04 删除后恢复、CSV 历史及待处理身份、预算 / 取消、未知字段和早期 1002 重开。也由 `check-core.sh` 执行。归档封装和独立回环需另验。见[宿主验收](../docs/validation/portability-cases.md#510-恢复后再次归档验收候选)。

`CARGO_NET_OFFLINE=true cargo test --locked -p radishledger-core --lib restore_roundtrip --jobs 4` 验证 `0.2` 通过 schema 1004 暂存、schema 1005 候选与条件选择在多个独占目录恢复。覆盖实际 CSV 历史、新交易、取消续作、错口令和篡改保全。测试仅使用合成资料和自动回收的 tempfile 目录。

`cargo test --locked --offline -p radishledger-core --lib restored_csv_` 覆盖 `0.3` 三段向量、1006 暂存与 1007 候选的提交前后强杀、按原任务续作及索引篡改。`cargo test --locked --offline -p radishledger-core --test bootstrap_process restored_csv_candidate` 从正常入口验证重选同一输入、独立保护和移除源文件后的跨进程重开。两者也随 `check-core.sh` 运行。[跨代验收](../docs/validation/portability-cases.md#519-恢复账簿-csv-历史的兼容与跨代样例)

`cargo test --locked --offline -p radishledger-core selected_csv_upgrade` 覆盖已选库的来源校验、取消、事务强停、重开及再次归档。实际旧版兼容须另将 `M0_PREVIOUS_SELECTED_WORKER` 指向升级前构建并独立保存的宿主 worker，再运行 `cargo test --locked --offline -p radishledger-core --test bootstrap_process selected_csv_upgrade_previous_worker_refuses_new_layout -- --ignored`。用例会让旧程序先写入旧布局，再尝试读写新布局。目标为合成临时目录。[已选库升级验收](../docs/validation/portability-cases.md#520-已选恢复账簿受控升级)

`cargo test --locked --offline -p radishledger-core selected_csv` 覆盖已选库升级、登记和预算回滚、首批提交前后强杀、原回执重放、暂停续跑及发布前后的独立归档恢复。测试使用临时 SQLCipher 库和宿主 worker，旧 worker 对照按上文条件单独运行。[宿主首批验收](../docs/validation/portability-cases.md#522-已选账簿首批发布与回执恢复) · [宿主续跑验收](../docs/validation/portability-cases.md#523-已选账簿暂停续跑与多批回执恢复)

`cargo test --locked --offline -p radishledger-core restored_csv` 复验 `0.3` 的 1006 暂存、1007 候选、提交边界中断及移除输入档后的同候选重开。Flutter 的 `test/restore_archive_test.dart` 经薄桥接与平台替身核对只读候选、首批认证取消、暂停后重开、继续取消、显式续跑及各批原回执。Android 正常 release 的系统认证、实际强停、新进程重读回执和 Downloads 回读独立取证。[已选账簿首批验收](../docs/validation/portability-cases.md#527-android-已选账簿-csv-首批发布与回执恢复)

### M0-E 新建归档文件

`CARGO_NET_OFFLINE=true cargo test --locked -p radishledger-core --lib e15_ --jobs 4` 验证 Unix 宿主私有目录上的有界文件写入、回读认证、无覆盖发布、未定结果复核及独立 SQLCipher 暂存恢复。`restore_roundtrip` 在宿主机上从实际保存的 `0.2` 文件开始第一代独立恢复。两组都由 `check-core.sh` 执行。

E15 的父测试在发布前后强杀自己启动的 worker，单 worker 等待上限为 20 秒。密文经匿名 stdin 传入，使用固定公开测试口令。父测试核对残留后回收本次独占 tempfile，复核入口保留未确认归属的临时文件。实际覆盖范围见 [E15 宿主文件验收](../docs/validation/portability-cases.md#511-e15-宿主新建归档文件)。

### M0 Android 内部账簿创建与重开

Android 的 `lib/main.dart` 使用 `--dart-define=RADISH_INTERNAL_LEDGER=true` 选择内部账簿页面。按设备授权范围取实际运行证据，使用合成口令与恢复材料。宿主可在 `apps/m0_probe` 执行 `flutter test --no-pub test/internal_ledger_test.dart`，经实际薄 C ABI 和 SQLCipher 验证创建确认、窄屏、账户分类和收支录入，以及页面重建后重新解锁核对交易与余额。平台保护使用替身。[内部账簿实现](../docs/development/mobile-core-prototype.md#8-android-内部账簿的创建与重开)

在仓库根执行 `CARGO_NET_OFFLINE=true cargo test --locked -p radishledger-core --test bootstrap_process --jobs 4`，覆盖实际子进程创建中断、待恢复 WAL、记账提交前回滚与提交后新 PID 原操作核对。定向复现可在命令末尾加 `local_book_reopens_receipts_transactions_and_balances_across_processes`。[首笔收支实现与复现](../docs/development/mobile-core-prototype.md#81-内部账簿首笔收支)

同一跨进程用例也覆盖普通收支编辑在提交前、提交后被强杀以及重开重试。A08 两个月的独立汇总预期可用 `cargo test --locked -p radishledger-core --lib local_edit_reopens_with_a08_months_and_category_totals` 单独复验。[编辑契约与设备结果](../docs/development/mobile-core-prototype.md#82-普通收支的日期与金额编辑)

上述跨进程用例也会在普通收支删除提交前后强杀，重开后核对原流水或删除修订、余额、保存回执及原操作重放。`cargo test --locked -p radishledger-core --lib ordinary_delete_` 单独覆盖删除对月度分类汇总的影响、历史保全、过期与冲突拒绝，以及交易显式恢复后的旧删除重放。[普通收支删除契约](../docs/development/mobile-core-prototype.md#83-普通收支删除)

[普通收支恢复](../docs/development/mobile-core-prototype.md#823-普通账簿已删除收支的显式恢复)沿用上述跨进程用例，增加恢复提交前后的强杀和重放。执行 `cargo test --locked --offline -p radishledger-core --lib --jobs 4 -- restore_entry local_ledger::tests` 核对删除来源、版本竞争、归档引用、分页和历史保全。Flutter 在 `apps/m0_probe` 执行 `flutter test --no-pub test/internal_ledger_test.dart --plain-name 'delete confirmation binds'` 核对取消、余额过期、错口令及重开。

普通账簿整笔转账用 `cargo test --locked --offline -p radishledger-core local_transfer --jobs 4` 复验 A04、提交前后强杀与原操作重放。另用 `--lib deleted_transfers_page` 核对删除修订分页，`--lib local_refund` 核对 A02 跨月修订、删除与恢复、原消费保全及 CSV 撤销隔离。上述 `local_book_reopens_receipts_transactions_and_balances_across_processes` 另在三个退款动作提交前后强杀并重放。Flutter 在 `apps/m0_probe` 执行 `flutter test --no-pub test/internal_ledger_test.dart --plain-name 普通转账`，验证转账余额过期、取消和整笔恢复，以及退款分类、修改到账日和金额、删除与恢复。实际 Android release 另验。[转账](../docs/development/mobile-core-prototype.md#821-普通账簿整笔转账) · [退款](../docs/development/mobile-core-prototype.md#822-普通账簿跨月退款)

在仓库根运行 `cargo test --locked --offline -p radishledger-core --jobs 4 local_adjustment`，覆盖 [A05 固定差额对账](../docs/development/mobile-core-prototype.md#824-普通账簿固定差额对账)、过期观察、账户冲突、带符号差额、提交前后中断、重放和归档回读。在 `apps/m0_probe` 运行 `flutter test --no-pub test/internal_ledger_test.dart --plain-name 固定差额`，用真实薄桥接验证确认前补录导致的预览失效、取消、零差额、错口令与重新预览。Android 设备验证另按[验收动作](../docs/design/mobile-experience.md#132-固定差额对账)执行。

[期初余额修改](../docs/development/mobile-core-prototype.md#825-普通账簿期初余额修改)用 `cargo test --locked --offline -p radishledger-core --jobs 4 local_opening` 验证 A10、同一事件历史、金额范围、过期与重复提交、歧义和冲突。上面的 `local_adjustment` 还覆盖已有对账后改期初的提交前后强杀、重放和归档回读。在 `apps/m0_probe` 运行 `flutter test --no-pub test/internal_ledger_test.dart --plain-name 期初`，核对无变化、取消、过期、错口令、重开及固定差额。[模拟器验收动作](../docs/design/mobile-experience.md#133-修改期初余额)

[账户和分类管理](../docs/development/mobile-core-prototype.md#826-普通账簿账户和分类管理)用 `cargo test --locked --offline -p radishledger-core --jobs 4 local_reference` 覆盖 A06、普通布局 1–3、同名对象、旧回执、旧确认及归档、改名和重新启用的进程中断。该命令包含已有的对账与期初跨进程用例，使用合成 SQLCipher 库、临时目录和独立加密归档。在 `apps/m0_probe` 执行 `flutter test --no-pub test/internal_ledger_test.dart --plain-name A06`，验证取消、错口令、重新打开、历史解释与旧表单竞争。设备另按[验收动作](../docs/design/mobile-experience.md#134-账户和分类管理)执行。

完整流水可用 `cargo test --locked -p radishledger-core --lib entry_pages_cover_ties_boundaries_and_reject_stale_reads` 复验同日排序、分页边界和并发变更。上述 Flutter 宿主入口覆盖从已打开的账簿浏览历史、取消翻页、错口令及重新解锁。[完整流水契约](../docs/development/mobile-core-prototype.md#84-普通收支的完整流水)

月汇总可用 `cargo test --locked -p radishledger-core --lib local_month_summaries_match_the_shared_checkpoints` 对照 A01、A02、A06、A08，覆盖期初、转账、跨月退款、归档改名和跨月编辑。Flutter 的 `test/internal_ledger_test.dart` 经真实薄桥接验证选月、空月、拒绝与重新解锁，以及删除后的分类净额。`monthly report keeps refund signs` 是独立的 Flutter 数据解析用例，核对退款符号、零金额分类和有活动时的零净支出。上述用例不覆盖明细查询和分页。[月汇总契约](../docs/development/mobile-core-prototype.md#85-业务月份的收支汇总与分类小计)

授权并核对隔离 Android 目标后，在 `apps/m0_probe` 执行 `flutter test --no-pub -d <已确认的模拟器> integration_test/internal_ledger_test.dart`。先按 debug 模式生成 Flutter 插件登记，避免复用 release 模式的生成文件。执行会安装 Android 测试包，测试期间口令和恢复材料只在测试进程内使用。该入口核对同进程页面重建及 A11 保全。正常 release 的实际键盘、后台和 App 新 PID 证据单独记录，按实际包及覆盖动作取证。[设备验收范围](../docs/development/mobile-core-prototype.md#8-android-内部账簿的创建与重开)

R05 分类明细设备路径使用 `integration_test/monthly_category_test.dart` 和 `test_driver/monthly_category_test.dart`。在隔离 Android 目标上执行 `flutter drive --profile --driver=test_driver/monthly_category_test.dart --target=integration_test/monthly_category_test.dart --device-id=<已确认的模拟器>`，只使用合成账户、分类、支出和退款，并将两页 profile 截图保存到 `local-evidence/m0-c/r05-android/`。当前 Flutter 不支持 `flutter drive --release`，因此该命令只提供 profile 设备行为证据。正常 release 需在 `apps/m0_probe` 以 `flutter --no-version-check build apk --release --target-platform android-arm64 --dart-define=RADISH_INTERNAL_LEDGER=true` 构建，再直接安装 APK 并按实际页面动作记录 release 证据。R05 的 release 页面核对已覆盖月汇总、两页明细、取消翻页、错口令、后台锁定和新 PID 重开，截图保存到 `local-evidence/m0-c/r05-android-release/`。[月报分类明细](../docs/development/mobile-core-prototype.md#85-业务月份的收支汇总与分类小计)

案例矩阵设备入口使用 `integration_test/monthly_category_cases_test.dart` 和 `test_driver/monthly_category_cases_test.dart`。同一隔离目标内写入 A02、A06、A08 与分页的合成最终状态，覆盖跨月退款、同名分类稳定 ID、业务日期迁移、取消翻页、错口令和重新打开。执行 `flutter drive --profile --driver=test_driver/monthly_category_cases_test.dart --target=integration_test/monthly_category_cases_test.dart --device-id=<已确认的模拟器>`，截图保存到 `local-evidence/m0-c/r05-android-cases/`。该入口仍是 profile 设备证据。案例级 release 使用 `flutter --no-version-check build apk --release --target-platform android-arm64 --dart-define=RADISH_INTERNAL_LEDGER=true` 构建后直接安装 APK，再用合成口令和 ADB/UIAutomator 核对 A02 月汇总、A06 分类明细、A08 日期修订与错误口令拒绝，截图保存到 `local-evidence/m0-c/r05-android-cases-release/`。release 页面证据仍不等同真人键盘或 Android 真机验收。

内部归档可用 `cargo test --locked -p radishledger-core --lib archive_captures_authenticated_history` 核对真实 SQLCipher 历史、回读和错口令。`apps/m0_probe` 内的 `flutter test --no-pub test/archive_download_test.dart` 经薄桥接覆盖发布前取消和回读被改动；提供方使用宿主替身。实际 Downloads 的验收在 Android release 单独进行。[内部归档契约](../docs/development/mobile-core-prototype.md#86-新建独立加密归档)

从文件恢复到独立空暂存的宿主回归复用上述 Rust A11 归档测试，并核对已有目标拒绝、重新打开和精确放弃。`test/restore_archive_test.dart` 使用独立 Go 归档向量，验证真实薄桥接、错误口令与前后台清理；系统文档选择器及强停后的新任务另在模拟器 release 验收。[恢复暂存契约](../docs/development/mobile-core-prototype.md#87-从实际归档恢复到空暂存并核对)

候选准备和重开可在仓库根用 `CARGO_NET_OFFLINE=true cargo test --locked -p radishledger-core --test bootstrap_process restore_candidate_reopens_a11_under_the_same_identity_across_processes --jobs 4` 复验。独立进程经 stdin 使用合成平台钥，从真实 A11 归档重建候选，核对同身份续作、错误钥、缺库保全和空新队列。在 `apps/m0_probe` 执行 `flutter test --no-pub test/restore_archive_test.dart`，经真实薄桥接及平台替身核对认证取消、阻断、重试、页面重开和后台晚结果。实际 Android Keystore 认证与强停新 PID 使用另行确认的 release 目标。[候选验收](../docs/validation/portability-cases.md#513-android-候选账簿准备与重开)

同一 Rust 进程用例还覆盖已选账簿的旧操作拒绝、保存前后 SIGKILL、同交易重开、`0.2` 回读认证及空目标恢复。Flutter 用例从正常活动入口核对设备保护替身分别授权保存、查询和再次归档。实际下载与系统认证使用另行确认的 release 目标。[已选账簿验收](../docs/validation/portability-cases.md#515-android-已选账簿写入与再次归档)

同一 Rust 进程用例也覆盖已选账簿的只读 CSV 预览、选择 ID 与序号过期拒绝。普通账簿的 A01 选择、映射及后台清理可在 `apps/m0_probe` 运行 `flutter test --no-pub test/internal_ledger_test.dart --plain-name 'CSV 从活动账簿映射 A01'` 复验。宿主调用实际薄桥接，文件选择器使用替身。实际系统选择器和平台只读缓冲的前后台证据见 [Android CSV 验收](../docs/validation/portability-cases.md#516-android-csv-只读导入预览)。
