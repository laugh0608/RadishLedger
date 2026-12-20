import 'dart:typed_data';

import 'bootstrap.dart';
import 'bootstrap_selection.dart';
import 'probe.dart';

enum InternalLedgerState {
  empty,
  initializing,
  registered,
  pendingOriginalSwitch,
  pendingCandidateSwitch,
  selectedRestore,
}

enum EntryList { active, deletedTransfers, deletedEntries }

enum LedgerUnlock { password, recovery, system }

typedef LedgerIdentity = (String, String);
typedef InternalLedgerLocation = ({
  InternalLedgerState state,
  LedgerIdentity? identity,
  ActiveRestoreSelection? selection,
});

class ActiveRestoreSelection {
  ActiveRestoreSelection(Map<String, dynamic> report)
    : id = _identity(report['selection']),
      candidate = _identity(report['candidate']),
      generation = _identity(report['generation']),
      originalPresent = report['originalPresent'] is bool
          ? report['originalPresent'] as bool
          : throw const BootstrapFailure('invalid_response');

  static String _identity(Object? value) =>
      BootstrapSelection.validIdentity(value)
      ? value as String
      : throw const BootstrapFailure('invalid_response');

  final String id;
  final String candidate;
  final String generation;
  final bool originalPresent;

  Map<String, Object?> action(Map<String, Object?> operation) => {
    'kind': 'selectedLedger',
    'candidate': candidate,
    'selection': id,
    'operation': operation,
  };

  bool matches(Map<String, dynamic> report) =>
      report['candidate'] == candidate &&
      report['selection'] == id &&
      report['ready'] == true;
}

/// Android 实验目录内的单一位置。账簿与设备身份由 Rust 独立生成。
class InternalLedger {
  InternalLedger(String directory, SystemProtection platform)
    : service = BootstrapService(
        directory,
        run,
        BridgeCandidate.thin,
        platform,
      );

  static const run = '00000000000000000000000000000001';
  final BootstrapService service;

  static Future<InternalLedger> open(SystemProtection platform) async =>
      InternalLedger(await platform.internalLedgerStorage(), platform);

  static LedgerIdentity identity(Map<String, dynamic> report) {
    final vault = report['vault'];
    final device = report['device'];
    if (!BootstrapSelection.validIdentity(vault) ||
        !BootstrapSelection.validIdentity(device)) {
      throw const BootstrapFailure('invalid_response');
    }
    return (vault as String, device as String);
  }

  Future<InternalLedgerLocation> locate() async {
    final result = await service.core({'kind': 'locate'}, Uint8List(0));
    try {
      result.requireSuccess();
      final state = InternalLedgerState.values
          .where((state) => state.name == result.report['state'])
          .firstOrNull;
      return switch (state) {
        InternalLedgerState.empty => (
          state: state!,
          identity: null,
          selection: null,
        ),
        InternalLedgerState.initializing || InternalLedgerState.registered => (
          state: state!,
          identity: identity(result.report),
          selection: null,
        ),
        InternalLedgerState.pendingOriginalSwitch ||
        InternalLedgerState.pendingCandidateSwitch ||
        InternalLedgerState.selectedRestore => (
          state: state!,
          identity: null,
          selection: ActiveRestoreSelection(result.report),
        ),
        null => throw const BootstrapFailure('invalid_response'),
      };
    } finally {
      result.clear();
    }
  }

  Future<BootstrapResult> create(
    Uint8List password, {
    bool includeLedger = false,
  }) async {
    BootstrapResult? generated;
    try {
      if (password.isEmpty || password.length > 1024) {
        throw const BootstrapFailure('invalid_password');
      }
      generated = await service.core({'kind': 'newRecovery'}, Uint8List(0));
      generated.requireSuccess();
      if (generated.secret.length != 80) {
        throw const BootstrapFailure('invalid_response');
      }
      final input = Uint8List(password.length + generated.secret.length)
        ..setAll(0, password)
        ..setAll(password.length, generated.secret);
      final result = await _authenticated(
        {'kind': 'create'},
        input,
        null,
        includeLedger: includeLedger,
      );
      try {
        return BootstrapResult(
          result.status,
          Uint8List.fromList(generated.secret),
        );
      } finally {
        result.clear();
      }
    } finally {
      password.fillRange(0, password.length, 0);
      generated?.clear();
    }
  }

  Future<BootstrapResult> unlock(
    InternalLedgerLocation location,
    LedgerUnlock unlock,
    Uint8List input, {
    bool includeLedger = false,
  }) => _authenticated(
    {
      'kind': location.state == InternalLedgerState.initializing
          ? 'resume'
          : 'inspect',
      'unlock': unlock.name,
    },
    input,
    location.identity,
    includeLedger: includeLedger,
  );

  Future<BootstrapResult> confirm(
    LedgerIdentity expected,
    Uint8List input, {
    bool includeLedger = false,
  }) => _authenticated(
    {'kind': 'confirm'},
    input,
    expected,
    includeLedger: includeLedger,
  );

  Future<BootstrapResult> reissue(LedgerIdentity expected, Uint8List input) =>
      _authenticated({'kind': 'reissueRecovery'}, input, expected);

