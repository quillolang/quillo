package org.quillolang.app

import android.app.Activity
import android.app.ActivityManager
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.MediaStore
import android.util.Base64
import androidx.core.content.FileProvider
import android.util.Log
import android.view.WindowInsets
import android.window.OnBackInvokedDispatcher
import android.view.WindowInsetsController
import android.widget.FrameLayout
import android.webkit.ConsoleMessage
import android.webkit.GeolocationPermissions
import android.webkit.PermissionRequest
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import org.json.JSONObject
import java.io.File
import java.util.Locale
import java.util.TimeZone

/**
 * A Quillo program as an Android app: the runtime runs it in this process with no socket,
 * and one WebView gets its pages from it at [ORIGIN], which the WebView's requests are
 * answered for here (FEEDBACK39.md, Q-465 to Q-470; branch feedback36-39). Android's
 * interceptor carries no body, so every request with one goes through the bridge, as do
 * connections for live data and channels. `window.quilloNative` is on the program's own
 * pages for what a WebView cannot reach (see Bridge.kt), as the iOS app has.
 */
class MainActivity : Activity() {
    private lateinit var web: WebView
    private lateinit var bridge: Bridge
    private var origin = ""
    /** app.toml's `site`, https only (FEEDBACK33.md, Q-410; branch feedback27-35-fixes). */
    private val site: String by lazy {
        val s = getString(R.string.quillo_site)
        val u = Uri.parse(s)
        if (s.startsWith("https://") && !u.host.isNullOrEmpty()) "https://${u.host}${if (u.port > 0) ":${u.port}" else ""}" else ""
    }
    // `--es eval "<js>"` (and eval2, eval3, ...): run in the page as each one loads, in
    // turn, for screenshots and tests. Only with the token adb put in the app's own files
    // (see `launchScripts`).
    private val pendingEvals = ArrayDeque<String>()
    private var chooser: ValueCallback<Array<Uri>>? = null
    private var captured: Uri? = null

    // Runtime permissions asked for, by request code, and what to do with the answer.
    private val asked = HashMap<Int, (Boolean) -> Unit>()
    private var nextAsk = 100

