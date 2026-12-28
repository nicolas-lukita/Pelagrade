import 'dart:async';
import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:material_ui/material_ui.dart';

import '../engine/engine.dart';
import '../state/item.dart';
import '../state/library.dart';
import 'canvas.dart';
import 'crop.dart';
import 'dial.dart';
import 'export_dialog.dart';
import 'histogram.dart';
import 'library_screen.dart' show clock;
import 'theme.dart';

enum _Step { auto, adjust, frame }

/// One photo or clip: first Auto's result, then adjusting by hand, then crop or trim.
class EditorScreen extends ConsumerStatefulWidget {
  const EditorScreen(this.id, {super.key});
  final String id;

  @override
  ConsumerState<EditorScreen> createState() => _EditorScreenState();
}

class _EditorScreenState extends ConsumerState<EditorScreen> with SingleTickerProviderStateMixin {
  late String _id = widget.id;
  _Step _step = _Step.auto;
  Compare _compare = Compare.off;
  bool _picking = false;
  bool _dragging = false;
  String? _slider;
  double? _ratio; // crop shape, width over height
  double _time = 0;
  bool _playing = false;
  late final Ticker _ticker;
  Duration _lastTick = Duration.zero;
  final _histogram = ValueNotifier<Histogram?>(null);

  Library get _library => ref.read(libraryProvider.notifier);
  Item? get _item => ref.read(libraryProvider).find(_id);

  @override
  void initState() {
    super.initState();
    _ticker = createTicker(_tick);
    _time = _startOf(_item);
  }

  @override
  void dispose() {
    _ticker.dispose();
    _histogram.dispose();
    super.dispose();
  }

  static double _startOf(Item? i) => i?.edits?.trim?.$1 ?? 0;
  static double _endOf(Item i) => i.edits?.trim?.$2 ?? i.duration;

  void _tick(Duration now) {
    final item = _item;
    if (item == null) return;
    final passed = (now - _lastTick).inMicroseconds / 1e6;
    _lastTick = now;
    final next = _time + passed;
    if (next >= _endOf(item)) {
      _pause();
      setState(() => _time = _startOf(item));
    } else {
      setState(() => _time = next);
    }
  }

  void _pause() {
    if (_playing) {
      _ticker.stop();
      setState(() => _playing = false);
    }
  }

  void _togglePlay() {
    final item = _item;
    if (item == null || !item.isClip) return;
    if (_playing) return _pause();
    _lastTick = Duration.zero;
    setState(() {
      _playing = true;
      if (_time >= _endOf(item) - 0.05 || _time < _startOf(item)) _time = _startOf(item);
    });
    _ticker.start();
  }

  void _go(int by) {
    final items = ref.read(libraryProvider).items.where((i) => i.isReady).toList();
    final at = items.indexWhere((i) => i.id == _id) + by;
    if (at < 0 || at >= items.length) return;
    _pause();
    _endDrag();
    setState(() {
      _id = items[at].id;
      _time = _startOf(items[at]);
      _picking = false;
      _ratio = null;
      if (_step == _Step.frame) _step = _Step.auto;
    });
  }

  void _startDrag() {
    _library.startDrag(_id);
    setState(() => _dragging = true);
  }

  void _drag(Map<String, Object?> change) => _library.drag(_id, change);

  void _endDrag() {
    _library.endDrag(_id);
    if (_dragging) setState(() => _dragging = false);
  }

  void _change(Map<String, Object?> change) => _library.change(_id, change);

