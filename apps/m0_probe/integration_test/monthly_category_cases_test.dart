import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:radishledger_probe/internal_ledger_app.dart';
import 'package:radishledger_probe/src/bootstrap.dart';
import 'package:radishledger_probe/src/internal_ledger.dart';

class _OwnedDirectory extends SystemProtection {
  const _OwnedDirectory(this.directory);

  final Directory directory;

  @override
  Future<String> internalLedgerStorage() async => directory.path;
}

Future<void> _wait(WidgetTester tester, bool Function() ready) async {
  final deadline = DateTime.now().add(const Duration(seconds: 35));
  while (DateTime.now().isBefore(deadline)) {
    await tester.pump(const Duration(milliseconds: 50));
    if (ready()) return;
  }
  throw StateError('页面未在限定时间进入预期状态');
}

Future<void> _tap(WidgetTester tester, String label) async {
  final control = find.text(label);
  await tester.ensureVisible(control);
  await _wait(tester, () => control.hitTestable().evaluate().length == 1);
  await tester.tap(control, warnIfMissed: false);
  await tester.pump();
}

Future<void> _enterText(
  WidgetTester tester,
  SystemProtection platform,
  String value,
) async {
  final field = find.byType(TextField).first;
  await tester.ensureVisible(field);
  final widget = tester.widget<TextField>(field);
  if (widget.enabled != true || widget.controller == null) {
    throw StateError('账簿输入当前不可用');
  }
  widget.controller!.text = value;
  await tester.pumpWidget(InternalLedgerApp(platform: platform));
}

Future<void> _enterCredential(
  WidgetTester tester,
  SystemProtection platform,
  String value,
) async {
  final field = find.byWidgetPredicate(
    (widget) => widget is TextField && widget.obscureText,
  );
  await tester.ensureVisible(field);
  final widget = tester.widget<TextField>(field);
  if (widget.enabled != true || widget.controller == null) {
    throw StateError('账簿口令输入当前不可用');
  }
  widget.controller!.text = value;
  await tester.pumpWidget(InternalLedgerApp(platform: platform));
}

Future<void> _waitText(WidgetTester tester, String text) async {
  await _wait(tester, () => find.text(text).evaluate().isNotEmpty);
}

Future<Map<String, dynamic>> _report(Future<BootstrapResult> call) async {
  final result = await call;
  try {
    result.requireSuccess();
    return result.report;
  } finally {
    result.clear();
  }
}

String _id(int value) => value.toRadixString(16).padLeft(32, '0');

Map<String, String> _identity(int value) => {
  'operationId': _id(1000 + value * 3),
  'eventId': _id(1001 + value * 3),
  'revisionId': _id(1002 + value * 3),
};

