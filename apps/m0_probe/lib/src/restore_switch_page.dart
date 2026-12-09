import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import 'archive_download.dart';
import 'archive_form.dart';
import 'bootstrap.dart';
import 'bootstrap_selection.dart';
import 'csv_preview_page.dart';
import 'csv_tasks_page.dart';
import 'internal_ledger.dart';
import 'local_book.dart';
import 'monthly_summary.dart';
import 'restore_archive.dart';
import 'restore_candidate.dart';
import 'restored_facts.dart';

class RestoreSwitchPage extends StatefulWidget {
  const RestoreSwitchPage({super.key, required this.ledger, this.reviewed});

  final InternalLedger ledger;
  final RestoreCandidate? reviewed;

  @override
  State<RestoreSwitchPage> createState() => _RestoreSwitchPageState();
}

class _SwitchPreview {
  _SwitchPreview(this.report, this.secret, this.unlock);

  final Map<String, dynamic> report;
  final Uint8List secret;
  final LedgerUnlock? unlock;

  void clear() => secret.fillRange(0, secret.length, 0);
}

class _RestoreSwitchPageState extends State<RestoreSwitchPage>
    with WidgetsBindingObserver {
  final _credential = TextEditingController();
  final _upgradePassword = TextEditingController();
  InternalLedgerLocation? _location;
  LedgerUnlock _unlock = LedgerUnlock.password;
  _SwitchPreview? _preview;
  Map<String, dynamic>? _opened;
  LocalBook? _book;
  int? _schemaVersion;
  bool _archiveReview = false;
  bool _choosingUpgradeBackup = false;
  bool _upgradeBackupPicked = false;
  bool _busy = false;
  bool _prompt = false;
  int _epoch = 0;
  String? _message;

  InternalLedger get _ledger => widget.ledger;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    unawaited(_run((_) async {}));
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed ||
        state == AppLifecycleState.detached ||
        _choosingUpgradeBackup ||
        (_prompt && state == AppLifecycleState.inactive)) {
      return;
    }
    _stop();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _epoch++;
    _preview?.clear();
    _credential.clear();
    _credential.dispose();
    _upgradePassword.clear();
    _upgradePassword.dispose();
    super.dispose();
  }

  void _stop() {
    _epoch++;
    _credential.clear();
    _preview?.clear();
    if (_prompt) {
      _prompt = false;
      unawaited(_cancelPrompt());
    }
    setState(() {
      _preview = null;
      _lockBook();
      _message = _busy ? '已停止等待。请核对实际活动账簿。' : null;
    });
  }

  void _lockBook() {
    _opened = null;
    _book = null;
    _schemaVersion = null;
    _archiveReview = false;
    _clearUpgradeInput();
  }

  void _clearUpgradeInput() {
    _upgradePassword.clear();
    _upgradeBackupPicked = false;
  }

  Future<void> _cancelPrompt() async {
    try {
      await _ledger.service.platform.cancel();
    } catch (error) {
      if (mounted) setState(() => _message = _explain(error));
    }
  }

  void _requireCurrent(int epoch) {
    if (!mounted || _epoch != epoch) {
      throw const BootstrapFailure('interrupted');
    }
  }

  String _explain(Object error) => switch (error) {
    BootstrapFailure(code: 'selection_stale') => '活动账簿或账务已有变化，请重新核对。',
    BootstrapFailure(code: 'selection_uncertain') => '切换结果待核对，请按当前选择重新解锁。',
    BootstrapFailure(code: 'local_save_uncertain') => '保存结果待核对，请重新解锁并查看流水。',
    BootstrapFailure(code: 'archived_operation') => '归档历史中的意图已保全。请重新录入这笔记录。',
    BootstrapFailure(
      code: 'stale_revision' ||
          'stale_candidates' ||
          'stale_entry_page' ||
          'stale_month_summary',
    ) =>
      '账务已有变化，请重新解锁核对。',
    BootstrapFailure(code: 'archive_publish_uncertain') =>
      '归档保存结果待核对，请查看 Download/RadishLedger。',
    BootstrapFailure(code: 'csv_upgrade_backup') =>
      '备份与当前账簿不匹配。请重新保存独立加密归档，再选择新备份。',
    BootstrapFailure(code: 'archive_unlock_failed') => '归档口令不正确或备份已损坏。',
    BootstrapFailure(code: 'invalid_archive_password') =>
      '归档口令需为 1–80 个 UTF-8 字节。',
    BootstrapFailure(
      code: 'csv_upgrade_uncertain' || 'csv_upgrade_committed',
    ) =>
      '请重新解锁活动账簿，核对 CSV 存储是否已升级。',
    BootstrapFailure(
      code: 'authentication_failed' || 'invalid_recovery' || 'invalid_password',
    ) =>
      '原账簿解锁材料无效，请检查后重试。',
    BootstrapFailure(
      code: 'authentication_unavailable' ||
          'item_missing' ||
          'material_missing' ||
          'item_invalidated',
    ) =>
      '当前系统保护不可用。原账簿、候选和归档保留。',
    BootstrapFailure(code: 'user_cancelled' || 'interrupted' || 'cancelled') =>
      '已停止设备认证，原材料保留。',
    BootstrapFailure(:final code) => '活动账簿操作未完成（$code），原材料保留。',
    _ => '无法核对活动账簿，原材料保留。',
  };

  Future<void> _run(Future<void> Function(int) action) async {
    if (_busy) return;
    final epoch = ++_epoch;
    setState(() {
      _busy = true;
      _message = null;
    });
    try {
      await action(epoch);
    } catch (error) {
      if (mounted && epoch == _epoch) _message = _explain(error);
    } finally {
      if (mounted) {
        try {
          final previous = _location?.selection;
          final location = await _ledger.locate();
          if (mounted) {
            _location = location;
            if (previous?.id != location.selection?.id ||
                previous?.candidate != location.selection?.candidate ||
                previous?.generation != location.selection?.generation) {
              _lockBook();
            }
          }
          if (_location?.selection != null) {
            _preview?.clear();
            _preview = null;
          }
        } catch (error) {
          _location = null;
          _lockBook();
          _message ??= _explain(error);
        }
      }
      if (mounted) setState(() => _busy = false);
    }
  }

  Uint8List _takeCredential() {
    final value = Uint8List.fromList(utf8.encode(_credential.text));
    _credential.clear();
    FocusManager.instance.primaryFocus?.unfocus();
    return value;
  }

  Future<Map<String, dynamic>> _core(
    Map<String, Object?> action,
    Uint8List input,
  ) async {
    final result = await _ledger.service.core(action, input);
    try {
      result.requireSuccess();
      return result.report;
    } finally {
      result.clear();
    }
  }

  Future<void> _review() => _run((epoch) async {
    final candidate = widget.reviewed!;
    final unlock = _location!.state == InternalLedgerState.empty
        ? null
        : _unlock;
    final old = _takeCredential();
    Uint8List? secret;
    Uint8List? merged;
    try {
      if (unlock != null && (old.isEmpty || old.length > 1024)) {
        throw const BootstrapFailure('invalid_password');
      }
      _prompt = true;
      secret = await candidate.authenticate(
        _ledger,
        () => _requireCurrent(epoch),
      );
      _prompt = false;
      _requireCurrent(epoch);
      merged = Uint8List(secret.length + old.length)
        ..setAll(0, secret)
        ..setAll(secret.length, old);
      final report = await _core({
        'kind': 'previewRestoreSwitch',
        'candidate': candidate.id,
        'original_unlock': unlock?.name,
      }, Uint8List.fromList(merged));
      _requireCurrent(epoch);
      if (report['candidate'] != candidate.id ||
          report['confirmation'] is! Map ||
          report['original'] is! Map ||
          report['activeQueueCount'] != 0) {
        throw const BootstrapFailure('invalid_response');
      }
      RestoreArchive.verifiedReport(report);
      _preview = _SwitchPreview(report, merged, unlock);
      merged = null;
    } finally {
      _prompt = false;
      old.fillRange(0, old.length, 0);
      if (secret != null) secret.fillRange(0, secret.length, 0);
      if (merged != null) merged.fillRange(0, merged.length, 0);
    }
  });

  Future<void> _confirm() => _run((epoch) async {
    final preview = _preview!;
    _preview = null;
    try {
      await _core({
        'kind': 'confirmRestoreSwitch',
        'candidate': widget.reviewed!.id,
        'original_unlock': preview.unlock?.name,
        'confirmation': preview.report['confirmation'],
      }, preview.secret);
      _requireCurrent(epoch);
      _message = '已切换活动账簿，请重新解锁核对。';
    } finally {
      preview.clear();
    }
  });

  Future<void> _resolveOriginal() => _run((epoch) async {
    final selection = _location!.selection!;
    final input = _takeCredential();
    try {
      await _core({
        'kind': 'resolveOriginalRestoreSwitch',
        'selection': selection.id,
        'original_unlock': selection.originalPresent ? _unlock.name : null,
      }, input);
      _requireCurrent(epoch);
      _message = '已核对原活动选择，候选账簿仍保留。';
    } finally {
      input.fillRange(0, input.length, 0);
    }
  });

  Future<Uint8List> _authenticate(
    ActiveRestoreSelection selection,
    int epoch,
  ) async {
    FocusManager.instance.primaryFocus?.unfocus();
    final platform = _ledger.service.platform;
    if ((await platform.capabilities())['supported'] != true) {
      throw const BootstrapFailure('authentication_unavailable');
    }
    _requireCurrent(epoch);
    _prompt = true;
    try {
      final secret = await platform.read(
        selection.candidate,
        selection.generation,
      );
      if (!mounted || _epoch != epoch) {
        secret.fillRange(0, secret.length, 0);
        throw const BootstrapFailure('interrupted');
      }
      return secret;
    } finally {
      _prompt = false;
    }
  }

  Future<void> _openSelected() => _run((epoch) async {
    _lockBook();
    final selection = _location!.selection!;
    final secret = await _authenticate(selection, epoch);
    try {
      final report = await _core({
        'kind': 'openSelectedRestore',
        'candidate': selection.candidate,
        'selection': selection.id,
      }, secret);
      _requireCurrent(epoch);
      final queued = report['activeQueueCount'];
      if (!selection.matches(report) || queued is! int || queued < 0) {
        throw const BootstrapFailure('invalid_response');
      }
      final schema = report['schemaVersion'];
      if ((schema != null && schema is! int) ||
          (schema == 1008 &&
              !BootstrapSelection.validIdentity(report['csvTargetId']))) {
        throw const BootstrapFailure('invalid_response');
      }
      final book = report['bookUnavailable'] == 'local_reference_limit'
          ? null
          : LocalBook.fromReport(report);
      _opened = RestoreArchive.verifiedReport(report);
      _book = book;
      _schemaVersion = schema as int?;
      if (report['lastSaveCommitted'] case final bool committed) {
        _message = committed ? '最近核对的保存已提交。' : '最近核对的保存未提交，请先核对流水。';
      }
    } finally {
      secret.fillRange(0, secret.length, 0);
    }
  });

  Future<void> _chooseUpgradeBackup() => _run((epoch) async {
    _clearUpgradeInput();
    _choosingUpgradeBackup = true;
    try {
      final picked = await archivePicker.invokeMethod<bool>('choose');
      _requireCurrent(epoch);
      _upgradeBackupPicked = picked == true;
    } finally {
      _choosingUpgradeBackup = false;
    }
  });

  Future<void> _upgradeSelected() => _run((epoch) async {
    final selection = _location!.selection!;
    final password = Uint8List.fromList(utf8.encode(_upgradePassword.text));
    _upgradePassword.clear();
    FocusManager.instance.primaryFocus?.unfocus();
    RestoreArchive? copy;
    Uint8List? protection;
    var submitted = false;
    try {
      if (password.isEmpty || password.length > 80) {
        throw const BootstrapFailure('invalid_archive_password');
      }
      _upgradeBackupPicked = false;
      copy = await RestoreArchive.copySelection(_ledger);
      _requireCurrent(epoch);
      protection = await _authenticate(selection, epoch);
      _requireCurrent(epoch);
      final input = Uint8List(protection.length + password.length)
        ..setAll(0, protection)
        ..setAll(protection.length, password);
      submitted = true;
      final report = await _core(
        selection.action({
          'kind': 'upgradeCsvStorage',
          'input_directory': copy.directory,
          'stage': copy.stage,
          'archive_bytes': password.length,
        }),
        input,
      );
      _requireCurrent(epoch);
      if (!selection.matches(report) ||
          report['schemaVersion'] != 1008 ||
          !BootstrapSelection.validIdentity(report['csvTargetId'])) {
        throw const BootstrapFailure('invalid_response');
      }
      _lockBook();
      _message = 'CSV 存储已升级。请重新解锁核对。';
    } catch (error) {
      if (mounted && epoch == _epoch) {
        final code = error is BootstrapFailure ? error.code : null;
        if (submitted &&
            (code == null ||
                const {
                  'csv_upgrade_uncertain',
                  'csv_upgrade_committed',
                  'internal_error',
                  'invalid_output',
                  'invalid_response',
                }.contains(code))) {
          _lockBook();
          _message = _explain(const BootstrapFailure('csv_upgrade_uncertain'));
        } else {
          _message = _explain(error);
        }
      }
    } finally {
      password.fillRange(0, password.length, 0);
      protection?.fillRange(0, protection.length, 0);
      try {
        await copy?.discard();
      } catch (_) {
        if (mounted && epoch == _epoch) {
          _message = '${_message ?? ''} 本次备份副本清理未完成。'.trim();
        }
      }
    }
  });

  Future<void> _operate(
    Map<String, Object?> operation,
    void Function(Map<String, dynamic>) receive, {
    bool saving = false,
  }) => _run((epoch) async {
    final selection = _location!.selection!;
    final input = await _authenticate(selection, epoch);
    try {
      final report = await _core(selection.action(operation), input);
      _requireCurrent(epoch);
      if (!selection.matches(report)) {
        throw const BootstrapFailure('invalid_response');
      }
      receive(report);
    } catch (error) {
      if (mounted && epoch == _epoch) {
        final code = error is BootstrapFailure ? error.code : 'internal_error';
        if (saving &&
            const {
              'local_save_uncertain',
              'bootstrap_publish_uncertain',
              'internal_error',
              'invalid_output',
              'invalid_response',
            }.contains(code)) {
          _lockBook();
          throw const BootstrapFailure('local_save_uncertain');
        }
        if (const {
          'invalid_response',
          'selection_stale',
          'selection_uncertain',
          'selection_mismatch',
          'stale_revision',
          'stale_candidates',
          'stale_entry_page',
          'stale_month_summary',
        }.contains(code)) {
          _lockBook();
        }
      }
      rethrow;
    } finally {
      input.fillRange(0, input.length, 0);
    }
  });

  Future<bool> _save(Map<String, Object?> command) async {
    var saved = false;
    await _operate({'kind': 'saveLocal', 'command': command}, (report) {
      final book = LocalBook.fromReport(report);
      if (book.lastSaveCommitted != true) {
        throw const BootstrapFailure('invalid_response');
      }
      _book = book;
      _opened = null;
      _message = command['kind'] == 'deleteEntry' ? '已删除这笔收支' : '已保存到本机';
      saved = true;
    }, saving: true);
    return saved && _book != null;
  }

  Future<EntryPage?> _readPage(int index) async {
    final book = _book!;
    EntryPage? page;
    await _operate({
      'kind': 'readEntries',
      'index': index,
      'sequence': book.firstPage.sequence,
    }, (report) => page = book.readPage(report, index));
    return _book == null ? null : page;
  }

  Future<MonthlySummary?> _readMonth(String month) async {
    final sequence = _book!.firstPage.sequence;
    MonthlySummary? summary;
    await _operate(
      {'kind': 'readMonth', 'month': month, 'sequence': sequence},
      (report) => summary = MonthlySummary.fromReport(report, month, sequence),
    );
    return _book == null ? null : summary;
  }

  Future<String?> _export(String name, Uint8List password) async {
    String? actual;
    try {
      await _run((epoch) async {
        final selection = _location!.selection!;
        final input = await _authenticate(selection, epoch);
        final result = await exportArchive(
          directory: _ledger.service.directory,
          run: InternalLedger.run,
          selection: selection,
          unlock: LedgerUnlock.system.name,
          name: name,
          local: input,
          password: password,
          active: () => mounted && epoch == _epoch,
        );
        _requireCurrent(epoch);
        actual = result.report['archiveName'] as String;
      });
      return _book == null && _opened == null ? null : actual;
    } finally {
      password.fillRange(0, password.length, 0);
    }
  }

  Future<void> _openCsvPreview() async {
    final location = _location!;
    _stop();
    await Navigator.of(context).push<void>(
      MaterialPageRoute(
        builder: (_) => CsvPreviewPage(ledger: _ledger, location: location),
      ),
    );
    if (mounted) await _run((_) async {});
  }

  Future<void> _openCsvImport() async {
    final location = _location!;
    _stop();
    await Navigator.of(context).push<void>(
      MaterialPageRoute(
        builder: (_) => CsvTasksPage(ledger: _ledger, location: location),
      ),
    );
    if (mounted) await _run((_) async {});
  }

  List<Widget> _originalCredential() => [
    TextField(
      controller: _credential,
      enabled: !_busy,
      obscureText: true,
      autocorrect: false,
      enableSuggestions: false,
      enableIMEPersonalizedLearning: false,
      decoration: InputDecoration(
        labelText: _unlock == LedgerUnlock.password ? '原账簿口令' : '原账簿恢复材料',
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
      child: Text(_unlock == LedgerUnlock.password ? '使用原账簿恢复材料' : '使用原账簿口令'),
    ),
  ];

  @override
  Widget build(BuildContext context) {
    final state = _location?.state;
    final preview = _preview?.report;
    final opened = _opened;
    final book = _book;
    final selection = _location?.selection;
    return PopScope(
      canPop: !_busy,
      onPopInvokedWithResult: (popped, _) {
        if (!popped) _stop();
      },
      child: Scaffold(
        appBar: AppBar(title: const Text('活动账簿')),
        body: SafeArea(
          child: ListView(
            padding: const EdgeInsets.all(20),
            children: [
              if ((book != null || opened != null) && selection != null) ...[
                const Text('已解锁并核对活动账簿'),
                Text('候选编号 ${selection.candidate.substring(0, 12)}'),
                if (opened != null) ...[
                  ...restoredFacts(opened, sequenceLabel: '活动账簿序号'),
                  if (opened['activeQueueCount'] == 0)
                    const Text('新发送队列为空。')
                  else
                    Text('本机待发送意图 ${opened['activeQueueCount']}'),
                ],
                if (_schemaVersion == 1008)
                  const Text('CSV 存储已升级。')
                else if (_schemaVersion == 1003 || _schemaVersion == 1005) ...[
                  const Text('升级前请保存独立加密归档。升级会保留当前账务及历史。'),
                  OutlinedButton(
                    onPressed: _busy ? null : _chooseUpgradeBackup,
                    child: Text(_upgradeBackupPicked ? '重新选择备份' : '选择升级前备份'),
                  ),
                  if (_upgradeBackupPicked) ...[
                    TextField(
                      controller: _upgradePassword,
                      enabled: !_busy,
                      obscureText: true,
                      autocorrect: false,
                      enableSuggestions: false,
                      enableIMEPersonalizedLearning: false,
                      decoration: const InputDecoration(labelText: '升级备份口令'),
                    ),
                    FilledButton(
                      onPressed: _busy ? null : _upgradeSelected,
                      child: const Text('核对备份并升级'),
                    ),
                    TextButton(
                      onPressed: _busy
                          ? null
                          : () => setState(_clearUpgradeInput),
                      child: const Text('取消升级'),
                    ),
                  ],
                ],
                if (book != null)
                  LocalBookPanel(
                    book: book,
                    unlock: LedgerUnlock.system,
                    credential: _credential,
                    busy: _busy,
                    message: _message,
                    clearMessage: () => setState(() => _message = null),
                    save: _save,
                    readPage: _readPage,
                    readMonth: _readMonth,
                    export: _export,
                    openCsvPreview: _openCsvPreview,
                    openCsvImport: _schemaVersion == 1008
                        ? _openCsvImport
                        : null,
                  )
                else ...[
                  const Text('账户或分类超过内部记账界面的 256 项上限。仍可核对账务和新建归档。'),
                  if (_archiveReview)
                    ArchiveForm(
                      credential: _credential,
                      unlock: LedgerUnlock.system,
                      busy: _busy,
                      message: _message,
                      save: _export,
                      leave: () => setState(() {
                        _archiveReview = false;
                        _message = null;
                      }),
                    )
                  else
                    OutlinedButton(
                      onPressed: _busy
                          ? null
                          : () => setState(() {
                              _archiveReview = true;
                              _message = null;
                            }),
                      child: const Text('新建加密归档'),
                    ),
                ],
              ] else if (state ==
                  InternalLedgerState.pendingOriginalSwitch) ...[
                const Text('发布中断，需核对原活动选择。'),
                if (selection!.originalPresent) ..._originalCredential(),
                FilledButton(
                  onPressed: _busy ? null : _resolveOriginal,
                  child: const Text('重新核对原活动账簿'),
                ),
              ] else if (selection != null) ...[
                if (state == InternalLedgerState.pendingCandidateSwitch)
                  const Text('切换结果待核对，请解锁已选候选。'),
                Text('候选编号 ${selection.candidate.substring(0, 12)}'),
                FilledButton(
                  onPressed: _busy ? null : _openSelected,
                  child: const Text('解锁活动账簿'),
                ),
              ] else if (preview != null) ...[
                const Text('核对候选账簿'),
                ...restoredFacts(preview),
                if (preview['original']['state'] == 'empty')
                  const Text('原活动槽为空。')
                else ...[
                  Text(
                    '原账簿净资产 ${restoredMoney(preview['original']['netAssetsMinor'])}',
                  ),
                  Text(
                    '原账簿账户 ${preview['original']['accounts']} · 本机待发送意图 ${preview['original']['queued']}',
                  ),
                ],
                const Text('切换会让原账簿退出活动槽，原账簿和归档保留。解锁活动账簿后可以继续记账和创建归档。'),
                FilledButton(
                  onPressed: _busy ? null : _confirm,
                  child: const Text('确认切换活动账簿'),
                ),
                TextButton(
                  onPressed: _busy ? null : _stop,
                  child: const Text('取消切换'),
                ),
              ] else if (widget.reviewed != null &&
                  (state == InternalLedgerState.empty ||
                      state == InternalLedgerState.registered)) ...[
                const Text('先核对原活动账簿和候选。'),
                if (state == InternalLedgerState.registered)
                  ..._originalCredential(),
                FilledButton(
                  onPressed: _busy ? null : _review,
                  child: const Text('核对切换内容'),
                ),
              ] else if (!_busy && _location == null)
                OutlinedButton(
                  onPressed: () => _run((_) async {}),
                  child: const Text('重新核对'),
                ),
              if (_busy) ...[
                const LinearProgressIndicator(),
                TextButton(onPressed: _stop, child: const Text('停止等待')),
              ],
              if (_message != null && book == null && !_archiveReview)
                Semantics(liveRegion: true, child: Text(_message!)),
            ],
          ),
        ),
      ),
    );
  }
}
