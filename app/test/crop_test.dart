import 'dart:math' as math;
import 'dart:ui';

import 'package:flutter_test/flutter_test.dart';
import 'package:pelagrade/src/ui/crop.dart';

void main() {
  test('dragging never leaves the frame and keeps the shape', () {
    final random = math.Random(1);
    for (var n = 0; n < 5000; n++) {
      final ratio = 0.3 + random.nextDouble() * 3;
      final start = cropToRatio(Rect.fromLTWH(random.nextDouble() * 0.5, random.nextDouble() * 0.5, 0.4, 0.4), ratio);
      final grab = Offset(random.nextInt(3) - 1.0, random.nextInt(3) - 1.0);
      final by = Offset(random.nextDouble() * 3 - 1.5, random.nextDouble() * 3 - 1.5);
      final r = dragCrop(start, grab, by, ratio);
      expect(r.left, greaterThanOrEqualTo(-1e-9));
      expect(r.top, greaterThanOrEqualTo(-1e-9));
      expect(r.right, lessThanOrEqualTo(1 + 1e-9));
      expect(r.bottom, lessThanOrEqualTo(1 + 1e-9));
      expect(r.width / r.height, closeTo(ratio, 1e-6));
      expect(r.width, greaterThan(0));
    }
  });

  test('the opposite corner stays put', () {
    const start = Rect.fromLTRB(0.2, 0.2, 0.8, 0.8);
    final r = dragCrop(start, const Offset(-1, -1), const Offset(0.1, 0.2), null);
    expect(r, const Rect.fromLTRB(0.30000000000000004, 0.4, 0.8, 0.8));
  });
}
