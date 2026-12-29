import 'package:path/path.dart' as p;

import '../engine/engine.dart';

enum ItemStatus { waiting, working, ready, failed }

/// One photo or clip in the grid.
class Item {
  const Item({
    required this.id,
    required this.path,
    required this.kind,
    this.width = 0,
    this.height = 0,
    this.duration = 0,
    this.status = ItemStatus.waiting,
    this.progress = 0,
    this.error,
    this.auto,
    this.edits,
    this.undo = const [],
    this.redo = const [],
  });

  final String id;
  final String path;
  final MediaKind kind;
  final int width;
  final int height;
  final double duration;
  final ItemStatus status;
  final double progress;
  final String? error;

  /// What Auto chose, before any change.
  final Edits? auto;
  final Edits? edits;
  final List<Edits> undo;
  final List<Edits> redo;

  String get name => p.basename(path);
  bool get isClip => kind == MediaKind.clip;
  bool get isReady => status == ItemStatus.ready && edits != null;

  Item copyWith({
    int? width,
    int? height,
    double? duration,
    ItemStatus? status,
    double? progress,
    String? Function()? error,
    Edits? auto,
    Edits? edits,
    List<Edits>? undo,
    List<Edits>? redo,
  }) => Item(
    id: id,
    path: path,
    kind: kind,
    width: width ?? this.width,
    height: height ?? this.height,
    duration: duration ?? this.duration,
    status: status ?? this.status,
    progress: progress ?? this.progress,
    error: error == null ? this.error : error(),
    auto: auto ?? this.auto,
    edits: edits ?? this.edits,
    undo: undo ?? this.undo,
    redo: redo ?? this.redo,
  );
}
