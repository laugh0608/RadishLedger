import 'dart:math';

import 'package:flutter/material.dart';

import 'archive_form.dart';
import 'bootstrap.dart';
import 'internal_ledger.dart';
import 'monthly_summary.dart';

part 'adjustment_form.dart';
part 'opening_preview.dart';
part 'reference_manager.dart';

class LocalBook {
  LocalBook._(
    this._accounts,
    this._categories,
    this.balances,
    this.firstPage,
    this.deletedTransfers,
    this.deletedEntries,
    this.lastSaveCommitted,
    this.readOnly,
    this.ordinary,
    this.adjustments,
    this._openings,
  );

  factory LocalBook.fromReport(Map<String, dynamic> report) {
    final book = report['book'];
    if (book is! Map<String, dynamic> ||
        (book['ordinary'] == true && report['canAdjust'] is! bool)) {
      throw const BootstrapFailure('invalid_response');
    }
    final result = LocalBook._(
      _references(book['accounts'] as List),
      _references(book['categories'] as List),
      Map<String, String>.from(book['balancesMinor'] as Map),
      EntryPage.fromJson(book, index: 0),
      book['deletedTransfers'] == null
          ? null
          : EntryPage.fromJson(
              book['deletedTransfers'],
              index: 0,
              list: EntryList.deletedTransfers,
            ),
      book['deletedEntries'] == null
          ? null
          : EntryPage.fromJson(
              book['deletedEntries'],
              index: 0,
              list: EntryList.deletedEntries,
            ),
      report['lastSaveCommitted'] as bool?,
      report['fixtureComplete'] == true,
      book['ordinary'] as bool,
      AdjustmentPreview.latest(
        book['adjustments'],
        report['canAdjust'] == true,
      ),
      _readOpenings(book['openings']),
    );
    if (result._openings.keys.any(
      (id) => !result.ordinary || !result._accounts.containsKey(id),
    )) {
      throw const BootstrapFailure('invalid_response');
    }
    result._validate(result.firstPage);
    if (result.adjustments case final records?) {
      if (!result.ordinary ||
          records.values.any(
            (a) =>
                !result._accounts.containsKey(a.accountId) ||
                a.sequence >= result.firstPage.sequence,
          )) {
        throw const BootstrapFailure('invalid_response');
      }
    }
    if (result.deletedTransfers case final deleted?) result._validate(deleted);
    if (result.deletedEntries case final deleted?) result._validate(deleted);
    return result;
  }

  static Map<String, _Reference> _references(List rows) => {
    for (final row in rows.cast<Map<String, dynamic>>())
      row['id'] as String: (
        name: row['name'] as String,
        kind: row['kind'] as String,
        archived: row['archived'] as bool,
      ),
  };

  final Map<String, _Reference> _accounts;
  final Map<String, _Reference> _categories;
  final Map<String, String> balances;
  final EntryPage firstPage;
  final EntryPage? deletedTransfers;
  final EntryPage? deletedEntries;

  EntryPage readPage(
    Map<String, dynamic> report,
    int index, {
    EntryList list = EntryList.active,
  }) {
    final page = EntryPage.fromJson(
      report['entryPage'],
      index: index,
      list: list,
    );
    _validate(page);
    return page;
  }

  MonthlyCategoryPage readMonthCategory(
    Map<String, dynamic> report,
    String month,
    ({String id, String name, String minor}) category,
    int index,
  ) {
    final page = MonthlyCategoryPage.fromReport(
      report,
      month: month,
      categoryId: category.id,
      index: index,
      sequence: firstPage.sequence,
    );
    if (page.categoryName != category.name ||
        page.netExpenseMinor != category.minor ||
        page.sequence != firstPage.sequence ||
        page.entries.any(
          (entry) =>
              entry.categoryId != category.id ||
              !entry.businessDate.startsWith(page.month) ||
              !_accounts.containsKey(entry.accountId) ||
              !_entryKinds.containsKey(entry.kind),
        )) {
      throw const BootstrapFailure('invalid_response');
    }
    return page;
  }

  void _validate(EntryPage page) {
    if (page.sequence != firstPage.sequence || (page.deleted && !ordinary)) {
      throw const BootstrapFailure('invalid_response');
    }
    for (final row in page._entries) {
      if ((!ordinary && row.kind == 'refund') ||
          (page.list == EntryList.deletedEntries &&
              !_entryKinds.containsKey(row.kind)) ||
          (page.list == EntryList.deletedTransfers && !row.transfer) ||
          !_accounts.containsKey(row.accountId) ||
          (row.transfer
              ? !_accounts.containsKey(row.toAccountId) ||
                    row.accountId == row.toAccountId
              : !_categories.containsKey(row.categoryId) ||
                    !_entryKinds.containsKey(row.kind))) {
        throw const BootstrapFailure('invalid_response');
      }
    }
  }

  final bool? lastSaveCommitted;
  final bool readOnly;
  final bool ordinary;
  final Map<String, AdjustmentPreview>? adjustments;
  final Map<String, _Opening> _openings;

  OpeningPreview checkOpening(
    Map<String, dynamic> report,
    Map<String, Object?> input,
  ) {
    final preview = OpeningPreview.read(report['opening']);
    if (!ordinary ||
        readOnly ||
        preview.accountId != input['accountId'] ||
        preview.sequence != firstPage.sequence ||
        preview.observed != balances[preview.accountId] ||
        preview._original != _openings[preview.accountId]) {
      throw const BootstrapFailure('invalid_response');
    }
    return preview;
  }

