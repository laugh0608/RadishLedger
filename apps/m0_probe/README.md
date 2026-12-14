# RadishLedger 移动核心实验

使用合成共同材料，通过薄 C ABI 与 flutter_rust_bridge 调用同一 Rust / SQLCipher 核心。不能接收真实账单，不能作为用户账簿。

Android 内部账簿通过 `--dart-define=RADISH_INTERNAL_LEDGER=true` 进入，使用薄 C ABI / Dart FFI。创建普通账簿并确认恢复材料后，可建立账户与分类，录入、编辑、删除和显式恢复收入、支出、独立退款及整笔转账。通过完整流水、余额和月汇总核对结果。已删除的转账单独列出，手动删除的收支与退款共用列表。[交易与恢复](../../docs/development/mobile-core-prototype.md#821-普通账簿整笔转账)

普通布局 1–3 支持修改期初、改名、归档和重新启用账户或分类。布局 2、3 还支持记录固定差额的对账。最近一次保存登记为账户或分类管理时，旧内部包无法识别新回执，请保留原文件并用新版重开。[期初](../../docs/development/mobile-core-prototype.md#825-普通账簿期初余额修改) · [管理与回执](../../docs/development/mobile-core-prototype.md#826-普通账簿账户和分类管理) · [对账](../../docs/development/mobile-core-prototype.md#824-普通账簿固定差额对账)

账簿概览可将独立加密归档保存到下载目录。创建页或解锁页可选择归档，在独立空暂存核对账务，当前活动账簿保持原状。[内部账簿说明](../../docs/development/mobile-core-prototype.md#8-android-内部账簿的创建与重开) · [宿主与设备复现](../../scripts/README.md#m0-android-内部账簿创建与重开)

有设备认证时，可在暂存核对后准备受保护的候选账簿，从恢复入口重新解锁。可切换的候选须由用户确认后才进入活动槽。`0.3` 恢复出的候选只供核对账务和 CSV 历史。已选账簿经系统认证后可登记账户与分类、录入和修订普通收支、查看收支流水和月报，并按本段任务状态保存 `0.2` 或 `0.3` 归档。[条件切换](../../docs/development/mobile-core-prototype.md#89-核对并确认切换活动账簿) · [分段归档恢复](../../docs/development/mobile-core-prototype.md#814-android-csv-分段归档恢复核对)

普通账簿及已选恢复账簿提供「预览 CSV 导入」。通过系统文件选择器读取合成 CSV，显式映射列和已有引用，查看逐行结果、错误及文件内的来源提示。凭独立备份升至 1008 的已选活动账簿还可进入「CSV 导入任务」，经系统认证核对继承历史、登记任务、分批发布、暂停续跑及核对各批原回执。[CSV 预览](../../docs/development/mobile-core-prototype.md#811-android-csv-只读导入预览) · [已选账簿暂停续跑](../../docs/development/mobile-core-prototype.md#817-android-已选账簿的-csv-暂停与续跑)

普通账簿在「CSV 导入任务」中凭独立备份显式升级。`2` 版支持分批导入，`3` 版增加「受限撤销」。从原导入任务核对资格并逐行确认，登记后单独确认每批。暂停或重开后，先核对原撤销任务和已提交回执。使用本地口令或恢复材料认证这些操作。[普通账簿升级与预览](../../docs/development/mobile-core-prototype.md#819-android-普通账簿受控升级与撤销预览) · [撤销批次](../../docs/development/mobile-core-prototype.md#820-android-普通账簿撤销批次)

契约、锁定工具链、构建 / 运行入口、许可与清理见[正式实验说明](../../docs/development/mobile-core-prototype.md)。实际结果与阶段门槛见[当前状态](../../docs/status/current.md)，native 许可通过 pubspec asset 随包保留。
