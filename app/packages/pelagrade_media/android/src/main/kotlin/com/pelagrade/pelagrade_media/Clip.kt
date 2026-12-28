package com.pelagrade.pelagrade_media

import android.media.Image
import android.media.MediaCodec
import android.media.MediaCodecInfo.CodecCapabilities
import android.media.MediaCodecInfo.CodecProfileLevel
import android.media.MediaCodecList
import android.media.MediaExtractor
import android.media.MediaFormat
import android.media.MediaMetadataRetriever
import android.media.MediaMuxer
import android.util.Log
import java.io.File
import java.nio.ByteBuffer
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import org.json.JSONObject

private const val WAIT_US = 10_000L

/** What the app needs to know about a clip before it decodes anything. */
internal class Clip(val path: String) {
    val width: Int
    val height: Int
    val turns: Int
    val fps: Double
    val duration: Double
    val bitrate: Int
    val bits: Int
    val hasAudio: Boolean
    val shownWidth get() = if (turns % 2 == 0) width else height
    val shownHeight get() = if (turns % 2 == 0) height else width

    init {
        val x = MediaExtractor()
        try {
            x.setDataSource(path)
            val track = x.find("video/") ?: throw MediaError("unsupported_format", "This file has no video in it.")
            val f = x.getTrackFormat(track)
            width = f.getInteger(MediaFormat.KEY_WIDTH)
            height = f.getInteger(MediaFormat.KEY_HEIGHT)
            turns = f.int(MediaFormat.KEY_ROTATION, 0) / 90
            duration = f.getLong(MediaFormat.KEY_DURATION) / 1e6
            hasAudio = x.find("audio/") != null
            val transfer = f.int(MediaFormat.KEY_COLOR_TRANSFER, 0)
            if (transfer == MediaFormat.COLOR_TRANSFER_HLG || transfer == MediaFormat.COLOR_TRANSFER_ST2084) {
                throw MediaError("unsupported_format", "HDR clips are not supported yet.")
            }
            val profile = f.int(MediaFormat.KEY_PROFILE, 0)
            val hevc = f.getString(MediaFormat.KEY_MIME) == MediaFormat.MIMETYPE_VIDEO_HEVC
            bits = if (hevc && profile == CodecProfileLevel.HEVCProfileMain10) 10 else 8
            val rate = f.int(MediaFormat.KEY_FRAME_RATE, 0)
            val info = MediaMetadataRetriever()
            try {
                info.setDataSource(path)
                val frames = info.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_FRAME_COUNT)?.toIntOrNull()
                fps = if (frames != null && duration > 0) frames / duration else max(1, rate).toDouble()
                bitrate = f.int(MediaFormat.KEY_BIT_RATE, 0).takeIf { it > 0 }
                    ?: info.extractMetadata(MediaMetadataRetriever.METADATA_KEY_BITRATE)?.toIntOrNull() ?: 0
            } finally {
                info.release()
            }
        } catch (e: java.io.IOException) {
            throw MediaError("unsupported_format", "This clip could not be read.")
        } finally {
            x.release()
        }
    }

    /** How many times smaller a frame can be and still fill the box. */
    fun stepFor(maxWidth: Int, maxHeight: Int): Int {
        val (w, h) = if (turns % 2 == 0) maxWidth to maxHeight else maxHeight to maxWidth
        val scale = max(width.toDouble() / max(1, w), height.toDouble() / max(1, h))
        return scale.roundToInt().coerceIn(1, 16)
    }
}

internal fun MediaExtractor.find(kind: String): Int? =
    (0 until trackCount).firstOrNull { getTrackFormat(it).getString(MediaFormat.KEY_MIME)?.startsWith(kind) == true }

internal fun MediaFormat.int(key: String, fallback: Int) = if (containsKey(key)) getInteger(key) else fallback

/** One decoded frame, packed for the engine. [data] is reused for the next frame. */
internal class Frame(val seconds: Double, val timeUs: Long, val data: ByteBuffer, val w: Int, val h: Int, val format: Int)

/**
 * Decodes a clip from a point in time to the end, in order. If a decoder gives up
 * before its first frame, the phone's next one is tried.
 */
internal class Decoder(private val clip: Clip, private val startUs: Long, private val step: Int) {
    private val extractor = MediaExtractor()
    private val track: Int
    private val names: Iterator<String>
    private val tooDeep: Boolean
    private var codec: MediaCodec? = null
    private val info = MediaCodec.BufferInfo()
    private var fed = false
    private var finished = false
    private var started = false
    private var buffer: ByteBuffer? = null

