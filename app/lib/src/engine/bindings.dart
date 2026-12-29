/// The C interface in engine/include/pelagrade.h.
@DefaultAsset('package:pelagrade/src/engine/bindings.dart')
library;

import 'dart:ffi';

import 'package:ffi/ffi.dart';

final class PgImage extends Struct {
  external Pointer<Uint8> data;
  @Uint32()
  external int width;
  @Uint32()
  external int height;
  @Uint64()
  external int len;
}

/// Frames are only touched by the Swift and Kotlin code, so they stay opaque here.
final class PgFrame extends Opaque {}

@Native<Void Function(Pointer<Utf8>)>(symbol: 'pg_string_free')
external void pgStringFree(Pointer<Utf8> s);

@Native<Void Function(Pointer<PgImage>)>(symbol: 'pg_image_free')
external void pgImageFree(Pointer<PgImage> image);

@Native<Pointer<Utf8> Function()>(symbol: 'pg_info')
external Pointer<Utf8> pgInfo();

@Native<Pointer<Utf8> Function(Pointer<Utf8>)>(symbol: 'pg_open')
external Pointer<Utf8> pgOpen(Pointer<Utf8> path);

@Native<Void Function(Uint64)>(symbol: 'pg_close')
external void pgClose(int media);

@Native<Pointer<Utf8> Function(Uint64, Pointer<Utf8>)>(symbol: 'pg_auto_start')
external Pointer<Utf8> pgAutoStart(int media, Pointer<Utf8> options);

@Native<Pointer<Utf8> Function(Uint64, Pointer<Utf8>, Pointer<Utf8>, Pointer<PgImage>)>(symbol: 'pg_preview')
external Pointer<Utf8> pgPreview(int media, Pointer<Utf8> edits, Pointer<Utf8> options, Pointer<PgImage> image);

@Native<Pointer<Utf8> Function(Uint64, Pointer<Utf8>, Pointer<Utf8>)>(symbol: 'pg_pick_white')
external Pointer<Utf8> pgPickWhite(int media, Pointer<Utf8> edits, Pointer<Utf8> options);

@Native<Pointer<Utf8> Function(Uint64, Pointer<Utf8>, Pointer<Utf8>)>(symbol: 'pg_export_start')
external Pointer<Utf8> pgExportStart(int media, Pointer<Utf8> edits, Pointer<Utf8> options);

@Native<Pointer<Utf8> Function(Uint64)>(symbol: 'pg_job')
external Pointer<Utf8> pgJob(int job);

@Native<Void Function(Uint64)>(symbol: 'pg_job_cancel')
external void pgJobCancel(int job);

@Native<Void Function(Uint64)>(symbol: 'pg_job_free')
external void pgJobFree(int job);

@Native<Pointer<Utf8> Function(Pointer<Utf8>, Pointer<Utf8>)>(symbol: 'pg_update')
external Pointer<Utf8> pgUpdate(Pointer<Utf8> edits, Pointer<Utf8> change);

@Native<Pointer<Utf8> Function(Pointer<Utf8>, Pointer<Utf8>, Pointer<Utf8>)>(symbol: 'pg_paste')
external Pointer<Utf8> pgPaste(Pointer<Utf8> from, Pointer<Utf8> onto, Pointer<Utf8> options);

@Native<Pointer<Utf8> Function(Uint64, Pointer<Utf8>)>(symbol: 'pg_play_start')
external Pointer<Utf8> pgPlayStart(int media, Pointer<Utf8> options);

@Native<Pointer<Utf8> Function(Uint64, Pointer<Utf8>, Uint32, Pointer<PgImage>)>(symbol: 'pg_play_next')
external Pointer<Utf8> pgPlayNext(int play, Pointer<Utf8> edits, int skip, Pointer<PgImage> image);

@Native<Void Function(Uint64)>(symbol: 'pg_play_free')
external void pgPlayFree(int play);

@Native<Pointer<Utf8> Function(Pointer<Utf8>)>(symbol: 'pg_scan_new')
external Pointer<Utf8> pgScanNew(Pointer<Utf8> info);

@Native<Pointer<Utf8> Function(Uint64, Double, Pointer<PgFrame>)>(symbol: 'pg_scan_frame')
external Pointer<Utf8> pgScanFrame(int scan, double seconds, Pointer<PgFrame> frame);

@Native<Pointer<Utf8> Function(Uint64, Pointer<Utf8>)>(symbol: 'pg_scan_finish')
external Pointer<Utf8> pgScanFinish(int scan, Pointer<Utf8> options);

@Native<Void Function(Uint64)>(symbol: 'pg_scan_free')
external void pgScanFree(int scan);

@Native<Pointer<Utf8> Function(Pointer<Utf8>, Double, Pointer<PgFrame>, Pointer<PgFrame>)>(symbol: 'pg_render_frame')
external Pointer<Utf8> pgRenderFrame(
  Pointer<Utf8> edits,
  double seconds,
  Pointer<PgFrame> input,
  Pointer<PgFrame> output,
);

/// Addresses for the Swift and Kotlin video code, which calls the engine directly.
Map<String, int> videoFunctionAddresses() => {
  'string_free': Native.addressOf<NativeFunction<Void Function(Pointer<Utf8>)>>(pgStringFree).address,
  'scan_new': Native.addressOf<NativeFunction<Pointer<Utf8> Function(Pointer<Utf8>)>>(pgScanNew).address,
  'scan_frame': Native.addressOf<NativeFunction<Pointer<Utf8> Function(Uint64, Double, Pointer<PgFrame>)>>(
    pgScanFrame,
  ).address,
  'scan_finish': Native.addressOf<NativeFunction<Pointer<Utf8> Function(Uint64, Pointer<Utf8>)>>(
    pgScanFinish,
  ).address,
  'scan_free': Native.addressOf<NativeFunction<Void Function(Uint64)>>(pgScanFree).address,
  'render_frame':
      Native.addressOf<
            NativeFunction<Pointer<Utf8> Function(Pointer<Utf8>, Double, Pointer<PgFrame>, Pointer<PgFrame>)>
          >(pgRenderFrame)
          .address,
};
