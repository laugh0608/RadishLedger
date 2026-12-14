part of 'local_book.dart';

/// 只展示和回传 Rust 核算的整数分。确认页不再接受金额、日期或原因输入。
class AdjustmentPreview {
  AdjustmentPreview._(this._data);
  final Map<String, dynamic> _data;
  String get accountId => _data['accountId'] as String;
  int get sequence => _data['sequence'] as int;
  String get observed => _data['observedBalanceMinor'] as String;
  String get target => _data['targetBalanceMinor'] as String;
  String get delta => _data['deltaMinor'] as String;
  String get reason => _data['reason'] as String;
  String get businessDate => _data['businessDate'] as String;
  String get signedDelta =>
      delta == '0' || delta.startsWith('-') ? _yuan(delta) : '+${_yuan(delta)}';

  factory AdjustmentPreview.read(Object? data) {
    const invalid = BootstrapFailure('invalid_response');
    if (data is! Map<String, dynamic> ||
        data.length != 7 ||
        data['sequence'] is! int ||
        (data['sequence'] as int) < 0 ||
        data['accountId'] is! String ||
        data['businessDate'] is! String ||
        data['reason'] is! String) {
      throw invalid;
    }
    for (final field in [
      'observedBalanceMinor',
      'targetBalanceMinor',
      'deltaMinor',
    ]) {
      final amount = data[field];
      if (amount is! String || int.tryParse(amount)?.toString() != amount) {
        throw invalid;
      }
    }
    return AdjustmentPreview._(Map.unmodifiable(data));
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

class _AdjustmentForm extends StatefulWidget {
  const _AdjustmentForm({
    required this.panel,
    required this.account,
    required this.credentialField,
    required this.leave,
  });
  final LocalBookPanel panel;
  final String account;
  final Widget Function(String) credentialField;
  final ValueChanged<bool> leave;

  @override
  State<_AdjustmentForm> createState() => _AdjustmentFormState();
}

class _AdjustmentFormState extends State<_AdjustmentForm> {
  final _target = TextEditingController();
  final _date = TextEditingController(
    text: DateTime.now().toIso8601String().substring(0, 10),
  );
  final _reason = TextEditingController();
  AdjustmentPreview? _preview;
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
      final result = await panel.previewAdjustment!({
        'accountId': widget.account,
        'sequence': panel.book.firstPage.sequence,
        'targetYuan': _target.text.trim(),
        'businessDate': _date.text.trim(),
        'reason': _reason.text.trim(),
      });
      if (mounted && result != null) {
        setState(() {
          _preview = result;
          _identity = result.delta == '0' ? null : _newIdentity();
        });
      }
      return;
    }
    if (preview.delta == '0') return;
    final saved = await panel.save({
      'kind': 'adjustment',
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
    final balanced = preview?.delta == '0';
    final ready =
        !panel.busy &&
        panel.credential.text.isNotEmpty &&
        _target.text.trim().isNotEmpty &&
        _reason.text.trim().isNotEmpty &&
        _date.text.trim().isNotEmpty;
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
            '${book._accounts[account]!.name} · ${preview == null ? "余额对账" : "核对固定差额"}',
            style: Theme.of(context).textTheme.titleMedium,
          ),
          const SizedBox(height: 8),
          Text(
            '观察余额 ${_yuan(book.balances[account]!)} · 观察版本 ${book.firstPage.sequence}',
          ),
          if (preview == null) ...[
            const Text('按当前余额计算差额，目标余额可填负数。预览不会改账。'),
            const SizedBox(height: 16),
            _field(
              _target,
              '目标余额（CNY）',
              22,
              keyboard: const TextInputType.numberWithOptions(
                decimal: true,
                signed: true,
              ),
            ),
            const SizedBox(height: 12),
            _field(_date, '对账日期（YYYY-MM-DD）', 10),
            const SizedBox(height: 12),
            _field(_reason, '对账原因', 120),
          ] else ...[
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
              balanced ? '余额一致，无需调整。' : '只记录这一次差额，不计入日常收支。后续流水会改变余额，不会自动追平目标。',
            ),
          ],
          if (!balanced) ...[
            const SizedBox(height: 12),
            widget.credentialField(preview == null ? '预览' : '对账'),
            const SizedBox(height: 8),
            FilledButton(
              onPressed: ready ? _submit : null,
              child: Text(preview == null ? '预览差额' : '确认调整'),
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
            child: Text(balanced ? '返回账簿' : '取消对账'),
          ),
        ],
      ),
    );
  }
}
