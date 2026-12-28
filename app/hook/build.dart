import 'dart:io';

import 'package:code_assets/code_assets.dart';
import 'package:hooks/hooks.dart';

/// Builds the Rust engine in ../engine for the platform Flutter is building,
/// and hands the library to Flutter, which bundles and signs it.
void main(List<String> args) => build(args, (input, output) async {
  if (!input.config.buildCodeAssets) return;
  final code = input.config.code;
  final repo = input.packageRoot.resolve('../');
  final engine = Directory.fromUri(repo.resolve('engine/'));
  final target = _target(code);
  final targetDir = Directory.fromUri(input.outputDirectoryShared.resolve('cargo/'));

  final environment = {'CARGO_TARGET_DIR': targetDir.path};
  // Xcode exports settings for the app target that break Rust's own build scripts.
  final drop = {'SDKROOT', 'LIBRARY_PATH', 'CPATH'};

  if (code.targetOS == OS.android) {
    final clang = File.fromUri(code.cCompiler!.compiler);
    final name = target.replaceFirst('armv7', 'armv7a');
    final linker = '${clang.parent.path}/$name${code.android.targetNdkApi}-clang';
    final key = target.toUpperCase().replaceAll('-', '_');
    environment['CARGO_TARGET_${key}_LINKER'] = linker;
    // Android 15 and later can use 16 KB memory pages.
    environment['CARGO_TARGET_${key}_RUSTFLAGS'] = '-C link-arg=-Wl,-z,max-page-size=16384';
  } else if (code.targetOS == OS.iOS) {
    environment['IPHONEOS_DEPLOYMENT_TARGET'] = _version(code.iOS.deploymentVersion);
  } else if (code.targetOS == OS.macOS) {
    environment['MACOSX_DEPLOYMENT_TARGET'] = _version(code.macOS.deploymentVersion);
  }

  final cargo = _cargo(repo, environment);
  final result = await Process.run(
    cargo,
    ['build', '--release', '--lib', '--target', target],
    workingDirectory: engine.path,
    environment: {
      for (final e in Platform.environment.entries)
        if (!drop.contains(e.key)) e.key: e.value,
      ...environment,
    },
    includeParentEnvironment: false,
  );
  if (result.exitCode != 0) {
    throw BuildError(
      message:
          'The Rust engine did not build for $target.\n${result.stderr}\n'
          'If the target is missing, run: rustup target add $target',
    );
  }

  output.assets.code.add(
    CodeAsset(
      package: input.packageName,
      name: 'src/engine/bindings.dart',
      linkMode: DynamicLoadingBundled(),
      file: targetDir.uri.resolve('$target/release/${code.targetOS.dylibFileName('pelagrade')}'),
    ),
  );

  output.dependencies.add(engine.uri.resolve('Cargo.toml'));
  for (final folder in ['src/', 'include/']) {
    final d = Directory.fromUri(engine.uri.resolve(folder));
    if (!d.existsSync()) continue;
    output.dependencies.addAll([
      for (final f in d.listSync(recursive: true))
        if (f is File) f.uri,
    ]);
  }
});

/// Rust wants a plain number such as 13.0; AppleVersion's own text is not one.
String _version(AppleVersion v) => '${v.major}.${v.minor}${v.patch == 0 ? '' : '.${v.patch}'}';

/// Xcode starts builds with a short PATH, so look in the usual places too.
/// A copy inside the repository (.tools/) wins, with its own rustup home.
String _cargo(Uri repo, Map<String, String> environment) {
  final local = File.fromUri(repo.resolve('.tools/cargo/bin/cargo'));
  if (local.existsSync()) {
    environment['CARGO_HOME'] = Directory.fromUri(repo.resolve('.tools/cargo')).path;
    environment['RUSTUP_HOME'] = Directory.fromUri(repo.resolve('.tools/rustup')).path;
    environment['PATH'] = '${local.parent.path}:${Platform.environment['PATH'] ?? ''}';
    return local.path;
  }
  final home = Platform.environment['HOME'];
  if (home != null) {
    final user = File('$home/.cargo/bin/cargo');
    if (user.existsSync()) {
      environment['PATH'] = '${user.parent.path}:${Platform.environment['PATH'] ?? ''}';
      return user.path;
    }
  }
  return 'cargo';
}

String _target(CodeConfig code) => switch ((code.targetOS, code.targetArchitecture)) {
  (OS.linux, Architecture.x64) => 'x86_64-unknown-linux-gnu',
  (OS.linux, Architecture.arm64) => 'aarch64-unknown-linux-gnu',
  (OS.macOS, Architecture.arm64) => 'aarch64-apple-darwin',
  (OS.macOS, Architecture.x64) => 'x86_64-apple-darwin',
  (OS.iOS, Architecture.arm64) =>
    code.iOS.targetSdk == IOSSdk.iPhoneSimulator ? 'aarch64-apple-ios-sim' : 'aarch64-apple-ios',
  (OS.iOS, Architecture.x64) => 'x86_64-apple-ios',
  (OS.android, Architecture.arm64) => 'aarch64-linux-android',
  (OS.android, Architecture.arm) => 'armv7-linux-androideabi',
  (OS.android, Architecture.x64) => 'x86_64-linux-android',
  final other => throw UnsupportedError('No Rust target for $other'),
};