  AdjustmentPreview checkAdjustment(
    Map<String, dynamic> report,
    Map<String, Object?> input,
  ) {
    final preview = AdjustmentPreview.read(report['adjustment']);
    if (adjustments == null ||
        preview.accountId != input['accountId'] ||
        preview.sequence != firstPage.sequence ||
        preview.observed != balances[preview.accountId] ||
        preview.businessDate != input['businessDate'] ||
        preview.reason != input['reason']) {
      throw const BootstrapFailure('invalid_response');
    }
    return preview;
  }
}

class EntryPage {
  EntryPage._(
    this.index,
    this.sequence,
    this.hasMore,
    this.list,
    this._entries,
  );

  factory EntryPage.fromJson(
    dynamic value, {
    required int index,
    EntryList list = EntryList.active,
  }) {
    if (value is! Map<String, dynamic> ||
        value['pageIndex'] != index ||
        value['deleted'] != (list != EntryList.active) ||
        value['sequence'] is! int ||
        value['hasMore'] is! bool ||
        value['recentEntries'] is! List) {
      throw const BootstrapFailure('invalid_response');
    }
    return EntryPage._(
      index,
      value['sequence'] as int,
      value['hasMore'] as bool,
      list,
      [
        for (final row
            in (value['recentEntries'] as List).cast<Map<String, dynamic>>())
          _BookEntry.fromJson(row),
      ],
    );
  }

  final int index;
  final int sequence;
  final bool hasMore;
  final EntryList list;
  bool get deleted => list != EntryList.active;
  String get title => switch (list) {
    EntryList.active => '完整流水',
    EntryList.deletedTransfers => '已删除的转账',
    EntryList.deletedEntries => '已删除的收支与退款',
  };
  final List<_BookEntry> _entries;
}

typedef _Reference = ({String name, String kind, bool archived});

class _BookEntry {
  _BookEntry.fromJson(Map<String, dynamic> row)
    : id = row['id'] as String,
      revisionId = row['revisionId'] as String,
      kind = row['kind'] as String,
      businessDate = row['businessDate'] as String,
      accountId =
          row[row['kind'] == 'transfer' ? 'fromAccountId' : 'accountId']
              as String,
      toAccountId = row['toAccountId'] as String?,
      categoryId = row['categoryId'] as String?,
      amountMinor = row['amountMinor'] as String;

  _BookEntry.fromCategoryEntry(MonthlyCategoryEntry entry)
    : id = entry.id,
      revisionId = entry.revisionId,
      kind = entry.kind,
      businessDate = entry.businessDate,
      accountId = entry.accountId,
      toAccountId = null,
      categoryId = entry.categoryId,
      amountMinor = entry.amountMinor;

  final String id;
  final String revisionId;
  final String kind;
  final String businessDate;
  final String accountId;
  final String? categoryId;
  final String? toAccountId;
  bool get transfer => kind == 'transfer';
  String get label => transfer ? '转账' : _entryKinds[kind]!;
  final String amountMinor;

  String changeImpact(LocalBook book, {required bool restoring}) {
    final account = book._accounts[accountId]!.name;
    final month = businessDate.substring(0, 7);
    final amount = _yuan(amountMinor);
    final increase = kind == 'expense' ? !restoring : restoring;
    final balance = '$account余额将${increase ? '增加' : '减少'}$amount。';
    if (kind == 'refund') {
      final category = book._categories[categoryId]!.name;
      return '${restoring ? "恢复" : "删除"}后，$month 的「$category」净支出将'
          '${restoring ? "减少" : "增加"}$amount，$balance原消费保持不变。';
    }
    return restoring
        ? '恢复后将按原日期重新计入流水和 $month 月汇总，$balance'
        : '这笔$label将从流水和当月汇总中移除，$balance';
  }

  String describe(LocalBook book) {
    final account = book._accounts[accountId]!.name;
    final detail = transfer
        ? '$account → ${book._accounts[toAccountId]!.name}'
        : '$account · ${book._categories[categoryId]!.name}';
    return '$businessDate · $label · ${_yuan(amountMinor)}\n$detail';
  }
}

List<Widget> _discardChoices({
  required VoidCallback resume,
  required VoidCallback discard,
}) => [
  const Text('丢弃未保存的输入？'),
  TextButton(onPressed: resume, child: const Text('继续编辑')),
  TextButton(onPressed: discard, child: const Text('丢弃输入')),
];

enum _MonthView { choose, report, category }

enum _Form { account, category, entry, revise, delete, transfer, restore }

const _accountKinds = {
  'cash': '现金',
  'bank': '银行账户',
  'wallet': '电子钱包',
  'credit_card': '信用卡',
};
const _directions = {'expense': '支出', 'income': '收入'};
const _entryKinds = {..._directions, 'refund': '退款'};

String _yuan(String minor, {bool currencySign = true}) {
  final negative = minor.startsWith('-');
  final digits = (negative ? minor.substring(1) : minor).padLeft(3, '0');
  final split = digits.length - 2;
  return '${negative ? '-' : ''}${currencySign ? '¥' : ''}${digits.substring(0, split)}.${digits.substring(split)}';
}

String _newId() {
  final random = Random.secure();
  return List.generate(
    16,
    (_) => random.nextInt(256).toRadixString(16).padLeft(2, '0'),
  ).join();
}

Map<String, String> _newIdentity([String? eventId]) => {
  'operationId': _newId(),
  'eventId': eventId ?? _newId(),
  'revisionId': _newId(),
};

