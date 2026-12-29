import '../engine/engine.dart';

/// Keeps a few files open in the engine. Open files hold decoded pixels, so a
/// whole dive must not stay open at once.
class MediaPool {
  MediaPool(this._engine, {this.limit = 3});

  final Engine _engine;
  final int limit;
  final _open = <String, _Entry>{};

  /// Runs [work] with the file open, and keeps it open until [work] ends.
  Future<T> use<T>(String path, Future<T> Function(MediaInfo media) work) async {
    final entry = _open.remove(path) ?? _Entry(_engine.open(path));
    _open[path] = entry; // most recent last
    entry.users++;
    try {
      return await work(await entry.media);
    } catch (_) {
      // A file that failed to open must be retried from scratch next time.
      final opened = await entry.media.then((_) => true, onError: (_) => false);
      if (!opened && identical(_open[path], entry)) _open.remove(path);
      rethrow;
    } finally {
      entry.users--;
      _trim();
    }
  }

  void _trim() {
    for (final path in _open.keys.toList()) {
      if (_open.length <= limit) return;
      if (_open[path]!.users == 0) _open.remove(path)!.media.then(_engine.close, onError: (_) {});
    }
  }

  void forget(String path) {
    if (_open[path]?.users == 0) _open.remove(path)!.media.then(_engine.close, onError: (_) {});
  }
}

class _Entry {
  _Entry(this.media);
  final Future<MediaInfo> media;
  int users = 0;
}
