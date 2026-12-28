import 'dart:async';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:desktop_drop/desktop_drop.dart';
import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:material_ui/material_ui.dart';

import '../engine/native_engine.dart';
import '../engine/system_video.dart';
import '../state/item.dart';
import '../state/library.dart';
import 'editor_screen.dart';
import 'export_dialog.dart';
import 'theme.dart';

/// The whole dive as a grid of corrected results.
class LibraryScreen extends ConsumerStatefulWidget {
  const LibraryScreen({super.key});

  @override
  ConsumerState<LibraryScreen> createState() => _LibraryScreenState();
}

class _LibraryScreenState extends ConsumerState<LibraryScreen> {
  bool _dropping = false;
  bool _onlyCheck = false;
  bool _importing = false;

  Library get _library => ref.read(libraryProvider.notifier);

  Future<void> _addFiles() async {
    try {
      final List<String> paths;
      if (isPhone) {
        setState(() => _importing = true);
        paths = await SystemVideo.pick(ref.read(storageProvider).imports.path);
      } else {
        final files = await openFiles(
          acceptedTypeGroups: [
            XTypeGroup(
              label: 'Photos and clips',
              extensions: [
                for (final e in [...photoExtensions, ...clipExtensions]) ...[
                  e.substring(1),
                  // Linux file dialogs treat JPG and jpg as different types.
                  if (Platform.isLinux) e.substring(1).toUpperCase(),
                ],
              ],
            ),
          ],
        );
        paths = [for (final f in files) f.path];
      }
      if (paths.isNotEmpty) await _add(paths);
    } on PlatformException catch (e) {
      _say(e.message ?? 'The files could not be opened.');
    } finally {
      if (mounted) setState(() => _importing = false);
    }
  }

  Future<void> _addFolder() async {
    final folder = await getDirectoryPath(confirmButtonText: 'Add folder');
    if (folder != null) await _add([folder]);
  }

  Future<void> _add(Iterable<String> paths) async {
    final n = await _library.add(paths);
    if (n == 0) _say('No new photos or clips found there. Pelagrade reads JPEG, PNG, TIFF, MP4 and MOV.');
  }

  void _say(String text) {
    if (!mounted) return;
    ScaffoldMessenger.of(context)
      ..clearSnackBars()
      ..showSnackBar(SnackBar(content: Text(text)));
  }

  void _open(Item item) {
    if (item.status == ItemStatus.failed) return _library.retry(item.id);
    if (item.isReady) Navigator.push(context, MaterialPageRoute<void>(builder: (_) => EditorScreen(item.id)));
  }

