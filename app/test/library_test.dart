import 'dart:io';

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pelagrade/src/engine/engine.dart';
import 'package:pelagrade/src/engine/mock_engine.dart';
import 'package:pelagrade/src/state/exporter.dart';
import 'package:pelagrade/src/state/item.dart';
import 'package:pelagrade/src/state/library.dart';
import 'package:pelagrade/src/state/media_pool.dart';

import 'helpers.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  late Setup setup;
  late ProviderContainer c;
  Library library() => c.read(libraryProvider.notifier);
  Item item(String name) => c.read(libraryProvider).items.firstWhere((i) => i.name == name);

  setUp(() {
    setup = Setup();
    c = setup.container();
  });
  tearDown(() {
    c.dispose();
    setup.dispose();
  });

  test('a folder is corrected, and a bad file does not stop the rest', () async {
    expect(await library().add([setup.dive]), 4);
    await settled(c);
    expect(item('reef.jpg').isReady, isTrue);
    expect(item('turtle.mp4').duration, 12);
    expect(item('deep.JPG').edits!.check, isTrue);
    expect(item('broken.jpg').status, ItemStatus.failed);
    expect(item('broken.jpg').error, contains('could not be read'));
    expect(await library().add([setup.dive]), 0, reason: 'nothing is added twice');
  });

  test('adding a folder again skips earlier exports', () async {
    for (final name in ['reef_pelagrade.jpg', 'reef_pelagrade_2.jpg']) {
      File(setup.file('Pelagrade/$name')).createSync(recursive: true);
    }
    expect(await library().add([setup.dive]), 4);
  });

  test('one drag is one undo step, and undo restores the exact edits', () async {
    await library().add([setup.file('reef.jpg')]);
    await settled(c);
    final id = item('reef.jpg').id, before = item('reef.jpg').edits;
    library().startDrag(id);
    for (var v = 13; v <= 40; v++) {
      library().drag(id, {'set': {'exposure': v}});
    }
    library().endDrag(id);
    expect(item('reef.jpg').edits!.value('exposure'), 40);
    expect(item('reef.jpg').undo, hasLength(1));
    library().undo(id);
    expect(item('reef.jpg').edits, same(before));
    library().redo(id);
    expect(item('reef.jpg').edits!.value('exposure'), 40);
    expect(item('reef.jpg').edits!.isManual('exposure'), isTrue);
  });

  test('a drag that changes nothing adds no undo step', () async {
    await library().add([setup.file('reef.jpg')]);
    await settled(c);
    library().startDrag(item('reef.jpg').id);
    library().endDrag(item('reef.jpg').id);
    expect(item('reef.jpg').undo, isEmpty);
  });

  test('edits and undo steps survive a restart', () async {
    await library().add([setup.file('reef.jpg')]);
    await settled(c);
    final id = item('reef.jpg').id;
    library().change(id, {'set': {'warmth': 25}});
    library().change(id, {'look': 'vivid'});
    library().flush();
    c.dispose();

    c = setup.container();
    final restored = item('reef.jpg');
    expect(restored.isReady, isTrue);
    expect(restored.edits!.look, 'vivid');
    expect(restored.edits!.json['measured'], {'gains': [2.0, 1.0, 0.8]});
    library()
      ..undo(id)
      ..undo(id);
    expect(item('reef.jpg').edits!.json, restored.auto!.json);
  });

  test('pasting keeps each photo on its own Auto values', () async {
    await library().add([setup.file('reef.jpg'), setup.file('deep.JPG')]);
    await settled(c);
    library()
      ..change(item('reef.jpg').id, {'look': 'vivid', 'set': {'exposure': 30}})
      ..copy(item('reef.jpg').id)
      ..paste([item('deep.JPG').id]);
    final pasted = item('deep.JPG').edits!;
    expect(pasted.look, 'vivid');
    expect(pasted.value('exposure'), pasted.autoValue('exposure') + 18);
    expect(pasted.check, isTrue);
  });

  test('removing an item keeps the original file', () async {
    await library().add([setup.file('reef.jpg')]);
    await settled(c);
    library().remove({item('reef.jpg').id});
    expect(c.read(libraryProvider).items, isEmpty);
    expect(File(setup.file('reef.jpg')).existsSync(), isTrue);
  });

  test('export never overwrites, and skips what is not ready', () async {
    await library().add([setup.dive]);
    await settled(c);
    final out = '${setup.folder.path}/out';
    Future<void> run() => c
        .read(exporterProvider.notifier)
        .start(c.read(libraryProvider).items, photos: ExportFormat.jpeg, clips: ExportFormat.hevc, folder: out);
    await run();
    final state = c.read(exporterProvider);
    expect(state.finished, hasLength(3));
    expect(state.failures, isEmpty);
    await run();
    final names = Directory(out).listSync().map((f) => f.uri.pathSegments.last).toSet();
    expect(names, containsAll(['reef_pelagrade.jpg', 'reef_pelagrade_2.jpg', 'turtle_pelagrade.mp4']));
    expect(File(setup.file('reef.jpg')).readAsStringSync(), 'original');
  });

  test('stopping an export ends it without reporting a failure', () async {
    c.dispose();
    final slow = Setup(engine: MockEngine(autoTime: const Duration(milliseconds: 60)));
    addTearDown(slow.dispose);
    c = slow.container();
    await library().add([slow.file('reef.jpg'), slow.file('deep.JPG')]);
    await settled(c);
    final exporter = c.read(exporterProvider.notifier);
    final done = exporter.start(
      c.read(libraryProvider).items,
      photos: ExportFormat.jpeg,
      clips: ExportFormat.hevc,
      folder: '${slow.folder.path}/out',
    );
    await Future<void>.delayed(const Duration(milliseconds: 20));
    exporter.cancel();
    await done;
    expect(c.read(exporterProvider).cancelled, isTrue);
    expect(c.read(exporterProvider).finished, isEmpty);
    expect(c.read(exporterProvider).failures, isEmpty);
  });

  test('the pool closes old files but never one in use', () async {
    final pool = MediaPool(setup.engine, limit: 2);
    await pool.use('a.jpg', (a) async {
      for (final other in ['b.jpg', 'c.jpg', 'd.jpg']) {
        await pool.use(other, (_) async {});
      }
      await Future<void>.delayed(Duration.zero);
      expect(setup.engine.closed, isNot(contains(a.handle)));
    });
    expect(setup.engine.closed, hasLength(2));
    await expectLater(pool.use('broken.jpg', (_) async {}), throwsA(isA<EngineException>()));
  });
}
