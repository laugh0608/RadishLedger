part of 'local_book.dart';

String _minorString(Object? amount) {
  if (amount is! String || int.tryParse(amount)?.toString() != amount) {
    throw const BootstrapFailure('invalid_response');
  }
  return amount;
}

Map<String, dynamic> _previewData(Object? data, int size) {
  if (data is! Map<String, dynamic> ||
      data.length != size ||
      data['sequence'] is! int ||
      (data['sequence'] as int) < 0 ||
      data['accountId'] is! String) {
    throw const BootstrapFailure('invalid_response');
  }
  _minorString(data['observedBalanceMinor']);
  return Map.unmodifiable(data);
}

/// 只展示和回传 Rust 核算的整数分。确认页不再接受金额、日期或原因输入。
sealed class _BalancePreview {
  _BalancePreview(this._data);
  final Map<String, dynamic> _data;
  String get accountId => _data['accountId'] as String;
  int get sequence => _data['sequence'] as int;
  String get observed => _data['observedBalanceMinor'] as String;
  bool get unchanged;
}

final class AdjustmentPreview extends _BalancePreview {
  AdjustmentPreview._(super.data);
  @override
  bool get unchanged => delta == '0';
  String get target => _data['targetBalanceMinor'] as String;
  String get delta => _data['deltaMinor'] as String;
  String get reason => _data['reason'] as String;
  String get businessDate => _data['businessDate'] as String;
  String get signedDelta =>
      delta == '0' || delta.startsWith('-') ? _yuan(delta) : '+${_yuan(delta)}';

  factory AdjustmentPreview.read(Object? data) {
    final checked = _previewData(data, 7);
    if (checked['businessDate'] is! String || checked['reason'] is! String) {
      throw const BootstrapFailure('invalid_response');
    }
    _minorString(checked['targetBalanceMinor']);
    _minorString(checked['deltaMinor']);
    return AdjustmentPreview._(checked);
  }

  static Map<String, AdjustmentPreview>? latest(Object? raw, bool supported) {
    const invalid = BootstrapFailure('invalid_response');
    if (raw == null) return supported ? const {} : null;
    if (!supported) throw invalid;
    if (raw is! Map<String, dynamic>) throw invalid;
    return raw.map((id, value) {
      final preview = AdjustmentPreview.read(value);
      if (preview.accountId != id) throw invalid;
      return MapEntry(id, preview);
    });
  }
}

class _BalanceForm extends StatefulWidget {
  const _BalanceForm({
    required this.panel,
    required this.account,
    required this.opening,
    required this.credentialField,
    required this.leave,
  });
  final LocalBookPanel panel;
  final String account;
  final _Opening? opening;
  final Widget Function(String) credentialField;
  final ValueChanged<bool> leave;

  @override
  State<_BalanceForm> createState() => _BalanceFormState();
}

class _BalanceFormState extends State<_BalanceForm> {
  late final _target = TextEditingController(
    text: widget.opening == null
        ? ''
        : _yuan(widget.opening!.amount, currencySign: false),
  );
  final _date = TextEditingController(
    text: DateTime.now().toIso8601String().substring(0, 10),
  );
  final _reason = TextEditingController();
  _BalancePreview? _preview;
  Map<String, String>? _identity;

  @override
  void dispose() {
    _target.dispose();
    _date.dispose();
    _reason.dispose();
    super.dispose();
  }

  Future<void> _submit() async {
    final panel = widget.panel;
    final preview = _preview;
    if (preview == null) {
      final common = {
        'accountId': widget.account,
        'sequence': panel.book.firstPage.sequence,
      };
      final result = widget.opening == null
          ? await panel.previewAdjustment!({
              ...common,
              'targetYuan': _target.text.trim(),
              'businessDate': _date.text.trim(),
              'reason': _reason.text.trim(),
            })
          : await panel.previewOpening!({
              ...common,
              'amountYuan': _target.text.trim(),
            });
      if (mounted && result != null) {
        setState(() {
          _preview = result;
          _identity = result.unchanged
              ? null
              : _newIdentity(widget.opening?.eventId);
        });
      }
      return;
    }
    if (preview.unchanged) return;
    final saved = await panel.save({
      'kind': preview is OpeningPreview ? 'reviseOpening' : 'adjustment',
      'preview': preview._data,
      'identity': _identity!,
    });
    if (mounted && saved) widget.leave(true);
  }

  void _edit() {
    widget.panel.credential.clear();
    widget.panel.clearMessage();
    setState(() {
      _preview = null;
      _identity = null;
    });
  }

