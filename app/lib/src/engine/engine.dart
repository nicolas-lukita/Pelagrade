import 'dart:async';
import 'dart:typed_data';
import 'dart:ui' as ui;

/// What the app needs from the color engine. [NativeEngine] calls the Rust
/// library; [MockEngine] stands in for it in tests.
abstract class Engine {
  EngineInfo get info;

  /// Whether this device can open clips.
  bool get canOpenClips;

  Future<MediaInfo> open(String path);
  void close(MediaInfo media);

  EngineJob<Edits> auto(MediaInfo media, {String look = 'auto', double strength = 80});
  Future<Picture> preview(MediaInfo media, Edits? edits, PreviewRequest request);

  /// Whether [pickWhite] works for this media.
  bool canPickWhite(MediaInfo media);

  /// Makes the point ([x], [y]), 0..1 in the finished picture, neutral.
  Future<Edits> pickWhite(MediaInfo media, Edits edits, double x, double y, {double time = 0});

  EngineJob<ExportResult> export(MediaInfo media, Edits edits, ExportRequest request);

  /// Instant. The keys of [change] are documented in engine/include/pelagrade.h.
  Edits update(Edits? edits, Map<String, Object?> change);

  /// Copies look, strength and manual changes of [from] on top of [onto].
  Edits paste(Edits from, Edits onto, {bool geometry = false});
}

class EngineException implements Exception {
  const EngineException(this.code, this.message);
  final String code;
  final String message;

  bool get isCancelled => code == 'cancelled';

  @override
  String toString() => message;
}

class SliderSpec {
  const SliderSpec({
    required this.id,
    required this.label,
    required this.group,
    required this.min,
    required this.max,
    required this.standard,
    this.step = 1,
  });

  factory SliderSpec.fromJson(Map<String, dynamic> j) => SliderSpec(
    id: j['id'] as String,
    label: j['label'] as String,
    group: j['group'] as String,
    min: (j['min'] as num).toDouble(),
    max: (j['max'] as num).toDouble(),
    standard: (j['default'] as num? ?? 0).toDouble(),
    step: (j['step'] as num? ?? 1).toDouble(),
  );

  final String id;
  final String label;
  final String group;
  final double min;
  final double max;
  final double standard;
  final double step;

  bool get bipolar => min < 0 && max > 0;

  double snap(double v) => ((v / step).round() * step).clamp(min, max).toDouble();
}

class LookSpec {
  const LookSpec(this.id, this.label);
  final String id;
  final String label;
}

class EngineInfo {
  const EngineInfo({required this.version, required this.sliders, required this.looks, this.ffmpeg = ''});

  factory EngineInfo.fromJson(Map<String, dynamic> j) => EngineInfo(
    version: '${j['version']}',
    sliders: [for (final s in j['sliders'] as List) SliderSpec.fromJson(s as Map<String, dynamic>)],
    looks: [for (final l in j['looks'] as List) LookSpec(l['id'] as String, l['label'] as String)],
    ffmpeg: (j['video'] as Map?)?['ffmpeg'] as String? ?? '',
  );

  final String version;
  final List<SliderSpec> sliders;
  final List<LookSpec> looks;
  final String ffmpeg;

  /// Slider groups in the order the engine lists them.
  List<String> get groups => {for (final s in sliders) s.group}.toList();
}

enum MediaKind { photo, clip }

class MediaInfo {
  const MediaInfo({
    required this.path,
    required this.handle,
    required this.kind,
    required this.width,
    required this.height,
    this.fps = 0,
    this.duration = 0,
    this.bits = 8,
    this.hasAudio = false,
    this.system = false,
  });

  factory MediaInfo.fromJson(String path, Map<String, dynamic> j, {bool system = false}) => MediaInfo(
    path: path,
    handle: (j['media'] as num? ?? 0).toInt(),
    kind: j['kind'] == 'clip' ? MediaKind.clip : MediaKind.photo,
    width: (j['width'] as num).toInt(),
    height: (j['height'] as num).toInt(),
    fps: (j['fps'] as num? ?? 0).toDouble(),
    duration: (j['duration'] as num? ?? 0).toDouble(),
    bits: (j['bits'] as num? ?? 8).toInt(),
    hasAudio: j['has_audio'] as bool? ?? false,
    system: system,
  );

  final String path;
  final int handle;
  final MediaKind kind;
  final int width;
  final int height;
  final double fps;
  final double duration;
  final int bits;
  final bool hasAudio;

  /// Decoded and encoded by the operating system instead of by the engine.
  final bool system;
}

/// The engine's edits object. The app reads it and passes it back unchanged.
class Edits {
  const Edits(this.json);
  final Map<String, dynamic> json;

  String get look => json['look'] as String? ?? '';
  double get strength => (json['strength'] as num? ?? 0).toDouble();
  bool get check => json['check'] as bool? ?? false;
  List<String> get reasons => [for (final r in json['reasons'] as List? ?? const []) '$r'];

  double value(String slider) => _number('values', slider);
  double autoValue(String slider) => _number('auto', slider);
  bool isManual(String slider) => _number('manual', slider) != 0;
  bool get hasManual => (json['manual'] as Map? ?? const {}).values.any((v) => v != 0);

  double _number(String group, String slider) =>
      ((json[group] as Map?)?[slider] as num? ?? 0).toDouble();

  Geometry get geometry => Geometry.fromJson((json['geometry'] as Map? ?? const {}).cast());

  /// Start and end in seconds, or null for the whole clip.
  (double, double)? get trim {
    final t = json['trim'] as List?;
    return t == null ? null : ((t[0] as num).toDouble(), (t[1] as num).toDouble());
  }
}

