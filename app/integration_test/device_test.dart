import 'dart:convert';
import 'dart:ffi';
import 'dart:io';

import 'package:ffi/ffi.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';
import 'package:pelagrade/main.dart';
import 'package:pelagrade/src/engine/bindings.dart';
import 'package:pelagrade/src/engine/engine.dart';
import 'package:pelagrade/src/engine/native_engine.dart';
import 'package:pelagrade/src/state/library.dart';
import 'package:pelagrade/src/state/storage.dart';

import 'clips.dart';

/// Runs on a real device, simulator or desktop: the engine, the system's video
/// tools and the screens together. `flutter test integration_test -d <device>`
void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();
  late NativeEngine engine;
  late Directory folder;

  setUpAll(() async {
    engine = NativeEngine.load();
    folder = Directory('${(await getTemporaryDirectory()).path}/pelagrade_test');
    if (folder.existsSync()) folder.deleteSync(recursive: true);
    folder.createSync(recursive: true);
  });

  File write(String name, String data) => File('${folder.path}/$name')..writeAsBytesSync(base64Decode(data));

  Future<void> check(String name, String data, {required bool turned, required int bits}) async {
    final media = await engine.open(write(name, data).path);
    final (w, h) = turned ? (280, 512) : (512, 280);
    expect((media.width, media.height), (w, h));
    expect(media.duration, closeTo(2, 0.1));
    expect(media.fps, closeTo(30, 0.5));
    expect(media.bits, bits);

    final edits = await engine.auto(media).result;
    final original = await engine.preview(media, edits, const PreviewRequest(time: 1, original: true));
    final fixed = await engine.preview(media, edits, const PreviewRequest(time: 1));
    for (final p in [original, fixed]) {
      expect((p.image.width, p.image.height), (w, h));
    }
    expect(fixed.histogram.red, isNot(original.histogram.red), reason: 'Auto must change the picture');

    final watch = Stopwatch()..start();
    for (var i = 0; i < 45; i++) {
      await engine.preview(media, edits, PreviewRequest(time: i / 30, playing: true));
    }
    debugPrint('$name: ${(45000 / watch.elapsedMilliseconds).toStringAsFixed(1)} frames a second while playing');

    final request = ExportRequest('${folder.path}/out_$name', ExportFormat.hevc);
    final out = await engine.export(media, engine.update(edits, {'trim': [0.5, 1.5]}), request).result;
    expect((out.width, out.height), (w, h));
    expect(out.bytes, File(out.path).lengthSync());
    final again = await engine.open(out.path);
    expect((again.width, again.height), (w, h));
    expect(again.duration, closeTo(1, 0.1));
    expect(again.hasAudio, media.hasAudio);
    debugPrint('$name: exported ${again.bits}-bit, ${out.bytes} bytes');

    // The export must look like the preview, not only have the right size.
    final a = await engine.preview(media, edits, const PreviewRequest(time: 1));
    final b = await engine.preview(again, null, const PreviewRequest(time: 0.5));
    final difference = await _difference(a, b);
    debugPrint('$name: mean difference between preview and export is ${difference.toStringAsFixed(2)} of 255');
    expect(difference, lessThan(8));

    final stopped = engine.export(media, edits, ExportRequest('${folder.path}/stopped_$name', ExportFormat.hevc));
    stopped.cancel();
    try {
      await stopped.result;
    } on EngineException catch (e) {
      expect(e.isCancelled, isTrue, reason: e.message);
      expect(File('${folder.path}/stopped_$name').existsSync(), isFalse);
    }
    engine
      ..close(media)
      ..close(again);
  }

  /// The Android emulator has no 10-bit decoder. Real phones that lack one are rare, and get the same message.
  Future<void> tenBit(Future<void> Function() body) async {
    try {
      await body();
    } on EngineException catch (e) {
      if (!Platform.isAndroid || !e.message.contains('cannot decode 10-bit')) rethrow;
      markTestSkipped(e.message);
    }
  }

  testWidgets('H.264 clip with sound', (t) => t.runAsync(() => check('swim.mp4', h264Sound, turned: false, bits: 8)));
  testWidgets('10-bit HEVC clip stored on its side', (t) => t.runAsync(() => tenBit(() => check('turned.mp4', hevcTurned, turned: true, bits: 10))));

  testWidgets('4K clip: time for color alone and for a whole export', (t) => t.runAsync(() => tenBit(() async {
    final media = await engine.open(write('uhd.mp4', hevc4k).path);
    expect((media.width, media.height, media.bits), (3840, 2160, 10));
    final edits = await engine.auto(media).result;
    debugPrint('4K color alone: ${_colorTime(jsonEncode(edits.json))} ms a frame');

    final watch = Stopwatch()..start();
    try {
      final request = ExportRequest('${folder.path}/out_uhd.mp4', ExportFormat.hevc);
      final out = await engine.export(media, edits, request).result;
      expect((out.width, out.height), (3840, 2160));
      debugPrint('4K export: ${(watch.elapsedMilliseconds / 30).round()} ms a frame, with decoding and encoding');
    } on EngineException catch (e) {
      // The Android emulator's encoder stops at 512 x 512; real phones go to 4K.
      if (!Platform.isAndroid || !e.message.contains('cannot write HEVC')) rethrow;
      debugPrint('4K export: not possible here. ${e.message}');
    }
    engine.close(media);
  })), timeout: const Timeout(Duration(minutes: 5)));

  testWidgets('import, Auto, adjust by hand', (t) async {
    final storage = Storage(Directory('${folder.path}/library'));
    final c = ProviderContainer(
      overrides: [engineProvider.overrideWithValue(engine), storageProvider.overrideWithValue(storage)],
    );
    addTearDown(c.dispose);
    await t.pumpWidget(UncontrolledProviderScope(container: c, child: const PelagradeApp()));
    await c.read(libraryProvider.notifier).add([write('grid.mp4', h264Sound).path]);
    for (var i = 0; i < 100 && c.read(libraryProvider).busy > 0; i++) {
      await t.pump(const Duration(milliseconds: 100));
    }
    expect(c.read(libraryProvider).items.single.isReady, isTrue, reason: c.read(libraryProvider).items.single.error);
    await t.pumpAndSettle();
    await t.tap(find.bySemanticsLabel(RegExp('^grid')));
    await t.pumpAndSettle(const Duration(milliseconds: 100), EnginePhase.sendSemanticsUpdate, const Duration(seconds: 20));
    await t.tap(find.text('Adjust'));
    await t.pumpAndSettle();
    expect(find.text('Exposure'), findsWidgets);
  });
}