  Widget _field(
    TextEditingController controller,
    String label,
    int limit, {
    TextInputType? keyboard,
  }) => TextField(
    controller: controller,
    enabled: !widget.panel.busy,
    keyboardType: keyboard,
    onChanged: (_) => setState(() {}),
    autocorrect: false,
    enableSuggestions: false,
    enableIMEPersonalizedLearning: false,
    maxLength: limit,
    decoration: InputDecoration(labelText: label, counterText: ''),
  );

  @override
  Widget build(BuildContext context) {
    final panel = widget.panel;
    final book = panel.book;
    final account = widget.account;
    final preview = _preview;
    final unchanged = preview?.unchanged == true;
    final opening = widget.opening;
    final title = opening == null
        ? (preview == null ? '余额对账' : '核对固定差额')
        : (preview == null ? '修改期初' : '核对期初修改');
    final action = opening == null
        ? (preview == null ? '预览差额' : '确认调整')
        : (preview == null ? '预览期初修改' : '确认修改期初');
    final ready =
        !panel.busy &&
        panel.credential.text.isNotEmpty &&
        _target.text.trim().isNotEmpty &&
        (opening != null ||
            (_reason.text.trim().isNotEmpty && _date.text.trim().isNotEmpty));
    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) {
        if (didPop || panel.busy) return;
        if (preview == null) {
          widget.leave(false);
        } else {
          _edit();
        }
      },
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          const SizedBox(height: 12),
          Text(
            '${book._accounts[account]!.name} · $title',
            style: Theme.of(context).textTheme.titleMedium,
          ),
          const SizedBox(height: 8),
          Text(
            '观察余额 ${_yuan(book.balances[account]!)} · 观察版本 ${book.firstPage.sequence}',
          ),
          if (opening != null) ...[
            Text('原期初 ${_yuan(opening.amount)} · 生效日期 ${opening.businessDate}'),
            const SizedBox(height: 8),
            const Text('修改会从原生效日重算历史余额，日常收支不变。'),
            if (book.adjustments?[account] case final latest?)
              Text('上次对账的固定差额 ${latest.signedDelta} 会保留。修改后请重新核对余额。'),
          ],
          if (preview == null) ...[
            Text(
              opening == null
                  ? '按当前余额计算差额，目标余额可填负数。预览不会改账。'
                  : '新期初可以是零或负数。预览不会改账。',
            ),
            const SizedBox(height: 16),
            _field(
              _target,
              opening == null ? '目标余额（CNY）' : '新期初金额（CNY）',
              22,
              keyboard: const TextInputType.numberWithOptions(
                decimal: true,
                signed: true,
              ),
            ),
            if (opening == null) ...[
              const SizedBox(height: 12),
              _field(_date, '对账日期（YYYY-MM-DD）', 10),
              const SizedBox(height: 12),
              _field(_reason, '对账原因', 120),
            ],
          ] else if (preview is OpeningPreview) ...[
            const SizedBox(height: 8),
            Text('新期初 ${_yuan(preview.amount)}'),
            Text(
              '当前余额 ${_yuan(preview.observed)} → ${_yuan(preview.resulting)}',
              style: Theme.of(context).textTheme.titleLarge,
            ),
            if (unchanged) const Text('期初金额未变化，无需保存。'),
          ] else if (preview is AdjustmentPreview) ...[
            Text('目标余额 ${_yuan(preview.target)}'),
            const SizedBox(height: 8),
            Text(
              '固定差额 ${preview.signedDelta}',
              style: Theme.of(context).textTheme.titleLarge,
            ),
            Text('对账日期 ${preview.businessDate}'),
            Text('对账原因 · ${preview.reason}'),
            const SizedBox(height: 8),
            Text(
              unchanged ? '余额一致，无需调整。' : '只记录这一次差额，不计入日常收支。后续流水会改变余额，不会自动追平目标。',
            ),
          ],
          if (!unchanged) ...[
            const SizedBox(height: 12),
            widget.credentialField(
              preview == null ? '预览' : (opening == null ? '对账' : '修改期初'),
            ),
            const SizedBox(height: 8),
            FilledButton(
              onPressed: ready ? _submit : null,
              child: Text(action),
            ),
          ],
          if (panel.message case final message?) ...[
            const SizedBox(height: 8),
            Semantics(liveRegion: true, child: Text(message)),
          ],
          if (preview != null)
            TextButton(
              onPressed: panel.busy ? null : _edit,
              child: const Text('返回修改'),
            ),
          TextButton(
            onPressed: panel.busy ? null : () => widget.leave(false),
            child: Text(
              unchanged ? '返回账簿' : (opening == null ? '取消对账' : '取消修改'),
            ),
          ),
        ],
      ),
    );
  }
}
