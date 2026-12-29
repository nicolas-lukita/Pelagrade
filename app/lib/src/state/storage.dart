import 'dart:convert';
import 'dart:io';

import 'package:path/path.dart' as p;

import '../engine/engine.dart';
import 'item.dart';

/// Keeps the grid, every edit and its undo steps between launches.
///
/// `library.json` lists the items; `edits/<id>.json` holds one item's edits.
class Storage {
  Storage(this.root) {
    for (final d in [_edits, thumbs, imports, exports]) {
      d.createSync(recursive: true);
    }
  }

  static const format = 1;
  final Directory root;

  Directory get _edits => Directory(p.join(root.path, 'edits'));
  Directory get thumbs => Directory(p.join(root.path, 'thumbs'));

  /// Copies of what the phone's photo picker returned.
  Directory get imports => Directory(p.join(root.path, 'imports'));

  /// Finished files on their way to the phone's photo library.
  Directory get exports => Directory(p.join(root.path, 'exports'));

  File get _list => File(p.join(root.path, 'library.json'));
  File _editFile(String id) => File(p.join(_edits.path, '$id.json'));
  File thumb(String id) => File(p.join(thumbs.path, '$id.png'));

  List<Item> load() {
    if (!_list.existsSync()) return [];
    final List<dynamic> entries;
    try {
      final j = jsonDecode(_list.readAsStringSync()) as Map<String, dynamic>;
      if (j['format'] != format) return [];
      entries = j['items'] as List;
    } on FormatException {
      return [];
    }
    return [
      for (final e in entries)
        if (File(_resolve(e['path'] as String)).existsSync()) _readItem(e as Map<String, dynamic>),
    ];
  }

  // iOS moves the app's folder on every update, so files in it are stored relative to it.
  String _resolve(String path) => p.isAbsolute(path) ? path : p.join(root.path, path);
  String _portable(String path) => p.isWithin(root.path, path) ? p.relative(path, from: root.path) : path;

  Item _readItem(Map<String, dynamic> e) {
    final item = Item(
      id: e['id'] as String,
      path: _resolve(e['path'] as String),
      kind: MediaKind.values.byName(e['kind'] as String),
      width: e['width'] as int,
      height: e['height'] as int,
      duration: (e['duration'] as num).toDouble(),
    );
    final file = _editFile(item.id);
    if (!file.existsSync()) return item;
    try {
      final j = jsonDecode(file.readAsStringSync()) as Map<String, dynamic>;
      // Undo steps share the engine's large "measured" block, so it is stored once.
      final measured = j['measured'] as List;
      Edits read(dynamic v) {
        final m = (v as Map).cast<String, dynamic>();
        return Edits({...m, 'measured': measured[m['measured'] as int]});
      }

      return item.copyWith(
        status: ItemStatus.ready,
        auto: read(j['auto']),
        edits: read(j['edits']),
        undo: [for (final v in j['undo'] as List) read(v)],
        redo: [for (final v in j['redo'] as List) read(v)],
      );
    } catch (_) {
      return item; // Unreadable: Auto runs again.
    }
  }

  void saveList(List<Item> items) => _write(_list, {
    'format': format,
    'items': [
      for (final i in items)
        {
          'id': i.id,
          'path': _portable(i.path),
          'kind': i.kind.name,
          'width': i.width,
          'height': i.height,
          'duration': i.duration,
        },
    ],
  });

  void saveEdits(Item item) {
    if (item.edits == null || item.auto == null) return;
    final measured = <String, int>{};
    final blocks = <Object?>[];
    Map<String, dynamic> pack(Edits e) {
      final index = measured.putIfAbsent(jsonEncode(e.json['measured']), () {
        blocks.add(e.json['measured']);
        return blocks.length - 1;
      });
      return {...e.json, 'measured': index};
    }

    final body = {
      'auto': pack(item.auto!),
      'edits': pack(item.edits!),
      'undo': [for (final e in item.undo) pack(e)],
      'redo': [for (final e in item.redo) pack(e)],
    };
    _write(_editFile(item.id), {...body, 'measured': blocks});
  }

  /// Forgets an item. Only deletes media that the app itself copied in.
  void remove(Item item) {
    for (final f in [_editFile(item.id), thumb(item.id)]) {
      if (f.existsSync()) f.deleteSync();
    }
    if (p.isWithin(imports.path, item.path)) {
      final copy = File(item.path);
      if (copy.existsSync()) copy.deleteSync();
    }
  }

  // Write beside the file and swap, so a crash never leaves half a file.
  void _write(File file, Object json) {
    final next = File('${file.path}.new')..writeAsStringSync(jsonEncode(json), flush: true);
    next.renameSync(file.path);
  }
}
