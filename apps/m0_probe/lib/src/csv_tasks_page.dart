import 'dart:async';
import 'dart:convert';
import 'dart:math';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'bootstrap.dart';
import 'bootstrap_selection.dart';
import 'csv_preview_page.dart';
import 'internal_ledger.dart';
import 'restore_archive.dart';
import 'restored_facts.dart' show restoredMoney;

class CsvTasksPage extends StatefulWidget {
  const CsvTasksPage({super.key, required this.ledger, required this.location});
  final InternalLedger ledger;
  final InternalLedgerLocation location;
  @override
  State<CsvTasksPage> createState() => _CsvTasksPageState();
}

class _CsvTasksPageState extends State<CsvTasksPage>
    with WidgetsBindingObserver {
  final _credential = TextEditingController();
  final _password = TextEditingController();
  final _scroll = ScrollController();
  LedgerUnlock _unlock = LedgerUnlock.password;
  int? _version;
  String? _target;
  List<Map<String, dynamic>> _tasks = [];
  String? _undoTask;
  Map<String, dynamic>? _undoPage;
  bool _more = false;
  bool _busy = false;
  bool _picking = false;
  bool _authenticating = false;
  bool _picked = false;
  int _epoch = 0;
  String? _message;
  LedgerIdentity get _identity => widget.location.identity!;
  ActiveRestoreSelection? get _selection => widget.location.selection;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state != AppLifecycleState.resumed &&
        state != AppLifecycleState.detached &&
        !_picking &&
        !(_authenticating && state == AppLifecycleState.inactive)) {
      setState(_lock);
    }
  }

  void _lock() {
    _epoch++;
    if (_authenticating) {
      _authenticating = false;
      unawaited(_cancelAuthentication());
    }
    _credential.clear();
    _password.clear();
    _picked = false;
    _target = null;
    _version = null;
    _tasks = [];
    _undoTask = null;
    _undoPage = null;
    _more = false;
    _message = null;
  }

  Future<void> _cancelAuthentication() async {
    try {
      await widget.ledger.service.platform.cancel();
    } catch (_) {
      if (mounted) setState(() => _message = '无法停止等待系统认证。');
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _lock();
    _credential.dispose();
    _password.dispose();
    _scroll.dispose();
    super.dispose();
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
    } catch (e) {
      if (mounted && epoch == _epoch) {
        _message = e is BootstrapFailure
            ? switch (e.code) {
                'user_cancelled' || 'interrupted' => '已取消本次认证。',
                _ => e.message ?? e.code,
              }
            : '无法完成操作，请重新核对原任务。';
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  void _check(int epoch) {
    if (!mounted || _epoch != epoch) {
      throw const BootstrapFailure('interrupted');
    }
  }

  Uint8List _take(TextEditingController field) {
    final bytes = Uint8List.fromList(utf8.encode(field.text));
    field.clear();
    return bytes;
  }

  Future<Map<String, dynamic>> _result(Future<BootstrapResult> future) async {
    final reply = await future;
    try {
      reply.requireSuccess();
      return reply.report;
    } finally {
      reply.clear();
    }
  }

  Future<Map<String, dynamic>> _call(
    Map<String, Object?> operation,
    Uint8List input,
  ) async {
    final selection = _selection;
    if (selection == null) {
      return _result(
        widget.ledger.csvImport(_identity, _unlock, operation, input),
      );
    }
    final report = await _result(
      widget.ledger.service.core(
        selection.action({'kind': 'csvImport', 'operation': operation}),
        input,
      ),
    );
    if (!selection.matches(report)) {
      throw const BootstrapFailure('selection_changed');
    }
    return report;
  }

  Future<Uint8List> _authenticate(ActiveRestoreSelection selection) async {
    _authenticating = true;
    try {
      return await widget.ledger.service.platform.read(
        selection.candidate,
        selection.generation,
      );
    } finally {
      _authenticating = false;
    }
  }

  Future<void> _load({bool next = false}) => _run((epoch) async {
    final selection = _selection;
    final input = selection == null
        ? _take(_credential)
        : await _authenticate(selection);
    try {
      _check(epoch);
      final report = selection == null
          ? await _result(
              widget.ledger.unlock(
                widget.location,
                _unlock,
                Uint8List.fromList(input),
                includeLedger: true,
              ),
            )
          : await _result(
              widget.ledger.service.core({
                'kind': 'openSelectedRestore',
                'candidate': selection.candidate,
                'selection': selection.id,
              }, Uint8List.fromList(input)),
            );
      _check(epoch);
      if (selection != null &&
          (!selection.matches(report) ||
              report['schemaVersion'] != 1008 ||
              !BootstrapSelection.validIdentity(report['csvTargetId']))) {
        throw const BootstrapFailure(
          'selection_changed',
          null,
          '活动账簿或导入目标已有变化，请重新打开账簿。',
        );
      }
      final version = report['schemaVersion'] as int;
      if (version != _version) {
        _picked = false;
        _password.clear();
      }
      _version = version;
      if (version == 1) return;
      final target = report['csvTargetId'] as String;
      final page = await _call({
        'kind': 'tasks',
        'target': target,
        if (next) 'after': _tasks.last['id'],
      }, input);
      _check(epoch);
      if (page['target'] != target) {
        throw const BootstrapFailure('csv_target_changed');
      }
      _target = target;
      // 新一页仅保留当前页，重新核对总是回到第一页。
      _tasks = List<Map<String, dynamic>>.from(page['tasks']);
      _more = page['more'] as bool;
    } catch (_) {
      if (selection != null && mounted && epoch == _epoch) {
        _target = null;
        _version = null;
        _tasks = [];
        _more = false;
      }
      rethrow;
    } finally {
      input.fillRange(0, input.length, 0);
    }
  });

  Future<void> _choose() => _run((epoch) async {
    _credential.clear();
    _password.clear();
    _picked = false;
    _picking = true;
    try {
      final selected = await archivePicker.invokeMethod<bool>('choose');
      _check(epoch);
      _picked = selected == true;
    } finally {
      _picking = false;
    }
  });

  Future<void> _upgrade() => _run((epoch) async {
    final installUndo = _version == 2;
    final originalTarget = _target;
    final local = _take(_credential);
    final password = _take(_password);
    RestoreArchive? copy;
    try {
      _picked = false;
      copy = await RestoreArchive.copySelection(widget.ledger);
      _check(epoch);
      if (installUndo) {
        // 先撤下旧任务。即使调用结果丢失，也从重新核对原账簿恢复。
        _version = null;
        _target = null;
        _tasks = [];
        _more = false;
      }
      final combined = Uint8List(local.length + password.length)
        ..setAll(0, local)
        ..setAll(local.length, password);
      final report = await _result(
        widget.ledger.upgradeCsv(
          _identity,
          _unlock,
          copy.directory,
          copy.stage,
          password.length,
          combined,
          installUndo: installUndo,
        ),
      );
      _check(epoch);
      final version = installUndo ? 3 : 2;
      final target = report['csvTargetId'];
      if (report['schemaVersion'] != version ||
          !BootstrapSelection.validIdentity(target) ||
          (installUndo && target != originalTarget)) {
        throw const BootstrapFailure('invalid_response');
      }
      if (installUndo) {
        _message = '账簿已升级到版本 3。请重新解锁，核对原任务与批次回执。';
        if (_scroll.hasClients) _scroll.jumpTo(0);
      } else {
        _version = version;
        _target = target as String;
        _message = '账簿已升级。';
      }
    } finally {
      local.fillRange(0, local.length, 0);
      password.fillRange(0, password.length, 0);
      await copy?.discard();
    }
  });

  Future<void> _previewUndo(String task, {Map<String, dynamic>? cursor}) =>
      _run((epoch) async {
        final target = _target!;
        final input = _take(_credential);
        try {
          final result = await _result(
            widget.ledger.previewCsvUndo(
              _identity,
              _unlock,
              target,
              task,
              input,
              cursor: cursor,
            ),
          );
          _check(epoch);
          if (result['target'] != target || result['task'] != task) {
            throw const BootstrapFailure('selection_changed');
          }
          _undoPage = result['preview'] as Map<String, dynamic>;
          _undoTask = task;
          if (_scroll.hasClients) _scroll.jumpTo(0);
        } on BootstrapFailure catch (error) {
          if (mounted &&
              epoch == _epoch &&
              (error.code == 'csv_undo_stale' ||
                  error.code == 'selection_changed' ||
                  error.code == 'csv_target_changed')) {
            _undoPage = null;
          }
          rethrow;
        } finally {
          input.fillRange(0, input.length, 0);
        }
      });

  Future<void> _change(
    Map<String, dynamic> task, {
    bool? paused,
    int? first,
  }) => _run((epoch) async {
    final selection = _selection;
    final id = task['id'];
    final target = _target!;
    final firstRecord = first ?? task['nextRecord'];
    final operation = <String, Object?>{
      'kind': paused == null ? 'publish' : 'pause',
      'target': target,
      'task': id,
      if (paused == null) 'first': firstRecord else 'paused': paused,
    };
    Uint8List? input;
    var submitted = false;
    try {
      input = selection == null
          ? _take(_credential)
          : await _authenticate(selection);
      _check(epoch);
      submitted = true;
      final result = await _call(operation, input);
      _check(epoch);
      final updated = result['task'] as Map<String, dynamic>;
      if (updated['id'] != id || updated['targetId'] != target) {
        throw const BootstrapFailure('selection_changed');
      }
      if (paused == null) {
        final receipt = result['batch'] as Map;
        if (receipt['firstRecord'] != firstRecord) {
          throw const BootstrapFailure('invalid_response');
        }
        final range = _recordRange(
          firstRecord as int,
          receipt['lastRecord'] as int,
        );
        final status = receipt['replayed'] == true ? '已取回原回执' : '已发布';
        _message =
            '$range$status。导入 ${receipt['imported']} 条，跳过 ${receipt['skipped']} 条。';
      } else if (selection != null) {
        _message = switch (updated['state']) {
          'cancelled' => '任务已暂停。已提交记录保留。',
          'ready' => '任务已恢复为就绪。请确认后发布下一批。',
          'complete' => '任务已全部处理。',
          _ => throw const BootstrapFailure('invalid_response'),
        };
      }
      _tasks = [
        for (final t in _tasks)
          if (t['id'] == id) updated else t,
      ];
    } catch (error) {
      if (mounted && epoch == _epoch) {
        _tasks = [];
        _target = null;
        _version = null;
        _more = false;
        if (selection != null &&
            submitted &&
            (error is! BootstrapFailure ||
                error.code == 'invalid_response' ||
                error.code == 'csv_batch_committed')) {
          throw BootstrapFailure(
            'csv_change_unconfirmed',
            null,
            paused == null
                ? '第 $firstRecord 条起的批次结果待核对。请重新核对原任务及该批回执。'
                : '任务状态待核对。请重新打开原任务查看暂停状态和下一批起点。',
          );
        }
      }
      rethrow;
    } finally {
      input?.fillRange(0, input.length, 0);
    }
  });

  String _recordRange(int first, int last) =>
      first == last ? '第 $first 条' : '第 $first–$last 条';

  Future<void> _reviewReceipt(Map<String, dynamic> task) async {
    final epoch = _epoch;
    final processed = (task['nextRecord'] as int) - 1;
    final batchSize = task['batchSize'] as int;
    final batchCount = (processed + batchSize - 1) ~/ batchSize;
    final first = await showModalBottomSheet<int>(
      context: context,
      useSafeArea: true,
      builder: (sheet) => Column(
        children: [
          const ListTile(title: Text('选择已处理的批次')),
          Expanded(
            child: ListView.builder(
              itemCount: batchCount,
              itemBuilder: (_, index) {
                final start = index * batchSize + 1;
                final end = min(start + batchSize - 1, processed);
                return ListTile(
                  title: Text(_recordRange(start, end)),
                  onTap: () => Navigator.pop(sheet, start),
                );
              },
            ),
          ),
        ],
      ),
    );
    if (mounted && epoch == _epoch && first != null) {
      await _change(task, first: first);
    }
  }

  Future<void> _newPlan() async {
    final target = _target!;
    setState(_lock);
    final registered = await Navigator.of(context).push<String>(
      MaterialPageRoute(
        builder: (_) => CsvPreviewPage(
          ledger: widget.ledger,
          location: widget.location,
          importTarget: target,
        ),
      ),
    );
    if (mounted) {
      setState(
        () => _message = registered == null
            ? '重新解锁可核对已登记任务及下一批起点。'
            : _selection == null
            ? '已登记任务 $registered。重新解锁后可发布第一批。'
            : '已登记任务 $registered。核对任务后可发布首批。',
      );
    }
  }

  Widget _secret(TextEditingController field, String label) => TextField(
    controller: field,
    enabled: !_busy,
    obscureText: true,
    autocorrect: false,
    enableSuggestions: false,
    enableIMEPersonalizedLearning: false,
    onChanged: (_) => setState(() {}),
    decoration: InputDecoration(labelText: label),
  );

  List<Widget> _taskActions(Map<String, dynamic> task, bool enabled) {
    final selected = _selection != null;
    final first = task['nextRecord'] as int;
    final batchSize = task['batchSize'] as int;
    final last = min(task['total'] as int, first + batchSize - 1);
    final state = task['state'];
    return [
      if ((selected || _version == 3) && first > 1)
        OutlinedButton(
          onPressed: enabled ? () => _reviewReceipt(task) : null,
          child: const Text('核对批次回执'),
        ),
      if (!selected && _version == 3)
        OutlinedButton(
          onPressed: enabled ? () => _previewUndo(task['id'] as String) : null,
          child: const Text('查看受限撤销预览'),
        ),
      if (state == 'complete')
        const Text('已全部处理')
      else
        Text('下一批从第 $first 条开始，每批最多 $batchSize 条。'),
      if (state == 'ready') ...[
        if (selected) Text('本批处理${_recordRange(first, last)}。'),
        FilledButton(
          onPressed: enabled ? () => _change(task) : null,
          child: Text(selected && first == 1 ? '发布首批' : '发布下一批'),
        ),
        TextButton(
          onPressed: enabled ? () => _change(task, paused: true) : null,
          child: const Text('暂停任务'),
        ),
      ] else if (state == 'cancelled') ...[
        if (selected) const Text('任务已暂停'),
        OutlinedButton(
          onPressed: enabled ? () => _change(task, paused: false) : null,
          child: const Text('继续已暂停任务'),
        ),
      ],
    ];
  }

  Widget _undoRecord(Map<String, dynamic> row) {
    final original = row['original'] as Map<String, dynamic>?;
    final restriction = switch (row['restriction']) {
      null => '可撤销',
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
    final detail = original == null
        ? null
        : '${original['businessDate']} · $kind · ${restoredMoney(original['amountMinor'] as String)}';
    return ListTile(
      contentPadding: EdgeInsets.zero,
      title: Text('第 ${row['record']} 条 · $restriction'),
      subtitle: detail == null ? null : Text(detail),
    );
  }

  List<Widget> _undoPreview(String task, bool enabled) {
    final page = _undoPage;
    final next = page?['next'] as Map<String, dynamic>?;
    return [
      OutlinedButton(
        onPressed: _busy
            ? null
            : () => setState(() {
                _credential.clear();
                _undoTask = null;
                _undoPage = null;
                _message = null;
              }),
        child: const Text('返回导入任务'),
      ),
      SelectableText('原任务 $task'),
      const Text('预览按原 CSV 记录号显示导入时的内容及当前撤销资格。'),
      if (page != null)
        for (final row in (page['rows'] as List).cast<Map<String, dynamic>>())
          _undoRecord(row),
      if (next != null)
        OutlinedButton(
          onPressed: enabled ? () => _previewUndo(task, cursor: next) : null,
          child: const Text('下一页记录'),
        ),
      OutlinedButton(
        onPressed: enabled ? () => _previewUndo(task) : null,
        child: const Text('重新核对预览'),
      ),
    ];
  }

  @override
  Widget build(BuildContext context) {
    final selected = _selection != null;
    final unlockedInput = !_busy && (selected || _credential.text.isNotEmpty);
    final undoTask = _undoTask;
    return Scaffold(
      appBar: AppBar(title: Text(undoTask == null ? 'CSV 导入任务' : '受限撤销预览')),
      body: SafeArea(
        child: ListView(
          controller: _scroll,
          padding: const EdgeInsets.all(20),
          children: [
            if (undoTask == null)
              const Text('内部验证仅使用合成 CSV。确认后，原文件内容会保存在本机加密账簿。'),
            if (_message != null)
              Semantics(liveRegion: true, child: Text(_message!)),
            if (_busy) const LinearProgressIndicator(),
            if (!selected) ...[
              _secret(
                _credential,
                _unlock == LedgerUnlock.password ? '本地口令' : '恢复材料',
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
                child: Text(
                  _unlock == LedgerUnlock.password ? '使用恢复材料' : '使用本地口令',
                ),
              ),
            ],
            if (undoTask != null)
              ..._undoPreview(undoTask, unlockedInput)
            else
              OutlinedButton(
                onPressed: unlockedInput ? () => _load() : null,
                child: const Text('核对账簿与任务'),
              ),
            if (!selected &&
                undoTask == null &&
                (_version == 1 || _version == 2)) ...[
              Text(
                _version == 1
                    ? '首次导入前，请先在账簿中保存独立加密归档，再选择该文件核对并升级。'
                    : '启用撤销预览需要将当前账簿从版本 2 升到版本 3。请先保存反映当前账簿和导入进度的独立加密归档。',
              ),
              OutlinedButton(
                onPressed: _busy ? null : _choose,
                child: Text(_picked ? '重新选择备份' : '选择升级前备份'),
              ),
              if (_picked) ...[
                _secret(_password, '独立归档口令'),
                FilledButton(
                  onPressed: unlockedInput && _password.text.isNotEmpty
                      ? _upgrade
                      : null,
                  child: Text(_version == 1 ? '核对备份并升级' : '核对备份并升到版本 3'),
                ),
              ],
            ],
            if (undoTask == null && _target != null) ...[
              FilledButton(
                onPressed: _busy ? null : _newPlan,
                child: const Text('新建 CSV 导入任务'),
              ),
              if (_tasks.isEmpty) const Text('当前页没有已登记任务。'),
              for (final task in _tasks) ...[
                const Divider(),
                SelectableText('任务 ${task['id']}'),
                Text(
                  '共 ${task['total']} 条 · 已导入 ${task['imported']} · 已跳过 ${task['skipped']}',
                ),
                ..._taskActions(task, unlockedInput),
              ],
              if (_more)
                OutlinedButton(
                  onPressed: unlockedInput ? () => _load(next: true) : null,
                  child: const Text('下一页任务'),
                ),
            ],
          ],
        ),
      ),
    );
  }
}