    init {
        extractor.setDataSource(clip.path)
        track = extractor.find("video/")!!
        extractor.selectTrack(track)
        val mime = extractor.getTrackFormat(track).getString(MediaFormat.KEY_MIME)!!
        val all = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.filter { !it.isEncoder && mime in it.supportedTypes }
        // Decoders that say they can do this profile come first.
        val able = all.filter { runCatching { it.getCapabilitiesForType(mime).isFormatSupported(plainFormat()) }.getOrDefault(false) }
        tooDeep = clip.bits == 10 && able.isEmpty()
        names = (able + (all - able.toSet())).map { it.name }.iterator()
        open(null)
    }

    /** The track without its frame rate, which makes some phones refuse. */
    private fun plainFormat() = extractor.getTrackFormat(track).apply { setString(MediaFormat.KEY_FRAME_RATE, null) }

    /** Starts the next decoder that accepts the clip, from the start position. */
    private fun open(cause: Exception?) {
        stop()
        var problem = cause
        while (names.hasNext()) {
            try {
                val c = MediaCodec.createByCodecName(names.next()).also { codec = it }
                val format = extractor.getTrackFormat(track)
                val formats = c.codecInfo.getCapabilitiesForType(format.getString(MediaFormat.KEY_MIME)!!).colorFormats
                val ten = clip.bits == 10 && CodecCapabilities.COLOR_FormatYUVP010 in formats
                format.setInteger(
                    MediaFormat.KEY_COLOR_FORMAT,
                    if (ten) CodecCapabilities.COLOR_FormatYUVP010 else CodecCapabilities.COLOR_FormatYUV420Flexible,
                )
                extractor.seekTo(startUs, MediaExtractor.SEEK_TO_PREVIOUS_SYNC)
                fed = false
                finished = false
                c.configure(format, null, null, 0)
                c.start()
                return
            } catch (e: Exception) {
                problem = e
                stop()
            }
        }
        close()
        Log.w("pelagrade_media", "No decoder worked for the clip", problem)
        throw MediaError(
            "decode_failed",
            if (tooDeep) "This phone cannot decode 10-bit clips." else "This phone could not decode the clip.",
        )
    }

    fun next(): Frame? {
        while (true) {
            try {
                return decode()?.also { started = true }
            } catch (e: IllegalStateException) { // includes CodecException
                if (started) throw MediaError("decode_failed", "This phone stopped decoding the clip partway.")
                open(e)
            }
        }
    }

    private fun decode(): Frame? {
        val codec = codec!!
        while (!finished) {
            if (!fed) {
                val i = codec.dequeueInputBuffer(0)
                if (i >= 0) {
                    val n = extractor.readSampleData(codec.getInputBuffer(i)!!, 0)
                    if (n < 0) {
                        codec.queueInputBuffer(i, 0, 0, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                        fed = true
                    } else {
                        codec.queueInputBuffer(i, 0, n, extractor.sampleTime, 0)
                        extractor.advance()
                    }
                }
            }
            val o = codec.dequeueOutputBuffer(info, WAIT_US)
            if (o < 0) continue
            if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) finished = true
            val image = if (info.size > 0) codec.getOutputImage(o) else null
            val frame = image?.use { pack(it) }
            codec.releaseOutputBuffer(o, false)
            if (frame != null) return frame
        }
        return null
    }

    private fun pack(image: Image): Frame {
        val (y, u, v) = image.planes
        val ten = y.pixelStride == 2
        val w = clip.width / step / 2 * 2
        val h = clip.height / step / 2 * 2
        val size = w * h * 3 / 2 * (if (ten) 2 else 1)
        val out = buffer?.takeIf { it.capacity() == size } ?: ByteBuffer.allocateDirect(size).also { buffer = it }
        val crop = image.cropRect
        Native.pack(
            y.buffer, y.rowStride, u.buffer, v.buffer, u.rowStride, u.pixelStride, crop.left, crop.top, out, w, h, step, ten,
        )
        val time = info.presentationTimeUs
        return Frame(time / 1e6, time, out, w, h, if (ten) Native.P010 else Native.NV12)
    }

    private fun stop() {
        codec?.let { c ->
            runCatching { c.stop() }
            c.release()
        }
        codec = null
    }

    fun close() {
        stop()
        extractor.release()
    }
}

/** Frames for the screen. While a clip plays it decodes forward instead of seeking for every frame. */
internal class FrameSource(val path: String, val step: Int) {
    val clip = Clip(path)
    private var decoder: Decoder? = null
    private var last: Double? = null
    private var pixels: ByteBuffer? = null

