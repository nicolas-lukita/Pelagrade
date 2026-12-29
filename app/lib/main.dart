import 'dart:io';
import 'dart:ui' show AppExitResponse;

import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path/path.dart' as p;
import 'package:path_provider/path_provider.dart';

import 'src/engine/engine.dart';
import 'src/engine/native_engine.dart';
import 'src/state/library.dart';
import 'src/state/storage.dart';
import 'src/ui/library_screen.dart';
import 'src/ui/theme.dart';

Future<void> main(List<String> arguments) async {
  WidgetsFlutterBinding.ensureInitialized();
  SystemChrome.setSystemUIOverlayStyle(SystemUiOverlayStyle.light);
  final Engine engine;
  final Storage storage;
  try {
    engine = NativeEngine.load();
    final support = await getApplicationSupportDirectory();
    storage = Storage(Directory(p.join(support.path, 'library')));
  } catch (e) {
    runApp(StartFailed('$e'));
    return;
  }
  runApp(
    ProviderScope(
      overrides: [engineProvider.overrideWithValue(engine), storageProvider.overrideWithValue(storage)],
      child: PelagradeApp(open: arguments.where((a) => !a.startsWith('-')).toList()),
    ),
  );
}

class PelagradeApp extends ConsumerStatefulWidget {
  const PelagradeApp({super.key, this.open = const []});

  /// Files or folders given on the command line.
  final List<String> open;

  @override
  ConsumerState<PelagradeApp> createState() => _PelagradeAppState();
}

class _PelagradeAppState extends ConsumerState<PelagradeApp> {
  late final AppLifecycleListener _lifecycle;

  @override
  void initState() {
    super.initState();
    void save() => ref.read(libraryProvider.notifier).flush();
    _lifecycle = AppLifecycleListener(
      onHide: save,
      onExitRequested: () async {
        save();
        return AppExitResponse.exit;
      },
    );
    if (widget.open.isNotEmpty) Future(() => ref.read(libraryProvider.notifier).add(widget.open));
  }

  @override
  void dispose() {
    _lifecycle.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => MaterialApp(
    title: 'Pelagrade',
    debugShowCheckedModeBanner: false,
    theme: buildTheme(),
    home: const LibraryScreen(),
  );
}

class StartFailed extends StatelessWidget {
  const StartFailed(this.reason, {super.key});
  final String reason;

  @override
  Widget build(BuildContext context) => MaterialApp(
    debugShowCheckedModeBanner: false,
    theme: buildTheme(),
    home: Scaffold(
      body: Center(
        child: Padding(
          padding: const EdgeInsets.all(32),
          child: SelectableText('Pelagrade could not start.\n\n$reason', textAlign: TextAlign.center),
        ),
      ),
    ),
  );
}