  Future<void> _pick(double x, double y) async {
    setState(() => _picking = false);
    try {
      await _library.pickWhite(_id, x, y, _time);
    } on EngineException catch (e) {
      if (mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(e.message)));
    }
  }

  void _toStep(_Step step) => setState(() {
    _step = step;
    _picking = false;
    if (step == _Step.frame) _compare = Compare.off;
  });

  @override
  Widget build(BuildContext context) {
    final item = ref.watch(itemProvider(_id));
    if (item == null || !item.isReady) return const Scaffold(body: SizedBox());
    final wide = MediaQuery.sizeOf(context).width >= 900;
    final cropping = _step == _Step.frame && !item.isClip;

    final canvas = PhotoCanvas(
      item: item,
      time: _time,
      moving: _dragging || _playing,
      playing: _playing,
      uncropped: cropping,
      compare: _compare,
      picking: _picking,
      onPick: _pick,
      onHistogram: (h) => _histogram.value = h,
      overlay: !cropping
          ? null
          : (size) => CropOverlay(
              size: size,
              crop: item.edits!.geometry.crop,
              ratio: _ratio,
              onStart: _startDrag,
              onEnd: _endDrag,
              onChanged: (r) => _drag({'geometry': item.edits!.geometry.copyWith(crop: r).toJson()}),
            ),
    );

    final picture = Column(
      children: [
        Expanded(
          child: Stack(
            children: [
              Positioned.fill(child: canvas),
              if (_picking)
                const Align(
                  alignment: Alignment.bottomCenter,
                  child: Padding(
                    padding: EdgeInsets.all(16),
                    child: Card(
                      color: Color(0xCC000000),
                      child: Padding(
                        padding: EdgeInsets.symmetric(horizontal: 16, vertical: 10),
                        child: Text('Tap something that should be white or gray, like sand or a tank'),
                      ),
                    ),
                  ),
                ),
            ],
          ),
        ),
        if (item.isClip) _playBar(item),
      ],
    );

    return CallbackShortcuts(
      bindings: _shortcuts(),
      child: Focus(
        autofocus: true,
        child: Scaffold(
          appBar: _bar(item, wide),
          body: SafeArea(
            child: wide
                ? Row(
                    children: [
                      Expanded(child: picture),
                      Container(width: 328, color: Tone.panel, child: _panel(item)),
                    ],
                  )
                : Column(
                    children: [
                      Expanded(child: picture),
                      Container(color: Tone.panel, child: _phoneTools(item)),
                    ],
                  ),
          ),
        ),
      ),
    );
  }

  Map<ShortcutActivator, VoidCallback> _shortcuts() {
    final mac = Platform.isMacOS;
    SingleActivator command(LogicalKeyboardKey key, {bool shift = false}) =>
        SingleActivator(key, meta: mac, control: !mac, shift: shift);
    return {
      command(LogicalKeyboardKey.keyZ): () => _library.undo(_id),
      command(LogicalKeyboardKey.keyZ, shift: true): () => _library.redo(_id),
      command(LogicalKeyboardKey.keyC): () => _library.copy(_id),
      command(LogicalKeyboardKey.keyV): () => _library.paste([_id]),
      command(LogicalKeyboardKey.keyE): () => showExport(context, [_item!]),
      const SingleActivator(LogicalKeyboardKey.arrowRight): () => _go(1),
      const SingleActivator(LogicalKeyboardKey.arrowLeft): () => _go(-1),
      const SingleActivator(LogicalKeyboardKey.space): _togglePlay,
      const SingleActivator(LogicalKeyboardKey.backslash): () =>
          setState(() => _compare = _compare == Compare.original ? Compare.off : Compare.original),
      const SingleActivator(LogicalKeyboardKey.escape): () {
        if (_picking) {
          setState(() => _picking = false);
        } else {
          Navigator.maybePop(context);
        }
      },
    };
  }

  PreferredSizeWidget _bar(Item item, bool wide) {
    final edits = item.edits!;
    final split = _compare == Compare.split;
    return AppBar(
      titleSpacing: 0,
      title: wide
          ? Text('${item.name}  ·  ${item.width} × ${item.height}', style: const TextStyle(fontSize: 14, color: Tone.quiet))
          : null,
      actions: [
        if (wide) ...[
          IconButton(tooltip: 'Previous (←)', onPressed: () => _go(-1), icon: const Icon(Icons.chevron_left)),
          IconButton(tooltip: 'Next (→)', onPressed: () => _go(1), icon: const Icon(Icons.chevron_right)),
          const SizedBox(width: 12),
        ],
        IconButton(
          tooltip: 'Undo',
          onPressed: item.undo.isEmpty ? null : () => _library.undo(_id),
          icon: const Icon(Icons.undo),
        ),
        IconButton(
          tooltip: 'Redo',
          onPressed: item.redo.isEmpty ? null : () => _library.redo(_id),
          icon: const Icon(Icons.redo),
        ),
        IconButton(
          tooltip: 'Compare side by side. Hold the picture to see the original.',
          isSelected: split,
          color: split ? Tone.accent : null,
          onPressed: _step == _Step.frame && !item.isClip
              ? null
              : () => setState(() => _compare = split ? Compare.off : Compare.split),
          icon: const Icon(Icons.compare),
        ),
        MenuAnchor(
          menuChildren: [
            MenuItemButton(onPressed: () => _library.copy(_id), child: const Text('Copy edits')),
            MenuItemButton(
              onPressed: ref.watch(libraryProvider.select((s) => s.clipboard)) == null
                  ? null
                  : () => _library.paste([_id]),
              child: const Text('Paste edits'),
            ),
            MenuItemButton(
              onPressed: identical(edits, item.auto) ? null : () => _library.resetToAuto(_id),
              child: const Text('Back to Auto'),
            ),
          ],
          builder: (_, menu, _) => IconButton(
            tooltip: 'More',
            onPressed: () => menu.isOpen ? menu.close() : menu.open(),
            icon: const Icon(Icons.more_horiz),
          ),
        ),
        if (wide) ...[
          const SizedBox(width: 4),
          FilledButton(onPressed: () => showExport(context, [item]), child: const Text('Export')),
          const SizedBox(width: 12),
        ] else
          IconButton(
            tooltip: 'Export',
            color: Tone.accent,
            onPressed: () => showExport(context, [item]),
            icon: const Icon(Icons.ios_share),
          ),
      ],
    );
  }

  // ---- Clips ----

  Widget _playBar(Item item) => ColoredBox(
    color: Tone.canvas,
    child: Padding(
      padding: const EdgeInsets.fromLTRB(8, 0, 16, 4),
      child: Row(
        children: [
          IconButton(
            tooltip: _playing ? 'Pause' : 'Play',
            onPressed: _togglePlay,
            icon: Icon(_playing ? Icons.pause : Icons.play_arrow),
          ),
          Text(clock(_time), style: numbers),
          Expanded(
            child: Slider(
              value: _time.clamp(0, item.duration),
              max: math.max(0.1, item.duration),
              onChangeStart: (_) {
                _pause();
                setState(() => _dragging = true);
              },
              onChanged: (v) => setState(() => _time = v),
              onChangeEnd: (_) => setState(() => _dragging = false),
            ),
          ),
          Text(clock(item.duration), style: numbers.copyWith(color: Tone.quiet)),
        ],
      ),
    ),
  );

  Widget _trim(Item item) {
    final (start, end) = item.edits!.trim ?? (0.0, item.duration);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        RangeSlider(
          values: RangeValues(start.clamp(0, item.duration), end.clamp(0, item.duration)),
          max: math.max(0.1, item.duration),
          onChangeStart: (_) => _startDrag(),
          onChanged: (r) {
            if (r.end - r.start < 0.5) return;
            setState(() => _time = r.start != start ? r.start : math.max(r.start, r.end - 0.04));
            _drag({
              'trim': r.start <= 0 && r.end >= item.duration ? null : [r.start, r.end],
            });
          },
          onChangeEnd: (_) => _endDrag(),
        ),
        Row(
          children: [
            Expanded(
              child: Text(
                '${start.toStringAsFixed(1)} s to ${end.toStringAsFixed(1)} s, ${(end - start).toStringAsFixed(1)} s long',
                style: numbers.copyWith(color: Tone.quiet),
              ),
            ),
            TextButton(
              onPressed: item.edits!.trim == null ? null : () => _change({'trim': null}),
              child: const Text('Whole clip'),
            ),
          ],
        ),
      ],
    );
  }

  // ---- Tools ----

  List<(_Step, String, IconData)> _steps(Item item) => [
    (_Step.auto, 'Auto', Icons.auto_awesome),
    (_Step.adjust, 'Adjust', Icons.tune),
    item.isClip ? (_Step.frame, 'Trim', Icons.content_cut) : (_Step.frame, 'Crop', Icons.crop_rotate),
  ];

  Widget _tabs(Item item) => SegmentedButton<_Step>(
    showSelectedIcon: false,
    segments: [
      for (final (step, label, icon) in _steps(item)) ButtonSegment(value: step, label: Text(label), icon: Icon(icon)),
    ],
    selected: {_step},
    onSelectionChanged: (s) => _toStep(s.first),
  );

  Widget _panel(Item item) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      Padding(
        padding: const EdgeInsets.fromLTRB(16, 16, 16, 12),
        child: ValueListenableBuilder(valueListenable: _histogram, builder: (_, h, _) => HistogramView(h)),
      ),
      Padding(padding: const EdgeInsets.symmetric(horizontal: 16), child: _tabs(item)),
      const SizedBox(height: 8),
      Expanded(
        child: ListView(
          padding: const EdgeInsets.fromLTRB(16, 8, 16, 24),
          children: switch (_step) {
            _Step.auto => _autoTools(item),
            _Step.adjust => _sliders(item),
            _Step.frame => [item.isClip ? _trim(item) : _crop(item)],
          },
        ),
      ),
    ],
  );

  Widget _check(Item item) => Padding(
    padding: const EdgeInsets.only(bottom: 16),
    child: Text(
      'Check this one. Auto was unsure (${item.edits!.reasons.join(', ')}), so it changed less.',
      style: const TextStyle(color: Tone.warning),
    ),
  );

  Widget _looks(Item item, {bool scroll = false}) {
    final chips = [
      for (final l in ref.read(engineProvider).info.looks)
        ChoiceChip(
          label: Text(l.label),
          selected: item.edits!.look == l.id,
          showCheckmark: false,
          onSelected: (_) => _change({'look': l.id}),
        ),
    ];
    return scroll
        ? SizedBox(
            height: 48,
            child: ListView.separated(
              scrollDirection: Axis.horizontal,
              padding: const EdgeInsets.symmetric(horizontal: 16),
              itemCount: chips.length,
              separatorBuilder: (_, _) => const SizedBox(width: 8),
              itemBuilder: (_, i) => Center(child: chips[i]),
            ),
          )
        : Wrap(spacing: 8, runSpacing: 8, children: chips);
  }

  Widget _strength(Item item) => _LabeledSlider(
    label: 'Strength',
    value: item.edits!.strength,
    min: 0,
    max: 100,
    mark: item.auto?.strength,
    onStart: _startDrag,
    onChanged: (v) => _drag({'strength': v.roundToDouble()}),
    onEnd: _endDrag,
    onReset: () => _change({'strength': item.auto?.strength ?? 80}),
  );

  List<Widget> _autoTools(Item item) => [
    if (item.edits!.check) _check(item),
    const _Heading('Look'),
    _looks(item),
    const SizedBox(height: 20),
    _strength(item),
    const SizedBox(height: 24),
    OutlinedButton.icon(
      onPressed: () => _toStep(_Step.adjust),
      icon: const Icon(Icons.tune),
      label: const Text('Adjust by hand'),
    ),
  ];

  bool _canPick(Item item) =>
      !item.isClip || Platform.isLinux || Platform.isWindows; // System clips are never open in the engine.

  Widget _pickButton() => TextButton.icon(
    onPressed: () => setState(() => _picking = !_picking),
    icon: const Icon(Icons.colorize, size: 18),
    label: Text(_picking ? 'Cancel' : 'Pick white'),
  );

  List<Widget> _sliders(Item item) {
    final info = ref.read(engineProvider).info;
    return [
      for (final group in info.groups) ...[
        Row(
          children: [
            Expanded(child: _Heading('${group[0].toUpperCase()}${group.substring(1)}')),
            if (group == 'color' && _canPick(item)) _pickButton(),
          ],
        ),
        for (final s in info.sliders.where((s) => s.group == group)) _slide(item, s),
        const SizedBox(height: 12),
      ],
      TextButton(
        onPressed: item.edits!.hasManual ? () => _change({'reset': 'all'}) : null,
        child: const Text('Clear manual changes'),
      ),
    ];
  }

  Widget _slide(Item item, SliderSpec s) => _LabeledSlider(
    key: ValueKey(s.id),
    label: s.label,
    value: item.edits!.value(s.id).clamp(s.min, s.max),
    min: s.min,
    max: s.max,
    mark: item.edits!.autoValue(s.id),
    changed: item.edits!.isManual(s.id),
    onStart: _startDrag,
    onChanged: (v) => _drag({
      'set': {s.id: s.snap(v)},
    }),
    onEnd: _endDrag,
    onReset: () => _change({
      'reset': [s.id],
    }),
  );

  static const _shapes = <(String, double?)>[
    ('Free', null),
    ('Original', 0),
    ('1:1', 1),
    ('4:3', 4 / 3),
    ('3:2', 3 / 2),
    ('16:9', 16 / 9),
    ('3:4', 3 / 4),
    ('9:16', 9 / 16),
  ];

  double _frameRatio(Item item) {
    final r = item.width / math.max(1, item.height);
    return item.edits!.geometry.turns.isOdd ? 1 / r : r;
  }

  Widget _crop(Item item, {bool phone = false}) {
    final g = item.edits!.geometry;
    void set(Geometry next) => _change({'geometry': next.toJson()});
    final shapes = [
      for (final (label, shape) in _shapes)
        ChoiceChip(
          label: Text(label),
          showCheckmark: false,
          selected: shape == null ? _ratio == null : _ratio == (shape == 0 ? _frameRatio(item) : shape),
          onSelected: (_) {
            final ratio = shape == 0 ? _frameRatio(item) : shape;
            setState(() => _ratio = ratio);
            if (ratio != null) set(g.copyWith(crop: cropToRatio(g.crop, ratio / _frameRatio(item))));
          },
        ),
    ];
    final buttons = Row(
      mainAxisAlignment: MainAxisAlignment.spaceEvenly,
      children: [
        IconButton(
          tooltip: 'Rotate left',
          onPressed: () {
            setState(() => _ratio = null);
            final c = g.crop;
            set(g.copyWith(turns: (g.turns + 3) % 4, crop: Rect.fromLTWH(c.top, 1 - c.right, c.height, c.width)));
          },
          icon: const Icon(Icons.rotate_90_degrees_ccw),
        ),
        IconButton(
          tooltip: 'Flip',
          onPressed: () => set(
            g.copyWith(flip: !g.flip, crop: Rect.fromLTWH(1 - g.crop.right, g.crop.top, g.crop.width, g.crop.height)),
          ),
          icon: const Icon(Icons.flip),
        ),
        TextButton(
          onPressed: g == const Geometry()
              ? null
              : () {
                  setState(() => _ratio = null);
                  set(const Geometry());
                },
          child: const Text('Reset'),
        ),
      ],
    );
    final straighten = Column(
      children: [
        Text('Straighten ${g.straighten.round()}°', style: numbers.copyWith(color: Tone.quiet)),
        RulerDial(
          label: 'Straighten',
          value: g.straighten,
          min: -45,
          max: 45,
          mark: 0,
          onStart: _startDrag,
          onChanged: (v) => _drag({'geometry': item.edits!.geometry.copyWith(straighten: v).toJson()}),
          onEnd: _endDrag,
          onReset: () => set(g.copyWith(straighten: 0)),
        ),
      ],
    );
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: phone
          ? [
              buttons,
              straighten,
              SizedBox(
                height: 48,
                child: ListView.separated(
                  scrollDirection: Axis.horizontal,
                  padding: const EdgeInsets.symmetric(horizontal: 16),
                  itemCount: shapes.length,
                  separatorBuilder: (_, _) => const SizedBox(width: 8),
                  itemBuilder: (_, i) => Center(child: shapes[i]),
                ),
              ),
            ]
          : [
              const _Heading('Shape'),
              Wrap(spacing: 8, runSpacing: 8, children: shapes),
              const SizedBox(height: 20),
              straighten,
              const SizedBox(height: 12),
              buttons,
            ],
    );
  }

  // ---- Phone ----

  Widget _phoneTools(Item item) => Column(
    mainAxisSize: MainAxisSize.min,
    children: [
      const SizedBox(height: 8),
      SizedBox(
        height: 176,
        child: switch (_step) {
          _Step.auto => Column(
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              if (item.edits!.check)
                Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 16),
                  child: Text(
                    'Check this one: ${item.edits!.reasons.join(', ')}',
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(color: Tone.warning),
                  ),
                ),
              _looks(item, scroll: true),
              Padding(padding: const EdgeInsets.symmetric(horizontal: 16), child: _strength(item)),
            ],
          ),
          _Step.adjust => _dials(item),
          _Step.frame => item.isClip
              ? Padding(padding: const EdgeInsets.symmetric(horizontal: 16), child: Center(child: _trim(item)))
              : _crop(item, phone: true),
        },
      ),
      Padding(
        padding: const EdgeInsets.fromLTRB(16, 8, 16, 8),
        child: SizedBox(width: double.infinity, child: _tabs(item)),
      ),
    ],
  );

  Widget _dials(Item item) {
    final sliders = ref.read(engineProvider).info.sliders;
    final current = sliders.firstWhere((s) => s.id == _slider, orElse: () => sliders.first);
    final edits = item.edits!;
    return Column(
      children: [
        SizedBox(
          height: 24,
          child: Text(
            '${current.label}  ${edits.value(current.id).round()}',
            style: numbers.copyWith(color: edits.isManual(current.id) ? Tone.accent : Tone.text),
          ),
        ),
        SizedBox(
          height: 74,
          child: ListView(
            scrollDirection: Axis.horizontal,
            padding: const EdgeInsets.symmetric(horizontal: 12),
            children: [
              if (_canPick(item))
                _RoundTool(
                  icon: Icons.colorize,
                  label: 'White',
                  selected: _picking,
                  onTap: () => setState(() => _picking = !_picking),
                ),
              for (final s in sliders)
                _RoundTool(
                  icon: _iconFor(s.id),
                  label: s.label,
                  selected: s.id == current.id,
                  fill: s.bipolar
                      ? edits.value(s.id) / (edits.value(s.id) < 0 ? -s.min : s.max)
                      : (edits.value(s.id) - s.min) / (s.max - s.min),
                  onTap: () => setState(() {
                    _slider = s.id;
                    _picking = false;
                  }),
                ),
            ],
          ),
        ),
        RulerDial(
          key: ValueKey(current.id),
          label: current.label,
          value: edits.value(current.id).clamp(current.min, current.max),
          min: current.min,
          max: current.max,
          mark: edits.autoValue(current.id).clamp(current.min, current.max),
          onStart: _startDrag,
          onChanged: (v) => _drag({
            'set': {current.id: v},
          }),
          onEnd: _endDrag,
          onReset: () => _change({
            'reset': [current.id],
          }),
        ),
      ],
    );
  }
}