    fun frame(time: Double, edits: String?): Map<String, Any> {
        val wanted = min(time, clip.duration - 1.5 / max(1.0, clip.fps)).coerceAtLeast(0.0)
        val before = last
        if (decoder == null || before == null || wanted < before || wanted > before + 1) {
            decoder?.close()
            decoder = Decoder(clip, (wanted * 1e6).toLong(), step)
        }
        // The first frame that is due, to within half a frame.
        var frame: Frame
        do {
            frame = try {
                decoder!!.next() ?: throw MediaError("decode_failed", "This part of the clip could not be decoded.")
            } catch (e: MediaError) {
                close()
                throw e
            }
        } while (frame.seconds < wanted - 0.5 / max(1.0, clip.fps))
        last = frame.seconds

        val size = frame.w * frame.h * 4
        val out = pixels?.takeIf { it.capacity() == size } ?: ByteBuffer.allocateDirect(size).also { pixels = it }
        val text = Native.keepText(edits?.toByteArray())
        try {
            Native.check(
                Native.render(text, frame.seconds, frame.data, frame.format, out, Native.RGBA, frame.w, frame.h),
            )
        } finally {
            Native.freeText(text)
        }
        val bytes = ByteArray(size)
        Native.turn(out, frame.w, frame.h, clip.turns, bytes)
        val swap = clip.turns % 2 == 1
        return mapOf(
            "bytes" to bytes,
            "width" to if (swap) frame.h else frame.w,
            "height" to if (swap) frame.w else frame.h,
        )
    }

    fun close() {
        decoder?.close()
        decoder = null
        last = null
    }
}

/** Reads the whole clip small and lets the engine choose the correction. */
internal fun autoClip(path: String, options: String, stopped: () -> Boolean, progress: (Double) -> Unit): String {
    val clip = Clip(path)
    val step = clip.stepFor(512, 512)
    val decoder = Decoder(clip, 0, step)
    var scan = 0L
    try {
        val info = JSONObject()
            .put("name", File(path).name)
            .put("width", clip.width / step / 2 * 2)
            .put("height", clip.height / step / 2 * 2)
            .put("fps", clip.fps)
        scan = Native.check(Native.scanNew(info.toString().toByteArray())).getLong("scan")
        while (true) {
            if (stopped()) throw cancelled()
            val f = decoder.next() ?: break
            Native.check(Native.scanFrame(scan, f.seconds, f.data, f.w, f.h, f.format))
            progress(f.seconds / max(0.1, clip.duration))
        }
        val done = scan
        scan = 0
        return String(Native.scanFinish(done, options.toByteArray()), Charsets.UTF_8)
    } finally {
        if (scan != 0L) Native.scanFree(scan)
        decoder.close()
    }
}

/**
 * Renders every frame at full size into a new HEVC file. Size, frame times and
 * rotation stay as they are, and the audio is copied. The result is 10-bit where
 * the phone's encoder can do that, and 8-bit otherwise.
 */