/// PgFrame in engine/include/pelagrade.h.
final class _Frame extends Struct {
  @Uint32()
  external int format, width, height, stride;
  external Pointer<Uint8> data;
  @Uint32()
  external int uvStride;
  external Pointer<Uint8> uv;
  @Uint32()
  external int fullRange;
}

/// Average milliseconds to correct one 10-bit 4K frame, after one to warm up.
int _colorTime(String edits) => using((arena) {
  const width = 3840, height = 2160, row = width * 2, p010 = 2;
  Pointer<_Frame> frame() {
    final data = arena<Uint8>(row * height * 3 ~/ 2);
    final samples = data.cast<Uint16>().asTypedList(width * height * 3 ~/ 2);
    for (var i = 0; i < samples.length; i++) {
      samples[i] = (300 + i % 400) << 6;
    }
    final f = arena<_Frame>();
    f.ref
      ..format = p010
      ..width = width
      ..height = height
      ..stride = row
      ..data = data
      ..uvStride = row
      ..uv = data + row * height
      ..fullRange = 0;
    return f;
  }

  final input = frame(), output = frame(), text = edits.toNativeUtf8(allocator: arena);
  void render(int i) {
    final reply = pgRenderFrame(text, i / 30, input.cast(), output.cast());
    expect(reply.toDartString(), isNot(contains('"error"')));
    pgStringFree(reply);
  }

  render(0);
  final watch = Stopwatch()..start();
  for (var i = 1; i <= 10; i++) {
    render(i);
  }
  return watch.elapsedMilliseconds ~/ 10;
});

Future<double> _difference(Picture a, Picture b) async {
  final x = (await a.image.toByteData())!.buffer.asUint8List(), y = (await b.image.toByteData())!.buffer.asUint8List();
  expect(x.length, y.length);
  var sum = 0, n = 0;
  for (var i = 0; i < x.length; i++) {
    if (i % 4 == 3) continue;
    sum += (x[i] - y[i]).abs();
    n++;
  }
  return sum / n;
}