  Future<void> _remove(Set<String> ids) async {
    final sure = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(ids.length == 1 ? 'Remove this item?' : 'Remove ${ids.length} items?'),
        content: const Text('This removes them and their edits from Pelagrade. Your original files are kept.'),
        actions: [
          TextButton(onPressed: () => Navigator.pop(context, false), child: const Text('Cancel')),
          FilledButton(onPressed: () => Navigator.pop(context, true), child: const Text('Remove')),
        ],
      ),
    );
    if (sure ?? false) _library.remove(ids);
  }

  @override
  Widget build(BuildContext context) {
    final state = ref.watch(libraryProvider);
    final engine = ref.watch(engineProvider);
    final onlyCheck = _onlyCheck && state.toCheck > 0;
    final items = onlyCheck ? state.items.where((i) => i.isReady && i.edits!.check).toList() : state.items;
    final wide = MediaQuery.sizeOf(context).width >= 700;
    final ready = state.targets.where((i) => i.isReady).toList();

    final body = state.items.isEmpty
        ? _Empty(onFiles: _addFiles, onFolder: isPhone ? null : _addFolder, clips: engine.canOpenClips, busy: _importing)
        : Column(
            children: [
              _Status(state, onlyCheck: onlyCheck, onCheck: () => setState(() => _onlyCheck = !onlyCheck)),
              Expanded(
                child: GridView.builder(
                  padding: const EdgeInsets.fromLTRB(16, 4, 16, 96),
                  gridDelegate: SliverGridDelegateWithMaxCrossAxisExtent(
                    maxCrossAxisExtent: wide ? 280 : 200,
                    mainAxisSpacing: 8,
                    crossAxisSpacing: 8,
                    childAspectRatio: 4 / 3,
                  ),
                  itemCount: items.length,
                  itemBuilder: (context, i) => _Tile(
                    key: ValueKey(items[i].id),
                    item: items[i],
                    selected: state.selected.contains(items[i].id),
                    selecting: state.selected.isNotEmpty,
                    onOpen: () => _open(items[i]),
                    onSelect: () => _library.toggle(items[i].id),
                  ),
                ),
              ),
            ],
          );

    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.escape): _library.clearSelection,
        SingleActivator(LogicalKeyboardKey.keyA, meta: Platform.isMacOS, control: !Platform.isMacOS):
            _library.selectAll,
        SingleActivator(LogicalKeyboardKey.keyO, meta: Platform.isMacOS, control: !Platform.isMacOS): _addFiles,
      },
      child: Focus(
        autofocus: true,
        child: Scaffold(
          appBar: AppBar(
            title: const Text('Pelagrade', style: TextStyle(fontWeight: FontWeight.w600)),
            actions: [
              if (state.items.isNotEmpty) ...[
                if (wide && !isPhone) TextButton(onPressed: _addFolder, child: const Text('Add folder')),
                IconButton(
                  tooltip: 'Add photos or clips',
                  onPressed: _importing ? null : _addFiles,
                  icon: _importing
                      ? const SizedBox.square(dimension: 20, child: CircularProgressIndicator(strokeWidth: 2))
                      : const Icon(Icons.add_photo_alternate_outlined),
                ),
                const SizedBox(width: 4),
                FilledButton(
                  onPressed: ready.isEmpty ? null : () => showExport(context, ready),
                  child: Text(state.selected.isEmpty ? 'Export all' : 'Export ${ready.length}'),
                ),
              ],
              const SizedBox(width: 16),
            ],
          ),
          body: DropTarget(
            enable: !isPhone,
            onDragEntered: (_) => setState(() => _dropping = true),
            onDragExited: (_) => setState(() => _dropping = false),
            onDragDone: (d) {
              setState(() => _dropping = false);
              unawaited(_add([for (final f in d.files) f.path]));
            },
            child: Stack(
              children: [
                body,
                if (_dropping)
                  Positioned.fill(
                    child: IgnorePointer(
                      child: Container(
                        margin: const EdgeInsets.all(12),
                        decoration: BoxDecoration(
                          color: const Color(0xCC181818),
                          border: Border.all(color: Tone.accent, width: 2),
                          borderRadius: BorderRadius.circular(16),
                        ),
                        alignment: Alignment.center,
                        child: const Text('Drop to correct', style: TextStyle(fontSize: 20)),
                      ),
                    ),
                  ),
              ],
            ),
          ),
          bottomNavigationBar: state.selected.isEmpty ? null : _SelectionBar(onRemove: () => _remove(state.selected)),
        ),
      ),
    );
  }
}

class _Status extends StatelessWidget {
  const _Status(this.state, {required this.onlyCheck, required this.onCheck});
  final LibraryState state;
  final bool onlyCheck;
  final VoidCallback onCheck;

  @override
  Widget build(BuildContext context) {
    final done = state.items.length - state.busy;
    return Padding(
      padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
      child: SizedBox(
        height: 36,
        child: Row(
          children: [
            Expanded(
              child: Text(
                state.busy > 0 ? 'Correcting $done of ${state.items.length}' : '${state.items.length} corrected',
                style: numbers.copyWith(color: Tone.quiet),
              ),
            ),
            if (state.toCheck > 0)
              FilterChip(
                label: Text('Check these ${state.toCheck}'),
                tooltip: 'Auto was unsure about these and changed less',
                selected: onlyCheck,
                onSelected: (_) => onCheck(),
              ),
          ],
        ),
      ),
    );
  }
}

class _Empty extends StatelessWidget {
  const _Empty({required this.onFiles, required this.onFolder, required this.clips, required this.busy});
  final VoidCallback onFiles;
  final VoidCallback? onFolder;
  final bool clips;
  final bool busy;

