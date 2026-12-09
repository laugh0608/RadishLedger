import 'dart:async';
import 'dart:convert';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'bootstrap.dart';
import 'internal_ledger.dart';
import 'restore_archive.dart';
import 'restore_candidate.dart';
import 'restore_switch_page.dart';
import 'restored_facts.dart';

class RestorePage extends StatefulWidget {
  const RestorePage({
    super.key,
    required this.ledger,
    required this.protectionAvailable,
  });
  final InternalLedger ledger;
  final bool protectionAvailable;
  @override
  State<RestorePage> createState() => _RestorePageState();
}

class _RestorePageState extends State<RestorePage> with WidgetsBindingObserver {
  final _password = TextEditingController();
  RestoreArchive? _session;
  RestoreCandidate? _candidate;
  Map<String, dynamic>? _report;
  bool _busy = false;
  bool _choosing = false;
  bool _authenticating = false;
  int _epoch = 0;
  String? _message;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    unawaited(
      _run((epoch) async {
        final candidate = await RestoreCandidate.locate(widget.ledger);
        if (mounted && epoch == _epoch) _candidate = candidate;
      }),
    );
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed ||
        state == AppLifecycleState.detached ||
        _choosing ||
        (_authenticating && state == AppLifecycleState.inactive)) {
      return;
    }
    _stop(lock: true);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _epoch++;
    _password.clear();
    _password.dispose();
    // 正常返回在清理后才放行；引擎销毁时释放内存中的钥。
    if (!_busy) _session?.forgetKey();
    super.dispose();
  }

  String _explain(Object error) {
    final code = switch (error) {
      BootstrapFailure(:final code) => code,
      PlatformException(:final code) => code,
      _ => 'restore_io',
    };
    return switch (code) {
      'archive_unlock_failed' => '归档口令不正确或密钥封装已损坏。',
      'invalid_password' => '请输入有效的归档口令。',
      'archive_picker_unavailable' => '本机文件选择器不可用。',
      'archive_limit' || 'oversized_bootstrap' => '归档超过本次恢复支持的资源范围。',
      'invalid_archive' ||
      'unsupported_archive' ||
      'unsupported_kdf' => '归档格式无效或版本不受支持。',
      'archive_content_auth_failed' ||
      'invalid_archive_payload' => '归档内容未通过认证或关系核对。',
      'restore_mismatch' || 'restore_stage_missing' => '恢复输入或暂存库已变化，请保留现场核对。',
      'restore_candidate_mismatch' => '候选与归档或登记不一致。请使用原归档核对，已登记的候选仍保留。',
      'authentication_unavailable' ||
      'unsupported' => '设备认证不可用，无法准备或打开受保护的候选账簿。',
      'item_missing' ||
      'item_invalidated' ||
      'material_missing' ||
      'corrupt_protection' => '候选的系统保护材料不可用。已保留候选、原账簿和原归档。',
      'user_cancelled' || 'interrupted' => '已停止设备认证。本机活动账簿和原归档保留。',
      _ => '恢复未完成（$code）。原归档和活动账簿已保留。',
    };
  }

  Future<void> _discard({
    bool releaseOnError = false,
    bool announce = true,
  }) async {
    final session = _session;
    if (session == null) return;
    try {
      await session.discard();
      _session = null;
      if (announce) _message = '已清理本次恢复暂存。';
    } catch (_) {
      if (!mounted || releaseOnError) {
        session.forgetKey();
        _session = null;
      }
      if (mounted) {
        _message = releaseOnError
            ? '暂存清理未完成，已释放暂存钥。请重新选择原归档核对。'
            : '本次暂存清理未完成。请重试放弃，原归档和账簿已保留。';
      }
    }
  }

  Future<void> _run(
    Future<void> Function(int) action, {
    bool refreshCandidate = false,
  }) async {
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
      if (!mounted || epoch != _epoch) await _discard(releaseOnError: true);
      if (mounted && refreshCandidate) {
        try {
          _candidate = await RestoreCandidate.locate(widget.ledger);
        } catch (error) {
          _message ??= _explain(error);
        }
      }
      if (mounted) setState(() => _busy = false);
    }
  }

  void _stop({bool lock = false}) {
    _epoch++;
    _password.clear();
    _report = null;
    if (_authenticating) {
      _authenticating = false;
      unawaited(_cancelProtection());
    }
    if (_busy) {
      setState(() => _message = '已停止等待。已登记的候选会保留。');
    } else if (_session != null) {
      unawaited(_run((_) => _discard(releaseOnError: lock)));
    } else {
      setState(() => _message = null);
    }
  }

  Future<void> _cancelProtection() async {
    try {
      await widget.ledger.service.platform.cancel();
    } catch (error) {
      if (mounted) setState(() => _message = _explain(error));
    }
  }

  Future<void> _choose() => _run((epoch) async {
    _report = null;
    _choosing = true;
    bool? selected;
    try {
      selected = await archivePicker.invokeMethod<bool>('choose');
    } finally {
      _choosing = false;
    }
    if (!mounted || epoch != _epoch || selected != true) return;
    _session = await RestoreArchive.copySelection(widget.ledger);
  });

  Future<void> _review() => _run((epoch) async {
    _report = null;
    final password = Uint8List.fromList(utf8.encode(_password.text));
    _password.clear();
    FocusManager.instance.primaryFocus?.unfocus();
    final report = await _session!.review(password);
    if (mounted && epoch == _epoch) _report = report;
  });

  void _requireCurrent(int epoch) {
    if (!mounted || epoch != _epoch) {
      throw const BootstrapFailure('interrupted');
    }
  }

  Future<void> _prepareCandidate() => _run((epoch) async {
    final password = Uint8List.fromList(utf8.encode(_password.text));
    _password.clear();
    FocusManager.instance.primaryFocus?.unfocus();
    final session = _session!;
    try {
      final platform = widget.ledger.service.platform;
      if ((await platform.capabilities())['supported'] != true) {
        throw const BootstrapFailure('authentication_unavailable');
      }
      _requireCurrent(epoch);
      final candidate = await RestoreCandidate.register(
        widget.ledger,
        session,
        password,
      );
      _requireCurrent(epoch);
      _candidate = candidate;
      _authenticating = true;
      final report = await candidate.prepare(
        widget.ledger,
        session,
        password,
        () => _requireCurrent(epoch),
      );
      _requireCurrent(epoch);
      _report = report;
      await _discard(announce: false);
    } finally {
      _authenticating = false;
      password.fillRange(0, password.length, 0);
    }
  }, refreshCandidate: true);

  Future<void> _reopenCandidate() => _run((epoch) async {
    _report = null;
    _authenticating = true;
    try {
      final report = await _candidate!.reopen(
        widget.ledger,
        () => _requireCurrent(epoch),
      );
      _requireCurrent(epoch);
      _report = report;
    } finally {
      _authenticating = false;
    }
  });

  Future<void> _switchCandidate() async {
    final candidate = _candidate!;
    await Navigator.of(context).push<void>(
      MaterialPageRoute(
        builder: (_) =>
            RestoreSwitchPage(ledger: widget.ledger, reviewed: candidate),
      ),
    );
    if (!mounted) return;
    await _run((epoch) async {
      final location = await widget.ledger.locate();
      _requireCurrent(epoch);
      if (mounted && location.selection != null) Navigator.of(context).pop();
    });
  }

  @override
  Widget build(BuildContext context) {
    final report = _report;
    final showingCandidate = report?['candidate'] != null;
    final candidate = _candidate;
    return PopScope(
      canPop: !_busy && _session == null,
      onPopInvokedWithResult: (popped, _) {
        if (!popped && !_choosing) _stop();
      },
      child: Scaffold(
        appBar: AppBar(title: const Text('从归档恢复')),
        body: SafeArea(
          child: ListView(
            padding: const EdgeInsets.all(20),
            children: [
              if (report == null && candidate == null) ...[
                const Text('在独立空目标恢复并核对合成账务。离开页面或切到后台会清理暂存，原归档和本机账簿保留。'),
                const SizedBox(height: 12),
              ],
              if (candidate != null && !candidate.ready)
                const Text('候选账簿已登记。使用同一份原归档核对后，可继续准备。'),
              if (candidate != null)
                Text('候选编号 ${candidate.id.substring(0, 12)}'),
              if (report != null) ...[
                Text(
                  showingCandidate ? '候选账簿已解锁并核对' : '恢复暂存已核对',
                  style: Theme.of(context).textTheme.headlineSmall,
                ),
                ...restoredFacts(report),
                if (report['csvHistory'] case final Map csv) ...[
                  Text(
                    'CSV 历史 · 归档 ${csv['segments']} 段 · 来源 ${csv['sources']} 条',
                  ),
                  Text(
                    '任务 ${csv['tasks']} 项 · 暂停 ${csv['pausedTasks']} 项 · 待处理 ${csv['pendingRows']} 行',
                  ),
                  Text('批次回执 ${csv['batches']} 条'),
                ],
                if (showingCandidate) const Text('新发送队列为空。原活动账簿仍保留。'),
                if (showingCandidate && report['canSelect'] == false)
                  const Text('此候选账簿仅可核对。'),
              ],
              if (!widget.protectionAvailable &&
                  (report != null || candidate != null))
                const Text('设备认证不可用，受保护的候选账簿暂不可用。'),
              if (candidate?.ready == true && _session == null) ...[
                if (showingCandidate && report?['canSelect'] == true)
                  FilledButton(
                    onPressed: _busy ? null : _switchCandidate,
                    child: const Text('核对并切换活动账簿'),
                  ),
                FilledButton(
                  onPressed: _busy || !widget.protectionAvailable
                      ? null
                      : _reopenCandidate,
                  child: const Text('解锁候选账簿'),
                ),
                OutlinedButton(
                  onPressed: _busy ? null : _choose,
                  child: const Text('选择本机归档'),
                ),
              ] else if (_session == null)
                FilledButton(
                  onPressed: _busy ? null : _choose,
                  child: const Text('选择本机归档'),
                )
              else ...[
                const SizedBox(height: 12),
                TextField(
                  enabled: !_busy,
                  controller: _password,
                  obscureText: true,
                  autocorrect: false,
                  enableSuggestions: false,
                  enableIMEPersonalizedLearning: false,
                  decoration: const InputDecoration(labelText: '归档口令'),
                ),
                if (report != null &&
                    !showingCandidate &&
                    candidate?.ready != true)
                  OutlinedButton(
                    onPressed: _busy || !widget.protectionAvailable
                        ? null
                        : _prepareCandidate,
                    child: Text(candidate == null ? '准备候选账簿' : '继续准备候选账簿'),
                  ),
                FilledButton(
                  onPressed: _busy ? null : _review,
                  child: Text(_session!.hasTarget ? '重新打开暂存核对' : '恢复到空暂存并核对'),
                ),
                TextButton(
                  onPressed: _busy ? null : _stop,
                  child: Text(_session!.hasTarget ? '放弃本次暂存' : '取消恢复'),
                ),
              ],
              if (_busy) ...[
                const LinearProgressIndicator(),
                if (!_choosing)
                  TextButton(onPressed: _stop, child: const Text('停止等待')),
              ],
              if (_message != null)
                Semantics(liveRegion: true, child: Text(_message!)),
            ],
          ),
        ),
      ),
    );
  }
}