class Geometry {
  const Geometry({
    this.crop = const ui.Rect.fromLTWH(0, 0, 1, 1),
    this.turns = 0,
    this.straighten = 0,
    this.flip = false,
  });

  factory Geometry.fromJson(Map<String, dynamic> j) {
    final c = [for (final v in j['crop'] as List? ?? const [0, 0, 1, 1]) (v as num).toDouble()];
    return Geometry(
      crop: ui.Rect.fromLTWH(c[0], c[1], c[2], c[3]),
      turns: (j['turns'] as num? ?? 0).toInt(),
      straighten: (j['straighten'] as num? ?? 0).toDouble(),
      flip: j['flip'] as bool? ?? false,
    );
  }

  final ui.Rect crop;
  final int turns;
  final double straighten;
  final bool flip;

  Geometry copyWith({ui.Rect? crop, int? turns, double? straighten, bool? flip}) => Geometry(
    crop: crop ?? this.crop,
    turns: turns ?? this.turns,
    straighten: straighten ?? this.straighten,
    flip: flip ?? this.flip,
  );

  Map<String, Object?> toJson() => {
    'crop': [crop.left, crop.top, crop.width, crop.height],
    'turns': turns,
    'straighten': straighten,
    'flip': flip,
  };

  @override
  bool operator ==(Object other) =>
      other is Geometry &&
      other.crop == crop &&
      other.turns == turns &&
      other.straighten == straighten &&
      other.flip == flip;

  @override
  int get hashCode => Object.hash(crop, turns, straighten, flip);
}

class PreviewRequest {
  const PreviewRequest({
    this.maxWidth = 1920,
    this.maxHeight = 1920,
    this.region,
    this.time = 0,
    this.original = false,
    this.uncropped = false,
    this.playing = false,
  });

  final int maxWidth;
  final int maxHeight;

  /// Part of the finished picture, 0..1.
  final ui.Rect? region;
  final double time;
  final bool original;
  final bool uncropped;

  /// Part of a run of frames going forward, so the decoder should keep its place.
  final bool playing;

  Map<String, Object?> toJson() => {
    'max_width': maxWidth,
    'max_height': maxHeight,
    if (region case final r?) 'region': [r.left, r.top, r.width, r.height],
    'time': time,
    if (original) 'original': true,
    if (uncropped) 'uncropped': true,
  };
}

/// A rendered picture on its way to the screen.
class Picture {
  Picture(this.image, this.histogram);
  final ui.Image image;
  final Histogram histogram;

  static Future<Picture> fromRgba(Uint8List rgba, int width, int height) {
    final histogram = Histogram.of(rgba);
    final done = Completer<Picture>();
    ui.decodeImageFromPixels(
      rgba,
      width,
      height,
      ui.PixelFormat.rgba8888,
      (image) => done.complete(Picture(image, histogram)),
    );
    return done.future;
  }
}

class Histogram {
  const Histogram(this.red, this.green, this.blue, this.clippedLow, this.clippedHigh);

  /// Counts from a sample of up to about 60,000 pixels.
  factory Histogram.of(Uint8List rgba) {
    final r = Uint32List(256), g = Uint32List(256), b = Uint32List(256);
    final pixels = rgba.length ~/ 4;
    final step = (pixels / 60000).ceil().clamp(1, 1 << 20);
    var low = 0, high = 0, seen = 0;
    for (var i = 0; i < pixels; i += step) {
      final p = i * 4;
      final cr = rgba[p], cg = rgba[p + 1], cb = rgba[p + 2];
      r[cr]++;
      g[cg]++;
      b[cb]++;
      if (cr < 2 && cg < 2 && cb < 2) low++;
      if (cr > 253 && cg > 253 && cb > 253) high++;
      seen++;
    }
    return Histogram(r, g, b, seen == 0 ? 0 : low / seen, seen == 0 ? 0 : high / seen);
  }

  final Uint32List red;
  final Uint32List green;
  final Uint32List blue;
  final double clippedLow;
  final double clippedHigh;
}

enum ExportFormat {
  jpeg('JPEG', 'jpg', 'Everyday copy, highest quality', MediaKind.photo),
  tiff('TIFF, 16-bit', 'tif', 'No compression loss, large file', MediaKind.photo),
  png('PNG, 16-bit', 'png', 'No compression loss, large file', MediaKind.photo),
  hevc('HEVC, 10-bit', 'mp4', 'Same size and frame rate as the original', MediaKind.clip),
  prores('ProRes 422 HQ', 'mov', 'For further editing, very large file', MediaKind.clip);

  const ExportFormat(this.label, this.extension, this.note, this.kind);
  final String label;
  final String extension;
  final String note;
  final MediaKind kind;
}

class ExportRequest {
  const ExportRequest(this.path, this.format);
  final String path;
  final ExportFormat format;

  Map<String, Object?> toJson() => {'path': path, 'format': format.name, 'overwrite': false};
}

class ExportResult {
  const ExportResult(this.path, this.width, this.height, this.bytes);

  factory ExportResult.fromJson(Map<String, dynamic> j) => ExportResult(
    j['path'] as String,
    (j['width'] as num? ?? 0).toInt(),
    (j['height'] as num? ?? 0).toInt(),
    (j['bytes'] as num? ?? 0).toInt(),
  );

  final String path;
  final int width;
  final int height;
  final int bytes;
}

/// Long work. [result] fails with an [EngineException] whose code is
/// `cancelled` after [cancel].
class EngineJob<T> {
  EngineJob(this.result, this.progress, this.cancel);
  final Future<T> result;
  final Stream<double> progress;
  final void Function() cancel;
}
