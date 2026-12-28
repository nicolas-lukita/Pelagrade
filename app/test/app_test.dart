import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:pelagrade/main.dart';
import 'package:pelagrade/src/state/library.dart';
import 'package:pelagrade/src/ui/crop.dart';
import 'package:pelagrade/src/ui/dial.dart';

import 'helpers.dart';

void main() {
  late Setup setup;
  late ProviderContainer c;

  Future<void> wait(WidgetTester t) async {
    for (var i = 0; i < 12; i++) {
      await t.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 15)));
      await t.pump(const Duration(milliseconds: 100));
    }
  }

  Future<void> start(WidgetTester t, Size size, List<String> files) async {
    t.view
      ..physicalSize = size
      ..devicePixelRatio = 1;
    addTearDown(t.view.reset);
    setup = Setup();
    c = setup.container();
    addTearDown(() {
      c.dispose();
      setup.dispose();
    });
    await t.pumpWidget(UncontrolledProviderScope(container: c, child: const PelagradeApp()));
    if (files.isNotEmpty) {
      await t.runAsync(() async {
        await c.read(libraryProvider.notifier).add([for (final f in files) setup.file(f)]);
        await settled(c);
      });
    }
    await wait(t);
  }

  const desktop = Size(1280, 800), phone = Size(390, 844), smallPhone = Size(320, 568);

  testWidgets('starts empty and says what to do', (t) async {
    await start(t, desktop, []);
    expect(find.text('Choose folder'), findsOneWidget);
  });

  testWidgets('desktop: open a result, adjust by hand, undo, export dialog', (t) async {
    await start(t, desktop, ['reef.jpg', 'deep.JPG']);
    expect(find.text('Check this one'), findsOneWidget);
    await t.tap(find.bySemanticsLabel(RegExp(r'^reef\.jpg')));
    await wait(t);
    await t.tap(find.text('Adjust by hand'));
    await wait(t);
    final id = c.read(libraryProvider).items.firstWhere((i) => i.name == 'reef.jpg').id;
    double exposure() => c.read(libraryProvider).find(id)!.edits!.value('exposure');
    final slider = find.descendant(of: find.byKey(const ValueKey('exposure')), matching: find.byType(Slider));
    await t.drag(slider, const Offset(60, 0));
    await wait(t);
    expect(exposure(), greaterThan(12));
    expect(c.read(libraryProvider).find(id)!.undo, hasLength(1));
    await t.tap(find.byTooltip('Undo'));
    await wait(t);
    expect(exposure(), 12);
    await t.tap(find.text('Export'));
    await wait(t);
    expect(find.text('Export 1 photo'), findsOneWidget);
    expect(find.text('TIFF, 16-bit'), findsOneWidget);
  });

  testWidgets('holding the picture shows the original', (t) async {
    await start(t, desktop, ['reef.jpg']);
    await t.tap(find.bySemanticsLabel(RegExp(r'^reef\.jpg')));
    await wait(t);
    final hold = await t.startGesture(const Offset(400, 400));
    await wait(t);
    expect(find.text('Original'), findsOneWidget);
    await hold.up();
    await wait(t);
    expect(find.text('Original'), findsNothing);
  });

  testWidgets('arrow keys move to the next photo', (t) async {
    await start(t, desktop, ['reef.jpg', 'deep.JPG']);
    await t.tap(find.bySemanticsLabel(RegExp(r'^deep\.JPG')));
    await wait(t);
    expect(find.textContaining('deep.JPG'), findsOneWidget);
    await t.sendKeyEvent(LogicalKeyboardKey.arrowRight);
    await wait(t);
    expect(find.textContaining('reef.jpg'), findsOneWidget);
  });

  for (final size in [phone, smallPhone]) {
    testWidgets('phone ${size.width.toInt()} px: dial, crop and trim fit and work', (t) async {
      await start(t, size, ['reef.jpg', 'turtle.mp4']);
      await t.tap(find.bySemanticsLabel(RegExp(r'^reef\.jpg')));
      await wait(t);
      await t.tap(find.text('Adjust'));
      await wait(t);
      await t.tap(find.text('Exposure'));
      await wait(t);
      await t.drag(find.byType(RulerDial), const Offset(-60, 0));
      await wait(t);
      final reef = c.read(libraryProvider).items.firstWhere((i) => i.name == 'reef.jpg');
      expect(reef.edits!.value('exposure'), greaterThan(12));
      expect(reef.undo, hasLength(1));

      await t.tap(find.text('Crop'));
      await wait(t);
      await t.tap(find.text('1:1'));
      await wait(t);
      expect(find.byType(CropOverlay), findsOneWidget);
      final crop = c.read(libraryProvider).find(reef.id)!.edits!.geometry.crop;
      expect(crop.width * reef.width, closeTo(crop.height * reef.height, 1));

      await t.tap(find.byType(BackButton));
      await wait(t);
      await t.tap(find.bySemanticsLabel(RegExp(r'^turtle\.mp4')));
      await wait(t);
      await t.tap(find.text('Trim'));
      await wait(t);
      expect(find.byType(RangeSlider), findsOneWidget);
    });
  }
}
