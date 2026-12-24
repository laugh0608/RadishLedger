# RadishLedger 协作约定

本文件为 RadishLedger 启动级长期约束，与 [RadishIntelligence/.github `agent-policy/v1`](https://github.com/RadishIntelligence/.github/tree/main/agent-policy/v1) 对齐，且**单仓完全自包含**（单仓会话启动时无需跨仓读取外部文件）。

## 称呼、语言与基本原则

- 对话开始或结束称呼项目所有者为 `萝卜SAMA`。
- 默认使用简体中文讨论、编写文档与交付总结；代码、路径、类型与协议字段保留原文。
- `docs/` 为正式真相源；当前阶段、顺位与停止线只维护在 `docs/status/current.md`，不复制到根入口。
- 按需读取最少必要文档；编码规范与上游字节例外见[开发规范](docs/development/README.md)与[协作规则](docs/governance/agent-collaboration.md)。
- 证据分层、绝不编造：结论不得超过实际验证证据；区分宿主、模拟器、真机与真实服务证据，不用静态检查或合成断言冒充用户可见交互通过。

## 任务文档路由

| 任务 | 优先入口 |
| --- | --- |
| 阶段、顺位与下一步 | [当前状态](docs/status/current.md) |
| 产品与第一版边界 | [产品范围](docs/product-scope.md)、[MVP 路线图](docs/mvp-roadmap.md) |
| 金额、余额、账户与报表 | [领域模型](docs/domain-model.md) |
| 架构、FFI 与职责 | [架构](docs/architecture.md) |
| 连接、同步、冲突与删除 | [同步方案](docs/sync-protocol.md) |
| 加密、恢复秘密与设备 | [威胁模型](docs/privacy-threat-model.md) |
| 自部署、升级与运营 | [自部署](docs/self-hosting.md) |
| 导入、备份、恢复与迁移 | [数据可迁移性](docs/data-portability.md) |
| 开发、编码、版本、上游字节例外与验证 | [开发规范](docs/development/README.md)、[贡献指南](CONTRIBUTING.md) |
| 工作区、执行授权、协作与交接 | [协作规则](docs/governance/agent-collaboration.md) |
| 分支、PR、合并、回流、CI 与 Rulesets | [仓库治理](docs/governance/repository-governance.md)、[治理决策](docs/adr/0002-repository-governance.md) |
| UI、交互、家族视觉与私有参考 | [UI 规范](docs/design/mobile-experience.md)、[UI 决策](docs/adr/0003-ui-family-and-private-references.md) |
| 文档职责、索引与检查入口 | [文档导航](docs/README.md)、[治理导航](docs/governance/README.md)、[检查说明](scripts/README.md) |
| 文档编写标准、元数据与 A/B/C 同步 | [docs/STANDARDS.md](docs/STANDARDS.md) |
| 许可、第三方材料与安全报告 | [许可策略](docs/licensing-strategy.md)、[安全报告](SECURITY.md) |

## 协作与推进规则

- **开工先查脏工作区**：开工前先查分支、暂存区、工作树与未跟踪文件，保留用户既有改动，不顺手提交任务外文件。
- **生命周期冻结降级**：若 `docs/status/current.md` 标注 `PAUSED` / `FROZEN` / `MAINTENANCE`，本仓默认锁定只读；除明确点名的小修外，不新建组件、重构或升级依赖。
- **两级方案确认**：需求明确且不触及架构、契约、安全、依赖或许可边界时，直接实施并做风险匹配验证。
- **高风险先查证再确认**：遇只读诉求、实质歧义或触及高风险边界时，先完成独立只读查证，再一次性列出方案与待确认项。
- **带建议提问**：遇到无法确定、需要项目所有者决策的事项时，提出问题的同时须附带推荐方案或建议及简短理由。
- **原子工作流包**：未要求提交时只交付本地差异与验证结果；用户可一次授权“精确提交 → 推 `dev` → PR → 合入 `master` → 快进回流 `dev`”整条流。
- **防 AI 噪音**：同一任务已覆盖动作不重复确认；默认不把 push、PR 或部署作为下一步建议反复追问。

## 子代理调度

- 默认由主代理独立完成任务；仅当存在边界清晰、低耦合、可并行或适合独立验证的子问题时，才派发子代理。任务难度本身不是增派子代理的理由，难而耦合紧密的工作由主代理亲自推进。
- 每个子代理只承担一个明确的交付物，派发时说明目标、范围、输出格式和停止条件；需要写文件时，各子代理的写入范围不得重叠。
- 控制规模：简单任务不派；一般任务允许派 1～2 个；确有多个独立子问题时再并行派发 3～4 个，单轮任务最大并发不超过 5 个，如需更大并发可向用户申请增派；非用户明确要求不做多层嵌套。
- 子代理只回传结论、关键证据（文件路径与行号、命令或测试结果）、不确定性和未完成项；不回传原始日志、大段代码和探路过程。
- 主代理负责汇总、决策、写回和最终验收；子代理的结论须核对关键证据后方可采信。

## 操作与授权边界

### 可直接执行

- 本仓只读检索、范围内代码与文档编辑、已批准方案内的常规实现修正。
- 沙盒内风险匹配的本地检查与单元测试。

### 须事前说明并取得当次授权

> 历史会话记录不延续授权；执行前须说明精确目标、主要副作用、预计时长与清理/恢复方式。

- 变更依赖或 lockfile、下载大文件、引入第三方资产包。
- 启动长驻服务、桌面/交互进程或高耗资源任务（Agent 自建进程须在任务结束前关闭）。
- 修改系统或全局配置、跨仓写入、处理真实个人数据或执行破坏性操作。
- 任何远端写入：`push`、创建/合并 PR、改 Ruleset、打 tag、发 Release 或部署。

### P0 不可逾越红线

- **金额禁浮点**：金额严禁浮点累计；余额为派生结果，转账原子提交。
- **服务端零明文与解密秘密**：服务端绝不接触账务明文或解密秘密，严禁降级为明文同步。
- **私人金融与凭据严禁入仓**：凭据、私钥、恢复秘密、真实账单及私人视觉原图与衍生材料严禁进入仓库、命令参数或输出。
- **破坏共享历史与脏工作区**：严禁未经要求自动 `git commit`、重写共享历史、默认跨仓写入或覆盖/回退用户既有工作区修改。

## 本项目长期边界与领域红线

- **本地优先可用**：记账、查询与统计必须本地可用；网络失败不得影响已提交的本地账务事实。
- **分层职责**：Flutter 负责展示与平台调用，Rust 核心承担账务、存储、加密与同步。
- **账务冲突与防复活**：同步冲突保留候选；删除具防复活语义；不用占位实现、吞错或放宽检查掩盖漂移。
- **域隔离与防迁移越权**：实例/同步域的凭据、密钥、队列、游标与恢复状态严格隔离；更换地址不自动迁移或上传账簿。
- **防降级与兼容自部署**：官方端点失败不静默回退、不改信任模式或禁用兼容自部署。
- **权限与数据保全**：登录权限与解密能力分别处理（撤销会话≠追回已取得密钥或历史）；恢复、升级、迁移与清本机默认保留未同步事实，可能丢数据须明示影响。
- **合成数据与私人视觉白名单**：日志、截图、fixture、诊断与提交只用合成数据，不接触真实账单或生产实例；私人视觉参考仅按明确授权本地观察，仓内只沉淀不含个人信息的抽象布局规范与合成数据。

## Git、验证与高频命令

- **分支与主线**：常态串行直推 `dev`，不自动建临时分支或 worktree；隔离或并行时统一使用 `agent/<topic>`。`master` 仅经 PR 晋级（`merge`/`rebase`，禁 `squash`）并回流 `dev`；细则见[仓库治理](docs/governance/repository-governance.md)。
- **工程基线与提交卫生**：使用当前用户身份与 Conventional Commits；提交卫生与 AI 署名由 `.githooks/commit-msg` 强制拦截，格式、UTF-8/LF 与体量（建议 ≤ 1000 行、原则 ≤ 1500 行）由检查脚本兜底。
- **架构图与日志**：模块归属、上下游、阶段或验收证据变化时同批更新[架构与进度图](docs/architecture/architecture-map.html)，活跃开发周收工按[同步约定](docs/governance/agent-collaboration.md#架构与进度图同步)复核；重要推进按 `Asia/Shanghai` 追加月度 devlog。
- **单文件体量门禁**：单文件源码与文档体量由 `.radish-size/check.sh`（`.radish-size/policy.tsv`）在 Git 钩子与 CI 强制约束（行数、UTF-8 字节数、最长单行与非空行平均字节数四维硬上限；存量超标文件只许缩小或持平，禁止压成长行规避）。

```bash
./scripts/check-repo.sh      # 完整仓库治理检查与检查器负向回归
./scripts/check-docs.sh      # 文档、本地链接/锚点、根入口与架构图检查
./scripts/check-core.sh      # Rust 核心 fmt / test / clippy / C header 检查
./scripts/check-mobile.sh    # Flutter format / analyze / test 与宿主桥接检查
```

## 入口文件维护

- 仅承载跨任务、跨阶段且启动即生效的长期约束；阶段状态与批次细节归入 `docs/status/current.md` 或专题。
- `CLAUDE.md` 保持指向本文件的精确 3 行指针（`# Claude Code Entry` / 空行 / `See @AGENTS.md`）。
- 根入口硬上限为 `300 行 / 20 KB`；修改后须运行 `./scripts/check-repo.sh` 验证通过。