    /**
     * Launch scripts are for tests, in debug builds only, and only from who can write into this
     * app's own files: the activity is open to other apps, and any of them could start a debug
     * build, the one a developer carries with real data in it, with a script of its own, which
     * then read every page and called every route as the person. `adb shell run-as` writes a token
     * there (`mobile/android/launch.sh`), the launch gives the same one, and it is good once
     * (FEEDBACK131.md, Q-2152, decided 2026-12-17; branch feedback131).
     */
    private fun launchScripts(intent: Intent?) {
        val debuggable = (applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE) != 0
        if (!debuggable) return
        // Taken away whatever the launch is: one left by a launch that never came serves no later one.
        val file = File(filesDir, ".quillo-eval")
        val token = runCatching { file.inputStream().use { val b = ByteArray(256); String(b, 0, maxOf(it.read(b), 0)) }.trim() }.getOrDefault("")
        file.delete()
        // Extras another app made may not even unpack here: then there are none.
        val scripts = runCatching { (listOf("eval") + (2..9).map { "eval$it" }).mapNotNull { intent?.getStringExtra(it) } }.getOrDefault(emptyList())
        if (scripts.isEmpty()) return
        val given = runCatching { intent?.getStringExtra("token") }.getOrNull().orEmpty()
        if (token.length < 16 || !java.security.MessageDigest.isEqual(token.toByteArray(), given.toByteArray())) {
            Log.w("quillo", "launch scripts refused: no token of this launch in the app's files (start it with mobile/android/launch.sh)")
            return
        }
        // A script may come as "base64:...", which adb's shell passes untouched.
        for (v in scripts) pendingEvals.add(if (v.startsWith("base64:")) String(Base64.decode(v.removePrefix("base64:"), Base64.DEFAULT)) else v)
    }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        web = WebView(this)
        web.settings.javaScriptEnabled = true
        web.settings.domStorageEnabled = true
        web.settings.mediaPlaybackRequiresUserGesture = false
        web.settings.setGeolocationEnabled(true)
        // Android 15 draws apps edge to edge: the page keeps clear of the status bar,
        // the navigation bar and the keyboard (as a web view on iOS does by itself). A
        // WebView ignores its own padding, so a frame around it takes it.
        val frame = FrameLayout(this)
        frame.addView(web, FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT))
        setContentView(frame)
        // Dark icons on the bars, over a light page.
        if (Build.VERSION.SDK_INT >= 30) {
            val light = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
            window.insetsController?.setSystemBarsAppearance(light, light)
        }
        frame.setOnApplyWindowInsetsListener { v, insets ->
            if (Build.VERSION.SDK_INT >= 30) {
                val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime())
                v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
                WindowInsets.CONSUMED
            } else {
                @Suppress("DEPRECATION")
                v.setPadding(insets.systemWindowInsetLeft, insets.systemWindowInsetTop, insets.systemWindowInsetRight, insets.systemWindowInsetBottom)
                @Suppress("DEPRECATION")
                insets.consumeSystemWindowInsets()
            }
        }
        bridge = Bridge(this, web)
        launchScripts(intent)
        web.webViewClient = object : WebViewClient() {
            // The program's pages, scripts, images and data, answered by the program here.
            override fun shouldInterceptRequest(view: WebView, req: WebResourceRequest): WebResourceResponse? {
                val url = req.url.toString()
                if (!own(url)) return null
                // A link with `download` is asked for with no `Accept` (measured in WebView 124).
                val download = req.requestHeaders.keys.none { it.equals("accept", true) }
                return answer(req.method, url, JSONObject(req.requestHeaders as Map<*, *>).toString(), req.isForMainFrame, download)
            }

            // The program's own pages stay here; a link to another site opens in the browser.
            override fun shouldOverrideUrlLoading(view: WebView, req: WebResourceRequest): Boolean {
                val url = req.url.toString()
                // A frame loads where it is (FEEDBACK33.md, Q-409; branch feedback27-35-fixes).
                if (!req.isForMainFrame) return false
                if (origin.isEmpty() || url.startsWith("$origin/") || url == origin) return false
                // The developer's own site, from app.toml (FEEDBACK33.md, Q-410).
                if (site.isNotEmpty() && (url == site || url.startsWith("$site/"))) return false
                if (url.startsWith("about:") || url.startsWith("data:") || url.startsWith("blob:")) return false
                // What the system handles: a link to dial or to mail does what it does in a
                // browser (FEEDBACK28.md, Q-346; branch feedback29-fixes).
                val system = listOf("http:", "https:", "tel:", "sms:", "mailto:", "geo:", "market:")
                if (system.any { url.startsWith(it) }) runCatching { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) }
                return true
            }

            override fun onPageStarted(view: WebView, url: String, icon: android.graphics.Bitmap?) { leavePagesBefore() }

            // The history as it is while the page lives: what is asked of a WebView whose process
            // has died is not promised an answer.
            override fun doUpdateVisitedHistory(view: WebView, url: String, again: Boolean) {
                view.post { if (!died && !isDestroyed) history = Bundle().also { web.saveState(it) } }
            }

            // Android may end the web view's process, for its memory above all, or the process
            // may fail; unanswered, the app ended with it. The activity is made again, with a
            // new web view at the same page and the same history, as iOS's is shown again
            // (FEEDBACK111.md, Q-1754; branch phone-stream).
            override fun onRenderProcessGone(view: WebView, detail: android.webkit.RenderProcessGoneDetail): Boolean {
                Log.w("quillo", "the web view's process ${if (detail.didCrash()) "failed" else "was ended by the system"}: its page is shown again")
                died = true
                for (a in open) a.close()
                bridge.close()
                frame.removeView(view)
                view.destroy()
                val now = android.os.SystemClock.elapsedRealtime()
                deaths.add(now)
                while (now - deaths.first() > 60_000) deaths.removeFirst()
                if (!isFinishing) recreate()
                return true
            }

            override fun onPageFinished(view: WebView, url: String) {
                val js = pendingEvals.removeFirstOrNull() ?: return
                view.evaluateJavascript("$js\n;0", null)
            }
        }
        web.webChromeClient = object : WebChromeClient() {
            // The camera and the microphone, for the program's own pages: the app asks the
            // person once (the system's own prompt), then the page does not ask again.
            override fun onPermissionRequest(req: PermissionRequest) {
                if (!own(req.origin.toString())) return req.deny()
                val want = req.resources.mapNotNull {
                    when (it) {
                        PermissionRequest.RESOURCE_VIDEO_CAPTURE -> android.Manifest.permission.CAMERA
                        PermissionRequest.RESOURCE_AUDIO_CAPTURE -> android.Manifest.permission.RECORD_AUDIO
                        else -> null
                    }
                }
                ask(want.toTypedArray()) { ok -> runOnUiThread { if (ok) req.grant(req.resources) else req.deny() } }
            }

            // The page's own geolocation: granted for the program's pages once the app has
            // the location permission, so the person is asked once, not twice.
            override fun onGeolocationPermissionsShowPrompt(at: String, cb: GeolocationPermissions.Callback) {
                if (!own(at)) return cb.invoke(at, false, false)
                ask(arrayOf(android.Manifest.permission.ACCESS_FINE_LOCATION, android.Manifest.permission.ACCESS_COARSE_LOCATION)) { ok -> cb.invoke(at, ok, false) }
            }

            // <input type="file">: the system's picker; with `capture` and images accepted,
            // the camera, as on iOS. The photo is written where FileProvider can hand it
            // to the page.
            override fun onShowFileChooser(view: WebView, cb: ValueCallback<Array<Uri>>, params: FileChooserParams): Boolean {
                chooser?.onReceiveValue(null)
                chooser = cb
                val images = params.acceptTypes.any { it.isEmpty() || it.startsWith("image/") }
                if (params.isCaptureEnabled && images) {
                    ask(arrayOf(android.Manifest.permission.CAMERA)) { ok ->
                        if (!ok) { chooser?.onReceiveValue(null); chooser = null; return@ask }
                        val dir = File(cacheDir, "captures").apply { mkdirs() }
                        val photo = File(dir, "photo-${System.currentTimeMillis()}.jpg")
                        val uri = FileProvider.getUriForFile(this@MainActivity, "$packageName.files", photo)
                        captured = uri
                        val shoot = Intent(MediaStore.ACTION_IMAGE_CAPTURE).putExtra(MediaStore.EXTRA_OUTPUT, uri)
                            .addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION or Intent.FLAG_GRANT_READ_URI_PERMISSION)
                        try { startActivityForResult(shoot, CAPTURE_REQUEST) } catch (e: Exception) { chooser?.onReceiveValue(null); chooser = null }
                    }
                    return true
                }
                return try {
                    startActivityForResult(params.createIntent(), FILE_REQUEST)
                    true
                } catch (e: Exception) {
                    chooser = null
                    false
                }
            }

            // The pages' console in the system's log, which other tools on a computer the phone is
            // plugged into read: in a debug build only, as launch scripts are. A release build's
            // pages wrote what they logged, the person's data too, there (FEEDBACK131.md,
            // Q-2156, decided 2026-12-18; branch feedback131).
            override fun onConsoleMessage(m: ConsoleMessage): Boolean {
                val debuggable = (applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE) != 0
                if (debuggable) Log.i("quillo-page", "${m.message()} (${m.sourceId()}:${m.lineNumber()})")
                return true
            }
        }
        // A link with `download`, or a file the WebView cannot show: it reads the answer and
        // then reports a download, and with nobody listening the tap did nothing. The file
        // goes to the share sheet, from which the person saves or sends it: the answer the
        // WebView was just given ([held]), so the program is not asked twice for one tap,
        // or, when that is not it, the program's answer to the address
        // (FEEDBACK123.md, Q-1991; branch feedback123-130).
        web.setDownloadListener { url, _, _, _, _ ->
            if (own(url)) {
                val kept = held?.takeIf { it.first == url }?.second
                held = null
                Thread {
                    val a = kept ?: asked("GET", url, "{}")
                    try {
                        if (a.status in 200..299) share(url, a) else Log.i("quillo", "download: $url answered ${a.status}")
                    } catch (e: java.io.IOException) {
                        Log.w("quillo", "download: $url could not be kept: $e")
                    } finally { a.close() }
                }.start()
            }
        }
        // Back goes back in the program's pages first. From Android 13 the system asks
        // for a callback (predictive back, the only way from Android 16); before, the
        // key comes to onBackPressed.
        if (Build.VERSION.SDK_INT >= 33) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT) {
                if (!died && web.canGoBack()) web.goBack() else finish()
            }
        }
        Program.startAsync(this) { said ->
            runOnUiThread {
                if (isDestroyed || isFinishing) return@runOnUiThread
                if (said.startsWith("error: ")) {
                    web.loadData("<meta name=viewport content='width=device-width'><body style='font:16px sans-serif;padding:24px'><h2>The program did not start</h2><pre style='white-space:pre-wrap'>${said.removePrefix("error: ")}</pre>", "text/html", "utf-8")
                    return@runOnUiThread
                }
                origin = ORIGIN
                bridge.attach(if (site.isEmpty()) setOf(origin) else setOf(origin, site))
                // A page that ends its process each time it is shown would do so for good.
                if (deaths.size >= 3) {
                    deaths.clear()
                    web.loadDataWithBaseURL(null, "<meta name=viewport content='width=device-width'><body style='font:16px sans-serif;padding:24px'><h2>The page stopped</h2><p>It stopped three times in a minute, so it was not opened again.</p><p><a href='$ORIGIN/'>Open the first page</a></p>", "text/html", "utf-8", null)
                    return@runOnUiThread
                }
                if (state == null || web.restoreState(state) == null) web.loadUrl(said)
            }
        }
    }

    private fun own(url: String) = origin.isNotEmpty() && (url == origin || url == "$origin/" || url.startsWith("$origin/"))

    /** The last answer the WebView may report as a download and not show (see the download
     *  listener): its address and the answer. */
    @Volatile private var held: Pair<String, Answered>? = null

    /** How many pages this activity's web view asked for, and the answers on their way, each with
     *  the page it is for. Its own: one that is closed may be destroyed after the next has begun,
     *  and must not end the next one's. */
    private val pages = java.util.concurrent.atomic.AtomicInteger(0)
    private val open: MutableSet<Answered> = java.util.concurrent.ConcurrentHashMap.newKeySet()
    @Volatile private var gone = false

    /** The program's answer to a request: its status, its headers and its body, which is read as
     *  the program makes it (FEEDBACK111.md, Q-1751; branch phone-stream), or from the file it
     *  was kept in ([keep]). */
    private class Answered(private val open: MutableSet<Answered>, private val id: Long, val status: Int, val fields: HashMap<String, String>, val page: Int, val asItGoes: Boolean) : java.io.InputStream() {
        /** What a script asks for its next part with: no other site's page can guess it. */
        val key: String = if (asItGoes) java.util.UUID.randomUUID().toString() else ""
        @Volatile var file: File? = null
        @Volatile private var done = false
        fun field(name: String) = fields.entries.firstOrNull { it.key.equals(name, true) }?.value
        val type get() = field("content-type") ?: "application/octet-stream"
        val mime get() = type.substringBefore(';').trim()
        /** Whether the program sent it to be saved, not shown: `content-disposition: attachment`. */
        val attached get() = status in 200..299 && (field("content-disposition") ?: "").trim().startsWith("attachment", true)

        override fun read(): Int {
            val one = ByteArray(1)
            return if (read(one, 0, 1) < 1) -1 else one[0].toInt() and 0xff
        }

        override fun read(into: ByteArray, at: Int, most: Int): Int {
            if (most == 0) return 0
            if (done) return -1
            val n = Quillo.answerRead(id, into, at, most)
            if (n < 0) close()
            return n
        }

        /** At its end, or when the WebView or the page has left it: the program makes no more. */
        override fun close() {
            if (done) return
            done = true
            open.remove(this)
            Quillo.answerStop(id)
        }

        /** Reads the whole of it into [to]. */
        fun keep(to: File): File {
            to.parentFile?.mkdirs()
            use { from -> to.outputStream().use { from.copyTo(it, 64 shl 10) } }
            file = to
            return to
        }
    }

    private fun asked(method: String, url: String, headers: String, page: Int = pages.get()): Answered {
        val id = Quillo.ask(method, url, headers, null)
        val b = java.nio.ByteBuffer.wrap(Quillo.answerHead(id) ?: ByteArray(0))
        val status = if (b.remaining() >= 5) b.int else 500
        val asItGoes = b.hasRemaining() && b.get() == 1.toByte()
        val hs = JSONObject(if (b.hasRemaining()) String(b.array(), b.position(), b.remaining(), Charsets.UTF_8) else "{}")
        val fields = HashMap<String, String>()
        for (k in hs.keys()) fields[k] = hs.optString(k)
        val a = Answered(open, id, status, fields, page, asItGoes)
        open.add(a)
        // One that came once its activity had gone: there is no page for it.
        if (gone) a.close()
        return a
    }

    /** A file of the program's, handed to the system's share sheet: written in the app's cache
     *  (the one before it removed), under the name the answer gives it or its address does,
     *  and read by the app the person picks through the app's FileProvider, for that one file
     *  (FEEDBACK123.md, Q-1991; branch feedback123-130). */
    private fun share(url: String, a: Answered) {
        val dir = File(cacheDir, "downloads").apply { deleteRecursively(); mkdirs() }
        // The name the program gave, as the header has it in full: `guessFileName` reads no header
        // with two, as the runtime writes it, and named the file after its address (found with
        // FEEDBACK111.md, Q-1751; branch phone-stream).
        val given = Regex("filename\\*\\s*=\\s*UTF-8''([^;\\s]+)", RegexOption.IGNORE_CASE).find(a.field("content-disposition") ?: "")?.groupValues?.get(1)?.let { Uri.decode(it) }
        val name = (given ?: android.webkit.URLUtil.guessFileName(url, a.field("content-disposition"), a.mime)).replace('/', '_').let { if (it.isBlank() || it == "." || it == "..") "download" else it }
        val file = File(dir, name)
        val kept = a.file
        if (kept == null) a.keep(file) else if (!kept.renameTo(file)) kept.copyTo(file, true)
        val uri = FileProvider.getUriForFile(this, "$packageName.files", file)
        val send = Intent(Intent.ACTION_SEND).setType(a.mime).putExtra(Intent.EXTRA_STREAM, uri)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        send.clipData = android.content.ClipData.newRawUri(name, uri)
        runOnUiThread { runCatching { startActivity(Intent.createChooser(send, null)) }.onFailure { Log.i("quillo", "download: no share sheet: $it") } }
    }

    /** The program's answer to a request, as the WebView takes it. An intercepted answer
     *  cannot be a 3xx: a redirect is sent as a 200 with the answer's own body, which for a
     *  page asked for is the page that goes on to the address, written by the runtime
     *  (`goes_on` in src/embed.rs), the one place that writes an address into a page. The
     *  shell wrote such a page itself before, for every request and every address, also one
     *  that runs as script (`javascript:`), which the runtime does not write
     *  (FEEDBACK126.md, Q-2052; branch feedback123-130). A page's address ([page]) that the
     *  program answers with a file to save goes to the share sheet, and the page stays: the
     *  WebView is told there is nothing to show (FEEDBACK123.md, Q-1991; branch
     *  feedback123-130). */
    private fun answer(method: String, url: String, headers: String, page: Boolean, download: Boolean): WebResourceResponse {
        if (url.startsWith("$ORIGIN/_quillo/part/")) return part(url.removePrefix("$ORIGIN/_quillo/part/"))
        val asks = JSONObject(headers).let { h -> h.keys().asSequence().associate { it.lowercase(Locale.ROOT) to h.optString(it) } }
        // The answers asked for from here on are this page's, once it is the one shown.
        val a = asked(method, url, headers, if (page) pages.incrementAndGet() else pages.get())
        val (status, fields) = a.status to a.fields
        if (page && a.attached) {
            try { share(url, a) } catch (e: java.io.IOException) { Log.w("quillo", "download: $url could not be kept: $e") } finally { a.close() }
            return WebResourceResponse("text/plain", "utf-8", 204, "No Content", HashMap(), java.io.ByteArrayInputStream(ByteArray(0)))
        }
        // A script's own `fetch` (the runtime's script says so) of an answer made as it goes: the
        // head now, and each part as the script asks for it ([part]). The WebView gives a
        // script an answer 2 KB at a time, so a smaller part waited for the next or the end
        // (FEEDBACK111.md, Q-1751; branch phone-stream).
        if (method == "GET" && a.asItGoes && asks.containsKey("x-quillo-fetch") && status !in 300..399) {
            val shown = HashMap(fields).apply { put("x-quillo-parts", a.key) }
            return WebResourceResponse(null, null, status, if (status in 200..299) "OK" else "Answer", shown, java.io.ByteArrayInputStream(ByteArray(0)))
        }
        val type = a.type
        val mime = a.mime
        var body: java.io.InputStream = a
        // What the WebView may report as a download, kept in a file for the listener: one answer,
        // the last such. Every report follows the WebView's own request for that address, so an
        // older one is never taken for it.
        if (method == "GET" && status in 200..299 && (download || (page && mime != "text/html" && mime != "text/plain"))) {
            try {
                // A name of its own: the one before it may still be read.
                val file = a.keep(File.createTempFile("held", null, cacheDir))
                body = java.io.FileInputStream(file)
                held?.second?.file?.delete()
                held = url to a
            } catch (e: java.io.IOException) {
                Log.w("quillo", "$url could not be kept: $e")
                return WebResourceResponse("text/plain", "utf-8", 500, "Answer", HashMap(), java.io.ByteArrayInputStream("the file could not be kept\n".toByteArray()))
            }
        }
        // The WebView skips to where a range starts itself, as if it were given the whole file, and
        // the program's answer starts there already: any part but the first failed, so a video
        // could not be moved in, and a whole answer to a range lost its start (found with
        // FEEDBACK111.md, Q-1751; branch phone-stream).
        val skips = Regex("^\\s*bytes\\s*=\\s*(\\d+)", RegexOption.IGNORE_CASE).find(asks["range"] ?: "")?.groupValues?.get(1)?.toLongOrNull() ?: 0L
        if (skips > 0) body = Skipped(body, skips)
        val charset = Regex("charset=([^;]+)", RegexOption.IGNORE_CASE).find(type)?.groupValues?.get(1)?.trim()
        val location = fields.entries.firstOrNull { it.key.equals("location", true) }?.value
        if (status in 300..399 && location != null) {
            // One with no type of its own is text: a type the WebView cannot show would be
            // reported to it as a download.
            val shown = if (a.field("content-type") == null) "text/plain" else mime
            return WebResourceResponse(shown, charset ?: "utf-8", 200, "OK", HashMap(), body)
        }
        val reason = if (status in 200..299) "OK" else "Answer"
        // To a script's `fetch` with the program's own header alone: the WebView writes the type it
        // is given into the headers, beside the one there, and a script read "text/plain,
        // text/plain; charset=utf-8". Given none, it guesses for a page, so a zip was shown as
        // text: all the rest has its type given (found with FEEDBACK111.md, Q-1751; branch
        // phone-stream).
        if (asks.containsKey("x-quillo-fetch")) return WebResourceResponse(null, null, status, reason, fields, body)
        return WebResourceResponse(mime, charset, status, reason, fields, body)
    }

    /** The next part of an answer a script reads as it is made, waited for: up to 64 KB, or a 204
     *  at its end. `?stop` leaves it. */
    private fun part(asked: String): WebResourceResponse {
        val key = asked.substringBefore('?')
        val a = open.firstOrNull { it.asItGoes && it.key == key }
        val none = { WebResourceResponse("text/plain", "utf-8", 204, "No Content", HashMap(), java.io.ByteArrayInputStream(ByteArray(0))) }
        if (a == null) return none()
        if (asked.endsWith("?stop")) { a.close(); return none() }
        val buf = ByteArray(64 shl 10)
        val n = a.read(buf, 0, buf.size)
        if (n < 0) return none()
        return WebResourceResponse("application/octet-stream", null, 200, "OK", hashMapOf("cache-control" to "no-store"), java.io.ByteArrayInputStream(buf, 0, n))
    }

    /** An answer whose first [free] bytes to skip are not there to skip. */
    private class Skipped(from: java.io.InputStream, private var free: Long) : java.io.FilterInputStream(from) {
        override fun skip(n: Long): Long {
            if (free <= 0 || n <= 0) return super.skip(n)
            val k = minOf(n, free)
            free -= k
            return k
        }
        // The size is of what is left, which the WebView would take for the whole.
        override fun available(): Int = 0
    }

    /** Ends the answers of the pages before the one shown now. The WebView closes one it has left
     *  only once it has a part of it, so one that was quiet kept its thread and the program's
     *  (FEEDBACK111.md, Q-1751; branch phone-stream). */
    private fun leavePagesBefore() {
        val now = pages.get()
        for (a in open) if (a.page < now) a.close()
    }

    /** Asks for [perms] the person has not granted yet; [done] gets whether all were. */
    fun ask(perms: Array<String>, done: (Boolean) -> Unit) {
        val missing = perms.filter { checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED }
        if (missing.isEmpty()) return done(true)
        val code = nextAsk++
        asked[code] = done
        requestPermissions(missing.toTypedArray(), code)
    }

    override fun onRequestPermissionsResult(code: Int, perms: Array<out String>, results: IntArray) {
        super.onRequestPermissionsResult(code, perms, results)
        // Location is granted when either fine or coarse is.
        val ok = results.isNotEmpty() && (results.all { it == PackageManager.PERMISSION_GRANTED } ||
            (perms.all { it.contains("LOCATION") } && results.any { it == PackageManager.PERMISSION_GRANTED }))
        asked.remove(code)?.invoke(ok)
    }

    @Deprecated("Activity results still come here on the platform's own Activity.")
    override fun onActivityResult(code: Int, result: Int, data: Intent?) {
        super.onActivityResult(code, result, data)
        if (code == FILE_REQUEST) {
            chooser?.onReceiveValue(WebChromeClient.FileChooserParams.parseResult(result, data))
            chooser = null
        } else if (code == CAPTURE_REQUEST) {
            val uri = captured
            chooser?.onReceiveValue(if (result == RESULT_OK && uri != null) arrayOf(uri) else null)
            chooser = null
            captured = null
        }
    }

    /** Whether the web view's process has died, so that nothing more is asked of it; and the
     *  history it had. */
    private var died = false
    private var history: Bundle? = null

    override fun onSaveInstanceState(out: Bundle) {
        super.onSaveInstanceState(out)
        if (died) history?.let { out.putAll(it) } else web.saveState(out)
    }

    override fun onDestroy() {
        bridge.close()
        // The WebView goes with its activity, and its page with it.
        gone = true
        for (a in open) a.close()
        super.onDestroy()
    }

    @Deprecated("The system back button goes back in the program's pages first.")
    override fun onBackPressed() { if (!died && web.canGoBack()) web.goBack() else @Suppress("DEPRECATION") super.onBackPressed() }

    override fun onStart() { super.onStart(); Quillo.resume() }

    override fun onStop() { Quillo.suspend(); super.onStop() }

    companion object {
        /** When web views died in the last minute. */
        private val deaths = ArrayDeque<Long>()
        const val FILE_REQUEST = 7
        const val CAPTURE_REQUEST = 8
        /** The program's origin, the same at every launch, so the page's storage stays with it
         *  (Q-466). A `.localhost` name never leads to the network. */
        const val ORIGIN = "https://quillo.localhost"
    }
}