class LocalBookPanel extends StatefulWidget {
  const LocalBookPanel({
    super.key,
    required this.book,
    required this.unlock,
    required this.credential,
    required this.busy,
    required this.message,
    required this.clearMessage,
    required this.save,
    required this.readPage,
    this.readDeleted,
    this.previewAdjustment,
    this.previewOpening,
    required this.readMonth,
    this.readMonthCategory,
    required this.export,
    required this.openCsvPreview,
    this.openCsvImport,
  });

  final SaveArchive export;
  final VoidCallback openCsvPreview;
  final VoidCallback? openCsvImport;
  final LocalBook book;
  final LedgerUnlock unlock;
  final TextEditingController credential;
  final bool busy;
  final String? message;
  final VoidCallback clearMessage;
  final Future<EntryPage?> Function(int) readPage;
  final Future<EntryPage?> Function(int, EntryList)? readDeleted;
  final Future<MonthlySummary?> Function(String) readMonth;
  final Future<MonthlyCategoryPage?> Function(
    String,
    ({String id, String name, String minor}),
    int,
  )?
  readMonthCategory;
  final Future<AdjustmentPreview?> Function(Map<String, Object?>)?
  previewAdjustment;
  final Future<OpeningPreview?> Function(Map<String, Object?>)? previewOpening;
  final Future<bool> Function(Map<String, Object?>) save;

  @override
  State<LocalBookPanel> createState() => _LocalBookPanelState();
}

class _LocalBookPanelState extends State<LocalBookPanel> {
  final _name = TextEditingController();
  final _amount = TextEditingController();
  final _date = TextEditingController();
  final _month = TextEditingController();
  bool _archiving = false;
  bool _managing = false;

  void _manage(bool open) {
    widget.credential.clear();
    widget.clearMessage();
    setState(() => _managing = open);
  }

  ({String account, _Opening? opening})? _adjusting;
  void _adjust(String? account, {_Opening? opening, bool saved = false}) {
    widget.credential.clear();
    if (!saved) widget.clearMessage();
    setState(() {
      _adjusting = account == null
          ? null
          : (account: account, opening: opening);
      if (saved) _summary = null;
    });
  }

  bool get _needsCredential => widget.unlock != LedgerUnlock.system;
  bool get _missingCredential =>
      _needsCredential && widget.credential.text.isEmpty;
  void _archive(bool open) {
    widget.clearMessage();
    widget.credential.clear();
    setState(() => _archiving = open);
  }

  _MonthView? _monthView;
  MonthlySummary? _summary;
  ({String id, String name, String minor})? _monthlyCategory;
  MonthlyCategoryPage? _categoryPage;
  _Form? _form;
  _BookEntry? _original;
  String _accountKind = 'cash';
  String _direction = 'expense';
  String? _account;
  String? _category;
  String? _destination;
  String? _referenceId;
  Map<String, String>? _writeIdentity;
  bool _confirmDiscard = false;
  EntryPage? _history;
  int? _requestedPage;

  void _chooseMonth(String month) {
    widget.clearMessage();
    widget.credential.clear();
    _month.text = month;
    setState(() => _monthView = _MonthView.choose);
  }

  void _openMonths() {
    if (_summary != null) {
      widget.clearMessage();
      setState(() => _monthView = _MonthView.report);
      return;
    }
    final latest = widget.book.firstPage._entries.firstOrNull?.businessDate;
    _chooseMonth((latest ?? DateTime.now().toIso8601String()).substring(0, 7));
  }

  void _leaveMonth() {
    widget.clearMessage();
    widget.credential.clear();
    setState(() {
      if (_monthView == _MonthView.category && _summary != null) {
        _monthlyCategory = null;
        _categoryPage = null;
        _requestedCategoryPage = null;
        _monthView = _MonthView.report;
      } else {
        _monthView = _monthView == _MonthView.choose && _summary != null
            ? _MonthView.report
            : null;
      }
    });
  }

  Future<void> _readMonth() async {
    final report = await widget.readMonth(_month.text);
    if (mounted && report != null) {
      setState(() {
        _summary = report;
        _monthView = _MonthView.report;
      });
    }
  }

  int? _requestedCategoryPage;

  void _openCategory(({String id, String name, String minor}) category) {
    if (widget.readMonthCategory == null) return;
    widget.clearMessage();
    widget.credential.clear();
    setState(() {
      _monthlyCategory = category;
      _categoryPage = null;
      _requestedCategoryPage = null;
      _monthView = _MonthView.category;
    });
  }

  Future<void> _readCategoryPage(int index) async {
    final category = _monthlyCategory;
    final month = _summary?.month;
    if (category == null || month == null) return;
    final page = await widget.readMonthCategory!(month, category, index);
    if (mounted && page != null) {
      widget.credential.clear();
      setState(() {
        _categoryPage = page;
        _requestedCategoryPage = null;
      });
    }
  }

  void _navigateCategory(int index) {
    if (index == 0 && _categoryPage?.index == 0) return;
    widget.clearMessage();
    setState(() => _requestedCategoryPage = index);
  }

  void _shiftMonth(String month, int offset) {
    final date = DateTime.utc(
      int.parse(month.substring(0, 4)),
      int.parse(month.substring(5)) + offset,
    );
    _chooseMonth(date.toIso8601String().substring(0, 7));
  }

  void _showPage(EntryPage? page) {
    widget.clearMessage();
    widget.credential.clear();
    setState(() {
      _history = page;
      _requestedPage = null;
    });
  }

