import 'dart:convert';
import 'dart:math';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'bootstrap.dart';
import 'internal_ledger.dart';
import 'restored_facts.dart' show restoredMoney;

class CsvUndoPage extends StatefulWidget {
  const CsvUndoPage({
    super.key,
    required this.ledger,
    required this.identity,
    required this.target,
    required this.importTask,
    required this.unlock,
  });

  final InternalLedger ledger;
  final LedgerIdentity identity;
  final String target;
  final String importTask;
  final LedgerUnlock unlock;

  @override
  State<CsvUndoPage> createState() => _CsvUndoPageState();
}

class _CsvUndoPageState extends State<CsvUndoPage> with WidgetsBindingObserver {
  final _secret = TextEditingController();
  final _batchSize = TextEditingController(text: '20');
  final _scroll = ScrollController();
  final _chosen = <int>{};
  late LedgerUnlock _unlock = widget.unlock;
  Map<String, dynamic>? _preview;
  Map<String, dynamic>? _taskPage;
  Map<String, dynamic>? _progress;
  Map<String, dynamic>? _receipt;
  int? _receiptFirst;
  int _epoch = 0;
  bool _busy = false;
  bool _staleBatch = false;
  String? _message;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state != AppLifecycleState.resumed &&
        state != AppLifecycleState.detached) {
      setState(() {
        _epoch++;
        _secret.clear();
        _clearResults();
        _message = null;
      });
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _secret.dispose();
    _batchSize.dispose();
    _scroll.dispose();
    super.dispose();
  }

  void _clearResults() {
    _chosen.clear();
    _preview = null;
    _taskPage = null;
    _progress = null;
    _receipt = null;
    _receiptFirst = null;
    _staleBatch = false;
  }

  Future<void> _query(
    Future<BootstrapResult> Function(Uint8List) call,
    void Function(Map<String, dynamic>) use, {
    bool write = false,
  }) async {
    if (_busy || _secret.text.isEmpty) return;
    final epoch = ++_epoch;
    final input = Uint8List.fromList(utf8.encode(_secret.text));
    _secret.clear();
    FocusScope.of(context).unfocus();
    setState(() {
      _busy = true;
      _message = null;
    });
    BootstrapResult? result;
    try {
      result = await call(input);
      if (!mounted || epoch != _epoch) return;
      result.requireSuccess();
      if (result.report['target'] != widget.target ||
          (result.report['importTask'] ?? result.report['task']) !=
              widget.importTask) {
        throw const BootstrapFailure('selection_changed');
      }
      use(result.report);
      if (_scroll.hasClients) _scroll.jumpTo(0);
    } catch (error) {
      if (!mounted || epoch != _epoch) return;
      final failure = error is BootstrapFailure ? error : null;
      if (failure?.code == 'csv_undo_stale') {
        _preview = null;
        _chosen.clear();
        _staleBatch = _progress != null;
      } else if (write || failure?.code == 'selection_changed') {
        _clearResults();
      }
      _message =
          failure?.message ?? (write ? '请重新核对已登记的撤销任务及回执。' : '无法核对撤销状态，请重新查询。');
    } finally {
      result?.clear();
      input.fillRange(0, input.length, 0);
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<BootstrapResult> _call(Map<String, Object?> op, Uint8List input) =>
      widget.ledger.csvUndo(
        widget.identity,
        _unlock,
        widget.target,
        widget.importTask,
        op,
        input,
      );

  Future<void> _readPreview({Map<String, dynamic>? cursor}) => _query(
    (input) => widget.ledger.previewCsvUndo(
      widget.identity,
      _unlock,
      widget.target,
      widget.importTask,
      input,
      cursor: cursor,
    ),
    (report) {
      final next = report['preview'] as Map<String, dynamic>;
      final previous = _preview?['observation'] as Map<String, dynamic>?;
      final observed = next['observation'] as Map<String, dynamic>;
      if (previous?['sequence'] != observed['sequence'] ||
          previous?['nextImportRecord'] != observed['nextImportRecord']) {
        _chosen.clear();
      }
      _taskPage = null;
      _progress = null;
      _receipt = null;
      _preview = next;
    },
  );

  Future<void> _readTasks({String? after}) => _query(
    (input) => _call({'kind': 'tasks', 'after': after}, input),
    (report) {
      _clearResults();
      _taskPage = report;
    },
  );

  void _showProgress(Map<String, dynamic> report) {
    _clearResults();
    _progress = report;
    _receipt = report['receipt'] as Map<String, dynamic>?;
  }

  Future<void> _register(int size) {
    final random = Random.secure();
    final id = List.generate(
      16,
      (_) => random.nextInt(256).toRadixString(16).padLeft(2, '0'),
    ).join();
    final records = _chosen.toList()..sort();
    final payload = utf8.encode(jsonEncode(records));
    final observed = _preview!['observation'];
    return _query(
      (input) async {
        final combined = Uint8List(input.length + payload.length)
          ..setAll(0, input)
          ..setAll(input.length, payload);
        try {
          return await _call({
            'kind': 'register',
            'undo': id,
            'batch_size': size,
            'observed': observed,
            'credential_bytes': input.length,
          }, combined);
        } finally {
          combined.fillRange(0, combined.length, 0);
        }
      },
      _showProgress,
      write: true,
    );
  }

  Future<void> _undoAction(
    String id,
    String kind, {
    bool? paused,
    int? first,
  }) => _query(
    (input) => _call({
      'kind': kind,
      'undo': id,
      'paused': ?paused,
      'first_ordinal': ?first,
    }, input),
    kind == 'receipt'
        ? (report) => _receipt = report['receipt'] as Map<String, dynamic>
        : _showProgress,
    write: kind == 'pause' || kind == 'publish',
  );

  String _recordList(Iterable<int> records) => records.join('、');

  Widget _previewRow(Map<String, dynamic> row, bool enabled) {
    final original = row['original'] as Map<String, dynamic>?;
    final record = row['record'] as int;
    final restriction = switch (row['restriction']) {
      null when row.containsKey('restriction') && original != null => '可撤销',
      'pending' => '尚未处理',
      'skipped' => '导入时已跳过',
      'changed_revision' => '账务已有后续修改',
      'conflict_candidates' => '有待处理的冲突候选',
      'dependent_history' => '存在后续修订记录',
      'deleted' => '该笔账务已删除',
      'already_undone' => '该笔账务已撤销',
      _ => '当前版本无法识别受限原因',
    };
    final kind = switch (original?['kind']) {
      'income' => '收入',
      'expense' => '支出',
      'transfer' => '转账',
      'refund' => '退款',
      _ => '其他交易',
    };
    final title = Text('第 $record 条 · $restriction');
    final detail = original == null
        ? null
        : Text(
            '${original['businessDate']} · $kind · ${restoredMoney(original['amountMinor'] as String)}',
          );
    if (restriction != '可撤销') {
      return ListTile(title: title, subtitle: detail);
    }
    return CheckboxListTile(
      value: _chosen.contains(record),
      onChanged: enabled
          ? (checked) => setState(() {
              if (checked == true) {
                _chosen.add(record);
              } else {
                _chosen.remove(record);
              }
            })
          : null,
      title: title,
      subtitle: detail,
    );
  }

  Iterable<Widget> _previewControls(
    Map<String, dynamic> page,
    bool authenticated,
  ) sync* {
    final next = page['next'] as Map<String, dynamic>?;
    final rows = (page['rows'] as List).cast<Map<String, dynamic>>();
    for (final row in rows) {
      yield _previewRow(row, !_busy);
    }
    if (next != null) {
      yield OutlinedButton(
        onPressed: authenticated ? () => _readPreview(cursor: next) : null,
        child: const Text('下一页记录'),
      );
    }
    if (rows.first['record'] != 1) {
      yield OutlinedButton(
        onPressed: authenticated ? _readPreview : null,
        child: const Text('返回第一页记录'),
      );
    }
    if (_chosen.isEmpty) return;
    yield Text('已选原 CSV 记录 ${_recordList(_chosen.toList()..sort())}');
    yield TextField(
      controller: _batchSize,
      enabled: !_busy,
      keyboardType: TextInputType.number,
      inputFormatters: [FilteringTextInputFormatter.digitsOnly],
      maxLength: 3,
      onChanged: (_) => setState(() {}),
      decoration: const InputDecoration(labelText: '每批记录数（1–100）'),
    );
    final size = int.tryParse(_batchSize.text);
    yield FilledButton(
      onPressed: authenticated && size != null && size >= 1 && size <= 100
          ? () => _register(size)
          : null,
      child: const Text('确认登记撤销任务'),
    );
  }

  String _stateLabel(Object? state) => switch (state) {
    'ready' => '待撤销',
    'complete' => '已完成',
    'cancelled' => '已暂停',
    _ => '状态无法识别',
  };

  Iterable<Widget> _progressControls(
    Map<String, dynamic> progress,
    bool authenticated,
  ) sync* {
    final task = progress['task'] as Map<String, dynamic>;
    final id = task['id'] as String;
    final state = task['state'];
    final batchSize = task['batchSize'] as int;
    final next = task['nextOrdinal'] as int;
    final records = (progress['nextRecords'] as List).cast<int>();
    yield SelectableText('撤销任务 $id');
    yield Text(
      '${_stateLabel(state)} · 已撤销 ${task['deleted']} / ${task['total']} 条',
    );
    if (records.isNotEmpty) {
      yield Text('下一批原 CSV 记录 ${_recordList(records)}');
    }
    if (state == 'ready') {
      yield FilledButton(
        onPressed: authenticated && !_staleBatch
            ? () => _undoAction(id, 'publish', first: next)
            : null,
        child: const Text('确认撤销本批'),
      );
      yield TextButton(
        onPressed: authenticated
            ? () => _undoAction(id, 'pause', paused: true)
            : null,
        child: const Text('暂停撤销任务'),
      );
    }
    if (state == 'cancelled') {
      yield OutlinedButton(
        onPressed: authenticated
            ? () => _undoAction(id, 'pause', paused: false)
            : null,
        child: const Text('继续撤销任务'),
      );
    }
    if (next > 1) {
      final first = _receiptFirst ?? 1;
      yield const Text('已撤销批次');
      yield DropdownButton<int>(
        value: first,
        items: [
          for (var start = 1; start < next; start += batchSize)
            DropdownMenuItem(value: start, child: Text('确认集合第 $start 条起')),
        ],
        onChanged: _busy
            ? null
            : (value) => setState(() => _receiptFirst = value),
      );
      yield OutlinedButton(
        onPressed: authenticated
            ? () => _undoAction(id, 'receipt', first: first)
            : null,
        child: const Text('核对原撤销回执'),
      );
    }
    if (_receipt case final receipt?) {
      final batch = receipt['batch'] as Map;
      final records = (receipt['records'] as List).cast<int>();
      final status = batch['replayed'] == true ? '已取回原撤销回执' : '已撤销本批';
      yield Semantics(
        liveRegion: true,
        child: Text('$status。原 CSV 记录 ${_recordList(records)}。'),
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final authenticated = !_busy && _secret.text.isNotEmpty;
    final taskPage = _taskPage;
    final preview = _preview;
    final progress = _progress;
    final tasks = (taskPage?['tasks'] as List?)?.cast<Map<String, dynamic>>();
    return Scaffold(
      appBar: AppBar(title: const Text('受限撤销')),
      body: SafeArea(
        child: ListView(
          controller: _scroll,
          padding: const EdgeInsets.all(20),
          children: [
            SelectableText('原导入任务 ${widget.importTask}'),
            if (_message != null)
              Semantics(liveRegion: true, child: Text(_message!)),
            if (_busy) const LinearProgressIndicator(),
            TextField(
              controller: _secret,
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
                      _secret.clear();
                      _unlock = _unlock == LedgerUnlock.password
                          ? LedgerUnlock.recovery
                          : LedgerUnlock.password;
                    }),
              child: Text(
                _unlock == LedgerUnlock.password ? '使用恢复材料' : '使用本地口令',
              ),
            ),
            OutlinedButton(
              onPressed: authenticated ? _readPreview : null,
              child: Text(preview == null ? '核对撤销预览' : '重新核对预览'),
            ),
            OutlinedButton(
              onPressed: authenticated ? _readTasks : null,
              child: const Text('核对已登记的撤销任务'),
            ),
            if (preview != null) ..._previewControls(preview, authenticated),
            if (progress != null) ..._progressControls(progress, authenticated),
            if (tasks != null) ...[
              if (tasks.isEmpty) const Text('原导入任务还没有撤销任务。'),
              for (final task in tasks)
                ListTile(
                  title: Text('撤销任务 ${task['id']}'),
                  subtitle: Text(
                    '${_stateLabel(task['state'])} · 已撤销 ${task['deleted']} / ${task['total']} 条',
                  ),
                  onTap: authenticated
                      ? () => _undoAction(task['id'] as String, 'progress')
                      : null,
                ),
              if (taskPage?['more'] == true)
                OutlinedButton(
                  onPressed: authenticated
                      ? () => _readTasks(after: tasks.last['id'] as String)
                      : null,
                  child: const Text('下一页撤销任务'),
                ),
            ],
          ],
        ),
      ),
    );
  }
}
