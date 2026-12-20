part of 'local_book.dart';

typedef _Opening = ({
  String eventId,
  String revisionId,
  String businessDate,
  String amount,
});

_Opening _readOpening(Object? raw) {
  if (raw is! Map<String, dynamic> ||
      raw.length != 4 ||
      raw['eventId'] is! String ||
      raw['revisionId'] is! String ||
      raw['businessDate'] is! String) {
    throw const BootstrapFailure('invalid_response');
  }
  return (
    eventId: raw['eventId'] as String,
    revisionId: raw['revisionId'] as String,
    businessDate: raw['businessDate'] as String,
    amount: _minorString(raw['amountMinor']),
  );
}

Map<String, _Opening> _readOpenings(Object? raw) {
  if (raw == null) return const {};
  if (raw is! Map<String, dynamic>) {
    throw const BootstrapFailure('invalid_response');
  }
  return raw.map((id, value) => MapEntry(id, _readOpening(value)));
}

final class OpeningPreview extends _BalancePreview {
  OpeningPreview._(super.data, this._original);
  final _Opening _original;
  String get amount => _data['amountMinor'] as String;
  String get resulting => _data['resultingBalanceMinor'] as String;
  @override
  bool get unchanged => amount == _original.amount;

  factory OpeningPreview.read(Object? data) {
    final checked = _previewData(data, 6);
    _minorString(checked['amountMinor']);
    _minorString(checked['resultingBalanceMinor']);
    return OpeningPreview._(checked, _readOpening(checked['original']));
  }
}
