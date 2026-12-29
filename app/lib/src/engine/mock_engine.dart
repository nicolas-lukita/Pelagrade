import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;
import 'dart:typed_data';

import 'engine.dart';

/// A stand-in engine for tests. It draws a synthetic reef and applies only
/// exposure, warmth and strength, so tests can see that an edit had an effect.
class MockEngine implements Engine {
  MockEngine({this.autoTime = Duration.zero});

  final Duration autoTime;
  final opened = <String>[];
  final closed = <int>[];
  final previews = <(int, Map<String, Object?>)>[];
  int _next = 1;

  @override
  final info = const EngineInfo(
    version: 'mock',
    ffmpeg: 'ffmpeg',
    sliders: [
      SliderSpec(id: 'cast', label: 'Color cast', group: 'water', min: 0, max: 100, standard: 0),
      SliderSpec(id: 'red', label: 'Red recovery', group: 'water', min: 0, max: 100, standard: 0),
      SliderSpec(id: 'exposure', label: 'Exposure', group: 'light', min: -100, max: 100, standard: 0),
      SliderSpec(id: 'contrast', label: 'Contrast', group: 'light', min: -100, max: 100, standard: 0),
      SliderSpec(id: 'warmth', label: 'Warmth', group: 'color', min: -100, max: 100, standard: 0),
      SliderSpec(id: 'definition', label: 'Definition', group: 'detail', min: 0, max: 100, standard: 0),
    ],
    looks: [
      LookSpec('natural', 'Natural'),
      LookSpec('vivid', 'Vivid'),
      LookSpec('deep_blue', 'Deep blue'),
      LookSpec('macro', 'Macro'),
    ],
  );

  @override
  bool get canOpenClips => true;

  @override
  Future<MediaInfo> open(String path) async {
    if (path.contains('broken')) throw const EngineException('unsupported_format', 'This file could not be read.');
    opened.add(path);
    final clip = path.toLowerCase().endsWith('.mp4');
    return MediaInfo(
      path: path,
      handle: _next++,
      kind: clip ? MediaKind.clip : MediaKind.photo,
      width: clip ? 3840 : 4000,
      height: clip ? 2160 : 3000,
      fps: clip ? 30 : 0,
      duration: clip ? 12 : 0,
      bits: clip ? 10 : 8,
      hasAudio: clip,
    );
  }

  @override
  void close(MediaInfo media) => closed.add(media.handle);

  @override
  EngineJob<Edits> auto(MediaInfo media, {String look = 'auto', double strength = 80}) {
    final auto = {'cast': 90, 'red': 100, 'exposure': 12, 'contrast': 8, 'warmth': 0, 'definition': 0};
    final edits = Edits({
      'format': 1,
      'engine': 'mock',
      'kind': media.kind.name,
      'look': look == 'auto' ? 'natural' : look,
      'strength': strength,
      'values': {...auto},
      'auto': auto,
      'manual': <String, dynamic>{},
      'geometry': const Geometry().toJson(),
      'trim': null,
      'check': media.path.contains('deep'),
      'reasons': [if (media.path.contains('deep')) 'almost no red left'],
      'measured': {'gains': [2.0, 1.0, 0.8]},
    });
    return _job(() => edits);
  }

  EngineJob<T> _job<T>(T Function() value) {
    final done = Completer<T>();
    final timer = Timer(autoTime, () => done.complete(value()));
    return EngineJob(done.future, const Stream.empty(), () {
      if (done.isCompleted) return;
      timer.cancel();
      done.completeError(const EngineException('cancelled', 'Cancelled.'));
    });
  }

  @override
  Future<Picture> preview(MediaInfo media, Edits? edits, PreviewRequest request) {
    previews.add((media.handle, request.toJson()));
    const w = 120, h = 90;
    final fix = edits != null && !request.original;
    final lift = fix ? math.pow(2, edits.value('exposure') / 60) : 1.0;
    final warm = fix ? edits.value('warmth') : 0;
    final red = fix ? 40 + edits.strength : 20;
    final rgba = Uint8List(w * h * 4);
    for (var y = 0; y < h; y++) {
      for (var x = 0; x < w; x++) {
        final reef = y > h * 0.6 + 8 * math.sin(x / 9);
        final i = (y * w + x) * 4;
        rgba[i] = ((reef ? red + 50 : red * 0.3) * lift + warm).clamp(0, 255).toInt();
        rgba[i + 1] = ((reef ? 95 : 110) * lift).clamp(0, 255).toInt();
        rgba[i + 2] = ((reef ? 80 : 160) * lift - warm).clamp(0, 255).toInt();
        rgba[i + 3] = 255;
      }
    }
    return Picture.fromRgba(rgba, w, h);
  }

  @override
  bool canPickWhite(MediaInfo media) => true;

  @override
  Future<Edits> pickWhite(MediaInfo media, Edits edits, double x, double y, {double time = 0}) async =>
      update(edits, {
        'set': {'warmth': 20},
      });

  @override
  EngineJob<ExportResult> export(MediaInfo media, Edits edits, ExportRequest request) => _job(() {
    File(request.path).writeAsStringSync('exported');
    return ExportResult(request.path, media.width, media.height, 8);
  });

  @override
  Edits update(Edits? edits, Map<String, Object?> change) {
    final j = jsonDecode(jsonEncode(edits!.json)) as Map<String, dynamic>;
    final auto = j['auto'] as Map, manual = j['manual'] as Map, values = j['values'] as Map;
    if (change['look'] case final look?) j['look'] = look;
    if (change['strength'] case final strength?) j['strength'] = strength;
    if (change['set'] case final Map set) {
      set.forEach((k, v) {
        values[k] = v;
        manual[k] = (v as num) - (auto[k] as num);
      });
    }
    if (change['reset'] case final reset?) {
      for (final k in reset == 'all' ? auto.keys.toList() : reset as List) {
        values[k] = auto[k];
        manual.remove(k);
      }
    }
    if (change['geometry'] case final Map g) j['geometry'] = {...j['geometry'] as Map, ...g};
    if (change.containsKey('trim')) j['trim'] = change['trim'];
    return Edits(j);
  }

  @override
  Edits paste(Edits from, Edits onto, {bool geometry = false}) {
    var out = update(onto, {'look': from.look, 'strength': from.strength, 'reset': 'all'});
    final manual = from.json['manual'] as Map;
    out = update(out, {
      'set': {for (final k in manual.keys) k: out.autoValue('$k') + (manual[k] as num)},
    });
    return geometry ? update(out, {'geometry': from.geometry.toJson()}) : out;
  }
}
