import 'dart:io';

import 'package:file_selector/file_selector.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path/path.dart' as p;

import '../engine/engine.dart';
import '../state/exporter.dart';
import '../state/item.dart';
import 'theme.dart';

bool get isPhone => Platform.isIOS || Platform.isAndroid;

Future<void> showExport(BuildContext context, List<Item> items) => showDialog<void>(
  context: context,
  barrierDismissible: false,
  builder: (_) => _ExportDialog(items.where((i) => i.isReady).toList()),
);

class _ExportDialog extends ConsumerStatefulWidget {
  const _ExportDialog(this.items);
  final List<Item> items;

  @override
  ConsumerState<_ExportDialog> createState() => _ExportDialogState();
}

class _ExportDialogState extends ConsumerState<_ExportDialog> {
  ExportFormat _photos = ExportFormat.jpeg;
  ExportFormat _clips = ExportFormat.hevc;
  late String _folder = widget.items.isEmpty
      ? ''
      : p.join(p.dirname(widget.items.first.path), 'Pelagrade');

  bool _offered(ExportFormat f) => switch (f) {
    // Android's photo library does not take TIFF, and ProRes files don't fit a phone.
    ExportFormat.tiff => !Platform.isAndroid,
    ExportFormat.prores => !isPhone,
    _ => true,
  };

  Widget _formats(MediaKind kind, ExportFormat value, ValueChanged<ExportFormat> onChanged) => RadioGroup<ExportFormat>(
    groupValue: value,
    onChanged: (v) => onChanged(v!),
    child: Column(
      children: [
        for (final f in ExportFormat.values.where((f) => f.kind == kind && _offered(f)))
          RadioListTile(
            value: f,
            title: Text(f.label),
            subtitle: Text(f.note),
            contentPadding: EdgeInsets.zero,
            dense: true,
          ),
      ],
    ),
  );

  @override
  Widget build(BuildContext context) {
    final state = ref.watch(exporterProvider);
    final exporter = ref.read(exporterProvider.notifier);
    final photos = widget.items.where((i) => !i.isClip).length;
    final clips = widget.items.length - photos;

    if (state.running) {
      return AlertDialog(
        title: Text('Exporting ${state.done + 1} of ${state.total}'),
        content: SizedBox(
          width: 420,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(state.current, overflow: TextOverflow.ellipsis, style: const TextStyle(color: Tone.quiet)),
              const SizedBox(height: 16),
              LinearProgressIndicator(value: state.overall == 0 ? null : state.overall),
            ],
          ),
        ),
        actions: [
          TextButton(onPressed: state.cancelled ? null : exporter.cancel, child: const Text('Stop')),
        ],
      );
    }

    if (state.hasResult) {
      final n = state.finished.length;
      return AlertDialog(
        title: Text(
          state.cancelled
              ? 'Export stopped'
              : n == 0
              ? 'Nothing was exported'
              : 'Export finished',
        ),
        content: SizedBox(
          width: 420,
          child: SingleChildScrollView(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                if (n > 0) SelectableText('${_count(n, 'file')} saved to ${state.folder ?? 'your photo library'}.'),
                for (final (name, why) in state.failures)
                  Padding(
                    padding: const EdgeInsets.only(top: 12),
                    child: Text('$name was not exported: $why', style: const TextStyle(color: Tone.error)),
                  ),
              ],
            ),
          ),
        ),
        actions: [
          if (n > 0 && state.folder != null)
            TextButton(
              onPressed: () => Process.run(Platform.isMacOS ? 'open' : 'xdg-open', [state.folder!]),
              child: const Text('Show folder'),
            ),
          FilledButton(
            onPressed: () {
              Navigator.pop(context);
              exporter.dismiss();
            },
            child: const Text('Done'),
          ),
        ],
      );
    }

    return AlertDialog(
      title: Text(
        'Export ${[if (photos > 0) _count(photos, 'photo'), if (clips > 0) _count(clips, 'clip')].join(' and ')}',
      ),
      content: SizedBox(
        width: 420,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              if (photos > 0) _formats(MediaKind.photo, _photos, (f) => setState(() => _photos = f)),
              if (photos > 0 && clips > 0) const Divider(height: 24),
              if (clips > 0) _formats(MediaKind.clip, _clips, (f) => setState(() => _clips = f)),
              const SizedBox(height: 12),
              const Text(
                'Full resolution. Your originals are not changed.',
                style: TextStyle(color: Tone.quiet, fontSize: 13),
              ),
              if (!isPhone) ...[
                const SizedBox(height: 16),
                Row(
                  children: [
                    Expanded(
                      child: Tooltip(
                        message: _folder,
                        child: Text('Save to $_folder', overflow: TextOverflow.ellipsis),
                      ),
                    ),
                    TextButton(
                      onPressed: () async {
                        final f = await getDirectoryPath(confirmButtonText: 'Save here');
                        if (f != null && mounted) setState(() => _folder = f);
                      },
                      child: const Text('Change'),
                    ),
                  ],
                ),
              ],
            ],
          ),
        ),
      ),
      actions: [
        TextButton(onPressed: () => Navigator.pop(context), child: const Text('Cancel')),
        FilledButton(
          onPressed: widget.items.isEmpty
              ? null
              : () => exporter.start(widget.items, photos: _photos, clips: _clips, folder: isPhone ? null : _folder),
          child: Text(isPhone ? 'Save to photo library' : 'Export'),
        ),
      ],
    );
  }
}

String _count(int n, String word) => n == 1 ? '1 $word' : '$n ${word}s';
