import 'dart:async';
import 'dart:convert';
import 'dart:ffi';
import 'dart:math' as math;

import 'package:ffi/ffi.dart';
import 'package:path/path.dart' as p;

import 'bindings.dart';
import 'engine.dart';
import 'system_video.dart';
import 'worker.dart';

const clipExtensions = {'.mp4', '.mov', '.m4v'};
const photoExtensions = {'.jpg', '.jpeg', '.png', '.tif', '.tiff'};

/// The Rust engine, called through its C interface.
class NativeEngine implements Engine {
  NativeEngine._(this.info) : _system = SystemVideo.supported ? SystemVideo(videoFunctionAddresses) : null;

  factory NativeEngine.load() => NativeEngine._(EngineInfo.fromJson(_read(pgInfo())));

  @override
  final EngineInfo info;
  final SystemVideo? _system;

  // Previews get their own isolate, so opening a large file never delays them.
  final _files = Worker('engine files');
  final _previews = Worker('engine previews');

  @override
  bool get canOpenClips => _system != null || info.ffmpeg.isNotEmpty;

  @override
  Future<MediaInfo> open(String path) async {
    if (clipExtensions.contains(p.extension(path).toLowerCase()) && _system != null) {
      return _system.open(path);
    }
    return MediaInfo.fromJson(path, await _files.run(() => _with([path], (a) => pgOpen(a[0]))));
  }

  @override
  void close(MediaInfo media) {
    if (_run case final run? when run.media == media.handle && !media.system) {
      pgPlayFree(run.id);
      _run = null;
    }
    if (!media.system) pgClose(media.handle);
  }

  @override
  EngineJob<Edits> auto(MediaInfo media, {String look = 'auto', double strength = 80}) {
    if (media.system) return _system!.auto(media, look, strength);
    final options = jsonEncode({'look': look, 'strength': strength});
    return _job(
      () => _with([options], (a) => pgAutoStart(media.handle, a[0])),
      (j) => Edits((j['edits'] as Map).cast()),
    );
  }

  @override
  Future<Picture> preview(MediaInfo media, Edits? edits, PreviewRequest request) async {
    if (media.system) return _system!.preview(media, edits, request);
    final text = edits == null ? null : jsonEncode(edits.json);
    final address = media.kind == MediaKind.clip && request.playing
        ? await _playNext(media, request.original ? null : text, request)
        : await _previews.run(_previewWork(media.handle, text, jsonEncode(request.toJson())));
    final image = Pointer<PgImage>.fromAddress(address);
    try {
      final ref = image.ref;
      return await Picture.fromRgba(ref.data.asTypedList(ref.len), ref.width, ref.height);
    } finally {
      pgImageFree(image);
      calloc.free(image);
    }
  }

  _Run? _run;

  /// Continues the run of frames that is playing, or starts one.
  Future<int> _playNext(MediaInfo media, String? edits, PreviewRequest r) async {
    var run = _run;
    if (run == null || !run.reaches(media, r)) {
      if (run != null) pgPlayFree(run.id);
      _run = null;
      final options = jsonEncode({'time': r.time, 'max_width': r.maxWidth, 'max_height': r.maxHeight});
      final started = await _previews.run(_playStartWork(media.handle, options));
      run = _run = _Run((started['play'] as num).toInt(), media.handle, r, media.fps);
    }
    final skip = run.last == null ? 0 : math.max(0, ((r.time - run.last!) * run.fps).round() - 1);
    final (time, address) = await _previews.run(_playNextWork(run.id, edits, skip));
    run.last = time ?? r.time;
    if (time != null) return address;
    return _previews.run(_previewWork(media.handle, edits, jsonEncode(r.toJson())));
  }

  static Map<String, dynamic> Function() _playStartWork(int media, String options) =>
      () => _with([options], (a) => pgPlayStart(media, a[0]));

  /// The frame's time and image, or null at the end of the clip.
  static (double?, int) Function() _playNextWork(int play, String? edits, int skip) => () {
    final image = calloc<PgImage>();
    try {
      final reply = _with([edits], (a) => pgPlayNext(play, a[0], skip, image));
      if (reply['end'] == true) {
        calloc.free(image);
        return (null, 0);
      }
      return ((reply['time'] as num).toDouble(), image.address);
    } catch (_) {
      calloc.free(image);
      rethrow;
    }
  };

