import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:radishledger_probe/internal_ledger_app.dart';
import 'package:radishledger_probe/src/bootstrap.dart';
import 'package:radishledger_probe/src/internal_ledger.dart';
import 'package:radishledger_probe/src/restore_archive.dart';
import 'package:radishledger_probe/src/restore_candidate.dart';
import 'package:radishledger_probe/src/restore_page.dart';

({List<int> cipher, String password}) _fixture({bool restoredCsv = false}) {
  final name = restoredCsv
      ? 'archive-restored-csv-review-vector.json'
      : 'archive-container-review-inputs.json';
  final vector = jsonDecode(
    File('../../docs/validation/$name').readAsStringSync(),
  );
  final hex =
      (restoredCsv ? vector['output'] : vector['cryptoExpected'])['archiveHex']
          as String;
  return (
    cipher: [
      for (int i = 0; i < hex.length; i += 2)
        int.parse(hex.substring(i, i + 2), radix: 16),
    ],
    password: restoredCsv
        ? jsonDecode(
                File(
                  '../../docs/validation/archive-restored-csv-review-input.json',
                ).readAsStringSync(),
              )['baseInput']['passwordUtf8']
              as String
        : vector['baseInput']['passwordUtf8'] as String,
  );
}

Future<void> _tap(WidgetTester tester, String label) async {
  final element = find.text(label);
  await tester.ensureVisible(element);
  await tester.tap(element);
  await tester.pump();
}

