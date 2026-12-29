import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/foundation.dart';
import 'package:flutter/scheduler.dart';

import '../engine/engine.dart';
import '../state/media_pool.dart';

/// What one picture on screen should show.
@immutable
class Shot {
  const Shot({
    required this.path,
    required this.edits,
    required this.size,
    this.region,
    this.time = 0,
    this.original = false,
    this.uncropped = false,
    this.moving = false,
    this.playing = false,
  });

  final String path;
  final Edits? edits;

  /// Pixels available on screen.
  final ui.Size size;
  final ui.Rect? region;
  final double time;
  final bool original;
  final bool uncropped;

  /// While a slider moves or a clip plays, speed matters more than sharpness.
  final bool moving;
  final bool playing;

  // The original only changes with crop and rotation, not with every slider step.
  Object? get _look => original ? edits?.geometry : edits?.json;

  bool sameAs(Shot? o) =>
      o != null &&
      o.path == path &&
      (original ? o._look == _look : identical(o._look, _look)) &&
      o.size == size &&
      o.region == region &&
      o.time == time &&
      o.original == original &&
      o.uncropped == uncropped &&
      o.moving == moving &&
      o.playing == playing;
}

/// Renders the newest [Shot] and skips the ones that were replaced meanwhile.
class PreviewController extends ChangeNotifier {
  PreviewController(this._engine, this._pool);

  static const _budget = 45.0; // ms for one picture while something moves

  final Engine _engine;
  final MediaPool _pool;

  Picture? picture;

  /// The shot that [picture] shows.
  Shot? shown;
  Object? error;
  Shot? _wanted;
  bool _busy = false;
  bool _gone = false;
  double _msPerMegapixel = 20;

  void show(Shot? shot) {
    if (shot == null) {
      _wanted = null;
      return;
    }
    if (shot.sameAs(_wanted)) return;
    _wanted = shot;
    if (!_busy) unawaited(_run());
  }

  void clear() {
    _wanted = null;
    _drop(picture);
    picture = null;
    shown = null;
  }

  // Pictures are large, so free them as soon as the next frame no longer uses them.
  static void _drop(Picture? old) {
    if (old != null) SchedulerBinding.instance.addPostFrameCallback((_) => old.image.dispose());
  }

  Future<void> _run() async {
    _busy = true;
    while (!_gone && _wanted != null && !_wanted!.sameAs(shown)) {
      final shot = _wanted!;
      final size = _renderSize(shot);
      final watch = Stopwatch()..start();
      try {
        final result = await _pool.use(
          shot.path,
          (m) => _engine.preview(
            m,
            shot.edits,
            PreviewRequest(
              maxWidth: size.width.round(),
              maxHeight: size.height.round(),
              region: shot.region,
              time: shot.time,
              original: shot.original,
              uncropped: shot.uncropped,
              playing: shot.playing,
            ),
          ),
        );
        if (_gone) {
          result.image.dispose();
          return;
        }
        final mp = result.image.width * result.image.height / 1e6;
        if (mp > 0.05) {
          _msPerMegapixel = 0.7 * _msPerMegapixel + 0.3 * watch.elapsedMilliseconds / mp;
        }
        error = null;
        if (_wanted?.path == shot.path && _wanted?.uncropped == shot.uncropped) {
          _drop(picture);
          picture = result;
          shown = shot;
          notifyListeners();
        } else {
          result.image.dispose();
        }
      } catch (e) {
        if (_gone) return;
        error = e;
        shown = shot; // Don't retry the same thing forever.
        notifyListeners();
      }
    }
    _busy = false;
  }

  ui.Size _renderSize(Shot shot) {
    // One size for the whole run, because the decoder starts over when it changes.
    if (shot.playing) return const ui.Size(1280, 1280);
    if (!shot.moving) return shot.size;
    final mp = shot.size.width * shot.size.height / 1e6;
    final scale = math.sqrt((_budget / (_msPerMegapixel * mp)).clamp(0.05, 1.0));
    return ui.Size(math.max(480, shot.size.width * scale), math.max(480, shot.size.height * scale));
  }

  @override
  void dispose() {
    _gone = true;
    _drop(picture);
    super.dispose();
  }
}