  @override
  Widget build(BuildContext context) => Center(
    child: SingleChildScrollView(
      padding: const EdgeInsets.all(32),
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 440),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            const Text(
              'Bring back the colors of your dive',
              textAlign: TextAlign.center,
              style: TextStyle(fontSize: 26, fontWeight: FontWeight.w600, height: 1.2),
            ),
            const SizedBox(height: 12),
            Text(
              onFolder == null
                  ? 'Pick photos and clips. Pelagrade corrects them, and you can adjust the result by hand.'
                  : 'Drop a dive folder here. Pelagrade corrects every photo and clip, and you can adjust the results by hand.',
              textAlign: TextAlign.center,
              style: const TextStyle(color: Tone.quiet, fontSize: 16, height: 1.4),
            ),
            const SizedBox(height: 28),
            Wrap(
              spacing: 12,
              runSpacing: 12,
              alignment: WrapAlignment.center,
              children: [
                if (onFolder != null) FilledButton(onPressed: onFolder, child: const Text('Choose folder')),
                if (onFolder != null)
                  OutlinedButton(onPressed: onFiles, child: const Text('Choose files'))
                else
                  FilledButton(
                    onPressed: busy ? null : onFiles,
                    child: Text(busy ? 'Copying from your library' : 'Choose photos and clips'),
                  ),
              ],
            ),
            if (!clips) ...[
              const SizedBox(height: 28),
              const Text(
                'Clips need FFmpeg, which was not found. Install it and restart Pelagrade.',
                textAlign: TextAlign.center,
                style: TextStyle(color: Tone.warning),
              ),
            ],
          ],
        ),
      ),
    ),
  );
}

class _Tile extends StatefulWidget {
  const _Tile({
    super.key,
    required this.item,
    required this.selected,
    required this.selecting,
    required this.onOpen,
    required this.onSelect,
  });

  final Item item;
  final bool selected;
  final bool selecting;
  final VoidCallback onOpen;
  final VoidCallback onSelect;

  @override
  State<_Tile> createState() => _TileState();
}

class _TileState extends State<_Tile> {
  bool _hover = false;

  @override
  Widget build(BuildContext context) {
    final item = widget.item;
    return Semantics(
      button: true,
      selected: widget.selected,
      label: item.name,
      child: MouseRegion(
        onEnter: (_) => setState(() => _hover = true),
        onExit: (_) => setState(() => _hover = false),
        cursor: SystemMouseCursors.click,
        child: GestureDetector(
          onTap: widget.selecting ? widget.onSelect : widget.onOpen,
          onLongPress: widget.onSelect,
          child: Container(
            clipBehavior: Clip.antiAlias,
            foregroundDecoration: widget.selected
                ? BoxDecoration(
                    border: Border.all(color: Tone.accent, width: 3),
                    borderRadius: BorderRadius.circular(8),
                  )
                : null,
            decoration: BoxDecoration(color: Tone.panel, borderRadius: BorderRadius.circular(8)),
            child: Stack(
              fit: StackFit.expand,
              children: [
                if (item.isReady) Thumbnail(item),
                if (!item.isReady) Center(child: _state(item)),
                if (item.isClip && item.duration > 0)
                  Positioned(right: 6, bottom: 6, child: _Badge(clock(item.duration), icon: Icons.videocam)),
                if (item.isReady && item.edits!.check)
                  Positioned(
                    left: 6,
                    bottom: 6,
                    child: Tooltip(
                      message: item.edits!.reasons.join(', '),
                      child: const _Badge('Check this one', color: Tone.warning),
                    ),
                  ),
                if (_hover || widget.selecting)
                  Positioned(
                    left: 0,
                    top: 0,
                    child: IconButton(
                      tooltip: widget.selected ? 'Deselect' : 'Select',
                      onPressed: widget.onSelect,
                      icon: Icon(
                        widget.selected ? Icons.check_circle : Icons.circle_outlined,
                        color: widget.selected ? Tone.accent : Colors.white,
                        shadows: const [Shadow(blurRadius: 4)],
                      ),
                    ),
                  ),
              ],
            ),
          ),
        ),
      ),
    );
  }

