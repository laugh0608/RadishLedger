import 'package:flutter/material.dart';

String restoredMoney(String minor) {
  final value = BigInt.parse(minor);
  final digits = value.abs().toString().padLeft(3, '0');
  final split = digits.length - 2;
  return '${value.isNegative ? '-' : ''}¥${digits.substring(0, split)}.${digits.substring(split)}';
}

List<Widget> restoredFacts(
  Map<String, dynamic> report, {
  String sequenceLabel = '归档快照序号',
}) => [
  Text('净资产 ${restoredMoney(report['netAssetsMinor'])}'),
  if ((report['accounts'] as int) > 8) const Text('按账户标识列出前 8 个余额'),
  for (final row in (report['balances'] as List).cast<Map>())
    Text('${row['name']} · ${restoredMoney(row['minor'])}'),
  Text(
    '资产 ${restoredMoney(report['assetsMinor'])} · 负债 ${restoredMoney(report['liabilitiesMinor'])}',
  ),
  Text(
    '账户 ${report['accounts']} · 分类 ${report['categories']} · 有效事件 ${report['activeEvents']}',
  ),
  Text('修订 ${report['revisions']} · 历史意图 ${report['intents']}'),
  Text('当前删除 ${report['deleted']} · 未决候选 ${report['candidates']}'),
  Text('$sequenceLabel ${report['sequence']}，其他设备的未同步范围未知。'),
];
