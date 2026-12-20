import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/material.dart';

import 'src/bootstrap.dart';
import 'src/csv_preview_page.dart';
import 'src/csv_tasks_page.dart';
import 'src/internal_ledger.dart';
import 'src/local_book.dart';
import 'src/monthly_summary.dart';
import 'src/archive_download.dart';
import 'src/restore_page.dart';
import 'src/restore_switch_page.dart';

class InternalLedgerApp extends StatelessWidget {
  const InternalLedgerApp({
    super.key,
    this.platform = const SystemProtection(),
  });

  final SystemProtection platform;

  @override
  Widget build(BuildContext context) => MaterialApp(
    title: '萝卜账簿',
    theme: ThemeData(
      colorScheme: ColorScheme.fromSeed(seedColor: const Color(0xff435c74)),
      inputDecorationTheme: const InputDecorationTheme(
        border: OutlineInputBorder(),
      ),
    ),
    home: _LedgerPage(platform),
  );
}

class _LedgerPage extends StatefulWidget {
  const _LedgerPage(this.platform);
  final SystemProtection platform;

  @override
  State<_LedgerPage> createState() => _LedgerPageState();
}

class _LedgerPageState extends State<_LedgerPage> with WidgetsBindingObserver {
  final _input = TextEditingController();
  InternalLedger? _ledger;
  InternalLedgerLocation? _location;
  bool _deviceAuthentication = false;
  bool _busy = true;
  LocalBook? _book;
  bool _pendingConfirmation = false;
  bool _reissuing = false;
  LedgerUnlock _method = LedgerUnlock.password;
  Uint8List? _issued;
  String? _message;
  int _epoch = 0;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _load();
  }

  Future<void> _load() async {
    try {
      final ledger = await InternalLedger.open(widget.platform);
      final location = await ledger.locate();
      final capabilities = await widget.platform.capabilities();
      if (!mounted) return;
      setState(() {
        _ledger = ledger;
        _location = location;
        if (location.selection != null) _book = null;
        _deviceAuthentication = capabilities['supported'] == true;
        _message = null;
        _busy = false;
      });
    } catch (error) {
      if (mounted) {
        setState(() {
          _location = null;
          _book = null;
          _message = _explain(error);
          _busy = false;
        });
      }
    }
  }

  String _explain(Object error) => switch (error) {
    BootstrapFailure(code: 'authentication_failed') =>
      '口令或恢复材料不正确，也可能是封装损坏。原账簿已保留。',
    BootstrapFailure(code: 'invalid_recovery') => '恢复材料格式或校验有误，请检查后重试。',
    BootstrapFailure(code: 'invalid_archive_password') =>
      '请使用与解锁材料不同的归档口令，长度为 1–80 个 UTF-8 字节。',
    BootstrapFailure(code: 'archive_already_exists') => '这个归档名已存在，请选择新文件名。',
    BootstrapFailure(code: 'archive_downloads_unavailable') =>
      '下载归档需要 Android 10 或以上。',
    BootstrapFailure(code: 'archive_publish_uncertain') =>
      '归档发布结果未定，请先在 Download/RadishLedger 核对文件。',
    BootstrapFailure(code: 'archive_cleanup_failed') => '归档清理未完成，请保留现场核对。',
    BootstrapFailure(code: 'archive_download_io' || 'archive_file_mismatch') =>
      '下载目录写入或回读核对失败，已有归档和账簿已保留。',
    BootstrapFailure(code: 'invalid_password') => '请输入有效的本地口令。',
    BootstrapFailure(code: 'vault_busy' || 'kdf_busy') => '上次操作尚未结束，请稍后重试。',
    BootstrapFailure(code: 'already_exists' || 'selection_changed') =>
      '账簿已存在或身份有变化，请重新核对原账簿。',
    BootstrapFailure(
      code: 'bootstrap_publish_uncertain' || 'invalid_response',
    ) =>
      '结果未定，请重新核对原账簿。',
    BootstrapFailure(code: 'local_save_uncertain') => '保存结果未定，请重新打开账簿核对上次保存。',
    BootstrapFailure(code: 'stale_month_summary') => '查询期间账务已变化。请重新解锁核对月汇总。',
    BootstrapFailure(code: 'stale_month_category_page') =>
      '查询期间账务已变化。请重新解锁核对月汇总和分类明细。',
    BootstrapFailure(code: 'stale_entry_page') => '翻页期间流水已变化。请重新解锁，从第一页核对。',
    BootstrapFailure(code: 'stale_observation') => '账户余额可能已变化。请重新解锁并核对流水。',
    BootstrapFailure(code: 'adjustment_conflict') =>
      '账户存在未解决的流水冲突。请先核对，暂时无法对账或修改期初。',
    BootstrapFailure(code: 'invalid_opening' || 'opening_unavailable') =>
      '无法核对原期初。请重新打开账簿查看。',
    BootstrapFailure(code: 'stale_reference' || 'archived_reference') =>
      '账户或分类已变化。请重新解锁并核对名称和归档状态。',
    BootstrapFailure(code: 'stale_revision') => '这笔流水已变化。请重新解锁并核对最新记录。',
    BootstrapFailure(code: 'stale_candidates') => '这笔流水存在冲突。请重新解锁核对，本次操作未提交。',
    BootstrapFailure(
      code: 'missing_database' ||
          'unexpected_database' ||
          'storage_error' ||
          'invalid_bootstrap' ||
          'bootstrap_io' ||
          'foreign_directory',
    ) =>
      '原账簿或创建材料不完整、损坏或不可读。文件已保留，请重新核对。',
    BootstrapFailure(message: final message?) => message,
    BootstrapFailure(code: final code) => '操作未完成（$code）。请重新核对。',
    _ => '无法核对本地账簿，请重试。',
  };

  void _clearIssued() {
    final bytes = _issued;
    bytes?.fillRange(0, bytes.length, 0);
    _issued = null;
  }

  void _lock() {
    _epoch++;
    _input.clear();
    _clearIssued();
    FocusManager.instance.primaryFocus?.unfocus();
    setState(() {
      _book = null;
      _pendingConfirmation = false;
      _reissuing = false;
      _method = LedgerUnlock.password;
      _message = _busy ? '已停止等待，核心结束后会核对原账簿。' : null;
    });
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state != AppLifecycleState.resumed) _lock();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _clearIssued();
    _input.clear();
    _input.dispose();
    super.dispose();
  }

  Future<bool> _submit(
    Future<BootstrapResult> Function(Uint8List) action, {
    required bool canWrite,
    String? savedMessage,
    void Function(Map<String, dynamic>)? receiveQuery,
  }) async {
    if (_busy) return false;
    final saving = savedMessage != null;
    final epoch = ++_epoch;
    final input = Uint8List.fromList(utf8.encode(_input.text));
    _input.clear();
    FocusManager.instance.primaryFocus?.unfocus();
    setState(() {
      _message = null;
      _busy = true;
    });
    BootstrapResult? result;
    var accepted = false;
    var refreshSelection = false;
    try {
      result = await action(input);
      if (!mounted || epoch != _epoch) return false;
      if (receiveQuery != null) {
        if (result.report['ready'] != true || result.secret.isNotEmpty) {
          throw const BootstrapFailure('invalid_response');
        }
        receiveQuery(result.report);
        accepted = true;
        return true;
      }
      final identity = InternalLedger.identity(result.report);
      final ready = result.report['ready'] == true;
      final book = ready ? LocalBook.fromReport(result.report) : null;
      if (saving &&
          (book?.lastSaveCommitted != true || result.secret.isNotEmpty)) {
        throw const BootstrapFailure('invalid_response');
      }
      if (result.secret.isNotEmpty && result.secret.length != 80) {
        throw const BootstrapFailure('invalid_response');
      }
      final released = result.secret.isEmpty
          ? null
          : Uint8List.fromList(result.secret);
      setState(() {
        _location = (
          state: InternalLedgerState.registered,
          identity: identity,
          selection: null,
        );
        _book = book;
        _pendingConfirmation = !ready;
        _reissuing = false;
        if (released != null || ready) _clearIssued();
        _issued ??= released;
        if (saving) {
          _message = savedMessage;
        } else if (book?.lastSaveCommitted case final committed?) {
          _message = committed ? '最近核对的保存已提交。' : '最近核对的保存未提交，请核对流水后再试。';
        }
      });
      accepted = true;
    } catch (error) {
      if (mounted && epoch == _epoch) {
        refreshSelection =
            error is BootstrapFailure &&
            const {
              'selection_stale',
              'selection_uncertain',
              'selection_mismatch',
            }.contains(error.code);
        setState(() {
          final uncertain =
              saving &&
              (error is! BootstrapFailure ||
                  const {
                    'local_save_uncertain',
                    'bootstrap_publish_uncertain',
                    'internal_error',
                    'invalid_output',
                    'invalid_response',
                    'selection_changed',
                  }.contains(error.code));
          if (refreshSelection ||
              uncertain ||
              error is BootstrapFailure &&
                  (error.code == 'stale_revision' ||
                      error.code == 'stale_observation' ||
                      error.code == 'stale_reference' ||
                      error.code == 'archived_reference' ||
                      error.code == 'adjustment_conflict' ||
                      error.code == 'invalid_adjustment' ||
                      error.code == 'invalid_opening' ||
                      error.code == 'opening_unavailable' ||
                      error.code == 'stale_candidates' ||
                      error.code == 'stale_entry_page' ||
                      error.code == 'stale_month_summary' ||
                      error.code == 'stale_month_category_page' ||
                      receiveQuery != null &&
                          const {
                            'selection_changed',
                            'invalid_response',
                          }.contains(error.code))) {
            _book = null;
          }
          if (refreshSelection) {
            _pendingConfirmation = false;
            _reissuing = false;
            _clearIssued();
            _location = null;
          } else if (error is BootstrapFailure &&
              (error.code == 'bootstrap_publish_uncertain' ||
                  error.code == 'selection_changed' ||
                  error.code == 'invalid_response')) {
            _pendingConfirmation = false;
            _reissuing = false;
            _clearIssued();
            if (!canWrite) _location = null;
          }
          _message =
              uncertain &&
                  (error is! BootstrapFailure ||
                      error.code != 'selection_changed')
              ? _explain(const BootstrapFailure('local_save_uncertain'))
              : _explain(error);
        });
      }
    } finally {
      result?.clear();
      input.fillRange(0, input.length, 0);
      if ((refreshSelection ||
              (canWrite && !saving) ||
              (saving && _book == null) ||
              epoch != _epoch) &&
          !accepted &&
          mounted &&
          _ledger != null) {
        try {
          final location = await _ledger!.locate();
          final previous = _location?.identity;
          if (previous != null && previous != location.identity) {
            throw const BootstrapFailure('selection_changed');
          }
          if (mounted) setState(() => _location = location);
        } catch (error) {
          if (mounted) {
            setState(() {
              _location = null;
              _pendingConfirmation = false;
              _clearIssued();
              _message = _explain(error);
            });
          }
        }
      }
      if (mounted) setState(() => _busy = false);
    }
    return accepted;
  }

  void _retry() {
    setState(() {
      _message = null;
      _busy = true;
    });
    _load();
  }

  void _changeMethod() {
    _input.clear();
    setState(() {
      _message = null;
      if (_pendingConfirmation) {
        _reissuing = !_reissuing;
      } else {
        _method = _method == LedgerUnlock.password
            ? LedgerUnlock.recovery
            : LedgerUnlock.password;
      }
    });
  }

  Future<EntryPage?> _readEntries(
    LocalBook book,
    InternalLedger ledger,
    LedgerIdentity identity,
    int index, {
    EntryList list = EntryList.active,
  }) async {
    EntryPage? page;
    await _submit(
      (input) => ledger.readEntries(
        identity,
        _method,
        input,
        index: index,
        sequence: book.firstPage.sequence,
        list: list,
      ),
      canWrite: false,
      receiveQuery: (report) => page = book.readPage(report, index, list: list),
    );
    return page;
  }

  @override
  Widget build(BuildContext context) {
    final ledger = _ledger;
    final location = _location;
    final book = _book;
    return Scaffold(
      appBar: AppBar(title: const Text('萝卜账簿')),
      body: SafeArea(
        child: SingleChildScrollView(
          padding: const EdgeInsets.all(20),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              const Text('仅用于合成数据'),
              const SizedBox(height: 16),
              if (book != null &&
                  ledger != null &&
                  location?.identity != null) ...[
                Text('账簿已打开', style: Theme.of(context).textTheme.headlineSmall),
                const SizedBox(height: 16),
                FilledButton(onPressed: _lock, child: const Text('关闭账簿')),
              ],
              if (_busy) ...[
                const SizedBox(height: 12),
                const LinearProgressIndicator(semanticsLabel: '正在处理本地账簿'),
                if (_location != null)
                  TextButton(onPressed: _lock, child: const Text('停止等待')),
              ],
              if (book == null && _message != null) ...[
                const SizedBox(height: 12),
                Semantics(liveRegion: true, child: Text(_message!)),
              ],
              if (book != null && ledger != null && location?.identity != null)
                LocalBookPanel(
                  book: book,
                  unlock: _method,
                  credential: _input,
                  busy: _busy,
                  message: _message,
                  clearMessage: () => setState(() => _message = null),
                  readPage: (index) =>
                      _readEntries(book, ledger, location!.identity!, index),
                  readDeleted: (index, list) => _readEntries(
                    book,
                    ledger,
                    location!.identity!,
                    index,
                    list: list,
                  ),
                  previewAdjustment: (input) async {
                    AdjustmentPreview? preview;
                    await _submit(
                      (credential) => ledger.previewAdjustment(
                        location!.identity!,
                        _method,
                        credential,
                        input,
                      ),
                      canWrite: false,
                      receiveQuery: (report) =>
                          preview = book.checkAdjustment(report, input),
                    );
                    return preview;
                  },
                  previewOpening: (input) async {
                    OpeningPreview? preview;
                    await _submit(
                      (credential) => ledger.previewOpening(
                        location!.identity!,
                        _method,
                        credential,
                        input,
                      ),
                      canWrite: false,
                      receiveQuery: (report) =>
                          preview = book.checkOpening(report, input),
                    );
                    return preview;
                  },
                  readMonth: (month) async {
                    MonthlySummary? summary;
                    final sequence = book.firstPage.sequence;
                    await _submit(
                      (input) => ledger.readMonth(
                        location!.identity!,
                        _method,
                        input,
                        month: month,
                        sequence: sequence,
                      ),
                      canWrite: false,
                      receiveQuery: (report) => summary =
                          MonthlySummary.fromReport(report, month, sequence),
                    );
                    return summary;
                  },
                  readMonthCategory: book.ordinary
                      ? (month, category, index) async {
                          MonthlyCategoryPage? page;
                          final sequence = book.firstPage.sequence;
                          await _submit(
                            (input) => ledger.readMonthCategory(
                              location!.identity!,
                              _method,
                              input,
                              month: month,
                              categoryId: category.id,
                              index: index,
                              sequence: sequence,
                            ),
                            canWrite: false,
                            receiveQuery: (report) =>
                                page = book.readMonthCategory(
                                  report,
                                  month,
                                  category,
                                  index,
                                ),
                          );
                          return page;
                        }
                      : null,
                  openCsvImport: () async {
                    final original = location!;
                    _lock();
                    await Navigator.of(context).push<void>(
                      MaterialPageRoute(
                        builder: (_) =>
                            CsvTasksPage(ledger: ledger, location: original),
                      ),
                    );
                    if (mounted) await _load();
                  },
                  openCsvPreview: () => _openCsvPreview(ledger, location!),
                  export: (name, password) async {
                    String? actual;
                    await _submit(
                      (input) {
                        final epoch = _epoch;
                        return exportArchive(
                          directory: ledger.service.directory,
                          run: InternalLedger.run,
                          identity: location!.identity!,
                          unlock: _method.name,
                          name: name,
                          local: input,
                          password: password,
                          active: () => mounted && epoch == _epoch,
                        );
                      },
                      canWrite: false,
                      receiveQuery: (report) =>
                          actual = report['archiveName'] as String,
                    );
                    return actual;
                  },
                  save: (command) => _submit(
                    (input) => ledger.save(
                      location!.identity!,
                      _method,
                      input,
                      command,
                    ),
                    canWrite: true,
                    savedMessage: switch (command) {
                      {
                        'kind': 'changeReference',
                        'change': {'action': 'rename'},
                      } =>
                        '已改名，历史流水显示新名称。',
                      {
                        'kind': 'changeReference',
                        'change': {'action': 'archive'},
                      } =>
                        '已归档，历史流水和余额已保留。',
                      {
                        'kind': 'changeReference',
                        'change': {'action': 'reactivate'},
                      } =>
                        '已重新启用，可用于新流水。',
                      {'kind': 'reviseOpening'} => '已修改期初并重算余额，日常收支不变。',
                      {'kind': 'adjustment'} => '已保存固定差额，日常收支不变。',
                      {'kind': 'deleteEntry'} => '已删除这笔流水',
                      {'kind': 'restoreEntry'} => '已恢复这笔流水',
                      {'kind': 'transfer', 'change': {'action': 'delete'}} =>
                        '已删除整笔转账',
                      {'kind': 'transfer', 'change': {'action': 'restore'}} =>
                        '已恢复整笔转账',
                      _ => '已保存到本机',
                    },
                  ),
                )
              else if (ledger != null && location?.selection != null)
                FilledButton(
                  onPressed: _busy
                      ? null
                      : () => _openRecovery(ledger, selected: true),
                  child: Text(
                    location!.state == InternalLedgerState.selectedRestore
                        ? '打开恢复后的活动账簿'
                        : '核对活动切换结果',
                  ),
                )
              else if (ledger != null && location != null)
                ..._form(context, ledger, location)
              else if (!_busy)
                OutlinedButton(onPressed: _retry, child: const Text('重新核对')),
            ],
          ),
        ),
      ),
    );
  }

  Future<void> _openCsvPreview(
    InternalLedger ledger,
    InternalLedgerLocation location,
  ) async {
    _lock();
    await Navigator.of(context).push<void>(
      MaterialPageRoute(
        builder: (_) => CsvPreviewPage(ledger: ledger, location: location),
      ),
    );
    if (mounted) await _load();
  }

  Future<void> _openRecovery(
    InternalLedger ledger, {
    bool selected = false,
  }) async {
    _input.clear();
    await Navigator.of(context).push<void>(
      MaterialPageRoute(
        builder: (_) => selected
            ? RestoreSwitchPage(ledger: ledger)
            : RestorePage(
                ledger: ledger,
                protectionAvailable: _deviceAuthentication,
              ),
      ),
    );
    if (mounted) await _load();
  }

  List<Widget> _form(
    BuildContext context,
    InternalLedger ledger,
    InternalLedgerLocation location,
  ) {
    final empty = location.state == InternalLedgerState.empty;
    final initializing = location.state == InternalLedgerState.initializing;
    final recovery = _pendingConfirmation
        ? !_reissuing
        : _method == LedgerUnlock.recovery;
    final title = empty
        ? '创建本地账簿'
        : _pendingConfirmation
        ? '确认恢复材料'
        : initializing
        ? '继续创建账簿'
        : '解锁本地账簿';
    final identity = location.identity;
    final (label, action, canWrite) = empty
        ? (
            '创建账簿',
            (Uint8List input) => ledger.create(input, includeLedger: true),
            true,
          )
        : _pendingConfirmation
        ? _reissuing
              ? (
                  '重新生成恢复材料',
                  (Uint8List input) => ledger.reissue(identity!, input),
                  true,
                )
              : (
                  '确认已保存的恢复材料',
                  (Uint8List input) =>
                      ledger.confirm(identity!, input, includeLedger: true),
                  true,
                )
        : (
            initializing ? '继续创建' : '打开账簿',
            (Uint8List input) =>
                ledger.unlock(location, _method, input, includeLedger: true),
            initializing,
          );
    final issued = _issued;
    return [
      Text(title, style: Theme.of(context).textTheme.headlineSmall),
      if (!_deviceAuthentication && !empty && !_pendingConfirmation)
        const Text('设备认证不可用。可使用本地口令或独立恢复材料。'),
      if (_pendingConfirmation && issued != null && !_reissuing) ...[
        const SizedBox(height: 12),
        const Text('请离线保存这份恢复材料，再输入已保存的内容确认。'),
        SelectableText(
          utf8.decode(issued),
          style: const TextStyle(fontFamily: 'monospace'),
        ),
      ],
      if (_reissuing) const Text('重新生成后，上一份尚未确认的恢复材料失效。'),
      const SizedBox(height: 16),
      TextField(
        controller: _input,
        enabled: !_busy,
        obscureText: true,
        enableSuggestions: false,
        autocorrect: false,
        enableIMEPersonalizedLearning: false,
        decoration: InputDecoration(labelText: recovery ? '恢复材料' : '本地口令'),
      ),
      const SizedBox(height: 12),
      FilledButton(
        onPressed: _busy ? null : () => _submit(action, canWrite: canWrite),
        child: Text(label),
      ),
      if (!_pendingConfirmation && !initializing)
        OutlinedButton(
          onPressed: _busy ? null : () => _openRecovery(ledger),
          child: const Text('从加密归档恢复'),
        ),
      if (!empty)
        TextButton(
          onPressed: _busy ? null : _changeMethod,
          child: Text(
            _pendingConfirmation
                ? _reissuing
                      ? '返回确认恢复材料'
                      : '使用口令重新生成'
                : recovery
                ? '改用本地口令'
                : '改用恢复材料',
          ),
        ),
    ];
  }
}