IconData _iconFor(String slider) => switch (slider) {
  'cast' => Icons.water_drop_outlined,
  'red' => Icons.invert_colors,
  'haze' => Icons.blur_on,
  'water' => Icons.waves,
  'exposure' => Icons.exposure,
  'brilliance' => Icons.flare,
  'highlights' => Icons.wb_sunny_outlined,
  'shadows' => Icons.nightlight_outlined,
  'contrast' => Icons.contrast,
  'brightness' => Icons.brightness_6_outlined,
  'black_point' || 'levels' => Icons.gradient,
  'saturation' => Icons.palette_outlined,
  'vibrance' => Icons.color_lens_outlined,
  'warmth' => Icons.thermostat,
  'tint' => Icons.format_color_fill,
  'reds' => Icons.favorite_outline,
  'sharpness' => Icons.change_history,
  'definition' => Icons.details,
  'noise' => Icons.grain,
  'vignette' => Icons.vignette_outlined,
  _ => Icons.tune,
};

class _RoundTool extends StatelessWidget {
  const _RoundTool({
    required this.icon,
    required this.label,
    required this.selected,
    required this.onTap,
    this.fill = 0,
  });

  final IconData icon;
  final String label;
  final bool selected;

  /// -1..1, drawn as a ring.
  final double fill;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => Semantics(
    button: true,
    selected: selected,
    label: label,
    child: InkResponse(
      onTap: onTap,
      child: SizedBox(
        width: 68,
        child: Column(
          children: [
            SizedBox.square(
              dimension: 46,
              child: CustomPaint(
                painter: _RingPainter(fill, selected),
                child: Icon(icon, size: 21, color: selected ? Tone.text : Tone.quiet),
              ),
            ),
            const SizedBox(height: 4),
            Text(
              label,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(fontSize: 11, color: selected ? Tone.text : Tone.quiet),
            ),
          ],
        ),
      ),
    ),
  );
}

