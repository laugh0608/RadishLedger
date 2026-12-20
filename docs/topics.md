# 能力专题与实施验收地图

整体范围与 R01–R12 定义以[产品规划](product-scope.md#4-第一版公开-mvp)为准；M0–M3 顺序、出口及 T01–T23 发布验收以[MVP 路线图](mvp-roadmap.md)为准。本页仅登记能力归属和阅读链，不重定义需求、复制共同案例或建立第二份任务状态表。

## 层级与进度来源

- 整体规划描述用户目标、范围、阶段依赖与出口。
- 大专题是跨阶段能力；下表为每个 R 编号指定一个主要归属，其余关系通过协同表达。
- 子专题复用现有正式文档或稳定章节。M0-A–M0-E 是风险验证工作包，D-* / E-* 是实施任务，A / B / C / S / E / T 编号继续表示各自案例或验收，不重新编号为另一套专题。
- current 维护阶段判断、跨专题接续顺位与阻塞；任务的详细范围、局部实施结果与案例分别留在原矩阵 / 案例章节，历史运行证据留在 devlog。地图只链接来源，不同步数值或逐项执行状态。

任务可分期交付，但“规格可评审”“宿主实验通过”“设备验收完成”和“生产交付”不能互相替代。按[ADR 0004](adr/0004-internal-development-and-platform-exits.md)，允许 M0 未全部退出时经准入核对进入受限内部开发；Android 真机风险在 M1 正式退出前关闭，iOS 在 M2 双端准入前关闭。M0 局部证据与内部流程均不等于整体 M0 或正式 M1 通过。当前阅读从 [current](status/current.md#接下来的事项)进入子专题，了解全局则从产品范围、路线图进入本页。

## 大专题与需求归属

| 大专题 | 主要需求 | 能力边界与权威设计 | 阶段 / 协同 | 目标范围完成条件 |
| --- | --- | --- | --- | --- |
| 账务核心与本地可靠性 | R03、R04、R05、R06 | [领域模型](domain-model.md)、[本地事务](architecture.md#3-本地事务与生命周期)：金额、日期、有效修订、账户分类、统计与本地事实保全 | M0-A / M1，后续同步与迁移复用同一账务语义 | 原数值案例、原子性与重启恢复成立；余额派生，不能靠同步成功代替本地提交 |
| 移动端体验与核心接入 | R01 | [移动体验](design/mobile-experience.md)、[分层架构](architecture.md#1-分层与数据路径)：双端主流程、桥接与生命周期 | M0-A 的 UX、M0-B、M1 Android / M2 iOS；协同所有业务主线 | 两端真实发行构建和主路径各有证据；模拟器、宿主与真机分列 |
| 隐私、密钥与恢复保护 | R08 | [威胁模型](privacy-threat-model.md)：本地加密、E2EE、解锁、系统保护、独立恢复材料与安全重建 | M0-C 至 M3；同步与归档共享经评审的身份 / 密钥边界 | 错误、取消、密钥不可取与独立恢复通过，真实硬件 / 生命周期未验不能冻结支持面 |
| 连接与多端同步 | R02、R07 | [同步方案](sync-protocol.md)：连接域、CAS、幂等、冲突、删除与恢复代次 | M0-D / M2 / M3；账务、隐私、可迁移与运维协同 | 客户端、envelope、真实事务与双端闭环分别成立；D-DB 不代替生产同步 |
| 数据交换、归档与迁移 | R09、R10 | [可迁移性](data-portability.md)：CSV、受限撤销、完整快照、认证容器、暂存恢复与空目标迁移 | M0-E / M1 / M3；依赖账务独立预期、隐私与 D 的恢复接口 | 原 E 案例及对应 T 验收覆盖预览、失败、中断与保真；CSV 不能冒充完整归档 |
| 服务交付与运维生命周期 | R11、R12 | [自部署](self-hosting.md)、[离开产品](data-portability.md#7-数据删除与离开产品)：服务授权、兼容、升级、运维恢复与删除控制 | M2 自部署 / M3 官方及公开交付；协同同步、隐私与迁移 | 实际端点、干净安装 / 独立恢复、版本失败与删除重应用分别验收，不预建未授权服务 |

R01–R12 的原定义保持唯一来源；本表是归属映射，不改变 MVP 范围。治理、许可和依赖审查是各主线共同约束，沿用原专题，不新增产品能力。

## 子专题与原验收入口

每个下列子专题入口只有一个主要归属；共同验收材料被不同能力引用时不复制正文或人工预期。

| 主要归属 | 子专题 / 正式范围入口 | 工作包与验收 | 任务状态及证据来源 |
| --- | --- | --- | --- |
| 账务核心与本地可靠性 | [金额、事件与有效版本](domain-model.md) | M0-A；[共同账务案例](validation/accounting-cases.md)；T01、T05–T07 等 | [current 能力表](status/current.md#已完成与证据入口)；具体输入与独立预期只维护在[原 JSON](validation/accounting-cases.json) |
| 移动端体验与核心接入 | [首笔记账与关键状态](design/mobile-experience.md#12-首笔记账与关键状态规格) | M0-A UX；原 12.5 节材料、T23 及真实主流程 | current 的实际能力与原 UI 规格 / devlog，不把设计走查当运行通过 |
| 移动端体验与核心接入 | [M0-B 桥接](development/mobile-core-validation.md#2-m0-b桥接与最小核心接入) | B01–B06；FFI、release、线程 / 所有权与依赖 | [实验入口](development/mobile-core-prototype.md)、[真机操作单](development/mobile-core-validation.md#64-单批操作单与验收停止线)；current 保留 Android 与真机阻塞 |
| 隐私、密钥与恢复保护 | [M0-C 加密与系统密钥](development/mobile-core-validation.md#3-m0-c加密与系统密钥) | 原 C 矩阵；T08–T12、T23 | 原矩阵与实验记录；真实系统认证、文件保护和硬件证据独立，不从桥接通过推导 |
| 连接与多端同步 | [D 实施任务](validation/sync-cases.md#5-后续实施任务与运行条件) | D-DB / D-CLIENT / D-ENVELOPE / D-RECOVERY / D-E2E；S01–S24 | 原第 5.1 节 D-DB 结果及 current；其他任务按原范围和前置推进，发布 T 映射见原第 6 节 |
| 数据交换、归档与迁移 | [E-CSV](data-portability.md#1-通用-csv) | E01–E08 / T16；原输入预览、持久批次、E07 受限撤销 | [宿主案例](validation/portability-cases.md#51-e-csv-输入预览候选)、[Android 只读预览](validation/portability-cases.md#516-android-csv-只读导入预览)、[Android 任务与续跑](validation/portability-cases.md#518-android-普通账簿-csv-持久导入)、[已选库宿主升级](validation/portability-cases.md#520-已选恢复账簿受控升级) |
| 数据交换、归档与迁移 | [一致快照](data-portability.md#31-一致快照与保真清单) | E-SNAPSHOT：E09、E13–E14、E16；关联 T17 | [宿主候选](validation/portability-cases.md#54-e-snapshot-最小一致逻辑快照候选)、原 E 任务表与 current；需独立保全集合与真实一致读取 |
| 数据交换、归档与迁移 | [认证容器](data-portability.md#32-认证容器与资源约束)、[暂存恢复与活动切换](data-portability.md#41-恢复任务与活动切换)、[迁移](data-portability.md#5-服务器迁移) | E-CONTAINER / E-RESTORE / E-MIGRATION，原 E 与 T 对应 | 容器、暂存、条件发布与物化的宿主基线见[共同案例第 5.5–5.10 节](validation/portability-cases.md#55-e-container-评审材料与输入)，恢复段 CSV 的独立密文与候选重开见[第 5.19 节](validation/portability-cases.md#519-恢复账簿-csv-历史的兼容与跨代样例)。跨域恢复与 D-ENVELOPE / D-RECOVERY 协同。 |
| 服务交付与运维生命周期 | [安装、备份与升级](self-hosting.md)、[删除与离开](data-portability.md#7-数据删除与离开产品) | M2 / M3；T13、T19–T22，恢复同时引用 T15 / T18 | 原交付清单与发布验收；远期临近实施再细化，不据文档宣布服务已交付 |

## 近期任务的读取链

接续顺位以 current 为准，以下仅说明归属与关闭依据。

| 接续项 | 牵头 / 协同 | 标准与证据入口 |
| --- | --- | --- |
| 已选账簿 CSV 与跨代归档 | 数据交换、归档与迁移，账务与本地存储协同 | [分段归档契约](data-portability.md#415-已选恢复账簿的-csv-历史归档契约) · [Android 登记与空目标恢复](validation/portability-cases.md#526-android-已选账簿-csv-持久登记与独立恢复) · [Android 首批与回执恢复](validation/portability-cases.md#527-android-已选账簿-csv-首批发布与回执恢复) · [Android 暂停续跑与多批回执](validation/portability-cases.md#528-android-已选账簿-csv-暂停与续跑) |
| E-CSV 受限撤销 E07 | 数据交换、归档与迁移，账务和隐私协同 | [普通账簿接入契约](data-portability.md#14-android-普通账簿-csv-受限撤销接入评审) · [宿主 E07](validation/portability-cases.md#53-e-csv-受限撤销候选) · [Android 升级与撤销预览](validation/portability-cases.md#531-android-普通账簿受控升级与撤销预览) · [Android 撤销批次与独立恢复](validation/portability-cases.md#532-android-普通账簿撤销批次与独立恢复) |
| E-SNAPSHOT 最小一致快照 | 数据交换、归档与迁移；账务 / 同步协同 | [只读候选](validation/portability-cases.md#54-e-snapshot-最小一致逻辑快照候选)、原 E 任务表与 current；保全事实、修订、候选、删除、来源、原意图及导入 / 撤销任务，不把摘要或原 DB 文件当归档 |
| E-CONTAINER 与 E-RESTORE | 数据交换、归档与迁移，隐私与本地可靠性协同 | [容器和保存约束](data-portability.md#32-认证容器与资源约束) · [候选库准备与活动切换](data-portability.md#41-恢复任务与活动切换) · [Android 再次归档及空目标恢复](validation/portability-cases.md#515-android-已选账簿写入与再次归档) |
| Android 整笔转账与独立退款的录入、修订和恢复 | 移动端体验与核心接入，账务核心与本地可靠性协同 | [整笔转账](development/mobile-core-prototype.md#821-普通账簿整笔转账) · [跨月退款](development/mobile-core-prototype.md#822-普通账簿跨月退款) · [验收动作](design/mobile-experience.md#131-普通账簿手动转账与退款) · [A04 与 A02 独立预期](validation/accounting-cases.md#2-案例索引) |
| 普通账簿固定差额对账 | 账务核心与本地可靠性，移动端体验与核心接入协同 | [观察与提交](development/mobile-core-prototype.md#824-普通账簿固定差额对账) · [A05 验收](design/mobile-experience.md#132-固定差额对账) · [领域模型](domain-model.md#5-账户分类与对账) |
| 普通账簿期初余额修改 | 账务核心与本地可靠性，移动端体验与核心接入协同 | [原事件修订与重放](development/mobile-core-prototype.md#825-普通账簿期初余额修改) · [A10 验收](design/mobile-experience.md#133-修改期初余额) · [领域模型](domain-model.md#5-账户分类与对账) |
| 普通账簿账户和分类管理 | 账务核心与本地可靠性，移动端体验与核心接入协同 | [改名、归档、重新启用及回执](development/mobile-core-prototype.md#826-普通账簿账户和分类管理) · [A06 验收](design/mobile-experience.md#134-账户和分类管理) · [领域模型](domain-model.md#5-账户分类与对账) |
| R04 两级分类 Rust schema 与关系校验 | 账务核心与本地可靠性，数据交换与归档协同，移动端体验配合 | [前置评审与实现边界](design/category-hierarchy-review.md) · [schema 设计与实现状态](design/category-hierarchy-schema.md) · [H01-H09 合成案例](validation/category-hierarchy-cases.md) · [R04 范围](product-scope.md#4-第一版公开-mvp) |
| R05 普通账簿月报支出分类明细 | 移动端体验与核心接入，账务核心与本地可靠性协同 | [既有月汇总](development/mobile-core-prototype.md#85-业务月份的收支汇总与分类小计) · [分类口径](domain-model.md#3-事件与报表) · [明细验收设计](design/mobile-experience.md#135-普通账簿月报支出分类明细) · [A02、A06、A08](validation/accounting-cases.md#2-案例索引) |
| Android 内部账簿与普通收支 | 移动端体验与核心接入，账务与隐私主线协同 | [创建与重开](development/mobile-core-prototype.md#8-android-内部账簿的创建与重开) · [首笔收支、编辑与删除](development/mobile-core-prototype.md#81-内部账簿首笔收支) · [恢复手动删除的收支](development/mobile-core-prototype.md#823-普通账簿已删除收支的显式恢复) · [流水分页](development/mobile-core-prototype.md#84-普通收支的完整流水) · [业务月份汇总](development/mobile-core-prototype.md#85-业务月份的收支汇总与分类小计) |
| 分期真机 release | 隐私、密钥与恢复保护牵头；移动主线协同 | current 条件线、B/C 矩阵与设备操作单；Android M1 / iOS M2 前分别关闭真实认证、保护、重启和资源缺口 |
| 内部准入与逐平台出口 | 移动端体验与核心接入牵头整合，六条主线协同 | [路线图](mvp-roadmap.md#内部开发准入与正式出口)及 current：先核对内部准入与单一桥接，再交付本地流程；正式冻结按对应平台证据，不从规划调整宣布退出 |

任务执行结果仍写回对应原任务 / 案例与 devlog，由 current 引用。金额 JSON、S / E 案例与冻结边界仍由原来源维护；本页只维护读取关系。
