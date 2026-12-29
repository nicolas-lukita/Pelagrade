/* Copies between Android's codec buffers and the tightly packed frames that the
 * engine reads, and calls the engine at addresses that the Dart side looked up. */
#include <jni.h>
#include <pelagrade.h>
#include <stdlib.h>
#include <string.h>

typedef void (*string_free_fn)(char *);
typedef char *(*scan_new_fn)(const char *);
typedef char *(*scan_frame_fn)(uint64_t, double, const PgFrame *);
typedef char *(*scan_finish_fn)(uint64_t, const char *);
typedef void (*scan_free_fn)(uint64_t);
typedef char *(*render_frame_fn)(const char *, double, const PgFrame *, PgFrame *);

static string_free_fn string_free;
static scan_new_fn scan_new;
static scan_frame_fn scan_frame;
static scan_finish_fn scan_finish;
static scan_free_fn scan_free;
static render_frame_fn render_frame;

#define FN(name) JNICALL Java_com_pelagrade_pelagrade_1media_Native_##name

JNIEXPORT void FN(init)(JNIEnv *env, jobject self, jlongArray addresses) {
  (void)self;
  jlong a[6];
  (*env)->GetLongArrayRegion(env, addresses, 0, 6, a);
  string_free = (string_free_fn)(intptr_t)a[0];
  scan_new = (scan_new_fn)(intptr_t)a[1];
  scan_frame = (scan_frame_fn)(intptr_t)a[2];
  scan_finish = (scan_finish_fn)(intptr_t)a[3];
  scan_free = (scan_free_fn)(intptr_t)a[4];
  render_frame = (render_frame_fn)(intptr_t)a[5];
}

/* Replies travel as bytes: JNI strings are not plain UTF-8. */
static jbyteArray reply(JNIEnv *env, char *text) {
  jsize n = (jsize)strlen(text);
  jbyteArray out = (*env)->NewByteArray(env, n);
  if (out) (*env)->SetByteArrayRegion(env, out, 0, n, (const jbyte *)text);
  string_free(text);
  return out;
}

static char *copy(JNIEnv *env, jbyteArray bytes) {
  if (!bytes) return NULL;
  jsize n = (*env)->GetArrayLength(env, bytes);
  char *s = malloc((size_t)n + 1);
  (*env)->GetByteArrayRegion(env, bytes, 0, n, (jbyte *)s);
  s[n] = 0;
  return s;
}

/* A malloc'ed copy of the edits, so that an export passes them once, not per frame. */
JNIEXPORT jlong FN(keepText)(JNIEnv *env, jobject self, jbyteArray text) {
  (void)self;
  return (jlong)(intptr_t)copy(env, text);
}

JNIEXPORT void FN(freeText)(JNIEnv *env, jobject self, jlong text) {
  (void)env, (void)self;
  free((void *)(intptr_t)text);
}

JNIEXPORT jbyteArray FN(scanNew)(JNIEnv *env, jobject self, jbyteArray info) {
  (void)self;
  char *s = copy(env, info);
  char *r = scan_new(s);
  free(s);
  return reply(env, r);
}

/* A packed frame: the Y plane, then the interleaved UV plane, without padding. */
static PgFrame packed(uint8_t *data, int w, int h, int format) {
  uint32_t bytes = format == PG_P010 ? 2 : 1;
  PgFrame f = {0};
  f.format = (uint32_t)format;
  f.width = (uint32_t)w;
  f.height = (uint32_t)h;
  f.data = data;
  if (format == PG_RGBA8) {
    f.stride = (uint32_t)w * 4;
    f.full_range = 1;
  } else {
    f.stride = (uint32_t)w * bytes;
    f.uv_stride = (uint32_t)w * bytes;
    f.uv = data + (size_t)f.stride * (size_t)h;
  }
  return f;
}

JNIEXPORT jbyteArray FN(scanFrame)(JNIEnv *env, jobject self, jlong scan, jdouble seconds, jobject buffer, jint w,
                                   jint h, jint format) {
  (void)self;
  PgFrame f = packed((*env)->GetDirectBufferAddress(env, buffer), w, h, format);
  return reply(env, scan_frame((uint64_t)scan, seconds, &f));
}

JNIEXPORT jbyteArray FN(scanFinish)(JNIEnv *env, jobject self, jlong scan, jbyteArray options) {
  (void)self;
  char *s = copy(env, options);
  char *r = scan_finish((uint64_t)scan, s);
  free(s);
  return reply(env, r);
}

JNIEXPORT void FN(scanFree)(JNIEnv *env, jobject self, jlong scan) {
  (void)env, (void)self;
  scan_free((uint64_t)scan);
}

JNIEXPORT jbyteArray FN(render)(JNIEnv *env, jobject self, jlong edits, jdouble seconds, jobject input, jint in_format,
                                jobject output, jint out_format, jint w, jint h) {
  (void)self;
  PgFrame in = packed((*env)->GetDirectBufferAddress(env, input), w, h, in_format);
  PgFrame out = packed((*env)->GetDirectBufferAddress(env, output), w, h, out_format);
  return reply(env, render_frame((const char *)(intptr_t)edits, seconds, &in, &out));
}