class _RingPainter extends CustomPainter {
  _RingPainter(this.fill, this.selected);
  final double fill;
  final bool selected;

  @override
  void paint(Canvas canvas, Size size) {
    final ring = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = 2.5
      ..color = selected ? Tone.quiet : Tone.line;
    final box = (Offset.zero & size).deflate(2);
    canvas
      ..drawArc(box, 0, 2 * math.pi, false, ring)
      ..drawArc(box, -math.pi / 2, 2 * math.pi * fill.clamp(-1, 1), false, ring..color = Tone.accent);
  }

  @override
  bool shouldRepaint(_RingPainter old) => old.fill != fill || old.selected != selected;
}

class _Heading extends StatelessWidget {
  const _Heading(this.text);
  final String text;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(top: 4, bottom: 8),
    child: Text(text, style: const TextStyle(fontWeight: FontWeight.w600)),
  );
}

/// Label and number above a slider. A dot marks Auto's value; double-click goes back to it.
class _LabeledSlider extends StatelessWidget {
  const _LabeledSlider({
    super.key,
    required this.label,
    required this.value,
    required this.min,
    required this.max,
    required this.onStart,
    required this.onChanged,
    required this.onEnd,
    required this.onReset,
    this.mark,
    this.changed = false,
  });

  final String label;
  final double value, min, max;
  final double? mark;
  final bool changed;
  final VoidCallback onStart, onEnd, onReset;
  final ValueChanged<double> onChanged;

