# RadishLedger 移动核心实验

使用合成共同材料，通过薄 C ABI 与 flutter_rust_bridge 调用同一 Rust / SQLCipher 核心。不能接收真实账单，不能作为用户账簿。

Android 内部账簿通过 `--dart-define=RADISH_INTERNAL_LEDGER=true` 进入，使用薄 C ABI / Dart FFI。创建账簿并确认恢复材料后，可以建立账户与分类，录入、编辑和删除普通收支，在完整流水和月汇总核对结果。账簿概览可将独立加密归档保存到下载目录。创建页或解锁页可选择归档，在独立空暂存核对账务，当前活动账簿保持原状。[内部账簿说明](../../docs/development/mobile-core-prototype.md#8-android-内部账簿的创建与重开) · [宿主与设备复现](../../scripts/README.md#m0-android-内部账簿创建与重开)

有设备认证时，可在暂存核对后准备受保护的候选账簿，从恢复入口重新解锁。用户明确确认后才切换活动账簿。已选账簿经系统认证后可继续记账、查询，并在下载目录新建 `0.2` 归档。[候选重开](../../docs/development/mobile-core-prototype.md#88-准备并重新解锁候选账簿) · [条件切换](../../docs/development/mobile-core-prototype.md#89-核对并确认切换活动账簿) · [已选账簿与再次归档](../../docs/development/mobile-core-prototype.md#810-已选账簿的日常使用与再次归档)

普通账簿及已选恢复账簿提供「预览 CSV 导入」。通过系统文件选择器读取合成 CSV，显式映射列和已有引用，查看逐行结果、错误及文件内的来源提示。预览只读，退到后台清除预览内容。[CSV 预览操作与范围](../../docs/development/mobile-core-prototype.md#811-android-csv-只读导入预览)

契约、锁定工具链、构建 / 运行入口、许可与清理见[正式实验说明](../../docs/development/mobile-core-prototype.md)。实际结果与阶段门槛见[当前状态](../../docs/status/current.md)，native 许可通过 pubspec asset 随包保留。