/* One plane into another, averaging step x step samples. Steps are in bytes. */
#define SHRINK(name, type)                                                                                     \
  static void name(const uint8_t *src, int src_row, int src_px, uint8_t *dst, int dst_row, int dst_px, int w, \
                   int h, int step) {                                                                          \
    for (int y = 0; y < h; y++) {                                                                              \
      type *to = (type *)(dst + (size_t)y * (size_t)dst_row);                                                  \
      const uint8_t *row = src + (size_t)y * (size_t)step * (size_t)src_row;                                   \
      int gap = dst_px / (int)sizeof(type);                                                                    \
      for (int x = 0; x < w; x++) {                                                                            \
        uint32_t sum = 0;                                                                                      \
        for (int j = 0; j < step; j++)                                                                         \
          for (int i = 0; i < step; i++)                                                                       \
            sum += *(const type *)(row + (size_t)j * (size_t)src_row + (size_t)(x * step + i) * (size_t)src_px); \
        to[x * gap] = (type)((sum + (uint32_t)(step * step) / 2) / (uint32_t)(step * step));                   \
      }                                                                                                        \
    }                                                                                                          \
  }
SHRINK(shrink8, uint8_t)
SHRINK(shrink16, uint16_t)

static void plane(int wide, const uint8_t *src, int src_row, int src_px, uint8_t *dst, int dst_row, int dst_px, int w,
                  int h, int step) {
  int size = wide ? 2 : 1;
  if (step == 1 && src_px == size && dst_px == size) {
    for (int y = 0; y < h; y++)
      memcpy(dst + (size_t)y * (size_t)dst_row, src + (size_t)y * (size_t)src_row, (size_t)w * (size_t)size);
  } else if (wide) {
    shrink16(src, src_row, src_px, dst, dst_row, dst_px, w, h, step);
  } else {
    shrink8(src, src_row, src_px, dst, dst_row, dst_px, w, h, step);
  }
}

/* w and h are the size of the packed frame; the codec image is step times larger. */
JNIEXPORT void FN(pack)(JNIEnv *env, jobject self, jobject y, jint y_row, jobject u, jobject v, jint uv_row, jint uv_px,
                        jint left, jint top, jobject out, jint w, jint h, jint step, jboolean ten_bit) {
  (void)self;
  int size = ten_bit ? 2 : 1;
  uint8_t *to = (*env)->GetDirectBufferAddress(env, out);
  uint8_t *uv = to + (size_t)w * (size_t)h * (size_t)size;
  const uint8_t *py = (*env)->GetDirectBufferAddress(env, y);
  const uint8_t *pu = (*env)->GetDirectBufferAddress(env, u);
  const uint8_t *pv = (*env)->GetDirectBufferAddress(env, v);
  size_t corner = (size_t)(top / 2) * (size_t)uv_row + (size_t)(left / 2) * (size_t)uv_px;
  plane(ten_bit, py + (size_t)top * (size_t)y_row + (size_t)(left * size), y_row, size, to, w * size, size, w, h, step);
  plane(ten_bit, pu + corner, uv_row, uv_px, uv, w * size, 2 * size, w / 2, h / 2, step);
  plane(ten_bit, pv + corner, uv_row, uv_px, uv + size, w * size, 2 * size, w / 2, h / 2, step);
}

JNIEXPORT void FN(unpack)(JNIEnv *env, jobject self, jobject in, jobject y, jint y_row, jobject u, jobject v,
                          jint uv_row, jint uv_px, jint w, jint h, jboolean ten_bit) {
  (void)self;
  int size = ten_bit ? 2 : 1;
  const uint8_t *from = (*env)->GetDirectBufferAddress(env, in);
  const uint8_t *uv = from + (size_t)w * (size_t)h * (size_t)size;
  plane(ten_bit, from, w * size, size, (*env)->GetDirectBufferAddress(env, y), y_row, size, w, h, 1);
  plane(ten_bit, uv, w * size, 2 * size, (*env)->GetDirectBufferAddress(env, u), uv_row, uv_px, w / 2, h / 2, 1);
  plane(ten_bit, uv + size, w * size, 2 * size, (*env)->GetDirectBufferAddress(env, v), uv_row, uv_px, w / 2, h / 2, 1);
}

/* RGBA pixels into a Java array, turned clockwise by quarter turns. */
JNIEXPORT void FN(turn)(JNIEnv *env, jobject self, jobject in, jint w, jint h, jint turns, jbyteArray out) {
  (void)self;
  const uint32_t *from = (*env)->GetDirectBufferAddress(env, in);
  uint32_t *to = (*env)->GetPrimitiveArrayCritical(env, out, NULL);
  if (!to) return;
  if (turns == 0) {
    memcpy(to, from, (size_t)w * (size_t)h * 4);
  } else {
    for (int y = 0; y < h; y++)
      for (int x = 0; x < w; x++) {
        size_t at = turns == 1   ? (size_t)x * (size_t)h + (size_t)(h - 1 - y)
                    : turns == 2 ? (size_t)(h - 1 - y) * (size_t)w + (size_t)(w - 1 - x)
                                 : (size_t)(w - 1 - x) * (size_t)h + (size_t)y;
        to[at] = from[(size_t)y * (size_t)w + (size_t)x];
      }
  }
  (*env)->ReleasePrimitiveArrayCritical(env, out, to, 0);
}