  Widget _state(Item item) => switch (item.status) {
    ItemStatus.failed => Padding(
      padding: const EdgeInsets.all(12),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Text(item.name, overflow: TextOverflow.ellipsis),
          const SizedBox(height: 4),
          Flexible(
            child: Text(
              '${item.error}',
              maxLines: 3,
              overflow: TextOverflow.ellipsis,
              textAlign: TextAlign.center,
              style: const TextStyle(color: Tone.error, fontSize: 12),
            ),
          ),
          const SizedBox(height: 4),
          const Text('Try again', style: TextStyle(color: Tone.accent)),
        ],
      ),
    ),
    ItemStatus.working => SizedBox(
      width: 90,
      child: LinearProgressIndicator(value: item.progress > 0 ? item.progress : null),
    ),
    _ => Text(
      item.name,
      style: const TextStyle(color: Tone.quiet, fontSize: 12),
      overflow: TextOverflow.ellipsis,
    ),
  };
}

/// The corrected picture, redrawn when its edits change.
class Thumbnail extends ConsumerStatefulWidget {
  const Thumbnail(this.item, {super.key});
  final Item item;

  @override
  ConsumerState<Thumbnail> createState() => _ThumbnailState();
}

class _ThumbnailState extends ConsumerState<Thumbnail> {
  ui.Image? _image;
  Timer? _wait;
  int _request = 0;

  @override
  void initState() {
    super.initState();
    unawaited(_load(saved: true));
  }

  @override
  void didUpdateWidget(Thumbnail old) {
    super.didUpdateWidget(old);
    if (!identical(old.item.edits, widget.item.edits)) {
      _wait?.cancel();
      _wait = Timer(const Duration(milliseconds: 400), _load);
    }
  }

  Future<void> _load({bool saved = false}) async {
    final request = ++_request;
    try {
      final image = await ref.read(libraryProvider.notifier).thumbnail(widget.item, saved: saved);
      if (!mounted || request != _request) {
        image?.dispose();
        return;
      }
      setState(() {
        _image?.dispose();
        _image = image;
      });
    } catch (_) {
      // The tile stays empty; opening the item shows the reason.
    }
  }

  @override
  void dispose() {
    _wait?.cancel();
    _image?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => _image == null
      ? const ColoredBox(color: Tone.panel)
      : RawImage(image: _image, fit: BoxFit.cover, filterQuality: FilterQuality.medium);
}

class _Badge extends StatelessWidget {
  const _Badge(this.text, {this.icon, this.color = Tone.text});
  final String text;
  final IconData? icon;
  final Color color;

  @override
  Widget build(BuildContext context) => Container(
    padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 3),
    decoration: BoxDecoration(color: const Color(0xB3000000), borderRadius: BorderRadius.circular(6)),
    child: Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        if (icon != null) ...[Icon(icon, size: 14, color: color), const SizedBox(width: 4)],
        Text(text, style: numbers.copyWith(fontSize: 12, color: color)),
      ],
    ),
  );
}

class _SelectionBar extends ConsumerWidget {
  const _SelectionBar({required this.onRemove});
  final VoidCallback onRemove;

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final state = ref.watch(libraryProvider);
    final library = ref.read(libraryProvider.notifier);
    final looks = ref.watch(engineProvider).info.looks;
    return Material(
      color: Tone.panel,
      child: SafeArea(
        child: SingleChildScrollView(
          scrollDirection: Axis.horizontal,
          padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
          child: Row(
            children: [
              Text('${state.selected.length} selected', style: numbers),
              const SizedBox(width: 16),
              MenuAnchor(
                menuChildren: [
                  for (final l in looks)
                    MenuItemButton(
                      onPressed: () => library.changeAll(state.selected, {'look': l.id}),
                      child: Text(l.label),
                    ),
                ],
                builder: (_, menu, _) => TextButton(onPressed: menu.open, child: const Text('Look')),
              ),
              TextButton(
                onPressed: state.clipboard == null ? null : () => library.paste(state.selected),
                child: const Text('Paste edits'),
              ),
              TextButton(onPressed: onRemove, child: const Text('Remove')),
              TextButton(onPressed: library.selectAll, child: const Text('Select all')),
              TextButton(onPressed: library.clearSelection, child: const Text('Done')),
            ],
          ),
        ),
      ),
    );
  }
}

String clock(double seconds) {
  final s = seconds.floor();
  return '${s ~/ 60}:${(s % 60).toString().padLeft(2, '0')}';
}