internal fun exportClip(
    path: String, edits: String, start: Double?, end: Double?, out: String, stopped: () -> Boolean,
    progress: (Double) -> Unit,
): String {
    val clip = Clip(path)
    if (File(out).exists()) throw MediaError("exists", "A file with this name already exists.")
    val startUs = ((start ?: 0.0) * 1e6).toLong()
    val endUs = ((end ?: (clip.duration + 1)) * 1e6).toLong()
    val lengthUs = max(1L, min(endUs, (clip.duration * 1e6).toLong()) - startUs)

    val (encoder, tenBit) = openEncoder(clip)
    val text = Native.keepText(edits.toByteArray())
    var decoder: Decoder? = null
    var muxer: MediaMuxer? = null
    var audio: MediaExtractor? = null
    var complete = false
    try {
        decoder = Decoder(clip, startUs, 1)
        val target = if (tenBit) Native.P010 else Native.NV12
        val rendered = ByteBuffer.allocateDirect(clip.width * clip.height * 3 / 2 * (if (tenBit) 2 else 1))
        muxer = MediaMuxer(out, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4)
        muxer.setOrientationHint(clip.turns * 90)
        val info = MediaCodec.BufferInfo()

        var audioIn = -1
        if (clip.hasAudio) {
            audio = MediaExtractor().apply { setDataSource(path) }
            audioIn = audio.find("audio/")!!
            audio.selectTrack(audioIn)
            audio.seekTo(startUs, MediaExtractor.SEEK_TO_CLOSEST_SYNC)
        }
        var videoOut = -1
        var audioOut = -1
        val sound = ByteBuffer.allocate(1 shl 20)
        val soundInfo = MediaCodec.BufferInfo()

        fun copyAudio(untilUs: Long) {
            val a = audio ?: return
            while (a.sampleTime in 0..min(untilUs + startUs, endUs)) {
                val n = a.readSampleData(sound, 0)
                if (n < 0) return
                if (a.sampleTime >= startUs) {
                    soundInfo.set(0, n, a.sampleTime - startUs, MediaCodec.BUFFER_FLAG_KEY_FRAME)
                    muxer.writeSampleData(audioOut, sound, soundInfo)
                }
                a.advance()
            }
        }

        var sent = false
        var pending: Frame? = null
        while (true) {
            if (stopped()) throw cancelled()
            if (!sent) {
                val frame = pending ?: nextInRange(decoder, startUs, endUs)
                pending = frame
                val i = encoder.dequeueInputBuffer(WAIT_US)
                if (i >= 0) {
                    if (frame == null) {
                        encoder.queueInputBuffer(i, 0, 0, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                        sent = true
                    } else {
                        Native.check(
                            Native.render(text, frame.seconds, frame.data, frame.format, rendered, target, frame.w, frame.h),
                        )
                        val image = encoder.getInputImage(i)
                            ?: throw MediaError("encode_failed", "This phone's video encoder is not supported.")
                        val (y, u, v) = image.planes
                        Native.unpack(
                            rendered, y.buffer, y.rowStride, u.buffer, v.buffer, u.rowStride, u.pixelStride, frame.w,
                            frame.h, tenBit,
                        )
                        val size = encoder.getInputBuffer(i)!!.capacity()
                        encoder.queueInputBuffer(i, 0, size, frame.timeUs - startUs, 0)
                        progress((frame.timeUs - startUs).toDouble() / lengthUs)
                        pending = null
                    }
                }
            }
            val o = encoder.dequeueOutputBuffer(info, if (sent) WAIT_US else 0)
            if (o == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                videoOut = muxer.addTrack(encoder.outputFormat)
                if (audioIn >= 0) audioOut = muxer.addTrack(audio!!.getTrackFormat(audioIn))
                muxer.start()
            } else if (o >= 0) {
                val config = info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0
                if (info.size > 0 && !config) {
                    muxer.writeSampleData(videoOut, encoder.getOutputBuffer(o)!!, info)
                    copyAudio(info.presentationTimeUs)
                }
                encoder.releaseOutputBuffer(o, false)
                if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) break
            }
        }
        if (videoOut < 0) throw MediaError("encode_failed", "No picture was encoded.")
        copyAudio(lengthUs)
        muxer.stop()
        complete = true
    } catch (e: MediaCodec.CodecException) {
        throw MediaError("encode_failed", "This phone's video tools stopped: ${e.diagnosticInfo}")
    } finally {
        decoder?.close()
        audio?.release()
        runCatching { encoder.stop() }
        encoder.release()
        runCatching { muxer?.release() }
        Native.freeText(text)
        if (!complete) File(out).delete()
    }
    return JSONObject()
        .put("ok", true)
        .put("path", out)
        .put("width", clip.shownWidth)
        .put("height", clip.shownHeight)
        .put("bits", if (tenBit) 10 else 8)
        .put("bytes", File(out).length())
        .toString()
}

private fun nextInRange(decoder: Decoder, startUs: Long, endUs: Long): Frame? {
    while (true) {
        val f = decoder.next() ?: return null
        if (f.timeUs >= endUs) return null
        if (f.timeUs >= startUs) return f
    }
}

private fun openEncoder(clip: Clip): Pair<MediaCodec, Boolean> {
    val mime = MediaFormat.MIMETYPE_VIDEO_HEVC
    val encoders = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos
        .filter { it.isEncoder && mime in it.supportedTypes }
        .filter { it.getCapabilitiesForType(mime).videoCapabilities!!.isSizeSupported(clip.width, clip.height) }
    for (ten in listOf(true, false)) {
        val color = if (ten) CodecCapabilities.COLOR_FormatYUVP010 else CodecCapabilities.COLOR_FormatYUV420Flexible
        for (choice in encoders) {
            val can = choice.getCapabilitiesForType(mime)
            if (color !in can.colorFormats) continue
            if (ten && can.profileLevels.none { it.profile == CodecProfileLevel.HEVCProfileMain10 }) continue
            val floor = 20e6 * clip.width * clip.height / (1920 * 1080)
            val format = MediaFormat.createVideoFormat(mime, clip.width, clip.height).apply {
                setInteger(MediaFormat.KEY_COLOR_FORMAT, color)
                // A little above the source, because this is a second encoding.
                val rate = max(clip.bitrate * 1.2, floor).toInt()
                setInteger(MediaFormat.KEY_BIT_RATE, can.videoCapabilities!!.bitrateRange.clamp(rate))
                setInteger(MediaFormat.KEY_FRAME_RATE, max(1, clip.fps.roundToInt()))
                setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1)
                setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT709)
                setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO)
                setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED)
                if (ten) setInteger(MediaFormat.KEY_PROFILE, CodecProfileLevel.HEVCProfileMain10)
            }
            val codec = runCatching { MediaCodec.createByCodecName(choice.name) }.getOrNull() ?: continue
            try {
                codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
                codec.start()
                return codec to ten
            } catch (_: Exception) {
                codec.release() // Claims support but refuses; try the next one.
            }
        }
    }
    throw MediaError("encode_failed", "This phone cannot write HEVC video at ${clip.width} x ${clip.height}.")
}
