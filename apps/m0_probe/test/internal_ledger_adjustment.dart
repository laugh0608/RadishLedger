part of 'internal_ledger_test.dart';

void _adjustmentTests() {
  late WidgetTester tester;
  late InternalLedger ledger;
  late LedgerIdentity identity;
  late Directory root;
  String id(int n) => n.toRadixString(16).padLeft(32, '0');
  Map<String, String> ids(int n) => {
    'operationId': id(n),
    'eventId': id(n + 1),
    'revisionId': id(n + 2),
  };
  Future<Map<String, dynamic>> save(Map<String, Object?> command) => _report(
    ledger.save(identity, LedgerUnlock.password, _bytes(_password), command),
  );
  Future<void> tap(String label, {bool first = false}) async {
    final target = first ? find.text(label).first : find.text(label).last;
    await tester.ensureVisible(target);
    await tester.tap(target);
    await tester.pump();
  }

  Future<void> fill(String label, String value) async {
    final field = find.widgetWithText(TextField, label);
    await tester.ensureVisible(field);
    await tester.enterText(field, value);
    await tester.pump();
  }

  Future<void> submit(
    String label,
    String action,
    String result, {
    String password = _password,
  }) async {
    await fill(label, password);
    await tap(action);
    await _until(
      tester,
      () =>
          find.text(result).evaluate().isNotEmpty &&
          find.byType(LinearProgressIndicator).evaluate().isEmpty,
    );
  }

  Future<void> open() async {
    await _until(tester, () => find.text('解锁本地账簿').evaluate().isNotEmpty);
    await submit('本地口令', '打开账簿', '账簿已打开');
  }

  Future<void> setup(WidgetTester current) async {
    tester = current;
    root = Directory.systemTemp.createTempSync('radish_balance_');
    addTearDown(() => root.deleteSync(recursive: true));
    final platform = UnavailableSystem(root);
    ledger = await InternalLedger.open(platform);
    await tester.runAsync(() async {
      final created = await ledger.create(_bytes(_password));
      identity = InternalLedger.identity(created.report);
      await _report(ledger.confirm(identity, created.secret));
      created.clear();
      await save({
        'kind': 'account',
        'id': id(1),
        'name': '现金',
        'accountKind': 'cash',
        'amountYuan': '100',
        'businessDate': '2026-01-01',
        'identity': ids(10),
      });
      await save({
        'kind': 'category',
        'id': id(2),
        'name': '餐饮',
        'categoryKind': 'expense',
      });
    });

    await tester.pumpWidget(InternalLedgerApp(platform: platform));
    await open();
  }

  testWidgets('A06 账户和分类归档、改名与重新启用保留历史，拒绝过期确认', (current) async {
    await setup(current);
    await tap('管理账户和分类');
    await tap('归档', first: true);
    await tester.runAsync(
      () => save({
        'kind': 'entry',
        'direction': 'expense',
        'accountId': id(1),
        'categoryId': id(2),
        'amountYuan': '10',
        'businessDate': '2026-01-05',
        'identity': ids(20),
      }),
    );
    await submit('确认用本地口令', '确认归档', '账户或分类已变化。请重新解锁并核对名称和归档状态。');
    await open();
    expect(find.text('现金 · 现金 · ¥90.00'), findsOneWidget);
    Future<void> report(String name) async {
      await tap('查看月汇总');
      await submit('查询用本地口令', '读取月汇总', '2026-01 月汇总');
      expect(find.text('收入 ¥0.00'), findsOneWidget);
      expect(find.text('净支出 ¥10.00'), findsOneWidget);
      expect(find.text('$name · ¥10.00'), findsOneWidget);
      await tap('返回账簿');
    }

    await report('餐饮');
    await tap('管理账户和分类');
    await tap('归档', first: true);
    await fill('确认用本地口令', _password);
    await tap('取消归档');
    expect(find.text('现金 · 现金 · ¥90.00 · 使用中'), findsOneWidget);
    await tap('归档', first: true);
    expect(
      tester
          .widget<TextField>(find.widgetWithText(TextField, '确认用本地口令'))
          .controller!
          .text,
      isEmpty,
    );
    await submit(
      '确认用本地口令',
      '确认归档',
      '口令或恢复材料不正确，也可能是封装损坏。原账簿已保留。',
      password: 'incorrect',
    );
    await submit('确认用本地口令', '确认归档', '现金 · 现金 · ¥90.00 · 已归档');
    await tap('归档');
    await submit('确认用本地口令', '确认归档', '餐饮 · 支出 · 已归档');
    await tap('改名', first: true);
    expect(
      tester
          .widget<FilledButton>(find.widgetWithText(FilledButton, '核对改名'))
          .onPressed,
      isNull,
    );
    await fill('新账户名称', '临时名称');
    await tap('取消改名');
    await tap('继续编辑');
    expect(find.text('临时名称'), findsOneWidget);
    await tap('取消改名');
    await tap('丢弃输入');
    await tap('改名', first: true);
    await fill('新账户名称', '临时名称');
    await tap('核对改名');
    await tap('返回修改');
    await fill('新账户名称', ' 合成现金账户 ');
    await tap('核对改名');
    expect(find.text('新名称 · 合成现金账户'), findsOneWidget);
    await submit('确认用本地口令', '确认改名', '合成现金账户 · 现金 · ¥90.00 · 已归档');
    await tap('改名');
    await fill('新分类名称', '合成餐饮分类');
    await tap('核对改名');
    await submit('确认用本地口令', '确认改名', '合成餐饮分类 · 支出 · 已归档');
    await tap('返回账簿');
    expect(find.textContaining('合成现金账户 · 合成餐饮分类'), findsOneWidget);
    expect(find.text('修改合成现金账户期初'), findsNothing);
    expect(
      tester
          .widget<FilledButton>(find.widgetWithText(FilledButton, '记一笔'))
          .onPressed,
      isNull,
    );
    await report('合成餐饮分类');
    await tap('关闭账簿');
    await open();
    expect(find.text('最近核对的保存已提交。'), findsOneWidget);
    expect(find.text('合成现金账户 · 现金 · ¥90.00 · 已归档'), findsOneWidget);
    await tap('管理账户和分类');
    await tap('重新启用', first: true);
    await submit('确认用本地口令', '确认重新启用', '合成现金账户 · 现金 · ¥90.00 · 使用中');
    await tap('返回账簿');
    await tap('记一笔');
    expect(find.textContaining('支出分类已全部归档。可返回「管理账户和分类」重新启用'), findsOneWidget);
    await tap('取消录入');
    await tap('丢弃输入');
    await tap('管理账户和分类');
    await tap('重新启用');
    await submit('确认用本地口令', '确认重新启用', '合成餐饮分类 · 支出 · 使用中');
    await tap('返回账簿');
    expect(find.text('修改合成现金账户期初'), findsOneWidget);
    await tap('记一笔');
    expect(find.textContaining('支出分类已全部归档。可返回「管理账户和分类」重新启用'), findsNothing);
    final dropdown = find.ancestor(
      of: find.text('分类'),
      matching: find.byType(DropdownButtonFormField<String>),
    );
    await tester.ensureVisible(dropdown);
    await tester.tap(dropdown);
    await tester.pumpAndSettle();
    await tap('合成餐饮分类');
    await tester.pumpAndSettle();
    await fill('金额（CNY）', '5');
    await tester.runAsync(
      () => save({
        'kind': 'changeReference',
        'target': 'category',
        'sequence': 8,
        'original': {
          'id': id(2),
          'kind': 'expense',
          'name': '合成餐饮分类',
          'archived': false,
        },
        'change': {'action': 'archive'},
      }),
    );
    await submit('保存用本地口令', '保存到本机', '账户或分类已变化。请重新解锁并核对名称和归档状态。');
    await open();
    expect(find.text('合成现金账户 · 现金 · ¥90.00'), findsOneWidget);
    expect(find.text('合成餐饮分类 · 支出 · 已归档'), findsOneWidget);
  });

  testWidgets('A10 期初修改须单独确认，取消和过期提交不写账', (current) async {
    await setup(current);
    await tap('修改现金期初');
    expect(find.text('原期初 ¥100.00 · 生效日期 2026-01-01'), findsOneWidget);
    await submit('预览用本地口令', '预览期初修改', '期初金额未变化，无需保存。');
    expect(find.text('确认修改期初'), findsNothing);
    await tap('返回修改');
    await fill('新期初金额（CNY）', '120');
    await submit('预览用本地口令', '预览期初修改', '当前余额 ¥100.00 → ¥120.00');
    expect(find.text('新期初金额（CNY）'), findsNothing);
    await tester.runAsync(
      () => save({
        'kind': 'entry',
        'direction': 'expense',
        'accountId': id(1),
        'categoryId': id(2),
        'amountYuan': '10',
        'businessDate': '2026-01-05',
        'identity': ids(20),
      }),
    );
    await submit('修改期初用本地口令', '确认修改期初', '账户余额可能已变化。请重新解锁并核对流水。');
    await open();
    expect(find.text('现金 · 现金 · ¥90.00'), findsOneWidget);
    Future<void> preview() async {
      await tap('修改现金期初');
      expect(
        tester
            .widget<TextField>(find.widgetWithText(TextField, '预览用本地口令'))
            .controller!
            .text,
        isEmpty,
      );
      await fill('新期初金额（CNY）', '120');
      await submit('预览用本地口令', '预览期初修改', '当前余额 ¥90.00 → ¥110.00');
    }

    await preview();
    await fill('修改期初用本地口令', _password);
    await tap('取消修改');
    expect(find.text('现金 · 现金 · ¥90.00'), findsOneWidget);
    await preview();
    await submit(
      '修改期初用本地口令',
      '确认修改期初',
      '口令或恢复材料不正确，也可能是封装损坏。原账簿已保留。',
      password: 'incorrect',
    );
    await submit('修改期初用本地口令', '确认修改期初', '已修改期初并重算余额，日常收支不变。');
    await tap('关闭账簿');
    await open();
    expect(find.text('现金 · 现金 · ¥110.00'), findsOneWidget);
    await tap('查看月汇总');
    await submit('查询用本地口令', '读取月汇总', '2026-01 月汇总');
    expect(find.text('净支出 ¥10.00'), findsOneWidget);
    expect(find.text('收入 ¥0.00'), findsOneWidget);
    expect(find.text('餐饮 · ¥10.00'), findsOneWidget);
  });

  testWidgets('固定差额对账保留观察版本，补录与期初修改不自动追平', (current) async {
    await setup(current);
    expect(find.text('核对现金余额'), findsNothing);
    expect(find.textContaining('对账需要保存原因'), findsOneWidget);
    await tap('关闭账簿');
    await tester.runAsync(() async {
      const stage = 'archive-adjustment';
      const password = 'synthetic adjustment archive';
      final stageDir = await Directory('${root.path}/$stage').create();
      await _report(
        callBootstrap(
          ledger.service.bridge,
          root.path,
          InternalLedger.run,
          {
            'kind': 'prepareArchive',
            'unlock': 'password',
            'stage': stage,
            'archive_bytes': password.length,
          },
          _bytes(_password + password),
          expectedIdentity: identity,
        ),
      );
      await File('${stageDir.path}/sealed').copy('${stageDir.path}/source.rla');
      await _report(
        ledger.upgradeCsv(
          identity,
          LedgerUnlock.password,
          root.path,
          stage,
          password.length,
          _bytes(_password + password),
          installUndo: false,
        ),
      );
    });
    await open();
    Future<void> draft(String target) async {
      await tap('核对现金余额');
      await fill('目标余额（CNY）', target);
      await fill('对账日期（YYYY-MM-DD）', '2026-01-12');
      await fill('对账原因', '合成对账差额');
    }

    await draft('100');
    await submit('预览用本地口令', '预览差额', '余额一致，无需调整。');
    expect(find.text('确认调整'), findsNothing);
    await tap('返回修改');
    await fill('目标余额（CNY）', '130');
    await submit('预览用本地口令', '预览差额', '固定差额 +¥30.00');
    await fill('对账用本地口令', _password);
    await tap('取消对账');
    expect(find.text('现金 · 现金 · ¥100.00'), findsOneWidget);
    await draft('130');
    expect(
      tester
          .widget<TextField>(find.widgetWithText(TextField, '预览用本地口令'))
          .controller!
          .text,
      isEmpty,
    );
    await submit('预览用本地口令', '预览差额', '固定差额 +¥30.00');
    await submit(
      '对账用本地口令',
      '确认调整',
      '口令或恢复材料不正确，也可能是封装损坏。原账簿已保留。',
      password: 'incorrect',
    );
    await submit('对账用本地口令', '确认调整', '已保存固定差额，日常收支不变。');
    expect(find.text('现金 · 现金 · ¥130.00'), findsOneWidget);
    expect(find.text('还没有流水。'), findsOneWidget);
    await draft('110');
    await submit('预览用本地口令', '预览差额', '固定差额 -¥20.00');
    await tester.runAsync(
      () => save({
        'kind': 'entry',
        'direction': 'expense',
        'accountId': id(1),
        'categoryId': id(2),
        'amountYuan': '10',
        'businessDate': '2026-01-11',
        'identity': ids(20),
      }),
    );
    await submit('对账用本地口令', '确认调整', '账户余额可能已变化。请重新解锁并核对流水。');
    await open();
    expect(find.text('现金 · 现金 · ¥120.00'), findsOneWidget);
    expect(find.textContaining('余额与上次目标不同'), findsOneWidget);
    expect(find.text('原因 · 合成对账差额'), findsOneWidget);
    await draft('110');
    await submit('预览用本地口令', '预览差额', '固定差额 -¥10.00');
    await tap('取消对账');
    await tap('修改现金期初');
    expect(find.textContaining('上次对账的固定差额 +¥30.00 会保留'), findsOneWidget);
    await fill('新期初金额（CNY）', '120');
    await submit('预览用本地口令', '预览期初修改', '当前余额 ¥120.00 → ¥140.00');
    await submit('修改期初用本地口令', '确认修改期初', '已修改期初并重算余额，日常收支不变。');
    expect(find.text('现金 · 现金 · ¥140.00'), findsOneWidget);
    expect(find.textContaining('余额与上次目标不同'), findsOneWidget);
    expect(find.textContaining('目标 ¥130.00 · 差额 +¥30.00'), findsOneWidget);
    await tap('查看月汇总');
    await submit('查询用本地口令', '读取月汇总', '2026-01 月汇总');
    expect(find.text('净支出 ¥10.00'), findsOneWidget);
    expect(find.text('收入 ¥0.00'), findsOneWidget);
  });
}
