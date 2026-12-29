import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:material_ui/material_ui.dart';

import '../engine/engine.dart';
import '../state/item.dart';
import '../state/library.dart';
import 'preview.dart';
import 'theme.dart';

enum Compare { off, original, split }

/// The large picture: zoom, pan, before/after and the white balance picker.
class PhotoCanvas extends ConsumerStatefulWidget {
  const PhotoCanvas({
    super.key,
    required this.item,
    this.time = 0,
    this.moving = false,
    this.playing = false,
    this.uncropped = false,
    this.compare = Compare.off,
    this.picking = false,
    this.onPick,
    this.onHistogram,
    this.overlay,
  });

  final Item item;
  final double time;
  final bool moving;
  final bool playing;

  /// The whole frame without zoom, for the crop screen.
  final bool uncropped;
  final Compare compare;
  final bool picking;
  final void Function(double x, double y)? onPick;
  final ValueChanged<Histogram>? onHistogram;

  /// Drawn over the picture. Gets the picture's size on screen.
  final Widget Function(Size size)? overlay;

  @override
  ConsumerState<PhotoCanvas> createState() => _PhotoCanvasState();
}

class _PhotoCanvasState extends ConsumerState<PhotoCanvas> {
  static const _maxZoom = 12.0;

  late final PreviewController _after, _before, _detail;
  double _zoom = 1;
  Offset _pan = Offset.zero; // picture center relative to the view center
  double _startZoom = 1;
  Offset _startFocal = Offset.zero, _startPan = Offset.zero;
  double _split = 0.5;
  bool _held = false;
  Timer? _hold, _settle;
  bool _settled = true;
  Offset _tapAt = Offset.zero;

  @override
  void initState() {
    super.initState();
    final engine = ref.read(engineProvider), pool = ref.read(poolProvider);
    _after = PreviewController(engine, pool)..addListener(_afterChanged);
    _before = PreviewController(engine, pool)..addListener(_changed);
    _detail = PreviewController(engine, pool)..addListener(_changed);
  }

  @override
  void didUpdateWidget(PhotoCanvas old) {
    super.didUpdateWidget(old);
    if (old.item.id != widget.item.id || old.uncropped != widget.uncropped) {
      _zoom = 1;
      _pan = Offset.zero;
      _detail.clear();
      if (old.item.id != widget.item.id) {
        _after.clear();
        _before.clear();
      }
    }
  }

  @override
  void dispose() {
    _hold?.cancel();
    _settle?.cancel();
    _after.dispose();
    _before.dispose();
    _detail.dispose();
    super.dispose();
  }

  void _changed() => setState(() {});

  void _afterChanged() {
    if (_after.picture case final p?) widget.onHistogram?.call(p.histogram);
    setState(() {});
  }

  void _touchZoom() {
    _settle?.cancel();
    _settled = false;
    _settle = Timer(const Duration(milliseconds: 180), () => setState(() => _settled = true));
  }

  void _zoomAt(Offset focal, double zoom, Size view, Size fitted) {
    final z = zoom.clamp(1.0, _maxZoom);
    final center = view.center(Offset.zero);
    setState(() {
      _pan = _bounded(focal - center - (focal - center - _pan) * (z / _zoom), z, view, fitted);
      _zoom = z;
      _touchZoom();
    });
  }

  static Offset _bounded(Offset pan, double zoom, Size view, Size fitted) {
    final x = math.max(0.0, (fitted.width * zoom - view.width) / 2);
    final y = math.max(0.0, (fitted.height * zoom - view.height) / 2);
    return Offset(pan.dx.clamp(-x, x), pan.dy.clamp(-y, y));
  }