  void _navigate(int index) {
    if (index == 0) {
      _showPage(switch (_history!.list) {
        EntryList.active => widget.book.firstPage,
        EntryList.deletedTransfers => widget.book.deletedTransfers,
        EntryList.deletedEntries => widget.book.deletedEntries,
      });
      return;
    }
    widget.clearMessage();
    setState(() => _requestedPage = index);
  }

  Future<void> _readPage(int index) async {
    final page = _history!.deleted
        ? await widget.readDeleted!(index, _history!.list)
        : await widget.readPage(index);
    if (mounted && page != null) _showPage(page);
  }

  Map<String, String> get _accounts => {
    for (final MapEntry(:key, :value) in widget.book._accounts.entries)
      if (!value.archived) key: value.name,
  };

  String get _categoryKind => _direction == 'refund' ? 'expense' : _direction;

  Map<String, String> get _categories => {
    for (final MapEntry(:key, :value) in widget.book._categories.entries)
      if (!value.archived && value.kind == _categoryKind) key: value.name,
  };

  void _open(_Form form, {_BookEntry? original}) {
    widget.clearMessage();
    setState(() {
      _form = form;
      _original = original;
      _name.clear();
      _amount.text = original != null
          ? _yuan(original.amountMinor, currencySign: false)
          : (form == _Form.account ? '0' : '');
      _date.text =
          original?.businessDate ??
          DateTime.now().toIso8601String().substring(0, 10);
      _accountKind = 'cash';
      _direction = 'expense';
      _account = original?.accountId ?? _accounts.keys.firstOrNull;
      _destination =
          original?.toAccountId ??
          _accounts.keys.where((id) => id != _account).firstOrNull;
      _category = null;
      _referenceId = null;
      _writeIdentity = null;
      _confirmDiscard = false;
    });
  }

  void _askDiscard() {
    if (widget.busy) return;
    FocusManager.instance.primaryFocus?.unfocus();
    widget.credential.clear();
    if (_form == _Form.delete || _form == _Form.restore) {
      widget.clearMessage();
      setState(() => _form = null);
      return;
    }
    setState(() => _confirmDiscard = true);
  }

  Map<String, String> _identity() =>
      _writeIdentity ??= _newIdentity(_original?.id);

  Map<String, Object?> _transferCommand(_Form form) => {
    'kind': 'transfer',
    'identity': _identity(),
    'sequence': widget.book.firstPage.sequence,
    'change': {
      'action': switch (form) {
        _Form.restore => 'restore',
        _Form.delete => 'delete',
        _ => _original == null ? 'record' : 'revise',
      },
      if (_original != null) 'previousRevisionId': _original!.revisionId,
      if (form == _Form.transfer) ...{
        'amountYuan': _amount.text,
        'businessDate': _date.text,
        'fromAccountId': _account,
        'toAccountId': _destination,
      },
    },
  };

  Future<void> _save(_Form form) async {
    final Map<String, Object?> command = switch (form) {
      _Form.transfer => _transferCommand(form),
      _Form.delete ||
      _Form.restore when _original!.transfer => _transferCommand(form),
      _Form.restore => {
        'kind': 'restoreEntry',
        'identity': _identity(),
        'previousRevisionId': _original!.revisionId,
        'sequence': widget.book.firstPage.sequence,
      },
      _Form.account => {
        'kind': 'account',
        'id': _referenceId ??= _newId(),
        'accountKind': _accountKind,
        'name': _name.text,
        'amountYuan': _amount.text,
        'businessDate': _date.text,
        'identity': _identity(),
      },
      _Form.category => {
        'kind': 'category',
        'id': _referenceId ??= _newId(),
        'categoryKind': _direction,
        'name': _name.text,
      },
      _Form.entry => {
        'kind': 'entry',
        'direction': _direction,
        'amountYuan': _amount.text,
        'businessDate': _date.text,
        'accountId': _account,
        'categoryId': _category,
        'identity': _identity(),
      },
      _Form.revise => {
        'kind': 'reviseEntry',
        'previousRevisionId': _original!.revisionId,
        'amountYuan': _amount.text,
        'businessDate': _date.text,
        'identity': _identity(),
      },
      _Form.delete => {
        'kind': 'deleteEntry',
        'previousRevisionId': _original!.revisionId,
        'identity': _identity(),
      },
    };
    if (await widget.save(command) && mounted) {
      setState(() {
        _form = null;
        _history = null;
        _summary = null;
      });
    }
  }

  @override
  void dispose() {
    _name.dispose();
    _amount.dispose();
    _date.dispose();
    _month.dispose();
    super.dispose();
  }

  Widget _choice(
    String label,
    Map<String, String> options,
    String? selected,
    ValueChanged<String?> change, {
    Key? key,
  }) => DropdownButtonFormField<String>(
    key: key,
    initialValue: selected,
    isExpanded: true,
    decoration: InputDecoration(labelText: label),
    items: [
      for (final MapEntry(:key, :value) in options.entries)
        DropdownMenuItem(
          value: key,
          child: Text(value, maxLines: 1, overflow: TextOverflow.ellipsis),
        ),
    ],
    onChanged: widget.busy ? null : change,
  );

  Widget _text(
    TextEditingController controller,
    String label,
    int limit, {
    TextInputType? keyboard,
    ValueChanged<String>? onChanged,
  }) => TextField(
    controller: controller,
    enabled: !widget.busy,
    maxLength: limit,
    autocorrect: false,
    keyboardType: keyboard,
    onChanged: onChanged,
    decoration: InputDecoration(labelText: label, counterText: ''),
  );

