import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';

import 'engine.dart';

/// Clips and the photo picker on macOS, iOS and Android. The Swift and Kotlin
/// side decodes and encodes with the system's own video tools and calls the
/// engine for the color of every frame.
class SystemVideo {
  SystemVideo(this._functions) {
    _channel.setMethodCallHandler((call) async {
      if (call.method == 'progress') {
        final a = call.arguments as Map;
        _progress[a['job']]?.add((a['value'] as num).toDouble().clamp(0, 1));
      }
    });
  }

  static const _channel = MethodChannel('pelagrade/media');
  static bool get supported => Platform.isMacOS || Platform.isIOS || Platform.isAndroid;

  final Map<String, int> Function() _functions;
  final _progress = <int, StreamController<double>>{};
  Future<void>? _ready;
  int _nextJob = 1;

  /// Opens the system photo picker. Returns untouched copies of the originals.
  static Future<List<String>> pick(String folder) async =>
      (await _channel.invokeListMethod<String>('pick', {'folder': folder})) ?? const [];

  Future<T> _call<T>(String method, Map<String, Object?> arguments) async {
    await (_ready ??= _channel.invokeMethod<void>('init', _functions()));
    try {
      return (await _channel.invokeMethod<T>(method, arguments)) as T;
    } on PlatformException catch (e) {
      throw EngineException(e.code, e.message ?? 'This clip could not be processed.');
    }
  }

  Future<MediaInfo> open(String path) async {
    final info = await _call<Map>('clipInfo', {'path': path});
    return MediaInfo.fromJson(path, {...info.cast<String, dynamic>(), 'kind': 'clip'}, system: true);
  }

  Future<Picture> preview(MediaInfo media, Edits? edits, PreviewRequest r) async {
    final f = await _call<Map>('clipFrame', {
      'path': media.path,
      'time': r.time,
      'maxWidth': r.maxWidth,
      'maxHeight': r.maxHeight,
      'edits': edits == null || r.original ? null : jsonEncode(edits.json),
    });
    return Picture.fromRgba(f['bytes'] as Uint8List, f['width'] as int, f['height'] as int);
  }

  EngineJob<T> _job<T>(String method, Map<String, Object?> arguments, T Function(Map<String, dynamic>) read) {
    final job = _nextJob++;
    final progress = _progress[job] = StreamController<double>.broadcast();
    final result = _call<String>(method, {'job': job, ...arguments}).then((text) {
      final reply = jsonDecode(text) as Map<String, dynamic>;
      if (reply['ok'] == false) {
        final e = reply['error'] as Map;
        throw EngineException('${e['code']}', '${e['message']}');
      }
      return read(reply);
    }).whenComplete(() {
      _progress.remove(job);
      progress.close();
    });
    return EngineJob(result, progress.stream, () => _channel.invokeMethod<void>('cancel', {'job': job}));
  }

  EngineJob<Edits> auto(MediaInfo media, String look, double strength) => _job('clipAuto', {
    'path': media.path,
    'options': jsonEncode({'look': look, 'strength': strength}),
  }, (j) => Edits((j['edits'] as Map).cast()));

  EngineJob<ExportResult> export(MediaInfo media, Edits edits, ExportRequest request) => _job('clipExport', {
    'path': media.path,
    'edits': jsonEncode(edits.json),
    'start': edits.trim?.$1,
    'end': edits.trim?.$2,
    'out': request.path,
    'format': request.format.name,
  }, ExportResult.fromJson);
}