  @override
  Widget build(BuildContext context) => ColoredBox(
    color: Tone.canvas,
    child: LayoutBuilder(
      builder: (context, box) {
        final view = box.biggest;
        final ratio = MediaQuery.devicePixelRatioOf(context);
        final item = widget.item;
        final edits = item.edits;
        final area = Size(math.max(1, view.width - 24), math.max(1, view.height - 24));

        Shot shot({bool original = false, Rect? region, Size? size}) => Shot(
          path: item.path,
          edits: edits,
          size: size ?? Size((area.width * ratio).clamp(1, 2560), (area.height * ratio).clamp(1, 2560)),
          region: region,
          time: widget.time,
          original: original,
          uncropped: widget.uncropped,
          moving: widget.moving,
          // The before view would compete for the same decoder.
          playing: widget.playing && !original,
        );

        final comparing = widget.compare != Compare.off || _held;
        _after.show(shot());
        // Fetch the original early, so holding to compare is immediate.
        if (comparing || (!widget.moving && _after.picture != null)) _before.show(shot(original: true));

        final image = _after.picture?.image;
        if (image == null) {
          return Center(
            child: _after.error == null
                ? const CircularProgressIndicator(strokeWidth: 2)
                : Padding(padding: const EdgeInsets.all(24), child: Text('${_after.error}', textAlign: TextAlign.center)),
          );
        }

        final fitted = applyBoxFit(BoxFit.contain, Size(image.width.toDouble(), image.height.toDouble()), area).destination;
        final shown = Rect.fromCenter(
          center: view.center(_pan),
          width: fitted.width * _zoom,
          height: fitted.height * _zoom,
        );
        final visible = shown.intersect(Offset.zero & view);

        Rect? region;
        if (_zoom > 1.01 && !widget.uncropped && !visible.isEmpty) {
          region = Rect.fromLTRB(
            (visible.left - shown.left) / shown.width,
            (visible.top - shown.top) / shown.height,
            (visible.right - shown.left) / shown.width,
            (visible.bottom - shown.top) / shown.height,
          );
          if (_settled && !comparing && !widget.moving) {
            _detail.show(shot(region: region, size: visible.size * ratio));
          }
        }
        final detail = _detail.shown;
        final sharp =
            region != null &&
                !comparing &&
                detail != null &&
                detail.region != null &&
                _detail.picture != null &&
                identical(detail.edits?.json, edits?.json) &&
                detail.time == widget.time
            ? detail.region
            : null;

        final showOriginal = widget.compare == Compare.original || _held;
        final before = _before.picture?.image;
        final splitX = shown.left + shown.width * _split;

        return Listener(
          onPointerSignal: (e) {
            if (e is PointerScrollEvent && !widget.uncropped) {
              _zoomAt(e.localPosition, _zoom * math.exp(-e.scrollDelta.dy / 300), view, fitted);
            }
          },
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTapDown: (d) {
              _tapAt = d.localPosition;
              if (widget.picking || widget.uncropped) return;
              _hold = Timer(const Duration(milliseconds: 220), () => setState(() => _held = true));
            },
            onTapUp: (d) {
              _release();
              if (widget.picking && shown.contains(d.localPosition)) {
                widget.onPick?.call(
                  (d.localPosition.dx - shown.left) / shown.width,
                  (d.localPosition.dy - shown.top) / shown.height,
                );
              }
            },
            onTapCancel: _release,
            onDoubleTap: widget.uncropped || widget.picking
                ? null
                : () => _zoomAt(_tapAt, _zoom > 1.01 ? 1 : 3, view, fitted),
            onDoubleTapDown: (d) => _tapAt = d.localPosition,
            onScaleStart: widget.uncropped
                ? null
                : (d) {
                    _release();
                    _startZoom = _zoom;
                    _startFocal = d.localFocalPoint;
                    _startPan = _pan;
                  },
            onScaleUpdate: widget.uncropped
                ? null
                : (d) {
                    if (_held) return;
                    final z = (_startZoom * d.scale).clamp(1.0, _maxZoom);
                    final c = view.center(Offset.zero);
                    setState(() {
                      _pan = _bounded(
                        d.localFocalPoint - c - (_startFocal - c - _startPan) * (z / _startZoom),
                        z,
                        view,
                        fitted,
                      );
                      _zoom = z;
                      _touchZoom();
                    });
                  },
            child: MouseRegion(
              cursor: widget.picking ? SystemMouseCursors.precise : MouseCursor.defer,
              child: ClipRect(
                child: Stack(
                  children: [
                    Positioned.fromRect(
                      rect: shown,
                      child: RawImage(
                        image: showOriginal && before != null ? before : image,
                        fit: BoxFit.fill,
                        filterQuality: FilterQuality.medium,
                      ),
                    ),
                    if (sharp != null)
                      Positioned.fromRect(
                        rect: Rect.fromLTWH(
                          shown.left + sharp.left * shown.width,
                          shown.top + sharp.top * shown.height,
                          sharp.width * shown.width,
                          sharp.height * shown.height,
                        ),
                        child: RawImage(
                          image: _detail.picture!.image,
                          fit: BoxFit.fill,
                          filterQuality: FilterQuality.medium,
                        ),
                      ),
                    if (widget.compare == Compare.split && !_held && before != null) ...[
                      Positioned.fromRect(
                        rect: shown,
                        child: ClipRect(
                          clipper: _LeftPart(_split),
                          child: RawImage(image: before, fit: BoxFit.fill, filterQuality: FilterQuality.medium),
                        ),
                      ),
                      Positioned(
                        left: splitX - 22,
                        top: visible.top,
                        height: visible.height,
                        width: 44,
                        child: _SplitHandle(
                          onMove: (dx) => setState(() => _split = (_split + dx / shown.width).clamp(0.0, 1.0)),
                        ),
                      ),
                    ],
                    if (showOriginal) const _Tag('Original', Alignment.topCenter),
                    if (widget.compare == Compare.split && !_held) ...const [
                      _Tag('Original', Alignment.topLeft),
                      _Tag('Pelagrade', Alignment.topRight),
                    ],
                    if (widget.overlay != null)
                      Positioned.fromRect(rect: shown, child: widget.overlay!(shown.size)),
                    if (_zoom > 1.01)
                      Positioned(
                        right: 12,
                        bottom: 12,
                        child: _Pill(
                          'Fit',
                          onTap: () => setState(() {
                            _zoom = 1;
                            _pan = Offset.zero;
                          }),
                        ),
                      ),
                  ],
                ),
              ),
            ),
          ),
        );
      },
    ),
  );

  void _release() {
    _hold?.cancel();
    if (_held) setState(() => _held = false);
  }
}

