package org.quillolang.app

import android.app.AlarmManager
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.location.Location
import android.location.LocationManager
import android.net.Uri
import android.os.BatteryManager
import android.os.Build
import android.os.CancellationSignal
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.provider.Settings
import android.view.HapticFeedbackConstants
import android.view.WindowManager
import android.webkit.WebView
import androidx.webkit.JavaScriptReplyProxy
import androidx.webkit.WebMessageCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import org.json.JSONArray
import org.json.JSONObject

/**
 * `window.quilloNative` on the program's own pages: what a WebView cannot reach,
 * called from a component with `js("quilloNative.location")` and the rest, each a
 * Promise, as on iOS (mobile/ios/Quillo/App.swift). Only the program's origin gets
 * the object and its messages: WebViewCompat checks the frame's origin.
 */
class Bridge(private val activity: MainActivity, private val web: WebView) {
    private var attached = false

    /** Puts the bridge on the pages of [origins]: the program's own (https://quillo.localhost), and app.toml's `site`
     *  when there is one (FEEDBACK33.md, Q-410; branch feedback27-35-fixes). */
    fun attach(origins: Set<String>) {
        if (attached) return
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER) ||
            !WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) return
        attached = true
        val only = origins
        WebViewCompat.addWebMessageListener(web, "quilloAndroid", only) { _, msg, _, isMainFrame, reply ->
            if (isMainFrame) onMessage(msg, reply)
        }
        WebViewCompat.addDocumentStartJavaScript(web, SCRIPT, only)
        // The program's own way out (src/embed.rs): bodies, forms and connections, which the
        // WebView's interceptor cannot carry. Only the program's origin.
        val program = setOf(MainActivity.ORIGIN)
        WebViewCompat.addWebMessageListener(web, "quilloWire", program) { _, msg, _, isMainFrame, reply ->
            if (!isMainFrame) return@addWebMessageListener
            wireReply = reply
            val text = msg.data ?: return@addWebMessageListener
            WirePump.send(text)
        }
        WebViewCompat.addDocumentStartJavaScript(web, Quillo.shellJs("quilloWire.postMessage", "bridge") + "\nquilloWire.onmessage = (e) => document.dispatchEvent(new CustomEvent(\"quillo-wire-receive\", { detail: e.data }));", program)
        WirePump.bind(deliver)
    }

    /** Where the program's messages for the page go: the page that last sent one. */
    @Volatile private var wireReply: JavaScriptReplyProxy? = null
    @Volatile private var closed = false
    private val deliver: (String) -> Unit = { m ->
        activity.runOnUiThread {
            if (!closed) wireReply?.postMessage(m)
        }
    }

    fun close() {
        closed = true
        wireReply = null
        WirePump.unbind(deliver)
    }

    /** Process-scoped reader/sender for Rust's global OUTBOX across Activity recreations (Q-1423). */
    private object WirePump {
        @Volatile private var target: ((String) -> Unit)? = null
        private var started = false
        private val sender = java.util.concurrent.Executors.newSingleThreadExecutor { r ->
            Thread(r, "quillo-wire-send").apply { isDaemon = true }
        }

        fun send(text: String) {
            sender.execute { Quillo.bridge(text) }
        }

        @Synchronized
        fun bind(deliver: (String) -> Unit) {
            target = deliver
            if (started) return
            started = true
            Thread({
                while (true) {
                    // Asleep until there is one: it looked once a second for as long as the app
                    // was open (FEEDBACK111.md, Q-1757; branch phone-stream).
                    val m = Quillo.bridgeNext(Int.MAX_VALUE) ?: continue
                    target?.invoke(m)
                }
            }, "quillo-wire-pump").apply { isDaemon = true }.start()
        }

        @Synchronized
        fun unbind(deliver: (String) -> Unit) {
            if (target === deliver) target = null
        }
    }

    private fun onMessage(msg: WebMessageCompat, reply: JavaScriptReplyProxy) {
        val m = try { JSONObject(msg.data ?: "{}") } catch (e: Exception) { return }
        val id = m.optInt("id")
        val args = m.optJSONArray("args") ?: JSONArray()
        val answer: (Any?, String?) -> Unit = { value, error ->
            val out = JSONObject().put("id", id)
            if (error != null) out.put("error", error) else out.put("value", value ?: JSONObject.NULL)
            activity.runOnUiThread { reply.postMessage(out.toString()) }
        }
        try {
            when (m.optString("name")) {
                "haptic" -> haptic(args.optString(0, "medium"), answer)
                "battery" -> battery(answer)
                "location" -> location(answer)
                "notify" -> notify(args, answer)
                "cancel" -> cancel(args, answer)
                "keepAwake" -> {
                    val on = if (args.length() > 0) args.optBoolean(0, true) else true
                    if (on) activity.window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                    else activity.window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                    answer(on, null)
                }
                "brightness" -> brightness(args, answer)
                "share" -> share(args, answer)
                "openSettings" -> {
                    activity.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${activity.packageName}")))
                    answer(true, null)
                }
                "info" -> answer(JSONObject().put("bridge", 1).put("calls", JSONArray(CALLS)), null)
                else -> answer(null, "no native call ${m.optString("name")}")
            }
        } catch (e: Exception) {
            answer(null, e.message ?: e.toString())
        }
    }

    // A tap the person feels, through the view: no vibration permission is needed.
    private fun haptic(kind: String, answer: (Any?, String?) -> Unit) {
        val c = when (kind) {
            "success" -> if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.CONFIRM else HapticFeedbackConstants.VIRTUAL_KEY
            "warning", "error" -> if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.REJECT else HapticFeedbackConstants.LONG_PRESS
            "selection" -> HapticFeedbackConstants.CLOCK_TICK
            "light", "soft" -> HapticFeedbackConstants.KEYBOARD_TAP
            "heavy" -> HapticFeedbackConstants.LONG_PRESS
            else -> HapticFeedbackConstants.VIRTUAL_KEY
        }
        web.performHapticFeedback(c)
        answer(kind, null)
    }

    private fun battery(answer: (Any?, String?) -> Unit) {
        val i = activity.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        val level = i?.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) ?: -1
        val scale = i?.getIntExtra(BatteryManager.EXTRA_SCALE, -1) ?: -1
        val state = when (i?.getIntExtra(BatteryManager.EXTRA_STATUS, -1)) {
            BatteryManager.BATTERY_STATUS_CHARGING -> "charging"
            BatteryManager.BATTERY_STATUS_FULL -> "full"
            BatteryManager.BATTERY_STATUS_DISCHARGING, BatteryManager.BATTERY_STATUS_NOT_CHARGING -> "unplugged"
            else -> "unknown"
        }
        val power = activity.getSystemService(Context.POWER_SERVICE) as PowerManager
        answer(JSONObject()
            .put("level", if (level >= 0 && scale > 0) level.toDouble() / scale else JSONObject.NULL)
            .put("state", state)
            .put("low_power", power.isPowerSaveMode), null)
    }

    private fun location(answer: (Any?, String?) -> Unit) {
        activity.ask(arrayOf(android.Manifest.permission.ACCESS_FINE_LOCATION, android.Manifest.permission.ACCESS_COARSE_LOCATION)) { ok ->
            if (!ok) return@ask answer(null, "location is turned off for this app")
            val lm = activity.getSystemService(Context.LOCATION_SERVICE) as LocationManager
            val provider = listOf(LocationManager.GPS_PROVIDER, LocationManager.NETWORK_PROVIDER).firstOrNull { lm.isProviderEnabled(it) }
                ?: return@ask answer(null, "location services are turned off")
            val send = { p: Location? ->
                if (p == null) answer(null, "no location: none came")
                else answer(JSONObject()
                    .put("lat", p.latitude).put("lon", p.longitude).put("accuracy", p.accuracy.toDouble())
                    .put("altitude", p.altitude).put("speed", p.speed.toDouble()).put("course", p.bearing.toDouble())
                    .put("at", p.time), null)
            }
            try {
                if (Build.VERSION.SDK_INT >= 30) {
                    lm.getCurrentLocation(provider, CancellationSignal(), activity.mainExecutor) { p -> send(p ?: lm.getLastKnownLocation(provider)) }
                } else {
                    @Suppress("DEPRECATION")
                    lm.requestSingleUpdate(provider, { p -> send(p) }, Looper.getMainLooper())
                }
            } catch (e: SecurityException) {
                answer(null, "location is turned off for this app")
            }
        }
    }

    // A local notification in `seconds`, delivered by the system's alarm even when the
    // app is not on the screen (NotifyReceiver).
    private fun notify(args: JSONArray, answer: (Any?, String?) -> Unit) {
        val title = args.optString(0, "")
        val body = args.optString(1, "")
        val seconds = args.optDouble(2, 0.0).coerceIn(0.0, 86_400.0 * 30)
        val perms = if (Build.VERSION.SDK_INT >= 33) arrayOf(android.Manifest.permission.POST_NOTIFICATIONS) else arrayOf()
        activity.ask(perms) { ok ->
            if (!ok) return@ask answer(null, "notifications are turned off for this app")
            // Two calls in one millisecond get two ids: with one id the second took the
            // first's alarm, and `cancel` of either took both (no FEEDBACK report: found
            // building mobile/examples/calculator's reminders, 2026-12-11; branch main).
            val id = maxOf((SystemClock.elapsedRealtime() % Int.MAX_VALUE).toInt(), if (lastId == Int.MAX_VALUE) 1 else lastId + 1)
            lastId = id
            val i = Intent(activity, NotifyReceiver::class.java).putExtra("title", title).putExtra("body", body).putExtra("id", id)
            if (seconds <= 0.0) {
                activity.sendBroadcast(i)
            } else {
                // One shot: the system forgets it once the alarm has gone off, which is how
                // `cancel` tells a notification still to come from one that has come.
                val pi = PendingIntent.getBroadcast(activity, id, i, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_ONE_SHOT)
                val am = activity.getSystemService(Context.ALARM_SERVICE) as AlarmManager
                am.setAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, SystemClock.elapsedRealtime() + (seconds * 1000).toLong(), pi)
            }
            answer(id.toString(), null)
        }
    }

    // Takes back notifications that have not come yet, by the ids `notify` answered with:
    // one id, a list of them, or several. The answer is how many it took back, as on iOS:
    // an id it does not know, one that has come, or anything that is not text counts for
    // nothing, and one that has come stays in the notification shade. No permission is
    // asked for. Before it, a program that changed or removed a reminder could not stop
    // the alarm already set (no FEEDBACK report: found building
    // mobile/examples/calculator's reminders, 2026-12-11; branch main).
    private fun cancel(args: JSONArray, answer: (Any?, String?) -> Unit) {
        val ids = LinkedHashSet<Int>()
        val take = { a: Any? -> if (a is String && ids.size < 1000) a.toIntOrNull()?.let { if (it > 0) ids.add(it) } }
        for (n in 0 until args.length()) {
            val a = args.opt(n)
            if (a is JSONArray) for (k in 0 until a.length()) take(a.opt(k)) else take(a)
        }
        val am = activity.getSystemService(Context.ALARM_SERVICE) as AlarmManager
        var found = 0
        for (id in ids) {
            // The same flags as `notify` set it with: the system looks one up by them too.
            val pi = PendingIntent.getBroadcast(activity, id, Intent(activity, NotifyReceiver::class.java),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_ONE_SHOT or PendingIntent.FLAG_NO_CREATE) ?: continue
            am.cancel(pi)
            pi.cancel()
            found++
        }
        answer(found, null)
    }

    // The app window's brightness, 0 to 1: read, or set while the app is on the screen.
    private fun brightness(args: JSONArray, answer: (Any?, String?) -> Unit) {
        val lp = activity.window.attributes
        if (args.length() > 0) {
            // Null or below 0 gives it back to the system (FEEDBACK28.md, Q-346; branch
            // feedback29-fixes).
            val asked = args.optDouble(0, -1.0)
            lp.screenBrightness = if (asked < 0 || asked.isNaN()) -1f else asked.coerceAtMost(1.0).toFloat()
            activity.window.attributes = lp
        }
        val now = if (lp.screenBrightness >= 0) lp.screenBrightness.toDouble()
            else Settings.System.getInt(activity.contentResolver, Settings.System.SCREEN_BRIGHTNESS, 128) / 255.0
        answer(now, null)
    }

    private fun share(args: JSONArray, answer: (Any?, String?) -> Unit) {
        val parts = (0 until args.length()).map { args.optString(it) }.filter { it.isNotEmpty() }
        if (parts.isEmpty()) return answer(null, "nothing to share")
        val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, parts.joinToString("\n"))
        activity.startActivity(Intent.createChooser(send, null))
        // As iOS answers: Android does not say whether it was sent (FEEDBACK28.md, Q-346;
        // branch feedback29-fixes).
        answer(org.json.JSONObject().put("shared", org.json.JSONObject.NULL).put("to", org.json.JSONObject.NULL), null)
    }

    companion object {
        private var lastId = 0

        val CALLS = listOf("haptic", "battery", "location", "notify", "cancel", "keepAwake", "brightness", "share", "openSettings")

        // The page's side: each call a Promise, answered by the app's reply.
        val SCRIPT = """
            window.quilloNative = (() => {
              const port = window.quilloAndroid;
              if (!port) return undefined;
              let next = 0;
              const waiting = new Map();
              port.onmessage = (e) => {
                const m = JSON.parse(e.data);
                const w = waiting.get(m.id);
                if (!w) return;
                waiting.delete(m.id);
                if (m.error != null) w.no(new Error(m.error)); else w.ok(m.value);
              };
              const call = (name, ...args) => new Promise((ok, no) => {
                const id = ++next;
                waiting.set(id, { ok, no });
                port.postMessage(JSON.stringify({ id, name, args }));
              });
              const names = ["haptic", "battery", "location", "notify", "cancel", "keepAwake", "brightness", "share", "openSettings", "info"];
              const api = Object.fromEntries(names.map((n) => [n, (...a) => call(n, ...a)]));
              api.wait = (ms) => new Promise((done) => setTimeout(() => done(true), Math.max(0, Math.min(60000, Number(ms) || 0))));
              return Object.freeze(api);
            })();
        """.trimIndent()
    }
}

/** Shows a notification the bridge scheduled. */
class NotifyReceiver : BroadcastReceiver() {
    override fun onReceive(ctx: Context, i: Intent) {
        val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        if (Build.VERSION.SDK_INT >= 26) nm.createNotificationChannel(NotificationChannel("program", "From the program", NotificationManager.IMPORTANCE_DEFAULT))
        val open = PendingIntent.getActivity(ctx, 0, Intent(ctx, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP), PendingIntent.FLAG_IMMUTABLE)
        @Suppress("DEPRECATION")
        val b = if (Build.VERSION.SDK_INT >= 26) android.app.Notification.Builder(ctx, "program") else android.app.Notification.Builder(ctx)
        val n = b.setContentTitle(i.getStringExtra("title")).setContentText(i.getStringExtra("body"))
            .setSmallIcon(android.R.drawable.ic_dialog_info).setContentIntent(open).setAutoCancel(true).build()
        try { nm.notify(i.getIntExtra("id", 1), n) } catch (e: SecurityException) {}
    }
}
