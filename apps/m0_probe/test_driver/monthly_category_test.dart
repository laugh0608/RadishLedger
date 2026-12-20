import 'dart:io';

import 'package:integration_test/integration_test_driver_extended.dart';

Future<void> main() async {
  final evidence = Directory('../../local-evidence/m0-c/r05-android');
  await evidence.create(recursive: true);
  await integrationDriver(
    writeResponseOnFailure: true,
    onScreenshot: (name, bytes, [arguments]) async {
      if (!name.startsWith('android-r05-category-page-') || bytes.isEmpty) {
        return false;
      }
      await File('${evidence.path}/$name.png').writeAsBytes(bytes);
      return true;
    },
  );
}
