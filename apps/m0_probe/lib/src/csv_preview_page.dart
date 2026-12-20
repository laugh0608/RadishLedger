import 'dart:async';
import 'dart:convert';
import 'dart:math';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'bootstrap.dart';
import 'internal_ledger.dart';
import 'restore_archive.dart' show archivePicker;
import 'restored_facts.dart' show restoredMoney;

const csvInput = MethodChannel('radishledger/internal/csv-input');

const _roles = {
  'kind': '交易类型',
  'amount': '金额',
  'date': '业务日期',
  'currency': '币种',
  'account': '资金账户',
  'category': '分类',
  'fromAccount': '转出账户',
  'toAccount': '转入账户',
  'sourceId': '来源 ID',
  'note': '备注',
  'ignore': '忽略此列',
};
const _kinds = {
  'income': '收入',
  'expense': '支出',
  'transfer': '转账或还款',
  'refund': '独立退款',
};

enum _Step { file, columns, authorize, bindings, result }

class _Bindings {
  _Bindings(this.section, this.sources)
    : selected = List<String?>.filled(sources.length, null);

  final String section;
  final List<String> sources;
  final List<String?> selected;
}

class CsvPreviewPage extends StatefulWidget {
  const CsvPreviewPage({
    super.key,
    required this.ledger,
    required this.location,
    this.importTarget,
  });

  final String? importTarget;
  final InternalLedger ledger;
  final InternalLedgerLocation location;

  @override
  State<CsvPreviewPage> createState() => _CsvPreviewPageState();
}

