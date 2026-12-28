package com.pelagrade.pelagrade_media

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.view.WindowManager
import io.flutter.embedding.engine.plugins.FlutterPlugin
import io.flutter.embedding.engine.plugins.activity.ActivityAware
import io.flutter.embedding.engine.plugins.activity.ActivityPluginBinding
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import io.flutter.plugin.common.PluginRegistry
import java.io.File
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

class PelagradeMediaPlugin :
    FlutterPlugin, MethodChannel.MethodCallHandler, ActivityAware, PluginRegistry.ActivityResultListener {
    private lateinit var channel: MethodChannel
    private lateinit var context: Context
    private var binding: ActivityPluginBinding? = null
    private val activity: Activity? get() = binding?.activity
    private val main = Handler(Looper.getMainLooper())
    private val previews: ExecutorService = Executors.newSingleThreadExecutor()
    private val work: ExecutorService = Executors.newCachedThreadPool()
    private val jobs = ConcurrentHashMap<Int, Boolean>() // true once cancelled
    private var source: FrameSource? = null // only touched on `previews`
    private var picking: Pair<String, MethodChannel.Result>? = null

    override fun onAttachedToEngine(b: FlutterPlugin.FlutterPluginBinding) {
        context = b.applicationContext
        channel = MethodChannel(b.binaryMessenger, "pelagrade/media")
        channel.setMethodCallHandler(this)
    }

    override fun onDetachedFromEngine(b: FlutterPlugin.FlutterPluginBinding) {
        channel.setMethodCallHandler(null)
        previews.execute { source?.close() }
        previews.shutdown()
        work.shutdown()
    }

    override fun onAttachedToActivity(b: ActivityPluginBinding) {
        binding = b
        b.addActivityResultListener(this)
    }

    override fun onDetachedFromActivity() {
        binding?.removeActivityResultListener(this)
        binding = null
    }

    override fun onReattachedToActivityForConfigChanges(b: ActivityPluginBinding) = onAttachedToActivity(b)
    override fun onDetachedFromActivityForConfigChanges() = onDetachedFromActivity()

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "init" -> {
                val names = listOf("string_free", "scan_new", "scan_frame", "scan_finish", "scan_free", "render_frame")
                Native.init(LongArray(names.size) { call.argument<Number>(names[it])!!.toLong() })
                result.success(null)
            }
            "pick" -> pick(call.argument("folder")!!, result)
            "cancel" -> {
                jobs.computeIfPresent(call.argument("job")!!) { _, _ -> true }
                result.success(null)
            }
            "clipInfo" -> answer(work, result) {
                val c = Clip(call.argument("path")!!)
                mapOf(
                    "width" to c.shownWidth, "height" to c.shownHeight, "fps" to c.fps, "duration" to c.duration,
                    "bits" to c.bits, "has_audio" to c.hasAudio,
                )
            }
            "clipFrame" -> answer(previews, result) {
                val path = call.argument<String>("path")!!
                val clip = source?.takeIf { it.path == path }?.clip ?: Clip(path)
                val step = clip.stepFor(call.argument("maxWidth")!!, call.argument("maxHeight")!!)
                if (source?.path != path || source?.step != step) {
                    source?.close()
                    source = FrameSource(path, step)
                }
                source!!.frame(call.argument<Double>("time")!!, call.argument("edits"))
            }
            "clipAuto" -> job(call, result) { stopped, progress ->
                autoClip(call.argument("path")!!, call.argument("options")!!, stopped, progress)
            }
            "clipExport" -> job(call, result) { stopped, progress ->
                exportClip(
                    call.argument("path")!!, call.argument("edits")!!, call.argument("start"), call.argument("end"),
                    call.argument("out")!!, stopped, progress,
                )
            }
            else -> result.notImplemented()
        }
    }

    private fun answer(on: ExecutorService, result: MethodChannel.Result, body: () -> Any?) = on.execute {
        try {
            val value = body()
            main.post { result.success(value) }
        } catch (e: MediaError) {
            main.post { result.error(e.code, e.message, null) }
        } catch (e: OutOfMemoryError) {
            main.post { result.error("memory", "There is not enough memory for this clip.", null) }
        } catch (e: Exception) {
            main.post { result.error("media", e.message?.takeIf { it.isNotBlank() } ?: e.javaClass.simpleName, null) }
        }
    }

    private fun job(call: MethodCall, result: MethodChannel.Result, body: (() -> Boolean, (Double) -> Unit) -> String) {
        val id = call.argument<Int>("job")!!
        jobs[id] = false
        keepAwake()
        var last = 0.0
        answer(work, result) {
            try {
                body({ jobs[id] == true }) { value ->
                    if (value - last > 0.005) {
                        last = value
                        main.post { channel.invokeMethod("progress", mapOf("job" to id, "value" to value)) }
                    }
                }
            } finally {
                jobs.remove(id)
                main.post { keepAwake() }
            }
        }
    }

    private fun keepAwake() {
        val flag = WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
        activity?.window?.let { if (jobs.isEmpty()) it.clearFlags(flag) else it.addFlags(flag) }
    }

    private fun pick(folder: String, result: MethodChannel.Result) {
        val from = activity ?: return result.error("picker", "The photo picker could not be opened.", null)
        if (picking != null) return result.error("picker", "The photo picker is already open.", null)
        val intent = if (Build.VERSION.SDK_INT >= 33) {
            Intent(MediaStore.ACTION_PICK_IMAGES).putExtra(MediaStore.EXTRA_PICK_IMAGES_MAX, MediaStore.getPickImagesMaxLimit())
        } else {
            Intent(Intent.ACTION_OPEN_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE)
                .setType("*/*")
                .putExtra(Intent.EXTRA_MIME_TYPES, arrayOf("image/*", "video/*"))
                .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        }
        picking = folder to result
        from.startActivityForResult(intent, REQUEST)
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?): Boolean {
        if (requestCode != REQUEST) return false
        val (folder, result) = picking ?: return true
        picking = null
        val many = data?.clipData
        val uris = when {
            resultCode != Activity.RESULT_OK || data == null -> emptyList()
            many != null -> (0 until many.itemCount).map { many.getItemAt(it).uri }
            else -> listOfNotNull(data.data)
        }
        answer(work, result) { uris.map { copy(it, folder) } }
        return true
    }

    /** Each file gets its own folder, so names are kept and never collide. */
    private fun copy(uri: Uri, folder: String): String {
        val name = context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { if (it.moveToFirst()) it.getString(0) else null }
            ?.substringAfterLast('/') ?: "photo.jpg"
        val own = File(folder, UUID.randomUUID().toString().take(8)).apply { mkdirs() }
        val target = File(own, name)
        val input = context.contentResolver.openInputStream(uri)
            ?: throw MediaError("picker", "$name could not be read from the library.")
        input.use { i -> target.outputStream().use { i.copyTo(it) } }
        return target.path
    }

    private companion object {
        const val REQUEST = 7341
    }
}