  @override
  Widget build(BuildContext context) => GestureDetector(
    onDoubleTap: onReset,
    behavior: HitTestBehavior.opaque,
    child: Column(
      children: [
        Row(
          children: [
            Expanded(child: Text(label, style: const TextStyle(fontSize: 13))),
            Text(
              '${value.round()}',
              style: numbers.copyWith(fontSize: 13, color: changed ? Tone.accent : Tone.quiet),
            ),
          ],
        ),
        SizedBox(
          height: 32,
          child: CustomPaint(
            painter: _TrackPainter(
              from: (0.0.clamp(min, max) - min) / (max - min),
              to: (value - min) / (max - min),
              mark: mark == null ? null : (mark! - min) / (max - min),
            ),
            child: Slider(
              activeColor: Colors.transparent,
              inactiveColor: Colors.transparent,
              thumbColor: Tone.text,
              padding: const EdgeInsets.symmetric(horizontal: 7),
              value: value,
              min: min,
              max: max,
              semanticFormatterCallback: (v) => '$label ${v.round()}',
              onChangeStart: (_) => onStart(),
              onChanged: onChanged,
              onChangeEnd: (_) => onEnd(),
            ),
          ),
        ),
      ],
    ),
  );
}

/// The track, filled from zero to the value, and a dot at Auto's value.
class _TrackPainter extends CustomPainter {
  _TrackPainter({required this.from, required this.to, required this.mark});
  final double from, to;
  final double? mark;

  @override
  void paint(Canvas canvas, Size size) {
    double x(double part) => 7 + (size.width - 14) * part.clamp(0, 1);
    final y = size.height / 2;
    final line = Paint()
      ..strokeWidth = 3
      ..strokeCap = StrokeCap.round
      ..color = Tone.line;
    canvas
      ..drawLine(Offset(x(0), y), Offset(x(1), y), line)
      ..drawLine(Offset(x(from), y), Offset(x(to), y), line..color = Tone.accent);
    if (mark case final m?) canvas.drawCircle(Offset(x(m), 5), 2, Paint()..color = Tone.quiet);
  }

  @override
  bool shouldRepaint(_TrackPainter old) => old.from != from || old.to != to || old.mark != mark;
}