  Future<BootstrapResult> readEntries(
    LedgerIdentity expected,
    LedgerUnlock unlock,
    Uint8List input, {
    required int index,
    required int sequence,
    EntryList list = EntryList.active,
  }) => _authenticated(
    {
      'kind': 'readEntries',
      if (list == EntryList.deletedTransfers) 'deleted_transfers': true,
      if (list == EntryList.deletedEntries) 'deleted_entries': true,
      'unlock': unlock.name,
      'index': index,
      'sequence': sequence,
    },
    input,
    expected,
  );

  Future<BootstrapResult> readMonth(
    LedgerIdentity expected,
    LedgerUnlock unlock,
    Uint8List input, {
    required String month,
    required int sequence,
  }) => _authenticated(
    {
      'kind': 'readMonth',
      'unlock': unlock.name,
      'month': month,
      'sequence': sequence,
    },
    input,
    expected,
  );

  Future<BootstrapResult> readMonthCategory(
    LedgerIdentity expected,
    LedgerUnlock unlock,
    Uint8List input, {
    required String month,
    required String categoryId,
    required int index,
    required int sequence,
  }) => _authenticated(
    {
      'kind': 'readMonthCategory',
      'unlock': unlock.name,
      'month': month,
      'category_id': categoryId,
      'index': index,
      'sequence': sequence,
    },
    input,
    expected,
  );

  Future<BootstrapResult> previewAdjustment(
    LedgerIdentity expected,
    LedgerUnlock unlock,
    Uint8List credential,
    Map<String, Object?> input,
  ) => _authenticated(
    {'kind': 'previewAdjustment', 'unlock': unlock.name, 'input': input},
    credential,
    expected,
  );

  Future<BootstrapResult> previewOpening(
    LedgerIdentity expected,
    LedgerUnlock unlock,
    Uint8List credential,
    Map<String, Object?> input,
  ) => _authenticated(
    {'kind': 'previewOpening', 'unlock': unlock.name, 'input': input},
    credential,
    expected,
  );

  Future<BootstrapResult> save(
    LedgerIdentity expected,
    LedgerUnlock unlock,
    Uint8List input,
    Map<String, Object?> command,
  ) => _authenticated(
    {'kind': 'saveLocal', 'unlock': unlock.name, 'command': command},
    input,
    expected,
  );

  Future<BootstrapResult> previewCsv(
    LedgerIdentity expected,
    LedgerUnlock unlock,
    Map<String, Object?> preview,
    Uint8List input,
  ) => _authenticated(
    {'kind': 'previewCsv', 'unlock': unlock.name, 'preview': preview},
    input,
    expected,
  );

  Future<BootstrapResult> csvImport(
    LedgerIdentity expected,
    LedgerUnlock unlock,
    Map<String, Object?> operation,
    Uint8List input,
  ) => _authenticated(
    {'kind': 'csvImport', 'unlock': unlock.name, 'operation': operation},
    input,
    expected,
  );

  Future<BootstrapResult> upgradeCsv(
    LedgerIdentity expected,
    LedgerUnlock unlock,
    String directory,
    String stage,
    int passwordBytes,
    Uint8List input, {
    required bool installUndo,
  }) => _authenticated(
    {
      'kind': installUndo ? 'upgradeCsvUndoStorage' : 'upgradeCsvStorage',
      'unlock': unlock.name,
      'input_directory': directory,
      'stage': stage,
      'archive_bytes': passwordBytes,
    },
    input,
    expected,
  );

  Future<BootstrapResult> previewCsvUndo(
    LedgerIdentity expected,
    LedgerUnlock unlock,
    String target,
    String task,
    Uint8List input, {
    Map<String, dynamic>? cursor,
  }) => _authenticated(
    {
      'kind': 'previewCsvUndo',
      'unlock': unlock.name,
      'target': target,
      'task': task,
      'cursor': cursor,
    },
    input,
    expected,
  );

  Future<BootstrapResult> csvUndo(
    LedgerIdentity expected,
    LedgerUnlock unlock,
    String target,
    String task,
    Map<String, Object?> operation,
    Uint8List input,
  ) => _authenticated(
    {
      'kind': 'csvUndo',
      'unlock': unlock.name,
      'target': target,
      'task': task,
      'operation': operation,
    },
    input,
    expected,
  );

  Future<BootstrapResult> csvReferences(
    LedgerIdentity expected,
    LedgerUnlock unlock,
    Uint8List input,
  ) => _authenticated(
    {'kind': 'csvReferences', 'unlock': unlock.name},
    input,
    expected,
  );

  Future<BootstrapResult> _authenticated(
    Map<String, Object?> action,
    Uint8List input,
    LedgerIdentity? expected, {
    bool includeLedger = false,
  }) async {
    final result = await callBootstrap(
      BridgeCandidate.thin,
      service.directory,
      run,
      action,
      input,
      expectedIdentity: expected,
      includeLedger: includeLedger,
    );
    try {
      result.requireSuccess();
      final actual = identity(result.report);
      if (expected != null && expected != actual) {
        throw const BootstrapFailure('selection_changed');
      }
      if (result.report['ready'] is! bool) {
        throw const BootstrapFailure('invalid_response');
      }
      return result;
    } catch (_) {
      result.clear();
      rethrow;
    }
  }
}