  Widget _credentialField(String action, {bool enabled = true}) => TextField(
    controller: widget.credential,
    enabled: !widget.busy && enabled,
    onChanged: (_) => setState(() {}),
    obscureText: true,
    enableSuggestions: false,
    autocorrect: false,
    enableIMEPersonalizedLearning: false,
    decoration: InputDecoration(
      labelText:
          '$action用${widget.unlock == LedgerUnlock.recovery ? '恢复材料' : '本地口令'}',
    ),
  );

  List<Widget> _transferFields(_Form form) {
    final edit = form == _Form.transfer;
    final deleting = form == _Form.delete;
    final restoring = form == _Form.restore;
    final original = _original;
    final action = deleting
        ? '删除'
        : restoring
        ? '恢复'
        : original == null
        ? '新增'
        : '编辑';
    final accounts = _accounts;
    final same = _account == _destination;
    final available =
        accounts.containsKey(_account) && accounts.containsKey(_destination);
    final ready =
        deleting ||
        (available &&
            !same &&
            _amount.text.isNotEmpty &&
            _date.text.isNotEmpty);
    String balance(String id) =>
        '${widget.book._accounts[id]!.name}（当前 ${_yuan(widget.book.balances[id]!)}）';
    return [
      Text('$action转账', style: Theme.of(context).textTheme.titleMedium),
      if (original != null)
        Text(
          '${restoring ? "已删除记录" : "原记录"}\n${original.describe(widget.book)}',
        ),
      if (edit) ...[
        _choice(
          '转出账户',
          accounts,
          accounts.containsKey(_account) ? _account : null,
          (value) => setState(() => _account = value),
        ),
        _choice(
          '转入账户',
          accounts,
          accounts.containsKey(_destination) ? _destination : null,
          (value) => setState(() => _destination = value),
        ),
        _text(
          _amount,
          '金额（CNY）',
          24,
          keyboard: const TextInputType.numberWithOptions(decimal: true),
          onChanged: (_) => setState(() {}),
        ),
        _text(_date, '业务日期（YYYY-MM-DD）', 10, onChanged: (_) => setState(() {})),
      ],
      if (!deleting && !available)
        const Text('请核对双方账户是否仍可用。')
      else if (same)
        const Text('转出和转入必须选择不同账户。')
      else ...[
        if (original != null && !restoring)
          Text(
            '撤回原转账\n${balance(original.accountId)} 增加 ${_yuan(original.amountMinor)}\n${balance(original.toAccountId!)} 减少 ${_yuan(original.amountMinor)}',
          ),
        if (!deleting && _amount.text.isNotEmpty)
          Text(
            '${original != null && edit ? "改为以下转账" : "本次转账"}\n${balance(_account!)} 转出 ¥${_amount.text}\n${balance(_destination!)} 转入 ¥${_amount.text}',
          ),
        const Text('两侧余额同时更新，不计入日常收支。'),
      ],
      _credentialField(deleting || restoring ? action : '保存', enabled: ready),
      FilledButton(
        onPressed: widget.busy || !ready || _missingCredential
            ? null
            : () => _save(form),
        child: Text(edit ? '确认转账' : '确认$action'),
      ),
      if (widget.message case final message?)
        Semantics(liveRegion: true, child: Text(message)),
      TextButton(
        onPressed: widget.busy ? null : _askDiscard,
        child: Text(edit ? '取消录入' : '取消$action'),
      ),
    ];
  }

