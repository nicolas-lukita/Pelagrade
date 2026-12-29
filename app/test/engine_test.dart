import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:pelagrade/src/engine/engine.dart';
import 'package:pelagrade/src/engine/native_engine.dart';

/// The app's bindings against the real Rust library.
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  late Directory folder;
  late NativeEngine engine;

  setUpAll(() => engine = NativeEngine.load());
  setUp(() => folder = Directory.systemTemp.createTempSync('pelagrade'));
  tearDown(() => folder.deleteSync(recursive: true));

  Future<String> photo() async {
    final recorder = ui.PictureRecorder();
    final canvas = ui.Canvas(recorder);
    canvas.drawRect(const ui.Rect.fromLTWH(0, 0, 640, 480), ui.Paint()..color = const ui.Color(0xFF1C7FA8));
    for (var i = 0; i < 400; i++) {
      canvas.drawRect(
        ui.Rect.fromLTWH(i * 37 % 640, 240 + i * 53 % 240, 14, 10),
        ui.Paint()..color = ui.Color.fromARGB(255, 30 + i % 50, 90 + i * 7 % 90, 100 + i * 5 % 90),
      );
    }
    final image = await recorder.endRecording().toImage(640, 480);
    final png = await image.toByteData(format: ui.ImageByteFormat.png);
    return (File('${folder.path}/reef.png')..writeAsBytesSync(png!.buffer.asUint8List())).path;
  }

  Future<String> clip() async {
    final path = '${folder.path}/swim.mp4';
    final r = await Process.run('ffmpeg', [
      ...['-v', 'error', '-f', 'lavfi', '-i', 'testsrc2=s=640x360:r=30:d=2'],
      ...['-f', 'lavfi', '-i', 'sine=d=2', '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-c:a', 'aac', path],
    ]);
    expect(r.exitCode, 0, reason: '${r.stderr}');
    return path;
  }

  test('photo: open, auto, change, preview, export', () async {
    final media = await engine.open(await photo());
    expect((media.width, media.height, media.kind), (640, 480, MediaKind.photo));
    final auto = await engine.auto(media).result;
    for (final s in engine.info.sliders) {
      expect(auto.value(s.id), inInclusiveRange(s.min, s.max), reason: s.id);
    }

    final brighter = engine.update(auto, {'set': {'exposure': 60}});
    expect(brighter.value('exposure'), 60);
    expect(brighter.isManual('exposure'), isTrue);
    expect(engine.update(brighter, {'reset': 'all'}).value('exposure'), auto.value('exposure'));

    const small = PreviewRequest(maxWidth: 320, maxHeight: 320);
    final a = await engine.preview(media, auto, small), b = await engine.preview(media, brighter, small);
    expect((a.image.width, a.image.height), (320, 240));
    double mean(Histogram h) {
      var sum = 0, n = 0;
      for (var i = 0; i < 256; i++) {
        sum += h.green[i] * i;
        n += h.green[i];
      }
      return sum / n;
    }

    expect(mean(b.histogram), greaterThan(mean(a.histogram) + 5));

    final cropped = engine.update(auto, {
      'geometry': const Geometry(crop: ui.Rect.fromLTWH(0, 0, 0.5, 1), turns: 1).toJson(),
    });
    final turned = await engine.preview(media, cropped, const PreviewRequest(uncropped: true));
    expect((turned.image.width, turned.image.height), (480, 640));

    for (final format in [ExportFormat.jpeg, ExportFormat.tiff, ExportFormat.png]) {
      final out = await engine.export(media, auto, ExportRequest('${folder.path}/out.${format.extension}', format)).result;
      expect((out.width, out.height), (640, 480));
      expect(File(out.path).lengthSync(), out.bytes);
    }
    final white = await engine.pickWhite(media, auto, 0.5, 0.8);
    expect(white.hasManual, isTrue);
    engine.close(media);
  });

  test('a file that is not a photo is refused with a reason', () async {
    final bad = File('${folder.path}/bad.jpg')..writeAsStringSync('not a photo');
    await expectLater(
      engine.open(bad.path),
      throwsA(isA<EngineException>().having((e) => e.code, 'code', 'unsupported_format')),
    );
  });

  test('clip: auto, scrub, play forward, trim and export', () async {
    final media = await engine.open(await clip());
    expect((media.width, media.height, media.hasAudio), (640, 360, true));
    expect(media.duration, closeTo(2, 0.1));
    final edits = await engine.auto(media).result;
    final still = await engine.preview(media, edits, const PreviewRequest(maxWidth: 320, maxHeight: 320, time: 1));
    expect(still.image.width, 320);
    for (var i = 0; i < 20; i++) {
      final frame = await engine.preview(
        media,
        edits,
        PreviewRequest(maxWidth: 320, maxHeight: 320, time: i / 10, playing: true),
      );
      expect(frame.image.width, 320);
    }
    final out = await engine
        .export(
          media,
          engine.update(edits, {'trim': [0.5, 1.5]}),
          ExportRequest('${folder.path}/out.mp4', ExportFormat.hevc),
        )
        .result;
    final again = await engine.open(out.path);
    expect(again.duration, closeTo(1, 0.1));
    expect((again.width, again.bits, again.hasAudio), (640, 10, true));
    engine
      ..close(media)
      ..close(again);
  }, skip: engineSkip);
}

/// macOS uses the system's video tools, which don't run inside `flutter test`.
final Object engineSkip = Platform.isLinux ? false : 'only Linux plays clips through ffmpeg';
