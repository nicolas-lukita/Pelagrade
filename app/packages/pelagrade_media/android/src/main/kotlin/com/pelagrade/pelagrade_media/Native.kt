package com.pelagrade.pelagrade_media

import java.nio.ByteBuffer
import org.json.JSONObject

class MediaError(val code: String, message: String) : Exception(message)

fun cancelled() = MediaError("cancelled", "Cancelled.")

/** The engine and the frame copies in frames.c. */
internal object Native {
    const val RGBA = 0
    const val NV12 = 1
    const val P010 = 2

    init {
        System.loadLibrary("pelagrade_media")
    }

    external fun init(addresses: LongArray)
    external fun keepText(text: ByteArray?): Long
    external fun freeText(text: Long)
    external fun scanNew(info: ByteArray): ByteArray
    external fun scanFrame(scan: Long, seconds: Double, frame: ByteBuffer, w: Int, h: Int, format: Int): ByteArray
    external fun scanFinish(scan: Long, options: ByteArray): ByteArray
    external fun scanFree(scan: Long)
    external fun render(
        edits: Long, seconds: Double, input: ByteBuffer, inFormat: Int, output: ByteBuffer, outFormat: Int, w: Int, h: Int,
    ): ByteArray

    external fun pack(
        y: ByteBuffer, yRow: Int, u: ByteBuffer, v: ByteBuffer, uvRow: Int, uvPixel: Int, left: Int, top: Int,
        out: ByteBuffer, w: Int, h: Int, step: Int, tenBit: Boolean,
    )

    external fun unpack(
        input: ByteBuffer, y: ByteBuffer, yRow: Int, u: ByteBuffer, v: ByteBuffer, uvRow: Int, uvPixel: Int, w: Int,
        h: Int, tenBit: Boolean,
    )

    external fun turn(input: ByteBuffer, w: Int, h: Int, turns: Int, out: ByteArray)

    fun check(reply: ByteArray): JSONObject {
        val json = JSONObject(String(reply, Charsets.UTF_8))
        if (json.optBoolean("ok")) return json
        val error = json.optJSONObject("error")
        throw MediaError(error?.optString("code") ?: "engine", error?.optString("message") ?: "The engine failed.")
    }
}