  List<Widget> _fields(_Form form) {
    if (form == _Form.transfer || _original?.transfer == true) {
      return _transferFields(form);
    }
    final entry = form == _Form.entry;
    final refund = entry ? _direction == 'refund' : _original?.kind == 'refund';
    final account = form == _Form.account;
    final deleting = form == _Form.delete;
    final restoring = form == _Form.restore;
    final archived =
        (restoring || form == _Form.revise) &&
        (widget.book._accounts[_original!.accountId]!.archived ||
            widget.book._categories[_original!.categoryId]!.archived);
    final action = deleting
        ? '删除'
        : restoring
        ? '恢复'
        : '保存';
    final hasReferences = !entry || (_account != null && _category != null);
    final noCategories = _categories.isEmpty;
    return [
      Text(switch (form) {
        _Form.account => '新建账户',
        _Form.category => '新建分类',
        _Form.entry => '记一笔',
        _Form.revise => refund ? '编辑退款' : '编辑收支',
        _Form.delete => refund ? '删除退款' : '删除收支',
        _Form.restore => refund ? '恢复退款' : '恢复收支',
        _Form.transfer => throw StateError('转账使用独立表单'),
      }),
      if (_original case final original?) ...[
        Text(
          '${restoring ? "已删除记录" : "原记录"}\n${original.describe(widget.book)}',
        ),
        if (refund && form == _Form.revise)
          const Text('修改后按新的到账日期和金额重算收款账户余额与分类净支出，原消费保持不变。'),
        if (deleting || restoring)
          Text(original.changeImpact(widget.book, restoring: restoring)),
        if (archived)
          Text(
            restoring ? '原账户或分类已归档，暂时无法恢复这笔流水。' : '原账户或分类已归档，重新启用后才能编辑这笔流水。',
          ),
      ],
      if (account || form == _Form.category)
        _text(_name, account ? '账户名称' : '分类名称', 64),
      if (account)
        _choice(
          '账户类型',
          _accountKinds,
          _accountKind,
          (value) => setState(() => _accountKind = value!),
        )
      else if (entry || form == _Form.category)
        _choice(
          '收支类型',
          entry && widget.book.ordinary ? _entryKinds : _directions,
          _direction,
          (value) {
            setState(() {
              _direction = value!;
              _category = null;
            });
          },
        ),
      if (entry) ...[
        _choice(
          refund ? '收款账户' : '资金账户',
          _accounts,
          _account,
          (value) => setState(() => _account = value),
        ),
        _choice(
          refund ? '支出分类' : '分类',
          _categories,
          _category,
          (value) => setState(() => _category = value),
          key: ValueKey(_direction),
        ),
        if (noCategories)
          if (widget.book.ordinary &&
              widget.book._categories.values.any(
                (category) =>
                    category.kind == _categoryKind && category.archived,
              ))
            Text('${_directions[_categoryKind]}分类已全部归档。可返回「管理账户和分类」重新启用，或新建分类。')
          else
            Text('请先新建${_directions[_categoryKind]}分类。'),
        if (refund) const Text('按实际到账日期冲减当月分类支出，不修改原消费。'),
      ],
      if (!deleting && !restoring && form != _Form.category) ...[
        _text(
          _amount,
          account ? '期初金额（CNY）' : '金额（CNY）',
          24,
          keyboard: TextInputType.numberWithOptions(
            decimal: true,
            signed: account,
          ),
        ),
        _text(
          _date,
          account
              ? '生效日期（YYYY-MM-DD）'
              : refund
              ? '到账日期（YYYY-MM-DD）'
              : '业务日期（YYYY-MM-DD）',
          10,
        ),
      ],
      if (_needsCredential && !archived)
        _credentialField(action, enabled: hasReferences),
      FilledButton(
        onPressed:
            widget.busy || archived || !hasReferences || _missingCredential
            ? null
            : () => _save(form),
        child: Text(deleting || restoring ? '确认$action' : '保存到本机'),
      ),
      if (widget.message case final message?)
        Semantics(liveRegion: true, child: Text(message)),
      TextButton(
        onPressed: widget.busy ? null : _askDiscard,
        child: Text(deleting || restoring ? '取消$action' : '取消录入'),
      ),
    ];
  }

  List<Widget> _overview(LocalBook book) => [
    if (widget.message case final message?)
      Semantics(liveRegion: true, child: Text(message)),
    if (book.readOnly)
      const Text('固定验收账簿仅供查看')
    else
      Wrap(
        spacing: 8,
        runSpacing: 4,
        children: [
          OutlinedButton(
            onPressed: widget.busy ? null : () => _open(_Form.account),
            child: const Text('新建账户'),
          ),
          OutlinedButton(
            onPressed: widget.busy ? null : () => _open(_Form.category),
            child: const Text('新建分类'),
          ),
          FilledButton(
            onPressed: widget.busy || _accounts.isEmpty
                ? null
                : () => _open(_Form.entry),
            child: const Text('记一笔'),
          ),
          if (widget.book.ordinary)
            OutlinedButton(
              onPressed: widget.busy || _accounts.length < 2
                  ? null
                  : () => _open(_Form.transfer),
              child: const Text('转账'),
            ),
          if (book.ordinary &&
              (book._accounts.isNotEmpty || book._categories.isNotEmpty))
            OutlinedButton(
              onPressed: widget.busy ? null : () => _manage(true),
              child: const Text('管理账户和分类'),
            ),
        ],
      ),
    OutlinedButton(
      onPressed: widget.busy ? null : _openMonths,
      child: const Text('查看月汇总'),
    ),
    OutlinedButton(
      onPressed: widget.busy ? null : () => _archive(true),
      child: const Text('新建加密归档'),
    ),
    OutlinedButton(
      onPressed: widget.busy ? null : widget.openCsvPreview,
      child: const Text('预览 CSV 导入'),
    ),
    if (!book.readOnly && widget.openCsvImport != null)
      OutlinedButton(
        onPressed: widget.busy ? null : widget.openCsvImport,
        child: const Text('CSV 导入任务'),
      ),
    Text('账户余额', style: Theme.of(context).textTheme.titleMedium),
    if (book._accounts.isEmpty) const Text('请先建立账户并确认期初金额。'),
    if (book.ordinary &&
        !book.readOnly &&
        book.adjustments == null &&
        _accounts.isNotEmpty)
      const Text('对账需要保存原因。请先新建加密归档，再到「CSV 导入任务」核对备份并升级账簿。'),
    for (final MapEntry(:key, :value) in book._accounts.entries) ...[
      Text(
        '${value.name} · ${_accountKinds[value.kind]} · ${_yuan(book.balances[key]!)}${value.archived ? " · 已归档" : ""}',
      ),
      if (book.adjustments?[key] case final latest?) ...[
        Text(
          '上次对账 ${latest.businessDate} · 目标 ${_yuan(latest.target)} · 差额 ${latest.signedDelta}',
        ),
        if (latest.reason.isNotEmpty) Text('原因 · ${latest.reason}'),
        if (book.balances[key] != latest.target)
          const Text('余额与上次目标不同，已保留原差额。如有需要，请重新对账。'),
      ],
      if (!book.readOnly &&
          !value.archived &&
          book.adjustments != null &&
          widget.previewAdjustment != null)
        OutlinedButton(
          onPressed: widget.busy ? null : () => _adjust(key),
          child: Text('核对${value.name}余额'),
        ),
      if (book.ordinary &&
          !book.readOnly &&
          !value.archived &&
          widget.previewOpening != null)
        if (book._openings[key] case final opening?)
          TextButton(
            onPressed: widget.busy
                ? null
                : () => _adjust(key, opening: opening),
            child: Text('修改${value.name}期初'),
          )
        else
          const Text('无法确定唯一有效的期初记录，暂时无法修改。'),
    ],
    Text('分类', style: Theme.of(context).textTheme.titleMedium),
    if (book._categories.isEmpty) const Text('还没有分类。'),
    for (final category in book._categories.values)
      Text(
        '${category.name} · ${_directions[category.kind]}${category.archived ? " · 已归档" : ""}',
      ),
    for (final deleted in [book.deletedEntries, book.deletedTransfers].nonNulls)
      TextButton(
        onPressed: widget.busy ? null : () => _showPage(deleted),
        child: Text(deleted.title),
      ),
    Text('最近流水（最多 20 笔）', style: Theme.of(context).textTheme.titleMedium),
    TextButton(
      onPressed: widget.busy ? null : () => _showPage(book.firstPage),
      child: const Text('查看完整流水'),
    ),
    ..._entryRows(book, book.firstPage),
  ];

