/* Pelagrade engine, C interface. Load it from Dart with dart:ffi.
 *
 * Rules
 * - Every char* that is returned is UTF-8 JSON. Free it with pg_string_free.
 *   Success: {"ok":true, ...}. Failure: {"ok":false,"error":{"code":"...","message":"..."}}.
 * - Every function may be called from any thread. Functions ending in _start return
 *   at once with {"ok":true,"job":N}; all others block, so call them off the UI thread.
 * - `edits` is a JSON object (see engine/README.md). Treat it as data: store it, pass it
 *   back, and change it only through pg_update and pg_pick_white.
 * - Original files are never written to.
 */
#ifndef PELAGRADE_H
#define PELAGRADE_H
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
  uint8_t *data;   /* RGBA, 8 bits a channel, sRGB, tightly packed, alpha 255 */
  uint32_t width;
  uint32_t height;
  uint64_t len;    /* width * height * 4 */
} PgImage;

enum { PG_RGBA8 = 0, PG_NV12 = 1, PG_P010 = 2 };

typedef struct {
  uint32_t format;     /* PG_RGBA8, PG_NV12 (8-bit) or PG_P010 (10-bit) */
  uint32_t width;
  uint32_t height;
  uint32_t stride;     /* bytes per row of data */
  uint8_t *data;       /* RGBA pixels, or the Y plane */
  uint32_t uv_stride;  /* bytes per row of uv; 0 for RGBA */
  uint8_t *uv;         /* interleaved U and V plane; NULL for RGBA */
  uint32_t full_range; /* 0 = video range (normal for camera clips), 1 = full range */
} PgFrame;             /* YUV frames are BT.709 */

void pg_string_free(char *s);
void pg_image_free(PgImage *image);

/* {"version","abi":1,"sliders":[{id,label,group,min,max,default,step,bipolar}],
 *  "looks":[{id,label}],"video":{"desktop":bool,"ffmpeg":"path or empty"}} */
char *pg_info(void);

/* {"ffmpeg":"/path","ffprobe":"/path","threads":N,"tuning":{...}}; every key is optional.
 * tuning takes any keys of src/tuning.json. Set threads before opening anything. */
char *pg_configure(const char *options_json);

/* ---- Files: photos everywhere, clips on desktop ---- */

/* {"media":N,"kind":"photo"|"clip","name","width","height"} and for clips also
 * "fps","frames","duration","bits","has_audio". Sizes are after rotation.
 * On phones a clip gives error code "needs_platform_video": use the frame calls below. */
char *pg_open(const char *path);
void pg_close(uint64_t media);

/* Run Auto. options: {"look":"auto","strength":80}. Job result: {"edits":{...}} */
char *pg_auto_start(uint64_t media, const char *options_json);

/* Render for the screen. options, all optional:
 *   "max_width","max_height"  output fits inside this (default 1920 x 1920), never enlarged
 *   "region":[x,y,w,h]        part of the finished picture, 0..1 (for zoom)
 *   "time":seconds            clips only
 *   "original":true           before view, with the same crop and rotation
 *   "uncropped":true          ignore the crop rectangle (for the crop screen)
 *   "histogram":true          adds "histogram":{"r":[256],"g":[256],"b":[256],
 *                             "clipped_low":0..1,"clipped_high":0..1}
 * edits may be NULL for the original. Returns {"width","height",...} and fills image. */
char *pg_preview(uint64_t media, const char *edits_json, const char *options_json, PgImage *image);

/* Make the point (x,y, 0..1 in the finished picture) neutral by moving warmth and tint.
 * options: {"x":0.4,"y":0.6,"time":0}. Returns {"edits":{...}} */
char *pg_pick_white(uint64_t media, const char *edits_json, const char *options_json);

/* options: {"path":"/out/file.jpg","format":"jpeg"|"tiff"|"png"|"hevc"|"prores",
 *           "quality":98,"overwrite":false}   quality is for JPEG only
 * JPEG is 4:4:4; TIFF and PNG are 16-bit; clips are 10-bit with the audio copied.
 * An unedited JPEG exported as JPEG is copied byte for byte.
 * Job result: {"path","width","height","bytes"} */
char *pg_export_start(uint64_t media, const char *edits_json, const char *options_json);

/* {"state":"running"|"done"|"failed"|"cancelled","progress":0..1,"result":{...}|null,
 *  "error":{...}|null}. Poll about 10 times a second. */
char *pg_job(uint64_t job);
void pg_job_cancel(uint64_t job);
void pg_job_free(uint64_t job);

/* ---- Edits ---- */

/* change, all optional:
 *   "look":"vivid", "strength":60      re-grade; manual changes are kept
 *   "set":{"exposure":12}              slider to this shown value
 *   "reset":["exposure"] or "all"      back to Auto's value
 *   "geometry":{"crop":[x,y,w,h],"turns":0..3,"straighten":-45..45,"flip":bool}
 *   "trim":[start,end] or null         clips, seconds
 * edits may be NULL to start from "no correction". Instant; no media needed.
 * Returns {"edits":{...}} */
char *pg_update(const char *edits_json, const char *change_json);

/* Copy look, strength and manual changes from one edit to another item's own Auto edit.
 * options: {"geometry":false}. Returns {"edits":{...}} */
char *pg_paste(const char *from_json, const char *onto_json, const char *options_json);

/* ---- Playing a clip on desktop, corrected live (no sound) ---- */

/* options: {"time":0,"max_width":960,"max_height":960}. Returns {"play":N,"width","height","fps"} */
char *pg_play_start(uint64_t media, const char *options_json);
/* The next frame. skip drops frames first, to catch up when drawing is slow. edits may change
 * from call to call; NULL plays the original. Returns {"end":false,"time":seconds,...}, or
 * {"end":true} with no image. */
char *pg_play_next(uint64_t play, const char *edits_json, uint32_t skip, PgImage *image);
void pg_play_free(uint64_t play);

/* ---- Clips on phones: the app decodes and encodes, the engine does the color ---- */

/* info: {"name","width","height","fps"}. Returns {"scan":N} */
char *pg_scan_new(const char *info_json);
/* Feed decoded frames in order, small ones are fine (long side 512). Every frame is best
 * for finding cuts; two a second is the minimum. Returns {"ok":true}. */
char *pg_scan_frame(uint64_t scan, double seconds, const PgFrame *frame);
/* options as in pg_auto_start. Frees the scan. Returns {"edits":{...}} */
char *pg_scan_finish(uint64_t scan, const char *options_json);
void pg_scan_free(uint64_t scan); /* only to abandon a scan */

/* Render one frame, for preview or export. in and out may use different formats but must
 * have the same size, and may point to the same memory if the format is the same. */
char *pg_render_frame(const char *edits_json, double seconds, const PgFrame *in, PgFrame *out);

#ifdef __cplusplus
}
#endif
#endif