  // Static, so the closure sent to the worker captures nothing but plain values.
  static int Function() _previewWork(int media, String? edits, String options) => () {
    final image = calloc<PgImage>();
    try {
      _with([edits, options], (a) => pgPreview(media, a[0], a[1], image));
      return image.address;
    } catch (_) {
      calloc.free(image);
      rethrow;
    }
  };

  @override
  bool canPickWhite(MediaInfo media) => !media.system;

  @override
  Future<Edits> pickWhite(MediaInfo media, Edits edits, double x, double y, {double time = 0}) async {
    final reply = await _previews.run(
      _pickWork(media.handle, jsonEncode(edits.json), jsonEncode({'x': x, 'y': y, 'time': time})),
    );
    return Edits((reply['edits'] as Map).cast());
  }

  static Map<String, dynamic> Function() _pickWork(int media, String edits, String options) =>
      () => _with([edits, options], (a) => pgPickWhite(media, a[0], a[1]));

  @override
  EngineJob<ExportResult> export(MediaInfo media, Edits edits, ExportRequest request) {
    if (media.system) return _system!.export(media, edits, request);
    final (e, o) = (jsonEncode(edits.json), jsonEncode(request.toJson()));
    return _job(() => _with([e, o], (a) => pgExportStart(media.handle, a[0], a[1])), ExportResult.fromJson);
  }

  @override
  Edits update(Edits? edits, Map<String, Object?> change) => Edits(
    (_with([
              edits == null ? null : jsonEncode(edits.json),
              jsonEncode(change),
            ], (a) => pgUpdate(a[0], a[1]))['edits']
            as Map)
        .cast(),
  );

  @override
  Edits paste(Edits from, Edits onto, {bool geometry = false}) => Edits(
    (_with([
              jsonEncode(from.json),
              jsonEncode(onto.json),
              jsonEncode({'geometry': geometry}),
            ], (a) => pgPaste(a[0], a[1], a[2]))['edits']
            as Map)
        .cast(),
  );

  EngineJob<T> _job<T>(Map<String, dynamic> Function() start, T Function(Map<String, dynamic>) read) {
    final result = Completer<T>();
    final progress = StreamController<double>.broadcast();
    int? job;
    try {
      job = (start()['job'] as num).toInt();
    } catch (e, s) {
      result.completeError(e, s);
    }
    if (job case final id?) {
      Timer.periodic(const Duration(milliseconds: 100), (timer) {
        void finish(void Function() complete) {
          timer.cancel();
          pgJobFree(id);
          progress.close();
          complete();
        }

        try {
          final status = _read(pgJob(id));
          switch (status['state']) {
            case 'running':
              progress.add((status['progress'] as num? ?? 0).toDouble());
            case 'done':
              final value = read((status['result'] as Map).cast());
              finish(() => result.complete(value));
            case 'cancelled':
              finish(() => result.completeError(const EngineException('cancelled', 'Cancelled.')));
            default:
              final e = status['error'] as Map? ?? const {};
              finish(
                () => result.completeError(EngineException('${e['code']}', '${e['message'] ?? 'Unknown error.'}')),
              );
          }
        } catch (e, s) {
          if (!result.isCompleted) finish(() => result.completeError(e, s));
        }
      });
    }
    return EngineJob(result.future, progress.stream, () {
      if (job != null && !result.isCompleted) pgJobCancel(job);
    });
  }
}

/// A clip that is playing through ffmpeg.
class _Run {
  _Run(this.id, this.media, this.request, this.fps);
  final int id;
  final int media;
  final PreviewRequest request;
  final double fps;
  double? last;

  bool reaches(MediaInfo m, PreviewRequest r) =>
      m.handle == media &&
      r.maxWidth == request.maxWidth &&
      r.maxHeight == request.maxHeight &&
      (last == null || (r.time >= last! - 0.5 / fps && r.time < last! + 1));
}

/// Calls [call] with C copies of [texts] and returns the engine's reply.
Map<String, dynamic> _with(List<String?> texts, Pointer<Utf8> Function(List<Pointer<Utf8>>) call) => using((arena) {
  return _read(call([for (final t in texts) t == null ? nullptr : t.toNativeUtf8(allocator: arena)]));
});

Map<String, dynamic> _read(Pointer<Utf8> reply) {
  final Map<String, dynamic> j;
  try {
    j = jsonDecode(reply.toDartString()) as Map<String, dynamic>;
  } finally {
    pgStringFree(reply);
  }
  if (j['ok'] == false) {
    final e = j['error'] as Map;
    throw EngineException('${e['code']}', '${e['message']}');
  }
  return j;
}
