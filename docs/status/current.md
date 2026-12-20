# 当前状态

更新于 2026-12-20。项目处于 M0 风险验证，按 [ADR 0004](../adr/0004-internal-development-and-platform-exits.md) 接续受限的 Android 本地记账开发。本轮已完成 R05 月报支出分类明细的 Rust 查询、薄桥接与 Flutter 只读流程，宿主（Rust 167 通过 / 7 既有忽略，Flutter 59 通过）、profile 案例入口（A02/A06/A08 与分页，6 张合成截图）及 release APK 脚本化核对（直接安装 + ADB/UIAutomator，3 张合成截图；`flutter drive` 不支持 release）均通过。从[能力专题地图](../topics.md#近期任务的读取链)定位接续工作、原案例与验收来源。

## 下一顺位与待冻结

### 接下来的事项

1. **补齐 R05 与案例真机边界**：继续核对 [A02、A06、A08](../validation/accounting-cases.md#2-案例索引) 的 Android internal release 边界，待真机条件具备后补齐真实人工键盘、真机 release、系统认证与文件保护证据。本轮不扩展到组合筛选、明细编辑或已选恢复账簿。
2. **两级分类 schema 与案例设计（R04）**：已建立[前置评审清单](../design/category-hierarchy-review.md)、[schema 草案](../design/category-hierarchy-schema.md)和[H01–H09 合成案例](../validation/category-hierarchy-cases.md)。下一步先对草案执行 Rust 领域 / 存储定向实现，保留旧 schema `1`、`2`、`3` 的父引用为空，并在 H07–H09 通过前不扩展 Flutter 或 CSV 新字段。
3. **转账删除来源对照已收口**：普通版本 3 的 CSV-A 第 5 条还款在批次撤销后不进入 `deletedTransfers`（返回 `stale_revision`），手动删除的 CSV 转账仍可恢复；隔离 Android internal release 已验证，仍不等同真人键盘、真机或系统文件保护验收。
4. **分期真机与阶段出口**：当前仅有模拟器，API 24 与 iOS 15 仍为编译候选。M1 正式退出须完整本地功能、CSV/独立归档及 Android 真机 release、认证/密钥恢复、文件保护、生命周期、KDF/资源与持久化；iOS 真机风险在 M2 双端准入前关闭。E15 细节及分层出口见[可迁移性](../data-portability.md#9-冻结条件与实现顺序)。
5. **后置与停止扩张**：完整 D-CLIENT/ENVELOPE/RECOVERY、Go 服务、官方/自部署端点、跨服务迁移/删除控制/运维恢复、CSV 新建引用/复杂关联/扩展格式、iOS 完整页面与无设备窗口的新测试控制器均后置。每轮完成单个本地用户动作及其失败/恢复后收口，不用更多宿主实验替代设备证据。

### 待冻结项

| 待冻结项 | 所需证据 |
| --- | --- |
| bridge / 生产 ABI / 具体依赖 | Android 内部已选薄 C ABI / Dart FFI；正式冻结仍需适用平台真机 release、编码/所有权/压力/并发/取消、维护取舍及依赖审查（Android M1、iOS M2 分期闭合） |
| 最低系统 / ABI / 机型 | 候选最低系统实际运行；API 24 / iOS 15 当前仅为编译候选 |
| SQLCipher 与密钥保护配置 | 已有宿主旧库兼容之外的设备升级、真机文件保护及系统密钥失效后的独立恢复 |
| KDF profile | 已有算法向量 / 超限拒绝之外的真机耗时、峰值内存和取消行为 |
| HTTP / envelope / 业务 schema / 归档 | M0-D / E 的条件提交、删除、迁移冻结、认证 / 保真与恢复验证 |

## 当前结论

项目处于 M0 移动核心与加密恢复验证，尚未满足 M0-B / M0-C 正式退出条件。已有 Flutter 合成验证 App、同一 Rust 领域 / SQLCipher 核心，以及薄 C ABI / Dart FFI 与 flutter_rust_bridge 两种候选；尚无正式用户账簿、同步服务、可交付备份 / 迁移流程或公开发行，实验 schema、ABI、依赖与工具链候选均未冻结为生产契约。

SQLCipher 链与原生依赖修补已收口：当前使用 rusqlite 0.41.0 / libsqlite3-sys 0.39.1 / sqlcipher-src 419.0.6（SQLCipher 4.19.0 / SQLite 3.53.4）；非 Apple 目标正式采用 OpenSSL 4.0.3、openssl-sys 最小版本约束补丁及完整 openssl-src 源包一处 SVE 前置修复，Apple 保持 CommonCrypto。133 项 Cargo 锁定依赖 OSV 查询无命中。两端真机 release、系统认证、硬件保护、生命周期、iOS 实际文件保护、真实 IO 故障与掉电仍有缺口；按 ADR 0004 不再整体阻塞合成数据下的内部开发准入，无真机时最多完成内部交付。

## 已完成与证据入口

产品、领域、隐私、自部署、可迁移性、UI 规格、M0-A 共同材料与仓库治理入口已建立。62 项逐能力证据与“尚不能据此证明”边界已迁出至[验证证据明细表](../validation/evidence-index.md)；逐批测试计数、产物版本与过程问题保留在[10 月记录](../devlogs/2026-10.md)、[11 月记录](../devlogs/2026-11.md)和[12 月记录](../devlogs/2026-12.md)。

| 工作包 / 主线 | 当前可用证据摘要 | 详细证据与契约入口 |
| --- | --- | --- |
| M0-B / M0-C 移动核心与加密 | 双桥接、SQLCipher 4.19.0 升级、OpenSSL 4.0.3 正式接入、81 组 pager、有界临时文件、正常 App 安全域、人工实验管理与 iOS Simulator 复验通过 | [证据明细表](../validation/evidence-index.md)、[移动核心实验](../development/mobile-core-prototype.md)、[两端矩阵](../development/mobile-core-validation.md) |
| M0-D 同步事务 | S01–S24 独立预期；PostgreSQL 17.10 / arm64 39 场景通过（锁等待、CAS、强杀恢复、分页、冻结竞争），缺客户端与公开 envelope | [同步事务案例](../validation/sync-cases.md#51-d-db-独立-postgresql-实验)、[证据明细表](../validation/evidence-index.md) |
| M0-E 数据可迁移 | CSV 预览/持久导入/受限撤销、普通账簿 `1→2→3` 与已选账簿 `1003/1005→1008` 升级、逻辑快照、认证容器 `0.1/0.2/0.3`、暂存恢复与活动切换在宿主及 Android 模拟器通过 | [可迁移共同案例](../validation/portability-cases.md)、[证据明细表](../validation/evidence-index.md) |
| Android 内部本地记账 | 创建重开、首笔收支、编辑、删除与显式恢复、分页流水、整笔转账、跨月退款、固定差额对账、期初修改、账户分类管理、月汇总与 R05 支出分类明细均取得宿主及模拟器证据 | [移动核心实验第 8 节](../development/mobile-core-prototype.md#8-android-内部账簿的创建与重开)、[证据明细表](../validation/evidence-index.md) |

## 工作区与外部状态

日常开发仍使用 `dev`，分支、PR 与远程规则见[仓库治理](../governance/repository-governance.md)。2026-10-29 历史状态见[整理前快照](planning-before-alignment-2026-11-01.md#工作区与外部状态)。[PR #4](https://github.com/laugh0608/RadishLedger/pull/4)（`64d81d7`）与 [PR #5](https://github.com/laugh0608/RadishLedger/pull/5)（`c9221e7`）均已合入 `master` 并快进回流 `dev`。后续本地推进记录见[12 月 9 日](../devlogs/2026-12.md#2026-12-09-收工复核)、[12 月 10 日](../devlogs/2026-12.md#2026-12-10-收工复核)和[12 月 14 日收工复核](../devlogs/2026-12.md#2026-12-14-收工复核)；本轮 R05 代码与测试改动尚未推送。

## 当前停止线

- 只使用固定合成材料和本次隔离目录，不导入真实账单、私人 UI 参考或生产秘密；保留无关工作区改动和其他任务资源。
- 系统项仅限明确授权批次的随机 Android alias / iOS service 引用；不操作宿主用户密钥链、正式签名 / 生产密钥，不改变共享模拟器锁屏。
- 不将随机内存 key 的合成实验当作生产解锁 / 恢复方案，不公开分发实验签名包，不降低系统保护制造通过。
- 按 ADR 0004 仅开发受限本地流程，不铺大量生产页面、Go 服务、同步端点或可部署模板；真机风险与正式冻结不跳过。
- 不推送本日工程或扩大远端授权，不改写共享历史或写入兄弟项目；除已批准的 sys 约束和 SVE 前置条件补丁外，额外 OpenSSL 修补/版本/系统环境调整须另定范围，不安排后台自动继续。
