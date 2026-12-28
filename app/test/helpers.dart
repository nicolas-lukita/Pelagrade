import 'dart:io';

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:path/path.dart' as p;
import 'package:pelagrade/src/engine/mock_engine.dart';
import 'package:pelagrade/src/state/library.dart';
import 'package:pelagrade/src/state/storage.dart';

class Setup {
  Setup({MockEngine? engine}) : engine = engine ?? MockEngine(), folder = Directory.systemTemp.createTempSync('pelagrade') {
    for (final name in ['reef.jpg', 'deep.JPG', 'turtle.mp4', 'broken.jpg', 'notes.txt', '.hidden.jpg']) {
      final f = File(p.join(folder.path, 'dive', name))..createSync(recursive: true);
      f.writeAsStringSync('original');
    }
  }

  final MockEngine engine;
  final Directory folder;

  String get dive => p.join(folder.path, 'dive');
  String file(String name) => p.join(dive, name);

  ProviderContainer container() => ProviderContainer(
    overrides: [
      engineProvider.overrideWithValue(engine),
      storageProvider.overrideWithValue(Storage(Directory(p.join(folder.path, 'app')))),
    ],
  );

  void dispose() => folder.deleteSync(recursive: true);
}

Future<void> settled(ProviderContainer c) async {
  while (c.read(libraryProvider).busy > 0) {
    await Future<void>.delayed(const Duration(milliseconds: 5));
  }
}
