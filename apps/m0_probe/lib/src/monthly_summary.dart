import 'bootstrap.dart';

class MonthlySummary {
  const MonthlySummary._({
    required this.month,
    required this.income,
    required this.expense,
    required this.refund,
    required this.netExpense,
    required this.surplus,
    required this.categories,
  });

  final String month;
  final String income;
  final String expense;
  final String refund;
  final String netExpense;
  final String surplus;
  final List<({String id, String name, String minor})> categories;

  bool get hasActivity => income != '0' || expense != '0' || refund != '0';

  factory MonthlySummary.fromReport(
    Map<String, dynamic> report,
    String month,
    int sequence,
  ) {
    const invalid = BootstrapFailure('invalid_response');
    final data = report['monthSummary'];
    if (data is! Map<String, dynamic> ||
        data['month'] != month ||
        data['sequence'] != sequence) {
      throw invalid;
    }
    String amount(Object? value) {
      if (value is! String || int.tryParse(value)?.toString() != value) {
        throw invalid;
      }
      return value;
    }

    final names = data['categoryNames'];
    final amounts = data['expenseCategoriesMinor'];
    if (names is! Map<String, dynamic> ||
        amounts is! Map<String, dynamic> ||
        names.length != amounts.length) {
      throw invalid;
    }
    final rows = <({String id, String name, String minor})>[];
    for (final entry in amounts.entries) {
      final name = names[entry.key];
      if (name is! String) throw invalid;
      rows.add((id: entry.key, name: name, minor: amount(entry.value)));
    }
    rows.sort((a, b) {
      final byTotal = int.parse(b.minor).compareTo(int.parse(a.minor));
      if (byTotal != 0) return byTotal;
      final byName = a.name.compareTo(b.name);
      return byName != 0 ? byName : a.id.compareTo(b.id);
    });
    return MonthlySummary._(
      month: month,
      income: amount(data['incomeMinor']),
      expense: amount(data['grossExpenseMinor']),
      refund: amount(data['refundMinor']),
      netExpense: amount(data['netExpenseMinor']),
      surplus: amount(data['surplusMinor']),
      categories: rows,
    );
  }
}

class MonthlyCategoryEntry {
  const MonthlyCategoryEntry({
    required this.id,
    required this.revisionId,
    required this.kind,
    required this.businessDate,
    required this.accountId,
    required this.categoryId,
    required this.amountMinor,
  });

  factory MonthlyCategoryEntry.fromJson(dynamic value) {
    const invalid = BootstrapFailure('invalid_response');
    if (value is! Map<String, dynamic>) throw invalid;
    String text(Object? input) {
      if (input is! String || input.isEmpty) throw invalid;
      return input;
    }

    final kind = text(value['kind']);
    if (kind != 'expense' && kind != 'refund') throw invalid;
    final date = text(value['businessDate']);
    if (date.length != 10 || date[4] != '-' || date[7] != '-') throw invalid;
    final amount = text(value['amountMinor']);
    if (int.tryParse(amount)?.toString() != amount) throw invalid;
    return MonthlyCategoryEntry(
      id: text(value['id']),
      revisionId: text(value['revisionId']),
      kind: kind,
      businessDate: date,
      accountId: text(value['accountId']),
      categoryId: text(value['categoryId']),
      amountMinor: amount,
    );
  }

  final String id;
  final String revisionId;
  final String kind;
  final String businessDate;
  final String accountId;
  final String categoryId;
  final String amountMinor;
}

class MonthlyCategoryPage {
  const MonthlyCategoryPage({
    required this.month,
    required this.categoryId,
    required this.categoryName,
    required this.netExpenseMinor,
    required this.sequence,
    required this.index,
    required this.hasMore,
    required this.entries,
  });

  factory MonthlyCategoryPage.fromReport(
    Map<String, dynamic> report, {
    required String month,
    required String categoryId,
    required int index,
    required int sequence,
  }) {
    const invalid = BootstrapFailure('invalid_response');
    final data = report['monthCategoryPage'];
    if (data is! Map<String, dynamic> ||
        data['month'] != month ||
        data['categoryId'] != categoryId ||
        data['pageIndex'] != index ||
        data['sequence'] != sequence ||
        data['categoryName'] is! String ||
        data['netExpenseMinor'] is! String ||
        int.tryParse(data['netExpenseMinor'] as String)?.toString() !=
            data['netExpenseMinor'] ||
        data['hasMore'] is! bool ||
        data['recentEntries'] is! List) {
      throw invalid;
    }
    return MonthlyCategoryPage(
      month: month,
      categoryId: categoryId,
      categoryName: data['categoryName'] as String,
      netExpenseMinor: data['netExpenseMinor'] as String,
      sequence: sequence,
      index: index,
      hasMore: data['hasMore'] as bool,
      entries: [
        for (final row in data['recentEntries'] as List)
          MonthlyCategoryEntry.fromJson(row),
      ],
    );
  }

  final String month;
  final String categoryId;
  final String categoryName;
  final String netExpenseMinor;
  final int sequence;
  final int index;
  final bool hasMore;
  final List<MonthlyCategoryEntry> entries;
}
