part of 'local_book.dart';

enum _ReferenceAction {
  rename('改名'),
  archive('归档'),
  reactivate('重新启用');

  const _ReferenceAction(this.label);
  final String label;
}

// 选中时冻结 ID、原名称、类型、归档状态和观察序号。列表排序变化不改变确认对象。
typedef _ReferenceEdit = ({
  bool account,
  String id,
  _Reference original,
  int sequence,
  _ReferenceAction action,
});

class _ReferenceManager extends StatefulWidget {
  const _ReferenceManager({
    required this.panel,
    required this.credentialField,
    required this.leave,
    required this.invalidateSummary,
  });

  final LocalBookPanel panel;
  final Widget Function(String) credentialField;
  final VoidCallback leave;
  final VoidCallback invalidateSummary;

  @override
  State<_ReferenceManager> createState() => _ReferenceManagerState();
}

class _ReferenceManagerState extends State<_ReferenceManager> {
  final _name = TextEditingController();
  _ReferenceEdit? _edit;
  String? _newName;
  bool _discard = false;

  @override
  void dispose() {
    _name.dispose();
    super.dispose();
  }

  void _select(_ReferenceEdit? edit, {bool saved = false}) {
    FocusManager.instance.primaryFocus?.unfocus();
    widget.panel.credential.clear();
    if (!saved) widget.panel.clearMessage();
    setState(() {
      _edit = edit;
      _discard = false;
      _name.text = edit?.original.name ?? '';
      _newName = null;
    });
  }

  void _back() {
    if (widget.panel.busy) return;
    if (_discard) {
      setState(() => _discard = false);
    } else if (_edit == null) {
      widget.leave();
    } else if (_newName != null) {
      widget.panel.credential.clear();
      widget.panel.clearMessage();
      setState(() => _newName = null);
    } else {
      _cancel(_edit!);
    }
  }

  void _cancel(_ReferenceEdit edit) {
    if (edit.action == _ReferenceAction.rename &&
        _name.text != edit.original.name) {
      FocusManager.instance.primaryFocus?.unfocus();
      widget.panel.credential.clear();
      widget.panel.clearMessage();
      setState(() => _discard = true);
    } else {
      _select(null);
    }
  }

  Future<void> _save(_ReferenceEdit edit) async {
    final original = edit.original;
    final saved = await widget.panel.save({
      'kind': 'changeReference',
      'target': edit.account ? 'account' : 'category',
      'sequence': edit.sequence,
      'original': {
        'id': edit.id,
        'kind': original.kind,
        'name': original.name,
        'archived': original.archived,
      },
      'change': {
        'action': edit.action.name,
        if (edit.action == _ReferenceAction.rename) 'name': _newName,
      },
    });
    if (!mounted || !saved) return;
    widget.invalidateSummary();
    _select(null, saved: true);
  }

  List<Widget> _section(BuildContext context, bool account) {
    final panel = widget.panel;
    final book = panel.book;
    final rows = account ? book._accounts : book._categories;
    final title = account ? '账户' : '分类';
    return [
      Text(title, style: Theme.of(context).textTheme.titleMedium),
      if (rows.isEmpty) Text('还没有$title。'),
      for (final MapEntry(:key, :value) in rows.entries) ...[
        Text(_description(book, account, key, value)),
        Wrap(
          spacing: 12,
          children: [
            for (final action in [
              _ReferenceAction.rename,
              value.archived
                  ? _ReferenceAction.reactivate
                  : _ReferenceAction.archive,
            ])
              OutlinedButton(
                onPressed: panel.busy
                    ? null
                    : () => _select((
                        account: account,
                        id: key,
                        original: value,
                        sequence: book.firstPage.sequence,
                        action: action,
                      )),
                child: Text(action.label),
              ),
          ],
        ),
        const Divider(height: 1),
      ],
    ];
  }

  String _description(LocalBook book, bool account, String id, _Reference row) {
    final type = account ? _accountKinds[row.kind] : _directions[row.kind];
    final balance = account ? ' · ${_yuan(book.balances[id]!)}' : '';
    return '${row.name} · $type$balance · ${row.archived ? "已归档" : "使用中"}';
  }

  List<Widget> _form(BuildContext context, _ReferenceEdit edit) {
    final panel = widget.panel;
    final action = edit.action;
    final title = edit.account ? '账户' : '分类';
    final name = _name.text.trim();
    final rename = action == _ReferenceAction.rename;
    return [
      Text(
        '$title${action.label}',
        style: Theme.of(context).textTheme.titleMedium,
      ),
      Text(_description(panel.book, edit.account, edit.id, edit.original)),
      if (rename && _newName == null) ...[
        TextField(
          controller: _name,
          maxLength: 64,
          enabled: !panel.busy,
          autocorrect: false,
          enableSuggestions: false,
          enableIMEPersonalizedLearning: false,
          onChanged: (_) => setState(() {}),
          decoration: InputDecoration(labelText: '新$title名称'),
        ),
        FilledButton(
          onPressed: panel.busy || name.isEmpty || name == edit.original.name
              ? null
              : () {
                  FocusManager.instance.primaryFocus?.unfocus();
                  setState(() => _newName = name);
                },
          child: const Text('核对改名'),
        ),
      ] else ...[
        if (rename)
          Text(
            '新名称 · $_newName',
            style: Theme.of(context).textTheme.titleMedium,
          ),
        Text(switch (action) {
          _ReferenceAction.rename => '历史流水将显示新名称。归档状态、余额和收支金额不变。',
          _ReferenceAction.archive =>
            '归档后新流水不能再选用此$title。历史流水、余额和月报保留，之后可重新启用。',
          _ReferenceAction.reactivate => '重新启用后，新流水可再次选用此$title。历史流水、余额和月报不变。',
        }),
        widget.credentialField('确认'),
        FilledButton(
          onPressed: panel.busy || panel.credential.text.isEmpty
              ? null
              : () => _save(edit),
          child: Text('确认${action.label}'),
        ),
        if (rename)
          TextButton(
            onPressed: panel.busy ? null : _back,
            child: const Text('返回修改'),
          ),
      ],
      TextButton(
        onPressed: panel.busy ? null : () => _cancel(edit),
        child: Text('取消${action.label}'),
      ),
    ];
  }

  @override
  Widget build(BuildContext context) {
    final panel = widget.panel;
    final edit = _edit;
    final children = [
      if (panel.message case final message?)
        Semantics(liveRegion: true, child: Text(message)),
      if (edit == null) ...[
        Text('管理账户和分类', style: Theme.of(context).textTheme.titleLarge),
        ..._section(context, true),
        ..._section(context, false),
        TextButton(
          onPressed: panel.busy ? null : _back,
          child: const Text('返回账簿'),
        ),
      ] else if (_discard)
        ..._discardChoices(resume: _back, discard: () => _select(null))
      else
        ..._form(context, edit),
    ];
    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) _back();
      },
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (final child in children)
            Padding(padding: const EdgeInsets.only(top: 12), child: child),
        ],
      ),
    );
  }
}
