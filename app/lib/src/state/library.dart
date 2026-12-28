import 'dart:async';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:path/path.dart' as p;

import '../engine/engine.dart';
import '../engine/native_engine.dart';
import 'item.dart';
import 'media_pool.dart';
import 'storage.dart';

final engineProvider = Provider<Engine>((ref) => throw UnimplementedError('set in main'));
final storageProvider = Provider<Storage>((ref) => throw UnimplementedError('set in main'));
final poolProvider = Provider<MediaPool>((ref) => MediaPool(ref.watch(engineProvider)));
final libraryProvider = NotifierProvider<Library, LibraryState>(Library.new);
final itemProvider = Provider.autoDispose.family<Item?, String>(
  (ref, id) => ref.watch(libraryProvider.select((s) => s.find(id))),
);

class LibraryState {
  const LibraryState({this.items = const [], this.selected = const {}, this.clipboard});

  final List<Item> items;
  final Set<String> selected;
  final Edits? clipboard;

  Item? find(String id) => items.where((i) => i.id == id).firstOrNull;
  int get toCheck => items.where((i) => i.isReady && i.edits!.check).length;
  int get busy => items.where((i) => i.status == ItemStatus.waiting || i.status == ItemStatus.working).length;

  /// The selected items, or everything when nothing is selected.
  List<Item> get targets => selected.isEmpty ? items : items.where((i) => selected.contains(i.id)).toList();

  LibraryState copyWith({List<Item>? items, Set<String>? selected, Edits? clipboard}) => LibraryState(
    items: items ?? this.items,
    selected: selected ?? this.selected,
    clipboard: clipboard ?? this.clipboard,
  );
}

class Library extends Notifier<LibraryState> {
  static const _undoLimit = 100;

  Engine get _engine => ref.read(engineProvider);
  Storage get _storage => ref.read(storageProvider);
  MediaPool get _pool => ref.read(poolProvider);

  bool _running = false;
  EngineJob<Edits>? _job;
  String? _jobItem;
  final _dirty = <String>{};
  Timer? _saveTimer;

  /// The edits before the drag that is going on now, by item.
  final _dragStart = <String, Edits>{};

  @override
  LibraryState build() {
    ref.onDispose(() => _saveTimer?.cancel());
    final items = _storage.load();
    if (items.any((i) => i.status == ItemStatus.waiting)) scheduleMicrotask(_run);
    return LibraryState(items: items);
  }

  // ---- Files ----

  /// Adds files and everything inside folders. Returns how many were new.
  Future<int> add(Iterable<String> paths) async {
    final found = <String>[];
    for (final path in paths) {
      if (await FileSystemEntity.isDirectory(path)) {
        await for (final f in Directory(path).list(recursive: true).handleError((_) {})) {
          // A folder often holds earlier results. Correcting those again would ruin them.
          if (f is File && !_ownResult.hasMatch(p.basename(f.path))) found.add(f.path);
        }
      } else {
        found.add(path);
      }
    }
    found.sort();
    final known = {for (final i in state.items) i.path};
    final now = DateTime.now().microsecondsSinceEpoch.toRadixString(36);
    final added = <Item>[];
    for (final path in found) {
      final kind = kindOf(path);
      if (kind == null || !known.add(path)) continue;
      added.add(Item(id: '$now-${added.length}', path: path, kind: kind));
    }
    if (added.isEmpty) return 0;
    state = state.copyWith(items: [...state.items, ...added]);
    _storage.saveList(state.items);
    unawaited(_run());
    return added.length;
  }

  static final _ownResult = RegExp(r'_pelagrade(_\d+)?\.[^.]+$');

  static MediaKind? kindOf(String path) {
    if (p.basename(path).startsWith('.')) return null;
    final e = p.extension(path).toLowerCase();
    if (photoExtensions.contains(e)) return MediaKind.photo;
    if (clipExtensions.contains(e)) return MediaKind.clip;
    return null;
  }

  /// Takes items out of the app. The original files stay where they are.
  void remove(Set<String> ids) {
    if (ids.contains(_jobItem)) _job?.cancel();
    for (final i in state.items.where((i) => ids.contains(i.id))) {
      _storage.remove(i);
      _pool.forget(i.path);
      _dirty.remove(i.id);
    }
    state = state.copyWith(
      items: state.items.where((i) => !ids.contains(i.id)).toList(),
      selected: state.selected.difference(ids),
    );
    _storage.saveList(state.items);
  }

  void toggle(String id) => state = state.copyWith(
    selected: state.selected.contains(id) ? state.selected.difference({id}) : {...state.selected, id},
  );
  void clearSelection() => state = state.copyWith(selected: {});
  void selectAll() => state = state.copyWith(selected: {for (final i in state.items) i.id});

  // ---- Auto ----

  void retry(String id) {
    _replace(id, (i) => i.copyWith(status: ItemStatus.waiting, error: () => null));
    unawaited(_run());
  }

  /// One item at a time: the engine already uses every core for one.
  Future<void> _run() async {
    if (_running) return;
    _running = true;
    try {
      while (ref.mounted) {
        final waiting = state.items.where((i) => i.status == ItemStatus.waiting);
        // Photos take a moment and clips take minutes, so photos go first.
        final next = waiting.where((i) => !i.isClip).firstOrNull ?? waiting.firstOrNull;
        if (next == null) return;
        await _auto(next);
      }
    } finally {
      _running = false;
    }
  }