/** The program, started once per process. */
object Program {
    @Volatile private var said: String? = null
    private var starting = false
    private val waiters = ArrayList<(String) -> Unit>()

    fun startAsync(activity: Activity, done: (String) -> Unit) {
        said?.let { done(it); return }
        val appCtx: android.content.Context
        val filesDir: File
        val mainName: String
        val deviceJson: String
        synchronized(this) {
            said?.let { done(it); return }
            waiters.add(done)
            if (starting) return
            starting = true
            appCtx = activity.applicationContext
            filesDir = activity.filesDir
            mainName = activity.getString(R.string.quillo_main)
            deviceJson = device(activity)
        }
        Thread({
            val result = try {
                // Assets are not files: the program is unpacked into the app's files first.
                // Answers kept for a download by a run that was ended ([MainActivity.answer]).
                appCtx.cacheDir.listFiles { f -> f.name.startsWith("held") && f.name.endsWith(".tmp") }?.forEach { it.delete() }
                val bundle = File(filesDir, "bundle")
                bundle.deleteRecursively()
                unpack(appCtx, "program", bundle)
                val data = File(filesDir, "quillo").apply { mkdirs() }
                val started = System.currentTimeMillis()
                // `main` in app.toml (FEEDBACK20.md, Q-169; branch feedback20-fixes).
                val failed = Quillo.open(bundle.path, data.path, mainName, deviceJson)
                val r = if (failed.isEmpty()) MainActivity.ORIGIN + "/" else "error: $failed"
                Log.i("quillo", "${if (failed.isNotEmpty()) "did not start: $failed" else "started"} in ${System.currentTimeMillis() - started} ms: data in ${data.path}")
                r
            } catch (e: Exception) {
                "error: ${e.message ?: "the program did not start"}"
            }
            val callbacks = synchronized(this) {
                said = result
                starting = false
                ArrayList(waiters).also { waiters.clear() }
            }
            for (cb in callbacks) cb(result)
        }, "quillo-start").start()
    }

