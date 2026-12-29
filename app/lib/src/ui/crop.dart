import 'dart:math' as math;

import 'package:material_ui/material_ui.dart';

/// A crop rectangle with corner and edge handles. All values are 0..1 of the frame.
class CropOverlay extends StatefulWidget {
  const CropOverlay({
    super.key,
    required this.size,
    required this.crop,
    required this.onChanged,
    required this.onStart,
    required this.onEnd,
    this.ratio,
  });

  /// The frame's size on screen.
  final Size size;
  final Rect crop;

  /// Width divided by height in pixels, or null for a free shape.
  final double? ratio;
  final ValueChanged<Rect> onChanged;
  final VoidCallback onStart;
  final VoidCallback onEnd;

  @override
  State<CropOverlay> createState() => _CropOverlayState();
}

class _CropOverlayState extends State<CropOverlay> {
  static const _reach = 28.0;
  Offset _grab = Offset.zero; // -1, 0 or 1 on each axis; zero moves the rectangle
  Offset _from = Offset.zero;
  Rect _start = Rect.zero;

  Rect get _box => Rect.fromLTRB(
    widget.crop.left * widget.size.width,
    widget.crop.top * widget.size.height,
    widget.crop.right * widget.size.width,
    widget.crop.bottom * widget.size.height,
  );

  void _down(Offset at) {
    final b = _box;
    double side(double v, double low, double high) {
      final toLow = (v - low).abs(), toHigh = (v - high).abs();
      if (math.min(toLow, toHigh) > _reach) return 0;
      return toLow < toHigh ? -1 : 1;
    }

    _grab = Offset(side(at.dx, b.left, b.right), side(at.dy, b.top, b.bottom));
    _from = at;
    _start = widget.crop;
    widget.onStart();
  }

  void _move(Offset at) {
    final d = Offset((at.dx - _from.dx) / widget.size.width, (at.dy - _from.dy) / widget.size.height);
    widget.onChanged(dragCrop(_start, _grab, d, widget.ratio == null ? null : widget.ratio! / widget.size.aspectRatio));
  }

  @override
  Widget build(BuildContext context) => GestureDetector(
    behavior: HitTestBehavior.opaque,
    onPanDown: (d) => _down(d.localPosition),
    onPanUpdate: (d) => _move(d.localPosition),
    onPanEnd: (_) => widget.onEnd(),
    onPanCancel: widget.onEnd,
    child: CustomPaint(painter: _CropPainter(_box)),
  );
}

/// Moves or resizes [start] by [by]. [grab] says which edges follow the pointer.
/// [ratio] is width over height in 0..1 units.
Rect dragCrop(Rect start, Offset grab, Offset by, double? ratio) {
  const least = 0.05;
  if (grab == Offset.zero) {
    return start.shift(Offset(by.dx.clamp(-start.left, 1 - start.right), by.dy.clamp(-start.top, 1 - start.bottom)));
  }
  var l = start.left, t = start.top, r = start.right, b = start.bottom;
  if (grab.dx < 0) l = (l + by.dx).clamp(0.0, r - least);
  if (grab.dx > 0) r = (r + by.dx).clamp(l + least, 1.0);
  if (grab.dy < 0) t = (t + by.dy).clamp(0.0, b - least);
  if (grab.dy > 0) b = (b + by.dy).clamp(t + least, 1.0);
  if (ratio == null) return Rect.fromLTRB(l, t, r, b);

  // Keep the shape: the opposite corner, or the middle of the opposite edge, stays put.
  var w = r - l, h = b - t;
  if (grab.dx == 0) {
    w = h * ratio;
  } else if (grab.dy == 0) {
    h = w / ratio;
  } else if (w / h > ratio) {
    h = w / ratio;
  } else {
    w = h * ratio;
  }
  final double maxW = grab.dx < 0
      ? start.right
      : grab.dx > 0
      ? 1 - start.left
      : 2 * math.min(start.center.dx, 1 - start.center.dx);
  final double maxH = grab.dy < 0
      ? start.bottom
      : grab.dy > 0
      ? 1 - start.top
      : 2 * math.min(start.center.dy, 1 - start.center.dy);
  final fit = math.min(1.0, math.min(maxW / w, maxH / h));
  w *= fit;
  h *= fit;
  final x = grab.dx < 0
      ? start.right - w
      : grab.dx > 0
      ? start.left
      : start.center.dx - w / 2;
  final y = grab.dy < 0
      ? start.bottom - h
      : grab.dy > 0
      ? start.top
      : start.center.dy - h / 2;
  return Rect.fromLTWH(x, y, w, h);
}

/// The largest rectangle of [ratio] (0..1 units) around the center of [crop].
Rect cropToRatio(Rect crop, double ratio) {
  var w = 1.0, h = 1.0 / ratio;
  if (h > 1) {
    h = 1;
    w = ratio;
  }
  final x = (crop.center.dx - w / 2).clamp(0.0, 1 - w), y = (crop.center.dy - h / 2).clamp(0.0, 1 - h);
  return Rect.fromLTWH(x, y, w, h);
}

class _CropPainter extends CustomPainter {
  _CropPainter(this.box);
  final Rect box;

  @override
  void paint(Canvas canvas, Size size) {
    canvas.drawPath(
      Path.combine(PathOperation.difference, Path()..addRect(Offset.zero & size), Path()..addRect(box)),
      Paint()..color = const Color(0xA6000000),
    );
    final thin = Paint()
      ..color = const Color(0x80FFFFFF)
      ..strokeWidth = 1;
    for (final part in [1 / 3, 2 / 3]) {
      final x = box.left + box.width * part, y = box.top + box.height * part;
      canvas
        ..drawLine(Offset(x, box.top), Offset(x, box.bottom), thin)
        ..drawLine(Offset(box.left, y), Offset(box.right, y), thin);
    }
    canvas.drawRect(
      box,
      Paint()
        ..color = Colors.white
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.5,
    );
    final thick = Paint()
      ..color = Colors.white
      ..strokeWidth = 4
      ..strokeCap = StrokeCap.square;
    final arm = math.min(20.0, math.min(box.width, box.height) / 3);
    for (final (corner, dx, dy) in [
      (box.topLeft, 1, 1),
      (box.topRight, -1, 1),
      (box.bottomLeft, 1, -1),
      (box.bottomRight, -1, -1),
    ]) {
      canvas
        ..drawLine(corner, corner.translate(arm * dx, 0), thick)
        ..drawLine(corner, corner.translate(0, arm * dy), thick);
    }
  }

  @override
  bool shouldRepaint(_CropPainter old) => old.box != box;
}