  List<Widget> _monthlyView() {
    if (_monthView == _MonthView.choose) {
      return [
        Text('查询月汇总', style: Theme.of(context).textTheme.titleMedium),
        _text(_month, '业务月份（YYYY-MM）', 7),
        if (_needsCredential) _credentialField('查询'),
        FilledButton(
          onPressed: widget.busy || _missingCredential ? null : _readMonth,
          child: const Text('读取月汇总'),
        ),
        if (widget.message case final message?)
          Semantics(liveRegion: true, child: Text(message)),
        TextButton(
          onPressed: widget.busy ? null : _leaveMonth,
          child: const Text('取消查询'),
        ),
      ];
    }
    final summary = _summary!;
    if (_monthView == _MonthView.category) {
      return _categoryView(widget.book, summary);
    }
    return [
      Text(
        '${summary.month} 月汇总',
        style: Theme.of(context).textTheme.titleMedium,
      ),
      Wrap(
        children: [
          TextButton(
            onPressed: widget.busy || summary.month == '0001-01'
                ? null
                : () => _shiftMonth(summary.month, -1),
            child: const Text('上个月'),
          ),
          TextButton(
            onPressed: widget.busy ? null : () => _chooseMonth(summary.month),
            child: const Text('选择月份'),
          ),
          TextButton(
            onPressed: widget.busy || summary.month == '9999-12'
                ? null
                : () => _shiftMonth(summary.month, 1),
            child: const Text('下个月'),
          ),
        ],
      ),
      if (!summary.hasActivity) const Text('这个月没有收支或退款。'),
      Text('收入 ${_yuan(summary.income)}'),
      Text('净支出 ${_yuan(summary.netExpense)}'),
      Text('结余 ${_yuan(summary.surplus)}'),
      Text('毛支出 ${_yuan(summary.expense)} · 退款 ${_yuan(summary.refund)}'),
      Text('支出分类净额', style: Theme.of(context).textTheme.titleSmall),
      if (summary.categories.isEmpty) const Text('还没有支出分类。'),
      for (final row in summary.categories)
        if (widget.book.ordinary && widget.readMonthCategory != null)
          TextButton(
            onPressed: widget.busy ? null : () => _openCategory(row),
            child: Text('${row.name} · ${_yuan(row.minor)}'),
          )
        else
          Text('${row.name} · ${_yuan(row.minor)}'),
      TextButton(
        onPressed: widget.busy ? null : _leaveMonth,
        child: const Text('返回账簿'),
      ),
    ];
  }

  List<Widget> _categoryView(LocalBook book, MonthlySummary summary) {
    final category = _monthlyCategory!;
    final page = _categoryPage;
    if (page == null) {
      return [
        Text(
          '${summary.month} · ${category.name}',
          style: Theme.of(context).textTheme.titleMedium,
        ),
        Text('分类净支出 ${_yuan(category.minor)}'),
        const Text('明细包含当月支出和退款，跨页后各页合计才是完整明细。'),
        if (_needsCredential) _credentialField('查询'),
        FilledButton(
          onPressed: widget.busy || _missingCredential
              ? null
              : () => _readCategoryPage(0),
          child: const Text('读取分类明细'),
        ),
        if (widget.message case final message?)
          Semantics(liveRegion: true, child: Text(message)),
        TextButton(
          onPressed: widget.busy ? null : _leaveMonth,
          child: const Text('返回月汇总'),
        ),
      ];
    }
    final requested = _requestedCategoryPage;
    return [
      Text(
        '${page.month} · ${page.categoryName} · 第 ${page.index + 1} 页',
        style: Theme.of(context).textTheme.titleMedium,
      ),
      Text('分类净支出 ${_yuan(page.netExpenseMinor)}'),
      if (requested case final next?) ...[
        if (_needsCredential) _credentialField('翻页'),
        FilledButton(
          onPressed: widget.busy || _missingCredential
              ? null
              : () => _readCategoryPage(next),
          child: Text('读取第 ${next + 1} 页'),
        ),
        TextButton(
          onPressed: widget.busy
              ? null
              : () => setState(() => _requestedCategoryPage = null),
          child: const Text('取消翻页'),
        ),
      ] else ...[
        Wrap(
          children: [
            if (page.index > 0)
              TextButton(
                onPressed: widget.busy
                    ? null
                    : () => _navigateCategory(page.index - 1),
                child: const Text('上一页'),
              ),
            if (page.hasMore)
              TextButton(
                onPressed: widget.busy
                    ? null
                    : () => _navigateCategory(page.index + 1),
                child: const Text('下一页'),
              ),
            TextButton(
              onPressed: widget.busy ? null : _leaveMonth,
              child: const Text('返回月汇总'),
            ),
          ],
        ),
        if (page.entries.isEmpty) const Text('这个月没有该分类明细。'),
        for (final entry in page.entries)
          Text(_BookEntry.fromCategoryEntry(entry).describe(book)),
        if (page.hasMore)
          OutlinedButton(
            onPressed: widget.busy
                ? null
                : () => _navigateCategory(page.index + 1),
            child: const Text('继续查看下一页'),
          ),
      ],
      if (widget.message case final message?)
        Semantics(liveRegion: true, child: Text(message)),
    ];
  }