  Future<void> _auto(Item item) async {
    _replace(item.id, (i) => i.copyWith(status: ItemStatus.working, progress: 0));
    try {
      await _pool.use(item.path, (media) async {
        final job = _job = _engine.auto(media);
        _jobItem = item.id;
        final progress = job.progress.listen((v) => _replace(item.id, (i) => i.copyWith(progress: v)));
        final Edits edits;
        try {
          edits = await job.result;
        } finally {
          await progress.cancel();
          _job = null;
          _jobItem = null;
        }
        if (!ref.mounted) return;
        _replace(
          item.id,
          (i) => i.copyWith(
            width: media.width,
            height: media.height,
            duration: media.duration,
            status: ItemStatus.ready,
            auto: edits,
            edits: edits,
          ),
        );
        _save(item.id);
        _storage.saveList(state.items);
      });
    } catch (e) {
      if (!ref.mounted) return;
      _replace(item.id, (i) => i.copyWith(status: ItemStatus.failed, error: () => '$e'));
    }
  }

  // ---- Edits ----

  /// One undo step.
  void change(String id, Map<String, Object?> change) {
    startDrag(id);
    drag(id, change);
    endDrag(id);
  }

  void startDrag(String id) {
    final edits = state.find(id)?.edits;
    if (edits != null) _dragStart.putIfAbsent(id, () => edits);
  }

  void drag(String id, Map<String, Object?> change) =>
      _replace(id, (i) => i.edits == null ? i : i.copyWith(edits: _engine.update(i.edits, change)));

  /// Everything since [startDrag] becomes one undo step.
  void endDrag(String id) {
    final before = _dragStart.remove(id);
    if (before == null || identical(before, state.find(id)?.edits)) return;
    _replace(id, (i) => i.copyWith(undo: _limited([...i.undo, before]), redo: const []));
    _save(id);
  }

  static List<Edits> _limited(List<Edits> steps) =>
      steps.length > _undoLimit ? steps.sublist(steps.length - _undoLimit) : steps;

  void _set(String id, Edits edits) {
    startDrag(id);
    _replace(id, (i) => i.copyWith(edits: edits));
    endDrag(id);
  }

  void undo(String id) {
    endDrag(id);
    _replace(
      id,
      (i) => i.undo.isEmpty
          ? i
          : i.copyWith(
              edits: i.undo.last,
              undo: i.undo.sublist(0, i.undo.length - 1),
              redo: [...i.redo, i.edits!],
            ),
    );
    _save(id);
  }

  void redo(String id) {
    endDrag(id);
    _replace(
      id,
      (i) => i.redo.isEmpty
          ? i
          : i.copyWith(
              edits: i.redo.last,
              redo: i.redo.sublist(0, i.redo.length - 1),
              undo: [...i.undo, i.edits!],
            ),
    );
    _save(id);
  }

  /// Back to exactly what Auto chose, including crop and trim.
  void resetToAuto(String id) {
    if (state.find(id)?.auto case final auto?) _set(id, auto);
  }

  void changeAll(Iterable<String> ids, Map<String, Object?> change) {
    for (final id in ids.toList()) {
      this.change(id, change);
    }
  }

  void copy(String id) => state = state.copyWith(clipboard: state.find(id)?.edits);

  /// Each photo keeps its own Auto result; look, strength and manual changes are copied.
  void paste(Iterable<String> ids) {
    final from = state.clipboard;
    if (from == null) return;
    for (final id in ids.toList()) {
      final onto = state.find(id)?.edits;
      if (onto != null) _set(id, _engine.paste(from, onto));
    }
  }

  Future<void> pickWhite(String id, double x, double y, double time) async {
    final item = state.find(id);
    if (item?.edits == null) return;
    final edits = await _pool.use(item!.path, (m) => _engine.pickWhite(m, item.edits!, x, y, time: time));
    if (ref.mounted && identical(state.find(id)?.edits, item.edits)) _set(id, edits);
  }

  // ---- Small pictures for the grid ----

  Future<ui.Image?> thumbnail(Item item, {bool saved = false}) async {
    final file = _storage.thumb(item.id);
    if (saved && file.existsSync()) {
      final codec = await ui.instantiateImageCodec(await file.readAsBytes());
      return (await codec.getNextFrame()).image;
    }
    final picture = await _pool.use(
      item.path,
      (m) => _engine.preview(m, item.edits, PreviewRequest(maxWidth: 480, maxHeight: 480, time: item.duration / 2)),
    );
    final png = await picture.image.toByteData(format: ui.ImageByteFormat.png);
    if (png != null && ref.mounted && state.find(item.id) != null) {
      await file.writeAsBytes(png.buffer.asUint8List());
    }
    return picture.image;
  }

  // ---- Helpers ----

  void _replace(String id, Item Function(Item) change) {
    if (!ref.mounted) return;
    state = state.copyWith(items: [for (final i in state.items) i.id == id ? change(i) : i]);
  }

  void _save(String id) {
    _dirty.add(id);
    _saveTimer ??= Timer(const Duration(milliseconds: 500), flush);
  }

  /// Writes pending edits now.
  void flush() {
    _saveTimer?.cancel();
    _saveTimer = null;
    for (final id in _dirty) {
      if (state.find(id) case final item?) _storage.saveEdits(item);
    }
    _dirty.clear();
  }
}