class _CsvPreviewPageState extends State<CsvPreviewPage>
    with WidgetsBindingObserver {
  final _credential = TextEditingController();
  final _namespace = TextEditingController();
  final _batch = TextEditingController(text: '50');
  String? _task;
  String? _proof;
  List<String?> _decisions = [];
  List<Map<String, dynamic>> _previous = [];
  List<Map<String, dynamic>> _inherited = [];
  String? _mappingFingerprint;
  bool get _importing => widget.importTarget != null;
  _Step _step = _Step.file;
  LedgerUnlock _unlock = LedgerUnlock.password;
  Uint8List? _file;
  bool _header = true;
  bool _hadBom = false;
  List<String>? _columns;
  List<String?> _fields = [];
  List<_Bindings> _bindings = [];
  int? _sequence;
  Map<String, String> _accounts = {};
  Map<String, String> _categories = {};
  List<Map<String, dynamic>> _rows = [];
  bool _busy = false;
  bool _picking = false;
  bool _authenticating = false;
  int _epoch = 0;
  Completer<void>? _resume;
  String? _message;

  InternalLedger get _ledger => widget.ledger;
  ActiveRestoreSelection? get _selection => widget.location.selection;
  bool get _foreground =>
      (WidgetsBinding.instance.lifecycleState ?? AppLifecycleState.resumed) ==
      AppLifecycleState.resumed;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) {
      _resume?.complete();
      _resume = null;
    } else if (!_picking &&
        !(_authenticating && state == AppLifecycleState.inactive)) {
      _stop();
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _clear();
    _credential.dispose();
    _namespace.dispose();
    _batch.dispose();
    super.dispose();
  }

  void _clear() {
    _epoch++;
    _resume?.complete();
    _resume = null;
    if (_authenticating) {
      _authenticating = false;
      unawaited(_cancelAuthentication());
    }
    _credential.clear();
    _file?.fillRange(0, _file!.length, 0);
    _file = null;
    _namespace.clear();
    _proof = null;
    _task = null;
    _decisions = [];
    _previous = [];
    _inherited = [];
    _mappingFingerprint = null;
    _columns = null;
    _fields = [];
    _bindings = [];
    _sequence = null;
    _accounts = {};
    _categories = {};
    _rows = [];
    _hadBom = false;
    _step = _Step.file;
  }

  void _stop() {
    _clear();
    setState(
      () => _message = _importing ? '预览已清除。如果刚确认登记，请返回导入任务核对结果。' : '已清除本次预览。',
    );
  }

  Future<void> _cancelAuthentication() async {
    try {
      await _ledger.service.platform.cancel();
    } catch (_) {
      if (mounted) setState(() => _message = '无法停止等待系统认证。');
    }
  }

  bool _current(int epoch) => mounted && _epoch == epoch;

  void _requireCurrent(int epoch) {
    if (!_current(epoch)) throw const BootstrapFailure('interrupted');
  }

  Future<void> _run(Future<void> Function(int) work) async {
    if (_busy) return;
    final epoch = ++_epoch;
    setState(() {
      _busy = true;
      _message = null;
    });
    try {
      await work(epoch);
    } catch (error) {
      if (_current(epoch)) {
        if (error is BootstrapFailure &&
            const {
              'selection_stale',
              'selection_changed',
              'selection_mismatch',
              'selection_uncertain',
              'stale_csv_preview',
            }.contains(error.code)) {
          _clear();
          _message = _importing
              ? '账簿、来源或任务已有变化。请返回导入任务重新解锁，核对原任务进度。'
              : '活动账簿或账务已有变化。请返回账簿重新解锁。';
        } else if (error is BootstrapFailure) {
          _message = switch (error.code) {
            'authentication_failed' ||
            'invalid_password' ||
            'invalid_recovery' => '解锁材料无效，请重新输入。',
            'user_cancelled' || 'interrupted' => '已取消本次认证。',
            _ => error.message ?? '无法完成 CSV 预览（${error.code}）。',
          };
        } else {
          _message =
              error is PlatformException && error.code == 'csv_file_limit'
              ? 'CSV 文件超过 1 MiB。'
              : '无法读取或核对 CSV 文件。';
        }
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<Map<String, dynamic>> _report(Future<BootstrapResult> future) async {
    final reply = await future;
    try {
      reply.requireSuccess();
      if (reply.secret.isNotEmpty) {
        throw const BootstrapFailure('invalid_response');
      }
      return reply.report;
    } finally {
      reply.clear();
    }
  }

  Future<void> _choose() => _run((epoch) async {
    final limits = await _report(
      _ledger.service.core({'kind': 'csvInputLimits'}, Uint8List(0)),
    );
    _requireCurrent(epoch);
    final limit = limits['maxBytes'];
    if (limit is! int || limit <= 0) {
      throw const BootstrapFailure('invalid_response');
    }
    _file?.fillRange(0, _file!.length, 0);
    _file = null;
    String? token;
    try {
      _picking = true;
      token = await archivePicker.invokeMethod<String>('chooseCsv');
      if (_current(epoch) && !_foreground) {
        _resume = Completer<void>();
        await _resume!.future;
      }
      _requireCurrent(epoch);
      if (token == null) return;
      _picking = false;
      final bytes = await csvInput.invokeMethod<Uint8List>('read', {
        'token': token,
        'limit': limit,
      });
      if (!_current(epoch) || bytes == null || bytes.length > limit) {
        _requireCurrent(epoch);
        throw const BootstrapFailure('invalid_response');
      }
      // 平台通道可能返回只读视图。页面只清理自己持有的可写副本。
      _file = Uint8List.fromList(bytes);
      token = null;
    } finally {
      _picking = false;
      if (token != null) {
        await archivePicker.invokeMethod<void>('discardCsv', {'token': token});
      }
    }
  });

  Future<Map<String, dynamic>> _shape({List<String?>? fields}) => _report(
    _ledger.service.core({
      'kind': 'inspectCsvInput',
      'has_header': _header,
      'fields': ?fields,
    }, Uint8List.fromList(_file!)),
  );

  Future<void> _inspect() => _run((epoch) async {
    final shape = await _shape();
    _requireCurrent(epoch);
    final count = shape['columnCount'] as int;
    _columns = shape['header'] == null
        ? null
        : List<String>.from(shape['header']);
    _fields = List<String?>.filled(count, null);
    _hadBom = shape['hadBom'] == true;
    _step = _Step.columns;
  });

  Future<void> _inspectBindings() => _run((epoch) async {
    final shape = await _shape(fields: _fields);
    _requireCurrent(epoch);
    final labels = shape['labels'] as Map;
    _bindings = [
      _Bindings('交易类型', List<String>.from(labels['kinds'])),
      _Bindings('账户', List<String>.from(labels['accounts'])),
      _Bindings('分类', List<String>.from(labels['categories'])),
    ];
    _step = _Step.authorize;
  });

  void _editColumns() {
    _credential.clear();
    setState(() {
      _message = null;
      _sequence = null;
      _accounts = {};
      _categories = {};
      _bindings = [];
      _step = _Step.columns;
    });
  }

  Future<Uint8List> _authenticate(int epoch) async {
    FocusManager.instance.primaryFocus?.unfocus();
    final selection = _selection;
    if (selection == null) {
      final bytes = Uint8List.fromList(utf8.encode(_credential.text));
      _credential.clear();
      return bytes;
    }
    _authenticating = true;
    try {
      final bytes = await _ledger.service.platform.read(
        selection.candidate,
        selection.generation,
      );
      if (!_current(epoch)) {
        bytes.fillRange(0, bytes.length, 0);
        _requireCurrent(epoch);
      }
      return bytes;
    } finally {
      _authenticating = false;
    }
  }

  Future<Map<String, dynamic>> _selectedReport(
    ActiveRestoreSelection selection,
    Map<String, Object?> action,
    Uint8List input,
  ) async {
    final report = await _report(_ledger.service.core(action, input));
    if (!selection.matches(report)) {
      throw const BootstrapFailure('selection_changed');
    }
    return report;
  }

  Future<void> _readReferences() => _run((epoch) async {
    final input = await _authenticate(epoch);
    try {
      final selection = _selection;
      final report = selection == null
          ? await _report(
              _ledger.csvReferences(widget.location.identity!, _unlock, input),
            )
          : await _selectedReport(
              selection,
              selection.action({'kind': 'csvReferences'}),
              input,
            );
      _requireCurrent(epoch);
      final references = report['references'] as Map;
      _sequence = references['sequence'] as int;
      _accounts = _referenceLabels(references['accounts'] as List);
      _categories = _referenceLabels(references['categories'] as List);
      _step = _Step.bindings;
    } finally {
      input.fillRange(0, input.length, 0);
    }
  });

  Future<void> _preview({bool register = false}) => _run((epoch) async {
    final credential = await _authenticate(epoch);
    try {
      _requireCurrent(epoch);
      final file = _file!;
      final mapping = <String, Object?>{
        'hasHeader': _header,
        'fields': _fields,
        'kinds': _bindings[0].selected,
        'accounts': _bindings[1].selected,
        'categories': _bindings[2].selected,
      };
      final choices = utf8.encode(
        jsonEncode(
          _importing
              ? {
                  'choices': mapping,
                  'namespace': _namespace.text,
                  if (register) 'decisions': _decisions,
                }
              : mapping,
        ),
      );
      final input = Uint8List(credential.length + file.length + choices.length)
        ..setAll(0, credential)
        ..setAll(credential.length, file)
        ..setAll(credential.length + file.length, choices);
      choices.fillRange(0, choices.length, 0);
      try {
        final request = <String, Object?>{
          'sequence': _sequence!,
          'credential_bytes': credential.length,
          'file_bytes': file.length,
        };
        final selection = _selection;
        if (_importing && !register) {
          final random = Random.secure();
          _task = List.generate(
            16,
            (_) => random.nextInt(256).toRadixString(16).padLeft(2, '0'),
          ).join();
        }
        final operation = <String, Object?>{
          'kind': register ? 'register' : 'review',
          'preview': request,
          'task': _task,
          'target': widget.importTarget,
          if (_importing) 'batch_size': int.parse(_batch.text),
          if (register) 'proof': _proof,
        };
        final Map<String, dynamic> report;
        if (selection != null) {
          final action = _importing
              ? {'kind': 'csvImport', 'operation': operation}
              : {'kind': 'previewCsv', 'preview': request};
          report = await _selectedReport(
            selection,
            selection.action(action),
            input,
          );
        } else if (_importing) {
          report = await _report(
            _ledger.csvImport(
              widget.location.identity!,
              _unlock,
              operation,
              input,
            ),
          );
        } else {
          report = await _report(
            _ledger.previewCsv(
              widget.location.identity!,
              _unlock,
              request,
              input,
            ),
          );
        }
        _requireCurrent(epoch);
        if (register) {
          final task = report['task'] as Map;
          if (task['targetId'] != widget.importTarget || task['id'] != _task) {
            throw const BootstrapFailure('invalid_response');
          }
          if (mounted) Navigator.of(context).pop(_task);
          return;
        }
        if (_importing) {
          if (report['target'] != widget.importTarget ||
              report['proof'] is! String) {
            throw const BootstrapFailure('invalid_response');
          }
          _proof = report['proof'] as String;
          _previous = List<Map<String, dynamic>>.from(report['previousTasks']);
          if (selection != null) {
            _inherited = List<Map<String, dynamic>>.from(
              report['inheritedTasks'],
            );
            _mappingFingerprint = report['mappingFingerprint'] as String;
          }
        }
        final preview = report['csvPreview'] as Map;
        if (preview['sequence'] != request['sequence']) {
          throw const BootstrapFailure('invalid_response');
        }
        _rows = List<Map<String, dynamic>>.from(preview['rows']);
        _decisions = List.filled(_rows.length, null);
        _step = _Step.result;
      } finally {
        input.fillRange(0, input.length, 0);
      }
    } finally {
      credential.fillRange(0, credential.length, 0);
    }
  });

  Widget _choice(
    String label,
    String? value,
    Map<String, String> options,
    ValueChanged<String?> change,
  ) => Padding(
    padding: const EdgeInsets.only(bottom: 12),
    child: DropdownButtonFormField<String>(
      key: ValueKey(label),
      isExpanded: true,
      initialValue: value,
      decoration: InputDecoration(
        label: Text(label, maxLines: 1, overflow: TextOverflow.ellipsis),
      ),
      items: [
        for (final entry in options.entries)
          DropdownMenuItem(
            value: entry.key,
            child: Text(entry.value, overflow: TextOverflow.ellipsis),
          ),
      ],
      onChanged: _busy ? null : (value) => setState(() => change(value)),
    ),
  );

  Widget _inheritedTask(Map<String, dynamic> task) {
    final mapping = task['mapping'] as Map;
    final range = task['processedRange'] as Map?;
    final progress = range == null
        ? '尚无已处理记录'
        : '已处理第 ${range['firstRecord']}–${range['lastRecord']} 条';
    final same = task['mappingFingerprint'] == _mappingFingerprint;
    return ExpansionTile(
      title: Text('继承任务 ${task['taskId']}'),
      subtitle: Text(
        '$progress，共 ${task['total']} 条 · ${same ? '与当前映射一致' : '与当前映射不同'}',
      ),
      children: [
        ListTile(
          title: Text('来源命名空间 ${mapping['sourceNamespace']}'),
          subtitle: Text(
            (mapping['fields'] as List).indexed
                .map((column) => '第 ${column.$1 + 1} 列 ${_roles[column.$2]}')
                .join('、'),
          ),
        ),
        for (final (field, names) in [
          ('kinds', _kinds),
          ('accounts', _accounts),
          ('categories', _categories),
        ])
          for (final entry in (mapping[field] as Map).entries)
            ListTile(
              title: Text(
                '${entry.key} → ${names[entry.value] ?? entry.value}',
              ),
            ),
      ],
    );
  }

  List<Widget> _authentication(String action, VoidCallback onPressed) => [
    if (_selection == null) ...[
      TextField(
        controller: _credential,
        enabled: !_busy,
        obscureText: true,
        autocorrect: false,
        enableSuggestions: false,
        enableIMEPersonalizedLearning: false,
        onChanged: (_) => setState(() {}),
        decoration: InputDecoration(
          labelText: _unlock == LedgerUnlock.password ? '本地口令' : '恢复材料',
        ),
      ),
      TextButton(
        onPressed: _busy
            ? null
            : () => setState(() {
                _credential.clear();
                _unlock = _unlock == LedgerUnlock.password
                    ? LedgerUnlock.recovery
                    : LedgerUnlock.password;
              }),
        child: Text(_unlock == LedgerUnlock.password ? '使用恢复材料' : '使用本地口令'),
      ),
    ],
    FilledButton(
      onPressed: _busy || (_selection == null && _credential.text.isEmpty)
          ? null
          : onPressed,
      child: Text(action),
    ),
  ];

  Map<String, String> _referenceLabels(List raw) {
    final references = {
      for (final row in raw.cast<Map>())
        row['id'] as String: row['name'] as String,
    };
    final counts = <String, int>{};
    for (final name in references.values) {
      counts.update(name, (count) => count + 1, ifAbsent: () => 1);
    }
    return {
      for (final entry in references.entries)
        entry.key: counts[entry.value] == 1
            ? entry.value
            : '${entry.value} · ${entry.key}',
    };
  }

  Widget _row(Map<String, dynamic> row, List<Map<String, String>> options) {
    final event = row['event'] as Map?;
    final errors = (row['errors'] as List).cast<Map>();
    final source = switch (row['source']) {
      'repeated' => '文件内重复，首条是第 ${row['firstRecord']} 条',
      'conflict' => '文件内来源 ID 冲突',
      'imported' => '该来源已导入，需跳过',
      _ => null,
    };
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 12),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(
            '第 ${row['record']} 条',
            style: Theme.of(context).textTheme.titleSmall,
          ),
          if (event != null) ...[
            Text(
              '${event['businessDate']} · ${_kinds[event['kind']]} · ${restoredMoney(event['amountMinor'])}',
            ),
            if (event['kind'] == 'transfer')
              Text(
                '${options[1][event['fromAccountId']] ?? '转出账户不可用'} → ${options[1][event['toAccountId']] ?? '转入账户不可用'}',
              )
            else
              Text(
                '${options[1][event['accountId']] ?? '账户不可用'} · ${options[2][event['categoryId']] ?? '分类不可用'}',
              ),
          ],
          if (_importing && row['sourceId'] != null)
            Text("来源 ID · ${row['sourceId']}"),
          if (_importing && (row['note'] as String? ?? '').isNotEmpty)
            Text("备注 · ${row['note']}"),
          if (source != null) Text(source),
          if (_importing) ...[
            const SizedBox(height: 12),
            _choice(
              '第 ${row['record']} 条决定',
              _decisions[(row['record'] as int) - 1],
              {
                if (errors.isEmpty && row['source'] != 'imported')
                  'import': '导入',
                'skip': '跳过',
              },
              (value) => _decisions[(row['record'] as int) - 1] = value,
            ),
          ],
          for (final error in errors)
            Text(
              error['message'] as String,
              style: TextStyle(color: Theme.of(context).colorScheme.error),
            ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final options = [_kinds, _accounts, _categories];
    final bindingOrder = [
      for (final (group, binding) in _bindings.indexed)
        for (var index = 0; index < binding.sources.length; index++)
          (group, index),
    ];
    final editColumns = TextButton(
      onPressed: _busy ? null : _editColumns,
      child: const Text('返回列映射'),
    );
    final head = <Widget>[
      if (_message case final message?)
        Semantics(liveRegion: true, child: Text(message)),
      if (_busy) ...[
        const LinearProgressIndicator(),
        TextButton(onPressed: _stop, child: const Text('停止预览')),
      ],
      switch (_step) {
        _Step.file => const Text('选择 UTF-8 逗号分隔的 CSV 文件，最多 1 MiB。'),
        _Step.columns => const Text('为每一列选择用途。无关列可明确忽略。'),
        _Step.authorize => const Text('解锁当前账簿以读取可映射的账户和分类。'),
        _Step.bindings => const Text('将来源值对应到交易类型、已有账户和分类。留空的映射会列入逐行错误。'),
        _Step.result => Text(
          '共 ${_rows.length} 条，${_rows.where((row) => (row['errors'] as List).isNotEmpty).length} 条有错误。预览未写入账簿。',
        ),
      },
      if (_step == _Step.result && _importing) ...[
        SelectableText('本次任务 $_task'),
        Text('来源：${_namespace.text} · 每批 ${_batch.text} 条'),
        for (final task in _previous)
          Text(
            '此文件已有任务 ${task['id']}，已导入 ${task['imported']}，已跳过 ${task['skipped']}，共 ${task['total']} 条。已处理范围为前 ${(task['nextRecord'] as int) - 1} 条。',
          ),
        for (final task in _inherited) _inheritedTask(task),
        TextButton(
          onPressed: _busy
              ? null
              : () => setState(() {
                  _decisions = [
                    for (final row in _rows)
                      if ((row['errors'] as List).isEmpty &&
                          row['source'] != 'imported' &&
                          (row['source'] != 'repeated' ||
                              row['firstRecord'] == row['record']))
                        'import'
                      else
                        'skip',
                  ];
                }),
          child: const Text('选中可导入的首条记录，其余跳过'),
        ),
        Text(
          '已选导入 ${_decisions.where((d) => d == 'import').length} 条，跳过 ${_decisions.where((d) => d == 'skip').length} 条。',
        ),
        if (!_decisions.contains(null))
          ..._authentication('确认并登记任务', () => _preview(register: true)),
      ],
      if (_step == _Step.result)
        OutlinedButton(
          onPressed: _busy
              ? null
              : () => setState(() {
                  _proof = null;
                  _decisions = [];
                  _previous = [];
                  _inherited = [];
                  _mappingFingerprint = null;
                  _rows = [];
                  _step = _Step.bindings;
                }),
          child: const Text('返回映射'),
        ),
    ];
    final tail = switch (_step) {
      _Step.file => <Widget>[
        OutlinedButton(
          onPressed: _busy ? null : _choose,
          child: Text(_file == null ? '选择 CSV 文件' : '重新选择 CSV 文件'),
        ),
        if (_file != null) ...[
          SwitchListTile(
            title: const Text('首行是表头'),
            value: _header,
            onChanged: _busy
                ? null
                : (value) => setState(() => _header = value),
          ),
          FilledButton(
            onPressed: _busy ? null : _inspect,
            child: const Text('读取表列'),
          ),
        ],
      ],
      _Step.columns => <Widget>[
        if (_hadBom) const Text('已识别 UTF-8 BOM。'),
        FilledButton(
          onPressed: _busy || _fields.contains(null) ? null : _inspectBindings,
          child: const Text('核对来源值'),
        ),
        TextButton(
          onPressed: _busy ? null : () => setState(() => _step = _Step.file),
          child: const Text('返回文件选项'),
        ),
      ],
      _Step.authorize => <Widget>[
        ..._authentication('核对已有账户和分类', _readReferences),
        editColumns,
      ],
      _Step.bindings => <Widget>[
        if (_importing) ...[
          TextField(
            controller: _namespace,
            enabled: !_busy,
            autocorrect: false,
            onChanged: (_) => setState(() {}),
            decoration: const InputDecoration(
              labelText: '来源命名空间',
              helperText: '同一来源使用同一标识，如 bank-a，仅限字母、数字、点、横线或下划线。',
              helperMaxLines: 3,
            ),
          ),
          TextField(
            controller: _batch,
            enabled: !_busy,
            keyboardType: TextInputType.number,
            onChanged: (_) => setState(() {}),
            decoration: const InputDecoration(labelText: '每批条数（1–100）'),
          ),
        ],
        if (!_importing ||
            (RegExp(r'^[a-zA-Z0-9._-]{1,128}$').hasMatch(_namespace.text) &&
                (int.tryParse(_batch.text) ?? 0) >= 1 &&
                (int.tryParse(_batch.text) ?? 101) <= 100))
          ..._authentication(
            _importing ? '核对导入计划' : '生成只读预览',
            () => _preview(),
          ),
        editColumns,
      ],
      _Step.result => <Widget>[],
    };
    final length = switch (_step) {
      _Step.columns => _fields.length,
      _Step.bindings => bindingOrder.length,
      _Step.result => _rows.length,
      _ => 0,
    };
    return Scaffold(
      appBar: AppBar(title: Text(_importing ? '新建 CSV 导入任务' : 'CSV 导入预览')),
      body: SafeArea(
        child: ListView.builder(
          key: ValueKey(_step),
          padding: const EdgeInsets.all(20),
          itemCount: head.length + length + tail.length,
          itemBuilder: (_, position) {
            if (position < head.length) return head[position];
            final index = position - head.length;
            if (index >= length) return tail[index - length];
            if (_step == _Step.columns) {
              final header = _columns == null ? '' : ' · ${_columns![index]}';
              return _choice(
                '第 ${index + 1} 列$header',
                _fields[index],
                _roles,
                (value) => _fields[index] = value,
              );
            }
            if (_step == _Step.bindings) {
              final (group, source) = bindingOrder[index];
              final binding = _bindings[group];
              return _choice(
                '${binding.section} · ${binding.sources[source]}',
                binding.selected[source] ?? '',
                {'': '未映射', ...options[group]},
                (value) =>
                    binding.selected[source] = value == '' ? null : value,
              );
            }
            return _row(_rows[index], options);
          },
        ),
      ),
    );
  }
}