Future<void> _until(WidgetTester tester, bool Function() done) async {
  for (var count = 0; count < 400; count++) {
    await tester.pump(const Duration(milliseconds: 20));
    if (done()) return;
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 20)),
    );
  }
  final labels = tester
      .widgetList<Text>(find.byType(Text))
      .map((text) => text.data)
      .whereType<String>()
      .join(' | ');
  fail('恢复预期状态未出现。页面文字 $labels');
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  testWidgets('三段 CSV 归档核对历史，清理暂存后仍可重开只读候选', (tester) async {
    tester.view.physicalSize = const Size(1000, 1200);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    final root = Directory.systemTemp.createTempSync('rl_restore_csv_');
    addTearDown(() => root.deleteSync(recursive: true));
    final ledger = InternalLedger(root.path, const SystemProtection());
    final (:cipher, :password) = _fixture(restoredCsv: true);
    final stage = 'archive-${'3' * 32}';
    final input = Directory('${root.path}/$stage');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    Uint8List? key;
    messenger.setMockMethodCallHandler(archivePicker, (_) async => true);
    messenger.setMockMethodCallHandler(archiveInput, (_) async {
      input.createSync();
      File('${input.path}/source.rla').writeAsBytesSync(cipher);
      return {'directory': root.path, 'stage': stage};
    });
    messenger.setMockMethodCallHandler(SystemProtection.channel, (call) async {
      if (call.method == 'capabilities') return {'supported': true};
      if (call.method == 'createRestoreCandidate') {
        key = Uint8List.fromList(call.arguments['secret'] as Uint8List);
        return {'created': true};
      }
      expect(call.method, 'read');
      final secret = key;
      if (secret == null) throw PlatformException(code: 'item_missing');
      return secret;
    });
    addTearDown(() {
      messenger.setMockMethodCallHandler(archivePicker, null);
      messenger.setMockMethodCallHandler(archiveInput, null);
      messenger.setMockMethodCallHandler(SystemProtection.channel, null);
      key?.fillRange(0, 32, 0);
    });
    Future<void> openPage() async {
      await tester.pumpWidget(
        MaterialApp(
          home: RestorePage(ledger: ledger, protectionAvailable: true),
        ),
      );
      await _until(
        tester,
        () => find.byType(LinearProgressIndicator).evaluate().isEmpty,
      );
    }

    void expectHistory() {
      expect(find.text('净资产 ¥88.00'), findsOneWidget);
      expect(find.text('CSV 历史 · 归档 3 段 · 来源 2 条'), findsOneWidget);
      expect(find.text('任务 3 项 · 暂停 1 项 · 待处理 1 行'), findsOneWidget);
      expect(find.text('批次回执 3 条'), findsOneWidget);
    }

    await openPage();
    await _tap(tester, '选择本机归档');
    await _until(tester, () => find.byType(TextField).evaluate().isNotEmpty);
    await tester.enterText(find.byType(TextField), password);
    await _tap(tester, '恢复到空暂存并核对');
    await _until(tester, () => find.text('恢复暂存已核对').evaluate().isNotEmpty);
    expectHistory();
    await tester.enterText(find.byType(TextField), password);
    await _tap(tester, '准备候选账簿');
    await _until(
      tester,
      () =>
          !input.existsSync() && find.text('候选账簿已解锁并核对').evaluate().isNotEmpty,
    );
    expect(find.text('此候选账簿仅可核对。'), findsOneWidget);
    expect(find.text('核对并切换活动账簿'), findsNothing);
    final candidate = (await tester.runAsync(
      () => RestoreCandidate.locate(ledger),
    ))!;
    await tester.pumpWidget(const SizedBox.shrink());
    await openPage();
    await _tap(tester, '解锁候选账簿');
    await _until(tester, () => find.text('此候选账簿仅可核对。').evaluate().isNotEmpty);
    expectHistory();
    expect(find.text('候选编号 ${candidate.id.substring(0, 12)}'), findsOneWidget);
    expect(find.text('新发送队列为空。原活动账簿仍保留。'), findsOneWidget);
    expect(find.text('核对并切换活动账簿'), findsNothing);
    expect(
      await tester.runAsync(() async => (await ledger.locate()).state),
      InternalLedgerState.empty,
    );
  });
  testWidgets('系统选择取消、独立向量恢复、错口令及后台收回暂存', (tester) async {
    final root = Directory.systemTemp.createTempSync('rl_restore_');
    addTearDown(() => root.deleteSync(recursive: true));
    final (:cipher, :password) = _fixture();
    final stage = 'archive-${'1' * 32}';
    final dir = Directory('${root.path}/$stage');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    var choose = false;
    Completer<void>? copying;
    messenger.setMockMethodCallHandler(archivePicker, (_) async => choose);
    messenger.setMockMethodCallHandler(archiveInput, (call) async {
      expect(call.arguments['limit'], greaterThan(cipher.length));
      expect(call.arguments['magic'], cipher.take(8).toList());
      dir.createSync();
      File('${dir.path}/source.rla').writeAsBytesSync(cipher);
      if (copying != null) await copying.future;
      return {'directory': root.path, 'stage': stage};
    });
    addTearDown(() {
      messenger.setMockMethodCallHandler(archivePicker, null);
      messenger.setMockMethodCallHandler(archiveInput, null);
    });
    final ledger = InternalLedger(root.path, const SystemProtection());
    await tester.pumpWidget(
      MaterialApp(
        home: RestorePage(ledger: ledger, protectionAvailable: false),
      ),
    );
    Future<void> tap(String label) => _tap(tester, label);
    Future<void> until(bool Function() done) => _until(tester, done);

    await until(() => find.byType(LinearProgressIndicator).evaluate().isEmpty);
    await tap('选择本机归档');
    await tester.pumpAndSettle();
    expect(dir.existsSync(), false);
    choose = true;
    await tap('选择本机归档');
    await until(() => find.byType(TextField).evaluate().isNotEmpty);
    await tester.enterText(find.byType(TextField), 'wrong');
    await tap('恢复到空暂存并核对');
    await until(() => find.textContaining('归档口令不正确').evaluate().isNotEmpty);
    expect(dir.listSync().length, 1);
    await tester.enterText(find.byType(TextField), password);
    await tap('恢复到空暂存并核对');
    await until(() => find.text('恢复暂存已核对').evaluate().isNotEmpty);
    expect(find.text('净资产 ¥0.00'), findsOneWidget);
    expect(
      tester
          .widget<OutlinedButton>(find.widgetWithText(OutlinedButton, '准备候选账簿'))
          .onPressed,
      isNull,
    );
    expect(
      await tester.runAsync(() => RestoreCandidate.locate(ledger)),
      isNull,
    );
    expect(dir.listSync().length, 2);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await until(
      () => !dir.existsSync() && find.text('选择本机归档').evaluate().isNotEmpty,
    );
    expect(find.text('恢复暂存已核对'), findsNothing);
    copying = Completer<void>();
    await tap('选择本机归档');
    await until(dir.existsSync);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    copying.complete();
    await until(
      () => !dir.existsSync() && find.text('已清理本次恢复暂存。').evaluate().isNotEmpty,
    );
    expect(find.byType(TextField), findsNothing);
    expect(
      await tester.runAsync(() async => (await ledger.locate()).state),
      InternalLedgerState.empty,
    );
  });

  testWidgets('已选账簿经认证升级、暂停重开、显式续跑并取回各批回执', (tester) async {
    final root = Directory.systemTemp.createTempSync('rl_restore_candidate_');
    addTearDown(() => root.deleteSync(recursive: true));
    final cache = Directory('${root.path}/cache')..createSync();
    final ledger = InternalLedger(root.path, const SystemProtection());
    final (:cipher, :password) = _fixture();
    final stage = 'archive-${'2' * 32}';
    final input = Directory('${cache.path}/$stage');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    var choose = true;
    var pickedCipher = cipher;
    messenger.setMockMethodCallHandler(archivePicker, (_) async => choose);
    messenger.setMockMethodCallHandler(archiveInput, (_) async {
      input.createSync();
      File('${input.path}/source.rla').writeAsBytesSync(pickedCipher);
      return {'directory': cache.path, 'stage': stage};
    });
    String? owner;
    Uint8List? key;
    var supported = true;
    var attempts = 0;
    var reads = 0;
    var cancellations = 0;
    var cancelNextRead = false;
    Completer<void>? delayRead;
    messenger.setMockMethodCallHandler(SystemProtection.channel, (call) async {
      if (call.method == 'capabilities') return {'supported': supported};
      if (call.method == 'internalLedgerStorage') return root.path;
      if (call.method == 'cancel') {
        cancellations++;
        return null;
      }
      final id = '${call.arguments['run']}.${call.arguments['generation']}';
      expect(id, owner ??= id);
      if (call.method == 'createRestoreCandidate') {
        if (attempts++ == 0) throw PlatformException(code: 'user_cancelled');
        key = Uint8List.fromList(call.arguments['secret'] as Uint8List);
        return {'created': true};
      }
      expect(call.method, 'read');
      reads++;
      if (cancelNextRead) {
        cancelNextRead = false;
        throw PlatformException(code: 'user_cancelled');
      }
      final secret = key;
      if (secret == null) {
        throw PlatformException(
          code: attempts == 0 ? 'item_missing' : 'material_missing',
        );
      }
      await delayRead?.future;
      return secret;
    });
    addTearDown(() {
      messenger.setMockMethodCallHandler(archivePicker, null);
      messenger.setMockMethodCallHandler(archiveInput, null);
      messenger.setMockMethodCallHandler(SystemProtection.channel, null);
      key?.fillRange(0, 32, 0);
    });
    Future<void> openPage() async {
      await tester.pumpWidget(
        MaterialApp(
          home: RestorePage(ledger: ledger, protectionAvailable: true),
        ),
      );
      await _until(
        tester,
        () => find.byType(LinearProgressIndicator).evaluate().isEmpty,
      );
    }

    await openPage();
    await _tap(tester, '选择本机归档');
    await _until(tester, () => find.byType(TextField).evaluate().isNotEmpty);
    await tester.enterText(find.byType(TextField), password);
    await _tap(tester, '恢复到空暂存并核对');
    await _until(tester, () => find.text('恢复暂存已核对').evaluate().isNotEmpty);
    await tester.enterText(find.byType(TextField), password);
    await _tap(tester, '准备候选账簿');
    await _until(
      tester,
      () => find.textContaining('已停止设备认证').evaluate().isNotEmpty,
    );
    final pending = (await tester.runAsync(
      () => RestoreCandidate.locate(ledger),
    ))!;
    expect(pending.ready, isFalse);
    expect(pending.canProvision, isTrue);
    expect(
      tester.widget<TextField>(find.byType(TextField)).controller!.text,
      isEmpty,
    );

    await tester.enterText(find.byType(TextField), password);
    await _tap(tester, '继续准备候选账簿');
    await _until(tester, () => find.text('候选账簿已解锁并核对').evaluate().isNotEmpty);
    expect(find.text('新发送队列为空。原活动账簿仍保留。'), findsOneWidget);
    expect(input.existsSync(), isFalse);
    final ready = (await tester.runAsync(
      () => RestoreCandidate.locate(ledger),
    ))!;
    expect(ready.id, pending.id);
    expect(ready.generation, pending.generation);
    expect(ready.ready, isTrue);
    expect(
      await tester.runAsync(() async => (await ledger.locate()).state),
      InternalLedgerState.empty,
    );

    await tester.pumpWidget(const SizedBox());
    await openPage();
    expect(find.text('候选编号 ${ready.id.substring(0, 12)}'), findsOneWidget);
    expect(find.text('选择本机归档'), findsOneWidget);
    expect(find.text('候选账簿已解锁并核对'), findsNothing);
    supported = false;
    await _tap(tester, '解锁候选账簿');
    await _until(
      tester,
      () => find.textContaining('无法准备或打开').evaluate().isNotEmpty,
    );
    supported = true;
    delayRead = Completer<void>();
    await _tap(tester, '解锁候选账簿');
    await _until(tester, () => find.text('停止等待').evaluate().isNotEmpty);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    delayRead.complete();
    delayRead = null;
    await _until(
      tester,
      () => find.byType(LinearProgressIndicator).evaluate().isEmpty,
    );
    expect(cancellations, 1);
    expect(find.text('候选账簿已解锁并核对'), findsNothing);
    await _tap(tester, '解锁候选账簿');
    await _until(tester, () => find.text('候选账簿已解锁并核对').evaluate().isNotEmpty);
    expect(find.text('净资产 ¥0.00'), findsOneWidget);
    expect(attempts, 2);

    await tester.pumpWidget(const SizedBox());
    await tester.pumpWidget(const InternalLedgerApp());
    await _until(tester, () => find.text('从加密归档恢复').evaluate().isNotEmpty);
    await _tap(tester, '从加密归档恢复');
    await _until(tester, () => find.text('解锁候选账簿').evaluate().isNotEmpty);
    await _tap(tester, '解锁候选账簿');
    await _until(tester, () => find.text('核对并切换活动账簿').evaluate().isNotEmpty);
    await _tap(tester, '核对并切换活动账簿');
    await _until(tester, () => find.text('核对切换内容').evaluate().isNotEmpty);
    await _tap(tester, '核对切换内容');
    await _until(tester, () => find.text('确认切换活动账簿').evaluate().isNotEmpty);
    expect(find.text('原活动槽为空。'), findsOneWidget);
    await _tap(tester, '取消切换');
    expect(
      await tester.runAsync(() async => (await ledger.locate()).state),
      InternalLedgerState.empty,
    );
    await _tap(tester, '核对切换内容');
    await _until(tester, () => find.text('确认切换活动账簿').evaluate().isNotEmpty);
    await _tap(tester, '确认切换活动账簿');
    await _until(tester, () => find.text('解锁活动账簿').evaluate().isNotEmpty);
    final selected = (await tester.runAsync(ledger.locate))!;
    expect(selected.state, InternalLedgerState.selectedRestore);
    expect(selected.selection!.candidate, ready.id);
    expect(find.text('已解锁并核对活动账簿'), findsNothing);
    // 切换成功时会替换路由，转场结束后返回按钮才唯一。
    await tester.pumpAndSettle();
    await tester.pageBack();
    await _until(tester, () => find.text('打开恢复后的活动账簿').evaluate().isNotEmpty);

    await tester.pumpWidget(const SizedBox());
    await tester.pumpWidget(const InternalLedgerApp());
    await _until(tester, () => find.text('打开恢复后的活动账簿').evaluate().isNotEmpty);
    expect(find.text('创建账簿'), findsNothing);
    await _tap(tester, '打开恢复后的活动账簿');
    await _until(tester, () => find.text('解锁活动账簿').evaluate().isNotEmpty);
    await _tap(tester, '解锁活动账簿');
    await _until(tester, () => find.text('已解锁并核对活动账簿').evaluate().isNotEmpty);
    expect(find.text('净资产 ¥0.00'), findsOneWidget);
    expect(find.text('候选编号 ${ready.id.substring(0, 12)}'), findsOneWidget);

    final beforeSave = reads;
    await _tap(tester, '新建账户');
    Future<void> fill(String label, String value) async {
      final field = find.widgetWithText(TextField, label);
      await tester.ensureVisible(field);
      await tester.enterText(field, value);
    }

    await fill('账户名称', '合成现金');
    await fill('期初金额（CNY）', '12.34');
    await fill('生效日期（YYYY-MM-DD）', '2026-11-01');
    expect(find.widgetWithText(TextField, '保存用本地口令'), findsNothing);
    await _tap(tester, '保存到本机');
    await _until(tester, () => find.text('已保存到本机').evaluate().isNotEmpty);
    expect(reads, beforeSave + 1);
    expect(find.text('合成现金 · 现金 · ¥12.34'), findsOneWidget);

    await _tap(tester, '查看月汇总');
    await fill('业务月份（YYYY-MM）', '2026-11');
    await _tap(tester, '读取月汇总');
    await _until(tester, () => find.text('2026-11 月汇总').evaluate().isNotEmpty);
    expect(reads, beforeSave + 2);
    await _tap(tester, '返回账簿');

    const download = MethodChannel('radishledger/internal/archive');
    final calls = <String>[];
    Uint8List? upgradeBackup;
    messenger.setMockMethodCallHandler(download, (call) async {
      calls.add(call.method);
      if (call.method == 'prepare') {
        expect(call.arguments['name'], '合成再次归档.rla');
        final stage = '${root.path}/${call.arguments['stage']}';
        final cipher = File('$stage/sealed').readAsBytesSync();
        expect(cipher.sublist(10, 12), [0, 2]);
        upgradeBackup = cipher;
        File('$stage/readback').writeAsBytesSync(cipher);
      }
      if (call.method == 'publish') return '合成再次归档.rla';
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(download, null));
    await _tap(tester, '新建加密归档');
    expect(find.widgetWithText(TextField, '归档用本地口令'), findsNothing);
    await fill('新文件名', '合成再次归档');
    await fill('独立归档口令', 'public synthetic second generation');
    await fill('确认归档口令', 'public synthetic second generation');
    await _tap(tester, '保存新归档');
    await _until(
      tester,
      () => find.textContaining('已回读认证并保存').evaluate().isNotEmpty,
    );
    expect(reads, beforeSave + 3);
    expect(calls, ['prepare', 'publish']);

    await _tap(tester, '返回账簿');
    choose = false;
    await _tap(tester, '选择升级前备份');
    await _until(
      tester,
      () => find.byType(LinearProgressIndicator).evaluate().isEmpty,
    );
    expect(find.text('核对备份并升级'), findsNothing);
    expect(input.existsSync(), false);
    choose = true;
    Future<void> upgrade(String archivePassword) async {
      await _tap(tester, '选择升级前备份');
      final field = find.widgetWithText(TextField, '升级备份口令');
      await _until(
        tester,
        () =>
            field.evaluate().isNotEmpty &&
            tester.widget<TextField>(field).enabled == true,
      );
      await fill('升级备份口令', archivePassword);
      final submit = find.widgetWithText(FilledButton, '核对备份并升级');
      await _until(
        tester,
        () => tester.widget<FilledButton>(submit).onPressed != null,
      );
      await Scrollable.ensureVisible(tester.element(submit), alignment: 0.5);
      await tester.pump();
      await tester.tap(submit.hitTestable());
      await tester.pump();
    }

    cancelNextRead = true;
    await upgrade(password);
    await _until(
      tester,
      () => find.textContaining('已停止设备认证').evaluate().isNotEmpty,
    );
    expect(input.existsSync(), false);
    expect(find.text('CSV 存储已升级。'), findsNothing);

    await upgrade(password);
    await _until(
      tester,
      () => find.textContaining('备份与当前账簿不匹配').evaluate().isNotEmpty,
    );
    expect(input.existsSync(), false);
    expect(find.text('CSV 存储已升级。'), findsNothing);

    pickedCipher = upgradeBackup!;
    await upgrade('public synthetic second generation');
    await _until(
      tester,
      () => find.text('CSV 存储已升级。请重新解锁核对。').evaluate().isNotEmpty,
    );
    expect(input.existsSync(), false);
    await _tap(tester, '解锁活动账簿');
    await _until(tester, () => find.text('CSV 存储已升级。').evaluate().isNotEmpty);
    expect(find.text('选择升级前备份'), findsNothing);
    expect(find.text('净资产 ¥12.34'), findsWidgets);
    expect(find.text('本机待发送意图 1'), findsOneWidget);

    await _tap(tester, '新建分类');
    await fill('分类名称', '合成餐饮');
    await _tap(tester, '保存到本机');
    await _until(tester, () => find.text('已保存到本机').evaluate().isNotEmpty);

    Future<void> openTasks() async {
      final button = find.widgetWithText(OutlinedButton, 'CSV 导入任务');
      await Scrollable.ensureVisible(tester.element(button), alignment: 0.5);
      await tester.pump();
      await tester.tap(button.hitTestable());
      await tester.pumpAndSettle();
    }

    await openTasks();
    expect(find.widgetWithText(TextField, '本地口令'), findsNothing);
    cancelNextRead = true;
    await _tap(tester, '核对账簿与任务');
    await _until(tester, () => find.text('已取消本次认证。').evaluate().isNotEmpty);
    expect(find.text('新建 CSV 导入任务'), findsNothing);
    await _tap(tester, '核对账簿与任务');
    await _until(tester, () => find.text('当前页没有已登记任务。').evaluate().isNotEmpty);
    await _tap(tester, '新建 CSV 导入任务');
    await tester.pumpAndSettle();
    expect(find.text('选择 CSV 文件'), findsOneWidget);
    await tester.pageBack();
    await tester.pumpAndSettle();

    // 登记合成任务沿用核心入口，界面验证聚焦于发布和回执恢复。
    final selection = selected.selection!;
    final open = {
      'kind': 'openSelectedRestore',
      'candidate': selection.candidate,
      'selection': selection.id,
    };
    Future<Map<String, dynamic>> core(
      Map<String, Object?> action, [
      Uint8List? input,
    ]) async {
      final reply = await ledger.service.core(
        action,
        input ?? Uint8List.fromList(key!),
      );
      reply.requireSuccess();
      reply.clear();
      return reply.report;
    }

    final task = 'a' * 32;
    final beforeBatch = (await tester.runAsync(() async {
      final book = await core(open);
      final refs = (await core(
        selection.action({'kind': 'csvReferences'}),
      ))['references'];
      final csv = utf8.encode(
        'kind,amount,date,currency,account,category\n'
        'E,1.01,2026-11-02,CNY,C,F\nE,2.02,2026-11-03,CNY,C,F\nE,3.03,2026-11-04,CNY,C,F\n',
      );
      final plan = <String, Object?>{
        'target': book['csvTargetId'],
        'task': task,
        'batch_size': 2,
        'preview': {
          'sequence': refs['sequence'],
          'file_bytes': csv.length,
          'credential_bytes': key!.length,
        },
      };
      final choices = {
        'hasHeader': true,
        'fields': ['kind', 'amount', 'date', 'currency', 'account', 'category'],
        'kinds': ['expense'],
        'accounts': [
          (refs['accounts'] as List).singleWhere(
            (ref) => ref['name'] == '合成现金',
          )['id'],
        ],
        'categories': [
          (refs['categories'] as List).singleWhere(
            (ref) => ref['name'] == '合成餐饮',
          )['id'],
        ],
      };
      Future<Map<String, dynamic>> prepare(String kind, {Object? proof}) =>
          core(
            selection.action({
              'kind': 'csvImport',
              'operation': {'kind': kind, ...plan, 'proof': ?proof},
            }),
            Uint8List.fromList([
              ...key!,
              ...csv,
              ...utf8.encode(
                jsonEncode({
                  'choices': choices,
                  'namespace': 'sample',
                  'decisions': proof == null
                      ? null
                      : ['skip', 'import', 'import'],
                }),
              ),
            ]),
          );
      final review = await prepare('review');
      await prepare('register', proof: review['proof']);
      return book;
    }))!;

    Future<void> loadTasks() async {
      await _tap(tester, '核对账簿与任务');
      await _until(tester, () => find.text('任务 $task').evaluate().isNotEmpty);
    }

    await loadTasks();
    expect(find.text('本批处理第 1–2 条。'), findsOneWidget);
    cancelNextRead = true;
    await _tap(tester, '发布首批');
    await _until(tester, () => find.text('已取消本次认证。').evaluate().isNotEmpty);
    await loadTasks();
    expect(find.text('共 3 条 · 已导入 0 · 已跳过 0'), findsOneWidget);
    final beforePublish = reads;
    await _tap(tester, '发布首批');
    await _until(
      tester,
      () => find.text('第 1–2 条已发布。导入 1 条，跳过 1 条。').evaluate().isNotEmpty,
    );
    expect(reads, beforePublish + 1);
    expect(find.textContaining('下一批从第 3 条开始'), findsOneWidget);
    await _tap(tester, '暂停任务');
    await _until(tester, () => find.text('任务已暂停').evaluate().isNotEmpty);
    expect(find.text('发布下一批'), findsNothing);

    await tester.pumpWidget(const SizedBox());
    await tester.pumpWidget(const InternalLedgerApp());
    await _until(tester, () => find.text('打开恢复后的活动账簿').evaluate().isNotEmpty);
    await _tap(tester, '打开恢复后的活动账簿');
    await _until(tester, () => find.text('解锁活动账簿').evaluate().isNotEmpty);
    await _tap(tester, '解锁活动账簿');
    await _until(tester, () => find.text('净资产 ¥10.32').evaluate().isNotEmpty);
    await openTasks();
    await loadTasks();
    expect(find.text('任务已暂停'), findsOneWidget);
    expect(find.text('发布下一批'), findsNothing);

    Future<void> receipt(String range, String result) async {
      final beforeRead = reads;
      await _tap(tester, '核对批次回执');
      await tester.pumpAndSettle();
      expect(reads, beforeRead);
      await _tap(tester, range);
      await _until(tester, () => find.text(result).evaluate().isNotEmpty);
      expect(reads, beforeRead + 1);
    }

    const firstReceipt = '第 1–2 条已取回原回执。导入 1 条，跳过 1 条。';
    await receipt('第 1–2 条', firstReceipt);
    expect(find.textContaining('下一批从第 3 条开始'), findsOneWidget);

    cancelNextRead = true;
    await _tap(tester, '继续已暂停任务');
    await _until(tester, () => find.text('已取消本次认证。').evaluate().isNotEmpty);
    await loadTasks();
    expect(find.text('任务已暂停'), findsOneWidget);
    await _tap(tester, '继续已暂停任务');
    await _until(tester, () => find.text('发布下一批').evaluate().isNotEmpty);
    expect(find.text('本批处理第 3 条。'), findsOneWidget);
    final continued = (await tester.runAsync(() => core(open)))!;
    expect(continued['netAssetsMinor'], '1032');
    expect(continued['sequence'], (beforeBatch['sequence'] as int) + 1);
    expect(
      continued['activeQueueCount'],
      (beforeBatch['activeQueueCount'] as int) + 1,
    );

    await _tap(tester, '发布下一批');
    await _until(tester, () => find.text('已全部处理').evaluate().isNotEmpty);
    expect(find.text('继续已暂停任务'), findsNothing);
    expect(find.text('暂停任务'), findsNothing);
    await receipt('第 3 条', '第 3 条已取回原回执。导入 1 条，跳过 0 条。');
    await receipt('第 1–2 条', firstReceipt);
    final persisted = (await tester.runAsync(() => core(open)))!;
    expect(persisted['netAssetsMinor'], '729');
    expect(persisted['sequence'], (beforeBatch['sequence'] as int) + 2);
    expect(
      persisted['activeQueueCount'],
      (beforeBatch['activeQueueCount'] as int) + 2,
    );
  });
}
