import 'dart:math' as math;

import 'package:material_ui/material_ui.dart';

import '../engine/engine.dart';
import 'theme.dart';

class HistogramView extends StatelessWidget {
  const HistogramView(this.histogram, {super.key});
  final Histogram? histogram;

  @override
  Widget build(BuildContext context) {
    final h = histogram;
    Widget corner(double share, String text) => Tooltip(
      message: '${(share * 100).toStringAsFixed(1)}% of the picture is $text',
      child: Icon(Icons.circle, size: 9, color: share > 0.002 ? Tone.warning : Tone.line),
    );
    return Container(
      height: 84,
      padding: const EdgeInsets.all(6),
      decoration: BoxDecoration(color: Tone.canvas, borderRadius: BorderRadius.circular(8)),
      child: h == null
          ? null
          : Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                corner(h.clippedLow, 'pure black'),
                const SizedBox(width: 4),
                Expanded(child: CustomPaint(size: Size.infinite, painter: _HistogramPainter(h))),
                const SizedBox(width: 4),
                corner(h.clippedHigh, 'pure white'),
              ],
            ),
    );
  }
}

class _HistogramPainter extends CustomPainter {
  _HistogramPainter(this.h);
  final Histogram h;

  @override
  void paint(Canvas canvas, Size size) {
    var top = 1.0;
    // The end bins can hold huge spikes, so they don't set the scale.
    for (final c in [h.red, h.green, h.blue]) {
      for (var i = 2; i < 254; i++) {
        top = math.max(top, c[i].toDouble());
      }
    }
    for (final (counts, color) in [
      (h.red, const Color(0xFFFF5A5A)),
      (h.green, const Color(0xFF55D66B)),
      (h.blue, const Color(0xFF5A9BFF)),
    ]) {
      final path = Path()..moveTo(0, size.height);
      for (var i = 0; i < 256; i += 2) {
        final v = (counts[i] + counts[i + 1]) / 2;
        path.lineTo(i / 254 * size.width, size.height * (1 - math.sqrt(math.min(1, v / top))));
      }
      path
        ..lineTo(size.width, size.height)
        ..close();
      canvas.drawPath(
        path,
        Paint()
          ..color = color.withValues(alpha: 0.55)
          ..blendMode = BlendMode.screen,
      );
    }
  }

  @override
  bool shouldRepaint(_HistogramPainter old) => old.h != h;
}
