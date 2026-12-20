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
  try {
    await _wait(tester, () => find.text(text).evaluate().isNotEmpty);
  } catch (_) {
    final visible = find
        .byType(Text)
        .evaluate()
        .map((element) => (element.widget as Text).data)
        .whereType<String>()
        .toSet()
        .join(' | ');
    throw StateError('未找到 $text，当前文本：$visible');
  }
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
  testWidgets('Android monthly category details paginate, cancel and reopen', (
    tester,
  ) async {
    expect(Platform.isAndroid, isTrue, reason: '需要实际 Android 运行环境');
    await binding.convertFlutterSurfaceToImage();
    const system = SystemProtection();
    final root = Directory(await system.internalLedgerStorage());
    final directory = await root.createTemp('monthly-category-ui-');
    final platform = _OwnedDirectory(directory);
    final ledger = await InternalLedger.open(platform);
    const passwordText = 'synthetic Android monthly category password';
    final password = Uint8List.fromList(utf8.encode(passwordText));
    Uint8List? recovery;
    var cleaned = false;

    try {
      final created = await ledger.create(Uint8List.fromList(password));
      recovery = Uint8List.fromList(created.secret);
      final identity = InternalLedger.identity(created.report);
      created.clear();
      await _report(ledger.confirm(identity, Uint8List.fromList(recovery)));
      await _report(
        ledger.save(
          identity,
          LedgerUnlock.recovery,
          Uint8List.fromList(recovery),
          {
            'kind': 'account',
            'id': _id(200),
            'accountKind': 'cash',
            'name': '设备现金',
            'amountYuan': '1000.00',
            'businessDate': '2026-01-01',
            'identity': _identity(200),
          },
        ),
      );
      await _report(
        ledger.save(
          identity,
          LedgerUnlock.recovery,
          Uint8List.fromList(recovery),
          {
            'kind': 'category',
            'id': _id(201),
            'categoryKind': 'expense',
            'name': '设备餐饮',
          },
        ),
      );
      for (var index = 0; index < 21; index++) {
        await _report(
          ledger.save(
            identity,
            LedgerUnlock.recovery,
            Uint8List.fromList(recovery),
            {
              'kind': 'entry',
              'direction': 'expense',
              'amountYuan': '1.00',
              'businessDate':
                  '2026-01-${(index + 1).toString().padLeft(2, '0')}',
              'accountId': _id(200),
              'categoryId': _id(201),
              'identity': _identity(300 + index),
            },
          ),
        );
      }
      await _report(
        ledger.save(
          identity,
          LedgerUnlock.recovery,
          Uint8List.fromList(recovery),
          {
            'kind': 'entry',
            'direction': 'refund',
            'amountYuan': '0.50',
            'businessDate': '2026-01-22',
            'accountId': _id(200),
            'categoryId': _id(201),
            'identity': _identity(400),
          },
        ),
      );

      await tester.pumpWidget(InternalLedgerApp(platform: platform));
      await _waitText(tester, '解锁本地账簿');
      await _enterCredential(tester, platform, passwordText);
      await _tap(tester, '打开账簿');
      await _waitText(tester, '账簿已打开');

      await _tap(tester, '查看月汇总');
      await _enterText(tester, platform, '2026-01');
      await _enterCredential(tester, platform, passwordText);
      await _tap(tester, '读取月汇总');
      await _waitText(tester, '2026-01 月汇总');
      expect(find.text('设备餐饮 · ¥20.50'), findsOneWidget);

      await _tap(tester, '设备餐饮 · ¥20.50');
      await _waitText(tester, '2026-01 · 设备餐饮');
      await _enterCredential(tester, platform, passwordText);
      await _tap(tester, '读取分类明细');
      await _waitText(tester, '2026-01 · 设备餐饮 · 第 1 页');
      expect(find.textContaining('2026-01-22 · 退款 · ¥0.50'), findsOneWidget);
      expect(find.textContaining('2026-01-03 · 支出 · ¥1.00'), findsOneWidget);
      await binding.takeScreenshot('android-r05-category-page-1');

      await _tap(tester, '下一页');
      await _waitText(tester, '取消翻页');
      await _tap(tester, '取消翻页');
      expect(find.text('2026-01 · 设备餐饮 · 第 1 页'), findsOneWidget);
      await _tap(tester, '下一页');
      await _enterCredential(tester, platform, passwordText);
      await _tap(tester, '读取第 2 页');
      await _waitText(tester, '2026-01 · 设备餐饮 · 第 2 页');
      expect(find.textContaining('2026-01-02 · 支出 · ¥1.00'), findsOneWidget);
      expect(find.textContaining('2026-01-01 · 支出 · ¥1.00'), findsOneWidget);
      await binding.takeScreenshot('android-r05-category-page-2');

      await _tap(tester, '返回月汇总');
      expect(find.text('2026-01 月汇总'), findsOneWidget);
      await _tap(tester, '下个月');
      await _waitText(tester, '取消查询');
      await _tap(tester, '取消查询');
      expect(find.text('2026-01 月汇总'), findsOneWidget);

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
      cleaned = true;
    } finally {
      password.fillRange(0, password.length, 0);
      recovery?.fillRange(0, recovery.length, 0);
      await tester.pumpWidget(const SizedBox.shrink());
      if (await directory.exists()) await directory.delete(recursive: true);
    }
    expect(cleaned, isTrue);
    expect(await directory.exists(), isFalse);
  });
}
