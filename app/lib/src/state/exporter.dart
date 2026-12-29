import 'dart:io';

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:gal/gal.dart';
import 'package:path/path.dart' as p;

import '../engine/engine.dart';
import 'item.dart';
import 'library.dart';

final exporterProvider = NotifierProvider<Exporter, ExportState>(Exporter.new);

class ExportState {
  const ExportState({
    this.running = false,
    this.done = 0,
    this.total = 0,
    this.current = '',
    this.progress = 0,
    this.finished = const [],
    this.failures = const [],
    this.folder,
    this.cancelled = false,
  });

  final bool running;
  final int done;
  final int total;
  final String current;
  final double progress;
  final List<ExportResult> finished;

  /// File name and what went wrong.
  final List<(String, String)> failures;

  /// Where the files went, or null for the phone's photo library.
  final String? folder;
  final bool cancelled;

  bool get hasResult => !running && total > 0;
  double get overall => total == 0 ? 0 : (done + progress) / total;

  ExportState copyWith({
    bool? running,
    int? done,
    String? current,
    double? progress,
    List<ExportResult>? finished,
    List<(String, String)>? failures,
    bool? cancelled,
  }) => ExportState(
    running: running ?? this.running,
    done: done ?? this.done,
    total: total,
    current: current ?? this.current,
    progress: progress ?? this.progress,
    finished: finished ?? this.finished,
    failures: failures ?? this.failures,
    folder: folder,
    cancelled: cancelled ?? this.cancelled,
  );
}

class Exporter extends Notifier<ExportState> {
  EngineJob<ExportResult>? _job;

  @override
  ExportState build() => const ExportState();

  /// [folder] null saves to the phone's photo library.
  Future<void> start(
    List<Item> items, {
    required ExportFormat photos,
    required ExportFormat clips,
    required String? folder,
  }) async {
    if (state.running) return;
    final work = items.where((i) => i.isReady).toList();
    state = ExportState(running: true, total: work.length, folder: folder);
    final into = Directory(folder ?? ref.read(storageProvider).exports.path);
    for (final item in work) {
      if (state.cancelled) break;
      state = state.copyWith(current: item.name, progress: 0);
      try {
        await into.create(recursive: true);
        if (folder == null && !await Gal.requestPermission()) {
          throw const EngineException('no_access', 'Pelagrade is not allowed to save to your photo library.');
        }
        final format = item.isClip ? clips : photos;
        final result = await _export(item, format, freePath(into.path, item.name, format.extension));
        if (folder == null) {
          item.isClip ? await Gal.putVideo(result.path) : await Gal.putImage(result.path);
          await File(result.path).delete();
        }
        state = state.copyWith(finished: [...state.finished, result]);
      } on EngineException catch (e) {
        if (e.isCancelled) break;
        state = state.copyWith(failures: [...state.failures, (item.name, e.message)]);
      } on GalException catch (e) {
        state = state.copyWith(failures: [...state.failures, (item.name, e.type.message)]);
      } on FileSystemException catch (e) {
        state = state.copyWith(failures: [...state.failures, (item.name, e.osError?.message ?? e.message)]);
      }
      state = state.copyWith(done: state.done + 1, progress: 0);
    }
    state = state.copyWith(running: false);
  }

  Future<ExportResult> _export(Item item, ExportFormat format, String path) {
    final engine = ref.read(engineProvider);
    return ref.read(poolProvider).use(item.path, (media) async {
      final job = _job = engine.export(media, item.edits!, ExportRequest(path, format));
      if (state.cancelled) job.cancel();
      final progress = job.progress.listen((v) => state = state.copyWith(progress: v));
      try {
        return await job.result;
      } finally {
        await progress.cancel();
        _job = null;
      }
    });
  }

  void cancel() {
    state = state.copyWith(cancelled: true);
    _job?.cancel();
  }

  void dismiss() {
    if (!state.running) state = const ExportState();
  }

  /// A name that is not taken yet, so nothing is ever overwritten.
  static String freePath(String folder, String source, String extension) {
    final base = '${p.basenameWithoutExtension(source)}_pelagrade';
    var path = p.join(folder, '$base.$extension');
    for (var n = 2; File(path).existsSync(); n++) {
      path = p.join(folder, '${base}_$n.$extension');
    }
    return path;
  }
}