class _LeftPart extends CustomClipper<Rect> {
  _LeftPart(this.part);
  final double part;

  @override
  Rect getClip(Size size) => Rect.fromLTWH(0, 0, size.width * part, size.height);

  @override
  bool shouldReclip(_LeftPart old) => old.part != part;
}

class _SplitHandle extends StatelessWidget {
  const _SplitHandle({required this.onMove});
  final ValueChanged<double> onMove;

  @override
  Widget build(BuildContext context) => MouseRegion(
    cursor: SystemMouseCursors.resizeLeftRight,
    child: GestureDetector(
      behavior: HitTestBehavior.opaque,
      onHorizontalDragUpdate: (d) => onMove(d.delta.dx),
      child: Stack(
        alignment: Alignment.center,
        children: [
          Container(width: 2, color: Colors.white),
          Container(
            width: 34,
            height: 34,
            decoration: const BoxDecoration(color: Colors.white, shape: BoxShape.circle),
            child: const Icon(Icons.compare_arrows, size: 20, color: Colors.black),
          ),
        ],
      ),
    ),
  );
}

class _Tag extends StatelessWidget {
  const _Tag(this.text, this.alignment);
  final String text;
  final Alignment alignment;

  @override
  Widget build(BuildContext context) => Align(
    alignment: alignment,
    child: Padding(padding: const EdgeInsets.all(16), child: _Pill(text)),
  );
}

class _Pill extends StatelessWidget {
  const _Pill(this.text, {this.onTap});
  final String text;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) => Material(
    color: const Color(0xB3000000),
    borderRadius: BorderRadius.circular(20),
    child: InkWell(
      onTap: onTap,
      borderRadius: BorderRadius.circular(20),
      child: Padding(
        padding: EdgeInsets.symmetric(horizontal: 14, vertical: onTap == null ? 5 : 10),
        child: Text(text, style: const TextStyle(fontSize: 13)),
      ),
    ),
  );
}
