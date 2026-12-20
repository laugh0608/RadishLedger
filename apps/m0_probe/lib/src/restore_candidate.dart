import 'dart:typed_data';

import 'bootstrap.dart';
import 'bootstrap_selection.dart';
import 'internal_ledger.dart';
import 'restore_archive.dart';

class RestoreCandidate {
  RestoreCandidate._(this.id, this.generation, this.ready, this.canProvision);

  factory RestoreCandidate.fromReport(Object? report) {
    if (report is! Map<String, dynamic> ||
        !BootstrapSelection.validIdentity(report['candidate']) ||
        !BootstrapSelection.validIdentity(report['generation']) ||
        report['ready'] is! bool ||
        report['canProvision'] is! bool) {
      throw const BootstrapFailure('invalid_response');
    }
    return RestoreCandidate._(
      report['candidate'] as String,
      report['generation'] as String,
      report['ready'] as bool,
      report['canProvision'] as bool,
    );
  }

  final String id;
  final String generation;
  final bool ready;
  final bool canProvision;

  static Future<RestoreCandidate?> locate(InternalLedger ledger) async {
    final result = await ledger.service.core({
      'kind': 'locateRestoreCandidate',
    }, Uint8List(0));
    try {
      result.requireSuccess();
      final entry = result.report['restoreCandidate'];
      return entry == null ? null : RestoreCandidate.fromReport(entry);
    } finally {
      result.clear();
    }
  }

  static Future<RestoreCandidate> register(
    InternalLedger ledger,
    RestoreArchive archive,
    Uint8List password,
  ) async {
    final result = await archive.callForCandidate(ledger, {
      'kind': 'registerRestoreCandidate',
    }, password);
    try {
      result.requireSuccess();
      return RestoreCandidate.fromReport(result.report);
    } finally {
      result.clear();
    }
  }

  Future<Uint8List> authenticate(
    InternalLedger ledger,
    void Function() requireCurrent, {
    bool provision = false,
  }) async {
    final platform = ledger.service.platform;
    if ((await platform.capabilities())['supported'] != true) {
      throw const BootstrapFailure('authentication_unavailable');
    }
    requireCurrent();
    try {
      return await platform.read(id, generation);
    } on BootstrapFailure catch (error) {
      if (!provision ||
          !canProvision ||
          (error.code != 'item_missing' && error.code != 'material_missing')) {
        rethrow;
      }
    }
    requireCurrent();
    final result = await ledger.service.core({
      'kind': 'newRestoreProtection',
      'candidate': id,
    }, Uint8List(0));
    try {
      result.requireSuccess();
      final owner = RestoreCandidate.fromReport(result.report);
      if (owner.id != id ||
          owner.generation != generation ||
          !owner.canProvision ||
          result.secret.length != 32) {
        throw const BootstrapFailure('invalid_response');
      }
      requireCurrent();
      await platform.createRestoreCandidate(id, generation, result.secret);
    } finally {
      result.clear();
    }
    requireCurrent();
    return platform.read(id, generation);
  }

  Future<Map<String, dynamic>> prepare(
    InternalLedger ledger,
    RestoreArchive archive,
    Uint8List password,
    void Function() requireCurrent,
  ) async {
    final secret = await authenticate(ledger, requireCurrent, provision: true);
    try {
      requireCurrent();
      final result = await archive.callForCandidate(
        ledger,
        {'kind': 'prepareRestoreCandidate', 'candidate': id},
        password,
        protection: secret,
      );
      return _report(result);
    } finally {
      secret.fillRange(0, secret.length, 0);
    }
  }

  Future<Map<String, dynamic>> reopen(
    InternalLedger ledger,
    void Function() requireCurrent,
  ) async {
    final secret = await authenticate(ledger, requireCurrent);
    try {
      requireCurrent();
      return _report(
        await ledger.service.core({
          'kind': 'reopenRestoreCandidate',
          'candidate': id,
        }, secret),
      );
    } finally {
      secret.fillRange(0, secret.length, 0);
    }
  }

  Map<String, dynamic> _report(BootstrapResult result) {
    try {
      result.requireSuccess();
      if (result.report['candidate'] != id ||
          result.report['activeQueueCount'] != 0 ||
          result.report['canSelect'] is! bool) {
        throw const BootstrapFailure('invalid_response');
      }
      return RestoreArchive.verifiedReport(result.report);
    } finally {
      result.clear();
    }
  }
}
