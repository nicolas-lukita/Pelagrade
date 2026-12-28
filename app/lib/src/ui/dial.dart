import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import 'theme.dart';

/// A ruler that slides under a fixed needle, like the one in iPhone Photos.
class RulerDial extends StatefulWidget {
  const RulerDial({
    super.key,
    required this.value,
    required this.min,
    required this.max,
    required this.onChanged,
    this.mark,
    this.onStart,
    this.onEnd,
    this.onReset,
    this.label = '',
  });

  final double value;
  final double min;
  final double max;

  /// A value to snap to and point out, such as Auto's choice.
  final double? mark;
  final ValueChanged<double> onChanged;
  final VoidCallback? onStart;
  final VoidCallback? onEnd;
  final VoidCallback? onReset;
  final String label;

  @override
  State<RulerDial> createState() => _RulerDialState();
}

class _RulerDialState extends State<RulerDial> {
  static const _pixelsPerUnit = 4.0;
  double _raw = 0;

  double get _unit => _pixelsPerUnit * 100 / math.max(1, math.min(100, widget.max - widget.min));

  void _move(double dx) {
    _raw = (_raw - dx / _unit).clamp(widget.min, widget.max);
    var v = _raw.roundToDouble();
    final mark = widget.mark;
    if (mark != null && (_raw - mark).abs() < 1.2) v = mark;
    if (v == widget.value) return;
    if (v == mark || v == 0) HapticFeedback.selectionClick();
    widget.onChanged(v);
  }

  void _step(double by) {
    final v = (widget.value + by).clamp(widget.min, widget.max);
    if (v == widget.value) return;
    widget.onStart?.call();
    widget.onChanged(v);
    widget.onEnd?.call();
  }

  @override
  Widget build(BuildContext context) => Semantics(
    slider: true,
    label: widget.label,
    value: '${widget.value.round()}',
    increasedValue: '${math.min(widget.max, widget.value + 1).round()}',
    decreasedValue: '${math.max(widget.min, widget.value - 1).round()}',
    onIncrease: () => _step(1),
    onDecrease: () => _step(-1),
    child: GestureDetector(
      behavior: HitTestBehavior.opaque,
      onHorizontalDragStart: (_) {
        _raw = widget.value;
        widget.onStart?.call();
      },
      onHorizontalDragUpdate: (d) => _move(d.delta.dx),
      onHorizontalDragEnd: (_) => widget.onEnd?.call(),
      onHorizontalDragCancel: widget.onEnd,
      onDoubleTap: widget.onReset,
      child: SizedBox(
        height: 52,
        width: double.infinity,
        child: CustomPaint(painter: _RulerPainter(widget.value, widget.min, widget.max, widget.mark, _unit)),
      ),
    ),
  );
}

class _RulerPainter extends CustomPainter {
  _RulerPainter(this.value, this.min, this.max, this.mark, this.unit);
  final double value, min, max, unit;
  final double? mark;

  @override
  void paint(Canvas canvas, Size size) {
    final middle = size.width / 2;
    final paint = Paint()..strokeWidth = 1.5;
    final step = max - min > 60 ? 2 : 1;
    for (var v = min; v <= max; v += step) {
      final x = middle + (v - value) * unit;
      if (x < 0 || x > size.width) continue;
      final major = (v.round() % (step * 5)) == 0;
      final fade = 1 - (x - middle).abs() / middle;
      paint.color = (major ? Tone.text : Tone.quiet).withValues(alpha: (major ? 0.9 : 0.6) * fade);
      canvas.drawLine(Offset(x, size.height - (major ? 24 : 18)), Offset(x, size.height - 8), paint);
    }
    if (mark case final m?) {
      canvas.drawCircle(Offset(middle + (m - value) * unit, size.height - 32), 3, Paint()..color = Tone.quiet);
    }
    canvas.drawLine(
      Offset(middle, 10),
      Offset(middle, size.height - 6),
      Paint()
        ..strokeWidth = 2.5
        ..color = Tone.accent,
    );
  }

  @override
  bool shouldRepaint(_RulerPainter old) => old.value != value || old.mark != mark || old.min != min || old.max != max;
}