  List<Widget> _historyView(LocalBook book, EntryPage page) => [
    Text(
      '${page.title} · 第 ${page.index + 1} 页',
      style: Theme.of(context).textTheme.titleMedium,
    ),
    if (page.list == EntryList.deletedEntries)
      const Text('仅列出手动删除的收入、支出和退款，不含 CSV 批次撤销的记录。'),
    if (_requestedPage case final next?) ...[
      if (_needsCredential) _credentialField('翻页'),
      FilledButton(
        onPressed: widget.busy || _missingCredential
            ? null
            : () => _readPage(next),
        child: Text('读取第 ${next + 1} 页'),
      ),
      TextButton(
        onPressed: widget.busy ? null : () => _showPage(page),
        child: const Text('取消翻页'),
      ),
    ] else ...[
      Wrap(
        children: [
          if (page.index > 0)
            TextButton(
              onPressed: widget.busy ? null : () => _navigate(page.index - 1),
              child: const Text('上一页'),
            ),
          if (page.hasMore)
            TextButton(
              onPressed: widget.busy ? null : () => _navigate(page.index + 1),
              child: const Text('下一页'),
            ),
          TextButton(
            onPressed: widget.busy ? null : () => _showPage(null),
            child: const Text('返回账簿'),
          ),
        ],
      ),
      if (!page.hasMore && page._entries.isNotEmpty) const Text('已到最后一页'),
      ..._entryRows(book, page),
      if (page.hasMore)
        OutlinedButton(
          onPressed: widget.busy ? null : () => _navigate(page.index + 1),
          child: const Text('继续查看下一页'),
        ),
    ],
    if (widget.message case final message?)
      Semantics(liveRegion: true, child: Text(message)),
  ];

  List<Widget> _entryRows(LocalBook book, EntryPage page) => [
    if (page._entries.isEmpty) const Text('还没有流水。'),
    for (final entry in page._entries) ...[
      Text(entry.describe(book)),
      if (page.deleted && !book.readOnly)
        TextButton.icon(
          icon: const Icon(Icons.restore),
          label: Text('恢复这笔${entry.label}'),
          onPressed: widget.busy
              ? null
              : () => _open(_Form.restore, original: entry),
        )
      else if (!book.readOnly)
        Wrap(
          children: [
            TextButton.icon(
              icon: const Icon(Icons.edit_outlined),
              label: Text('编辑这笔${entry.label}'),
              onPressed: widget.busy
                  ? null
                  : () => _open(
                      entry.transfer ? _Form.transfer : _Form.revise,
                      original: entry,
                    ),
            ),
            TextButton.icon(
              icon: const Icon(Icons.delete_outline),
              label: Text('删除这笔${entry.label}'),
              onPressed: widget.busy
                  ? null
                  : () => _open(_Form.delete, original: entry),
            ),
          ],
        ),
    ],
  ];

  @override
  Widget build(BuildContext context) {
    if (_managing) {
      return _ReferenceManager(
        panel: widget,
        credentialField: _credentialField,
        leave: () => _manage(false),
        invalidateSummary: () => setState(() => _summary = null),
      );
    }
    if (_adjusting case final edit?) {
      return _BalanceForm(
        panel: widget,
        account: edit.account,
        opening: edit.opening,
        credentialField: _credentialField,
        leave: (saved) => _adjust(null, saved: saved),
      );
    }
    final form = _form;
    final history = _history;
    final children = _archiving
        ? <Widget>[
            ArchiveForm(
              credential: widget.credential,
              unlock: widget.unlock,
              busy: widget.busy,
              message: widget.message,
              save: widget.export,
              leave: () => _archive(false),
            ),
          ]
        : _monthView != null
        ? _monthlyView()
        : form == null
        ? history == null
              ? _overview(widget.book)
              : _historyView(widget.book, history)
        : _confirmDiscard
        ? _discardChoices(
            resume: () => setState(() => _confirmDiscard = false),
            discard: () => setState(() => _form = null),
          )
        : _fields(form);
    return PopScope(
      canPop:
          !_archiving && form == null && history == null && _monthView == null,
      onPopInvokedWithResult: (didPop, _) {
        if (didPop || widget.busy) return;
        if (_archiving) {
          _archive(false);
        } else if (_monthView != null) {
          _leaveMonth();
        } else if (form != null) {
          _askDiscard();
        } else {
          _showPage(_requestedPage == null ? null : history);
        }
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