    private fun unpack(ctx: android.content.Context, from: String, to: File) {
        val names = ctx.assets.list(from) ?: return
        if (names.isEmpty()) {
            to.parentFile?.mkdirs()
            ctx.assets.open(from).use { i -> to.outputStream().use { o -> i.copyTo(o) } }
            return
        }
        to.mkdirs()
        for (n in names) unpack(ctx, "$from/$n", File(to, n))
    }

    /** What only the app knows of the device, for the program's platform(). */
    private fun device(activity: Activity): String {
        val metrics = activity.resources.displayMetrics
        val mem = ActivityManager.MemoryInfo().also { (activity.getSystemService(Activity.ACTIVITY_SERVICE) as ActivityManager).getMemoryInfo(it) }
        val pkg = activity.packageManager.getPackageInfo(activity.packageName, 0)
        val emulator = Build.FINGERPRINT.startsWith("generic") || Build.FINGERPRINT.contains("emulator") || Build.MODEL.contains("sdk_gphone") || Build.HARDWARE.contains("ranchu")
        val tablet = activity.resources.configuration.smallestScreenWidthDp >= 600
        return JSONObject()
            .put("os", "android")
            .put("os_name", "Android")
            .put("os_version", Build.VERSION.RELEASE)
            .put("sdk", Build.VERSION.SDK_INT)
            .put("device", if (tablet) "tablet" else "phone")
            .put("model", Build.MODEL)
            .put("model_family", Build.MANUFACTURER)
            .put("simulator", emulator)
            .put("memory", mem.totalMem)
            .put("cpus", Runtime.getRuntime().availableProcessors())
            .put("locale", Locale.getDefault().toLanguageTag())
            .put("time_zone", TimeZone.getDefault().id)
            .put("screen", JSONObject()
                .put("width", (metrics.widthPixels / metrics.density).toInt())
                .put("height", (metrics.heightPixels / metrics.density).toInt())
                .put("scale", metrics.density.toDouble()))
            .put("app", JSONObject()
                .put("id", activity.packageName)
                .put("name", activity.applicationInfo.loadLabel(activity.packageManager).toString())
                .put("version", pkg.versionName ?: "")
                .put("build", if (Build.VERSION.SDK_INT >= 28) pkg.longVersionCode.toString() else @Suppress("DEPRECATION") pkg.versionCode.toString()))
            .toString()
    }
}