void main() {
  final binding = IntegrationTestWidgetsFlutterBinding.ensureInitialized();
  testWidgets('Android R05 A02 A06 A08 category details', (tester) async {
    expect(Platform.isAndroid, isTrue, reason: '需要实际 Android 运行环境');
    await binding.convertFlutterSurfaceToImage();
    const system = SystemProtection();
    final root = Directory(await system.internalLedgerStorage());
    final directory = await root.createTemp('monthly-category-cases-');
    final platform = _OwnedDirectory(directory);
    final ledger = await InternalLedger.open(platform);
    const passwordText = 'synthetic Android R05 cases password';
    final password = Uint8List.fromList(utf8.encode(passwordText));
    Uint8List? recovery;

    Future<void> save(
      LedgerIdentity identity,
      Uint8List secret,
      Map<String, Object?> command,
    ) async {
      await _report(
        ledger.save(
          identity,
          LedgerUnlock.recovery,
          Uint8List.fromList(secret),
          command,
        ),
      );
    }

    try {
      final created = await ledger.create(Uint8List.fromList(password));
      recovery = Uint8List.fromList(created.secret);
      final identity = InternalLedger.identity(created.report);
      created.clear();
      await _report(ledger.confirm(identity, Uint8List.fromList(recovery)));

      final a08InitialIdentity = _identity(303);
      await save(identity, recovery, {
        'kind': 'account',
        'id': _id(200),
        'accountKind': 'bank',
        'name': '案例银行',
        'amountYuan': '1000.00',
        'businessDate': '2026-01-01',
        'identity': _identity(200),
      });
      for (final category in [
        (_id(201), '合成购物'),
        (_id(202), '合成餐饮'),
        (_id(203), '合成时区'),
        (_id(204), '合成分页'),
        (_id(205), '合成餐饮'),
      ]) {
        await save(identity, recovery, {
          'kind': 'category',
          'id': category.$1,
          'categoryKind': 'expense',
          'name': category.$2,
        });
      }

      await save(identity, recovery, {
        'kind': 'entry',
        'direction': 'expense',
        'amountYuan': '120.00',
        'businessDate': '2026-01-31',
        'accountId': _id(200),
        'categoryId': _id(201),
        'identity': _identity(300),
      });
      await save(identity, recovery, {
        'kind': 'entry',
        'direction': 'refund',
        'amountYuan': '150.00',
        'businessDate': '2026-02-02',
        'accountId': _id(200),
        'categoryId': _id(201),
        'identity': _identity(301),
      });
      await save(identity, recovery, {
        'kind': 'entry',
        'direction': 'expense',
        'amountYuan': '10.00',
        'businessDate': '2026-01-05',
        'accountId': _id(200),
        'categoryId': _id(202),
        'identity': _identity(302),
      });
      await save(identity, recovery, {
        'kind': 'entry',
        'direction': 'expense',
        'amountYuan': '2.00',
        'businessDate': '2026-01-06',
        'accountId': _id(200),
        'categoryId': _id(205),
        'identity': _identity(3021),
      });
      await save(identity, recovery, {
        'kind': 'entry',
        'direction': 'expense',
        'amountYuan': '10.00',
        'businessDate': '2026-01-31',
        'accountId': _id(200),
        'categoryId': _id(203),
        'identity': a08InitialIdentity,
      });
      await save(identity, recovery, {
        'kind': 'reviseEntry',
        'previousRevisionId': a08InitialIdentity['revisionId']!,
        'amountYuan': '25.00',
        'businessDate': '2026-02-01',
        'identity': {
          'operationId': _id(2000),
          'eventId': a08InitialIdentity['eventId']!,
          'revisionId': _id(2001),
        },
      });
      for (var index = 0; index < 21; index++) {
        await save(identity, recovery, {
          'kind': 'entry',
          'direction': 'expense',
          'amountYuan': '1.00',
          'businessDate': '2026-01-${(index + 1).toString().padLeft(2, '0')}',
          'accountId': _id(200),
          'categoryId': _id(204),
          'identity': _identity(400 + index),
        });
      }
      await save(identity, recovery, {
        'kind': 'entry',
        'direction': 'refund',
        'amountYuan': '0.50',
        'businessDate': '2026-01-22',
        'accountId': _id(200),
        'categoryId': _id(204),
        'identity': _identity(500),
      });

      await tester.pumpWidget(InternalLedgerApp(platform: platform));
      await _waitText(tester, '解锁本地账簿');
      await _enterCredential(tester, platform, passwordText);
      await _tap(tester, '打开账簿');
      await _waitText(tester, '账簿已打开');

      Future<void> openMonth(String month) async {
        await _tap(tester, '查看月汇总');
        if (find.text('选择月份').evaluate().isNotEmpty) {
          await _tap(tester, '选择月份');
        }
        await _enterText(tester, platform, month);
        await _enterCredential(tester, platform, passwordText);
        await _tap(tester, '读取月汇总');
        await _waitText(tester, '$month 月汇总');
      }

      Future<void> readCategory(
        String label,
        String pageTitle,
        String entry,
        String screenshot,
      ) async {
        await _tap(tester, label);
        await _waitText(tester, pageTitle);
        await _enterCredential(tester, platform, passwordText);
        await _tap(tester, '读取分类明细');
        await _waitText(tester, '$pageTitle · 第 1 页');
        expect(find.textContaining(entry), findsOneWidget);
        await binding.takeScreenshot(screenshot);
        await _tap(tester, '返回月汇总');
      }

      await openMonth('2026-01');
      expect(find.text('合成购物 · ¥120.00'), findsOneWidget);
      expect(find.text('合成餐饮 · ¥10.00'), findsOneWidget);
      expect(find.text('合成餐饮 · ¥2.00'), findsOneWidget);
      expect(find.text('合成时区 · ¥0.00'), findsOneWidget);
      await readCategory(
        '合成购物 · ¥120.00',
        '2026-01 · 合成购物',
        '2026-01-31 · 支出 · ¥120.00',
        'android-r05-cases-a02-january',
      );
      await readCategory(
        '合成餐饮 · ¥2.00',
        '2026-01 · 合成餐饮',
        '2026-01-06 · 支出 · ¥2.00',
        'android-r05-cases-a06-same-name',
      );
      await _tap(tester, '下个月');
      await _waitText(tester, '取消查询');
      await _tap(tester, '取消查询');
      await _tap(tester, '选择月份');
      await _enterText(tester, platform, '2026-02');
      await _enterCredential(tester, platform, passwordText);
      await _tap(tester, '读取月汇总');
      await _waitText(tester, '2026-02 月汇总');
      expect(find.text('合成购物 · -¥150.00'), findsOneWidget);
      expect(find.text('合成时区 · ¥25.00'), findsOneWidget);
      await readCategory(
        '合成购物 · -¥150.00',
        '2026-02 · 合成购物',
        '2026-02-02 · 退款 · ¥150.00',
        'android-r05-cases-a02-february',
      );
      await _tap(tester, '返回账簿');

      await openMonth('2026-02');
      await readCategory(
        '合成时区 · ¥25.00',
        '2026-02 · 合成时区',
        '2026-02-01 · 支出 · ¥25.00',
        'android-r05-cases-a08-february',
      );
      await _tap(tester, '返回账簿');

      await openMonth('2026-01');
      await readCategory(
        '合成分页 · ¥20.50',
        '2026-01 · 合成分页',
        '2026-01-22 · 退款 · ¥0.50',
        'android-r05-cases-pagination-page-1',
      );
      await _tap(tester, '合成分页 · ¥20.50');
      await _waitText(tester, '2026-01 · 合成分页');
      await _enterCredential(tester, platform, passwordText);
      await _tap(tester, '读取分类明细');
      await _waitText(tester, '2026-01 · 合成分页 · 第 1 页');
      await _tap(tester, '下一页');
      await _waitText(tester, '取消翻页');
      await _tap(tester, '取消翻页');
      expect(find.text('2026-01 · 合成分页 · 第 1 页'), findsOneWidget);
      await _tap(tester, '下一页');
      await _enterCredential(tester, platform, passwordText);
      await _tap(tester, '读取第 2 页');
      await _waitText(tester, '2026-01 · 合成分页 · 第 2 页');
      expect(find.textContaining('2026-01-01 · 支出 · ¥1.00'), findsOneWidget);
      await binding.takeScreenshot('android-r05-cases-pagination-page-2');

      await _tap(tester, '返回月汇总');
      await _tap(tester, '返回账簿');
      await _tap(tester, '关闭账簿');
      await _waitText(tester, '解锁本地账簿');
      await _enterCredential(tester, platform, 'incorrect synthetic password');
      await _tap(tester, '打开账簿');
      await _wait(
        tester,
        () => find.textContaining('不正确').evaluate().isNotEmpty,
      );
      expect(find.text('账簿已打开'), findsNothing);
      await _enterCredential(tester, platform, passwordText);
      await _tap(tester, '打开账簿');
      await _waitText(tester, '账簿已打开');
    } finally {
      password.fillRange(0, password.length, 0);
      recovery?.fillRange(0, recovery.length, 0);
      await tester.pumpWidget(const SizedBox.shrink());
      if (await directory.exists()) await directory.delete(recursive: true);
    }
    expect(await directory.exists(), isFalse);
  });
}
