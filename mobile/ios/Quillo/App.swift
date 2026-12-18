// A Quillo program as an iOS app: the runtime runs it inside this process, with no socket,
// and the one screen is a web view whose pages come from it through the `quillo://app/`
// scheme (FEEDBACK39.md, Q-465 to Q-470; branch feedback36-39). What a scheme cannot carry,
// connections for live data and channels, goes through the bridge. See mobile/README.md.
//
// What the web view cannot reach (haptics, the battery, local notifications, keeping
// the screen on, the screen's brightness, the share sheet, a location without the web
// view's own prompt) the app offers the page as `window.quilloNative`, each call a
// Promise answered by the native side (`Bridge` below); a Quillo component calls them
// with js("quilloNative.haptic", "success") and the like.

import CoreLocation
import UIKit
import UserNotifications
import WebKit

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        UNUserNotificationCenter.current().delegate = Notices.shared
        return true
    }

    func application(_ application: UIApplication, configurationForConnecting session: UISceneSession, options: UIScene.ConnectionOptions) -> UISceneConfiguration {
        let c = UISceneConfiguration(name: "Program", sessionRole: session.role)
        c.delegateClass = SceneDelegate.self
        return c
    }
}

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: scene)
        window.rootViewController = ProgramViewController(screen: scene.screen)
        window.makeKeyAndVisible()
        self.window = window
    }

    func sceneDidEnterBackground(_ scene: UIScene) {
        print("quillo-ios: background")
        quillo_suspend()
    }
    func sceneWillEnterForeground(_ scene: UIScene) {
        print("quillo-ios: foreground")
        quillo_resume()
    }
}

/// Notifications show while the app is open too.
final class Notices: NSObject, UNUserNotificationCenterDelegate {
    static let shared = Notices()
    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification, withCompletionHandler done: @escaping (UNNotificationPresentationOptions) -> Void) {
        done([.banner, .sound, .list])
    }
}

/// What starting the program gave: the URL to open, or why it did not start.
enum Started {
    case url(URL)
    case failed(String)
}

/// The program, started once per process.
enum Program {
    private static let lock = NSLock()
    nonisolated(unsafe) private static var started: Started?
    nonisolated(unsafe) private static var starting = false
    nonisolated(unsafe) private static var waiters: [@MainActor (Started) -> Void] = []

    /// What only the app knows of the device, for the program's `platform()`.
    @MainActor
    static func device(screen: UIScreen) -> String {
        let d = UIDevice.current
        var sys = utsname()
        uname(&sys)
        let machine = withUnsafeBytes(of: &sys.machine) { String(decoding: $0.prefix(while: { $0 != 0 }), as: UTF8.self) }
        #if targetEnvironment(simulator)
        let simulator = true
        let model = ProcessInfo.processInfo.environment["SIMULATOR_MODEL_IDENTIFIER"] ?? machine
        #else
        let simulator = false
        let model = machine
        #endif
        let info = Bundle.main.infoDictionary ?? [:]
        let size = screen.bounds.size
        let facts: [String: Any] = [
            "os": "ios",
            "os_name": d.systemName,
            "os_version": d.systemVersion,
            "device": d.userInterfaceIdiom == .pad ? "tablet" : "phone",
            "model": model,
            "model_family": d.model,
            "simulator": simulator,
            "memory": ProcessInfo.processInfo.physicalMemory,
            "cpus": ProcessInfo.processInfo.activeProcessorCount,
            "locale": Locale.preferredLanguages.first ?? Locale.current.identifier,
            "time_zone": TimeZone.current.identifier,
            "screen": ["width": Int(size.width), "height": Int(size.height), "scale": Double(screen.scale)],
            "app": [
                "id": info["CFBundleIdentifier"] as? String ?? "",
                "name": info["CFBundleDisplayName"] as? String ?? info["CFBundleName"] as? String ?? "",
                "version": info["CFBundleShortVersionString"] as? String ?? "",
                "build": info["CFBundleVersion"] as? String ?? "",
            ],
        ]
        // Keys in order: a Swift dictionary's order changes from one launch to the next.
        let json = try? JSONSerialization.data(withJSONObject: facts, options: [.sortedKeys])
        return json.flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
    }

    /// Keeps a file or a folder out of iCloud's and a computer's backups.
    private static func stayHere(_ at: URL) {
        var url = at, keep = URLResourceValues()
        keep.isExcludedFromBackup = true
        do { try url.setResourceValues(keep) } catch { print("quillo-ios: \(at.lastPathComponent) would go into a backup: \(error.localizedDescription)") }
    }

    @MainActor
    static func startAsync(screen: UIScreen, completion: @escaping @MainActor (Started) -> Void) {
        lock.lock()
        if let done = started {
            lock.unlock()
            completion(done)
            return
        }
        waiters.append(completion)
        if starting {
            lock.unlock()
            return
        }
        starting = true
        lock.unlock()

        let fm = FileManager.default
        let bundle = Bundle.main.resourceURL!.appendingPathComponent("program").path
        let data = fm.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("quillo")
        let main = (Bundle.main.object(forInfoDictionaryKey: "QuilloMain") as? String) ?? "main.qwe"
        let deviceJson = device(screen: screen)

        DispatchQueue.global(qos: .userInitiated).async {
            try? fm.createDirectory(at: data, withIntermediateDirectories: true)
            // The key the program's sessions are signed with and the cookie jar, which signs the
            // person in, stay with this phone: a backup has the program's data and neither, and on
            // a new phone the person signs in again (FEEDBACK131.md, Q-2151, decided 2026-12-17;
            // branch feedback131). The jar is written anew each time, so its folder is marked; the
            // key is there once the program has started.
            let jar = data.appendingPathComponent(".quillo")
            try? fm.createDirectory(at: jar, withIntermediateDirectories: true)
            stayHere(jar)
            defer { stayHere(data.appendingPathComponent(".quillo-secret")) }
            var out = [CChar](repeating: 0, count: 4096)
            let began = Date()
            let code = quillo_open(bundle, data.path, main, deviceJson, &out, out.count)
            let said = out.withUnsafeBufferPointer { String(cString: $0.baseAddress!) }
            let ms = Int(Date().timeIntervalSince(began) * 1000)
            let res: Started
            if code == 0 {
                print("quillo-ios: started in \(ms) ms, data in \(data.path)")
                res = .url(URL(string: "quillo://app/")!)
            } else {
                print("quillo-ios: did not start: \(said)")
                res = .failed(said)
            }
            lock.lock()
            started = res
            starting = false
            let pending = waiters
            waiters.removeAll()
            lock.unlock()
            DispatchQueue.main.async {
                for cb in pending { cb(res) }
            }
        }
    }
}

// The page's side of the bridge: window.quilloNative.<name>(...) posts to the app and
// gives a Promise of its answer.
let bridgeScript = """
window.quilloNative = (() => {
  const call = (name, ...args) => window.webkit.messageHandlers.quillo.postMessage({ name, args });
  const names = ["haptic", "battery", "location", "notify", "cancel", "keepAwake", "brightness", "share", "openSettings", "info"];
  const api = Object.fromEntries(names.map((n) => [n, (...a) => call(n, ...a)]));
  // A pause, which a Quillo component cannot make itself.
  api.wait = (ms) => new Promise((done) => setTimeout(() => done(true), Math.max(0, Math.min(60000, Number(ms) || 0))));
  return Object.freeze(api);
})();
"""

/// The page's requests, answered by the program in this process: the scheme carries text and
/// bytes, and the shell script turns a file or a form into bytes first (WebKit gives none of a
/// `Blob`'s), so every body arrives.
final class SchemeHandler: NSObject, WKURLSchemeHandler {
    private var stopped = Set<ObjectIdentifier>()

    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        let req = task.request
        let id = ObjectIdentifier(task)
        var body = req.httpBody ?? Data()
        if body.isEmpty, let stream = req.httpBodyStream {
            stream.open()
            var buf = [UInt8](repeating: 0, count: 64 << 10)
            while stream.hasBytesAvailable {
                let n = stream.read(&buf, maxLength: buf.count)
                if n <= 0 { break }
                body.append(buf, count: n)
            }
            stream.close()
        }
        let headers = (try? JSONSerialization.data(withJSONObject: req.allHTTPHeaderFields ?? [:])).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
        let method = req.httpMethod ?? "GET"
        let url = req.url?.absoluteString ?? "quillo://app/"
        DispatchQueue.global(qos: .userInitiated).async {
            let a = body.withUnsafeBytes { quillo_request(method, url, headers, $0.bindMemory(to: UInt8.self).baseAddress, body.count) }
            guard let a else { return }
            let status = Int(a.pointee.status)
            let hs = a.pointee.headers.map { String(cString: $0) } ?? "{}"
            let data = a.pointee.body.map { Data(bytes: $0, count: a.pointee.len) } ?? Data()
            quillo_free_answer(a)
            let fields = (try? JSONSerialization.jsonObject(with: Data(hs.utf8))) as? [String: String] ?? [:]
            DispatchQueue.main.async {
                if self.stopped.remove(id) != nil { return }
                guard let u = task.request.url, let resp = HTTPURLResponse(url: u, statusCode: status, httpVersion: "HTTP/1.1", headerFields: fields) else { return }
                // A page's address that the program answers with a file to save
                // (`content-disposition: attachment`) goes to the share sheet, and the page
                // stays: WebKit showed the file in the page's place, with no way back
                // (FEEDBACK123.md, Q-1991; branch feedback123-130).
                if (200..<300).contains(status), task.request.mainDocumentURL == u, isAttachment(fields), let file = keptDownload(resp, data) {
                    task.didFailWithError(NSError(domain: NSURLErrorDomain, code: NSURLErrorCancelled))
                    shareDownload(file)
                    return
                }
                // What WebKit may not be able to show, kept for the answer's policy
                // (`decidePolicyFor response`), which hands it over: one answer, the last such.
                if method == "GET", (200..<300).contains(status), task.request.mainDocumentURL == u, resp.mimeType != "text/html" { heldAnswer = (u, resp, data) }
                task.didReceive(resp)
                task.didReceive(data)
                task.didFinish()
            }
        }
    }

    // The web view gave the request up: its answer, when it comes, is dropped.
    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) { stopped.insert(ObjectIdentifier(task)) }
}

/// The last answer to a page's address that WebKit may not be able to show: read and written
/// on the main thread only.
var heldAnswer: (URL, HTTPURLResponse, Data)?

/// Whether the program sent an answer to be saved, not shown.
func isAttachment(_ fields: [String: String]) -> Bool {
    let said = fields.first { $0.key.caseInsensitiveCompare("content-disposition") == .orderedSame }?.value ?? ""
    return said.trimmingCharacters(in: .whitespaces).lowercased().hasPrefix("attachment")
}

/// A file of the program's, written where the share sheet can read it: in the app's temporary
/// folder (the one before it removed), under the name the answer gives it or its address does.
func keptDownload(_ resp: HTTPURLResponse, _ data: Data) -> URL? {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent("downloads", isDirectory: true)
    try? FileManager.default.removeItem(at: dir)
    try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    let name = (resp.suggestedFilename ?? "").replacingOccurrences(of: "/", with: "_")
    let file = dir.appendingPathComponent(name.isEmpty ? "download" : name)
    do { try data.write(to: file, options: .atomic) } catch { return nil }
    return file
}

/// The share sheet for a file, over whatever the app shows: the person saves it to Files or
/// sends it (FEEDBACK123.md, Q-1991; branch feedback123-130).
func shareDownload(_ file: URL) {
    let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap { $0.windows }
    guard var top = (windows.first { $0.isKeyWindow } ?? windows.first)?.rootViewController else { return }
    while let over = top.presentedViewController { top = over }
    let sheet = UIActivityViewController(activityItems: [file], applicationActivities: nil)
    sheet.popoverPresentationController?.sourceView = top.view
    sheet.popoverPresentationController?.sourceRect = CGRect(x: top.view.bounds.midX, y: top.view.bounds.midY, width: 0, height: 0)
    top.present(sheet, animated: true)
}

/// A link with `download`: the program is asked for the file here, and it goes to the share
/// sheet whatever the answer says of itself.
func downloadFromProgram(_ url: URL) {
    DispatchQueue.global(qos: .userInitiated).async {
        guard let a = quillo_request("GET", url.absoluteString, "{}", nil, 0) else { return }
        let status = Int(a.pointee.status)
        let hs = a.pointee.headers.map { String(cString: $0) } ?? "{}"
        let data = a.pointee.body.map { Data(bytes: $0, count: a.pointee.len) } ?? Data()
        quillo_free_answer(a)
        let fields = (try? JSONSerialization.jsonObject(with: Data(hs.utf8))) as? [String: String] ?? [:]
        guard (200..<300).contains(status), let resp = HTTPURLResponse(url: url, statusCode: status, httpVersion: "HTTP/1.1", headerFields: fields),
              let file = keptDownload(resp, data) else { return print("quillo-ios: download: \(url) answered \(status)") }
        DispatchQueue.main.async { shareDownload(file) }
    }
}

/// The page's messages for the program (the shell's script posts them), and the program's for the page,
/// taken one at a time on a thread of their own.
final class Wire: NSObject, WKScriptMessageHandler {
    weak var web: WKWebView?

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        // The program's own pages alone, as on Android: a page of app.toml's `site` got the wire,
        // and through it every route of the program with the person's session, and so did any
        // script on that site (FEEDBACK131.md, Q-2154, decided 2026-12-18; branch feedback131).
        // The site keeps `window.quilloNative` (`programOwns`).
        guard message.frameInfo.isMainFrame, programItself(message.frameInfo.securityOrigin), let text = message.body as? String else { return }
        DispatchQueue.global(qos: .userInitiated).async { quillo_bridge(text) }
    }

    func start() {
        Thread.detachNewThread { [weak self] in
            while true {
                guard let m = quillo_bridge_next(1000) else {
                    if self == nil { return }
                    continue
                }
                let json = String(cString: m)
                quillo_free_text(m)
                // To the program's page only: what it sends is not the site's to read (Q-2154).
                DispatchQueue.main.async {
                    guard let web = self?.web, web.url?.scheme == "quillo", web.url?.host == "app" else { return }
                    web.evaluateJavaScript("document.dispatchEvent(new CustomEvent(\"quillo-wire-receive\", { detail: \(json) }))")
                }
            }
        }
    }
}

let shellScript: String = {
    guard let js = quillo_shell_js("window.webkit.messageHandlers.quilloWire.postMessage", "bytes") else { return "" }
    defer { quillo_free_text(js) }
    // On the program's pages only (Q-2154).
    return "if (location.protocol === \"quillo:\" && location.host === \"app\") {\n\(String(cString: js))\n}"
}()

/// app.toml's `background_color`, which the build wrote in Info.plist as six hex digits:
/// the colour, and whether it is dark (by its luminance, as the eye weighs red, green and
/// blue). Nil when the program gave none, or anything that is not six hex digits.
func backgroundColor(_ hex: String?) -> (color: UIColor, dark: Bool)? {
    guard let hex, hex.utf8.count == 6, hex.utf8.allSatisfy({ ($0 >= 48 && $0 <= 57) || ($0 >= 97 && $0 <= 102) || ($0 >= 65 && $0 <= 70) }),
          let n = UInt32(hex, radix: 16) else { return nil }
    let r = CGFloat((n >> 16) & 0xff) / 255, g = CGFloat((n >> 8) & 0xff) / 255, b = CGFloat(n & 0xff) / 255
    return (UIColor(red: r, green: g, blue: b, alpha: 1), 0.2126 * r + 0.7152 * g + 0.0722 * b < 0.5)
}
let ownBackground = backgroundColor(Bundle.main.object(forInfoDictionaryKey: "QuilloBackground") as? String)

final class ProgramViewController: UIViewController, WKNavigationDelegate, WKUIDelegate {
    private let launchScreen: UIScreen
    private let wire = Wire()
    private var web: WKWebView!
    private var origin = ""
    private let site = ownSite
    private var bridge: Bridge!

    init(screen: UIScreen) {
        self.launchScreen = screen
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    // The clock and the battery are drawn light over a dark background_color and dark
    // over a light one; with none, as the system chooses.
    override var preferredStatusBarStyle: UIStatusBarStyle {
        guard let b = ownBackground else { return .default }
        return b.dark ? .lightContent : .darkContent
    }
    // `--eval <script>`: run in the page when it has loaded, for automation
    // (screenshots, tests). Given more than once, the scripts run in turn, one per page
    // loaded, so one can go to a page and the next act on it. Only launch arguments turn
    // it on, which on a phone only Xcode or `simctl launch` can pass.
    private var pendingEvals: [String] = {
        let args = ProcessInfo.processInfo.arguments
        return args.indices.filter { args[$0] == "--eval" && $0 + 1 < args.count }.map { args[$0 + 1] }
    }()

    override func viewDidLoad() {
        super.viewDidLoad()
        // What shows around the web view, the strip behind the status bar above all, is
        // app.toml's background_color when it gives one: it was the system's background,
        // white in light mode, over a dark page (no FEEDBACK report: found building
        // mobile/examples/calculator, 2026-12-10; branch feedback114-table).
        view.backgroundColor = ownBackground?.color ?? .systemBackground
        let config = WKWebViewConfiguration()
        // A <video> of the camera plays in the page, not in the full-screen player.
        config.allowsInlineMediaPlayback = true
        config.mediaTypesRequiringUserActionForPlayback = []
        bridge = Bridge(owner: self)
        config.userContentController.addScriptMessageHandler(bridge, contentWorld: .page, name: "quillo")
        config.userContentController.addUserScript(WKUserScript(source: bridgeScript, injectionTime: .atDocumentStart, forMainFrameOnly: true))
        config.userContentController.add(wire, name: "quilloWire")
        config.userContentController.addUserScript(WKUserScript(source: shellScript, injectionTime: .atDocumentStart, forMainFrameOnly: true))
        config.setURLSchemeHandler(SchemeHandler(), forURLScheme: "quillo")
        web = WKWebView(frame: .zero, configuration: config)
        wire.web = web
        wire.start()
        web.navigationDelegate = self
        web.uiDelegate = self
        web.translatesAutoresizingMaskIntoConstraints = false
        if let b = ownBackground {
            // The web view too, until its page has drawn: no white flash at launch.
            web.isOpaque = false
            web.backgroundColor = b.color
            web.scrollView.backgroundColor = b.color
        }
        // Safari's inspector, on a Mac the phone is plugged into: in what is built to work on,
        // not in a build for the App Store or `--release`, where anyone with the phone and a Mac
        // could read the person's pages and run code in them (FEEDBACK131.md, Q-2153, decided
        // 2026-12-18; branch feedback131). The build says which (`QuilloInspectable`).
        web.isInspectable = (Bundle.main.object(forInfoDictionaryKey: "QuilloInspectable") as? Bool) ?? false
        view.addSubview(web)
        let g = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            web.topAnchor.constraint(equalTo: g.topAnchor),
            web.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            web.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            web.trailingAnchor.constraint(equalTo: view.trailingAnchor),
        ])
        Program.startAsync(screen: launchScreen) { [weak self] res in
            guard let self else { return }
            switch res {
            case .url(let url):
                self.origin = "quillo://app"
                self.web.load(URLRequest(url: url))
            case .failed(let why):
                self.web.loadHTMLString("<meta name=viewport content='width=device-width'><body style='font:16px -apple-system;padding:24px'><h2>The program did not start</h2><pre style='white-space:pre-wrap'>\(why)</pre></body>", baseURL: nil)
            }
        }
    }

    func isOwn(_ origin: WKSecurityOrigin) -> Bool { programOwns(origin) }

    // The program's own pages stay here; a link to another site opens in Safari.
    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction, decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void) {
        guard let url = action.request.url, let scheme = url.scheme else { return decisionHandler(.allow) }
        // A link with `download` to the program's own address is a file to hand over, not a
        // page to go to (FEEDBACK123.md, Q-1991; branch feedback123-130).
        if action.shouldPerformDownload, !origin.isEmpty, url.absoluteString.hasPrefix(origin + "/") {
            downloadFromProgram(url)
            return decisionHandler(.cancel)
        }
        // A frame loads where it is, as in a browser: an embedded map or video is the page's,
        // not a link followed. A frame of another origin gets no bridge, which checks the
        // frame's origin (FEEDBACK33.md, Q-409; branch feedback27-35-fixes).
        if action.targetFrame?.isMainFrame == false { return decisionHandler(.allow) }
        let ownSite = !site.isEmpty && (url.absoluteString == site || url.absoluteString.hasPrefix(site + "/"))
        let mine = url.absoluteString.hasPrefix(origin) || ownSite || scheme == "about" || scheme == "data" || scheme == "blob"
        if mine || origin.isEmpty { return decisionHandler(.allow) }
        // What the system handles: a link to dial or to mail does what it does in a browser
        // (FEEDBACK28.md, Q-346; branch feedback29-fixes).
        if ["http", "https", "tel", "sms", "mailto", "facetime", "maps", "itms-apps"].contains(scheme) { UIApplication.shared.open(url) }
        decisionHandler(.cancel)
    }

    // A page's address answered by a file WebKit cannot show (a zip, plain bytes) that is not
    // said to be an attachment: it goes to the share sheet too, and the page stays. It is
    // the answer the scheme was just given, so the program is not asked twice, or, when
    // that is not it, the program's answer to the address
    // (FEEDBACK123.md, Q-1991; branch feedback123-130).
    func webView(_ webView: WKWebView, decidePolicyFor response: WKNavigationResponse, decisionHandler: @escaping @MainActor (WKNavigationResponsePolicy) -> Void) {
        guard response.isForMainFrame, !response.canShowMIMEType, let url = response.response.url,
              !origin.isEmpty, url.absoluteString.hasPrefix(origin + "/") else { return decisionHandler(.allow) }
        let kept = heldAnswer.flatMap { $0.0 == url ? $0 : nil }
        heldAnswer = nil
        if let kept, let file = keptDownload(kept.1, kept.2) { shareDownload(file) } else { downloadFromProgram(url) }
        decisionHandler(.cancel)
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        guard !pendingEvals.isEmpty else { return }
        let js = pendingEvals.removeFirst()
        webView.evaluateJavaScript(js + "\n;0") { _, error in
            if let error { print("quillo-ios: --eval failed: \(error)") }
        }
    }

    // iOS may end the web view's process while the app is away: show the page again.
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { webView.reload() }

    // The camera and the microphone, for the program's own pages: the app has asked
    // the person already (Info.plist says why), so the page does not ask again.
    func webView(_ webView: WKWebView, requestMediaCapturePermissionFor origin: WKSecurityOrigin, initiatedByFrame frame: WKFrameInfo, type: WKMediaCaptureType, decisionHandler: @escaping @MainActor (WKPermissionDecision) -> Void) {
        decisionHandler(isOwn(origin) ? .grant : .deny)
    }

    // Motion and orientation (DeviceOrientationEvent.requestPermission()), likewise.
    func webView(_ webView: WKWebView, requestDeviceOrientationAndMotionPermissionFor origin: WKSecurityOrigin, initiatedByFrame frame: WKFrameInfo, decisionHandler: @escaping @MainActor (WKPermissionDecision) -> Void) {
        decisionHandler(isOwn(origin) ? .grant : .deny)
    }

    // alert, confirm and prompt do nothing in a web view unless the app shows them.
    func webView(_ webView: WKWebView, runJavaScriptAlertPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping @MainActor () -> Void) {
        let a = UIAlertController(title: nil, message: message, preferredStyle: .alert)
        a.addAction(UIAlertAction(title: "OK", style: .default) { _ in completionHandler() })
        present(a, animated: true)
    }

    func webView(_ webView: WKWebView, runJavaScriptConfirmPanelWithMessage message: String, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping @MainActor (Bool) -> Void) {
        let a = UIAlertController(title: nil, message: message, preferredStyle: .alert)
        a.addAction(UIAlertAction(title: "Cancel", style: .cancel) { _ in completionHandler(false) })
        a.addAction(UIAlertAction(title: "OK", style: .default) { _ in completionHandler(true) })
        present(a, animated: true)
    }

    func webView(_ webView: WKWebView, runJavaScriptTextInputPanelWithPrompt prompt: String, defaultText: String?, initiatedByFrame frame: WKFrameInfo, completionHandler: @escaping @MainActor (String?) -> Void) {
        let a = UIAlertController(title: nil, message: prompt, preferredStyle: .alert)
        a.addTextField { $0.text = defaultText }
        a.addAction(UIAlertAction(title: "Cancel", style: .cancel) { _ in completionHandler(nil) })
        a.addAction(UIAlertAction(title: "OK", style: .default) { _ in completionHandler(a.textFields?.first?.text) })
        present(a, animated: true)
    }
}

/// The native side of window.quilloNative: each call answered once, with a value or
/// an error message (the page's Promise rejects, and Quillo's js() gives an error value).
final class Bridge: NSObject, WKScriptMessageHandlerWithReply, CLLocationManagerDelegate {
    private weak var owner: UIViewController?
    private let places = CLLocationManager()
    private var waitingForPlace: [(Any?, String?) -> Void] = []

    init(owner: UIViewController) {
        self.owner = owner
        super.init()
        places.delegate = self
        places.desiredAccuracy = kCLLocationAccuracyBest
    }

    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage, replyHandler: @escaping @MainActor (Any?, String?) -> Void) {
        // Only the program's own pages reach the app.
        guard message.frameInfo.isMainFrame, programOwns(message.frameInfo.securityOrigin) else { return replyHandler(nil, "not from the program") }
        let body = message.body as? [String: Any] ?? [:]
        let name = body["name"] as? String ?? ""
        let args = body["args"] as? [Any] ?? []
        switch name {
        case "haptic": haptic(args.first as? String ?? "medium", replyHandler)
        case "battery": battery(replyHandler)
        case "location": location(replyHandler)
        case "notify": notify(args, replyHandler)
        case "cancel": cancel(args, replyHandler)
        case "keepAwake":
            UIApplication.shared.isIdleTimerDisabled = (args.first as? Bool) ?? true
            replyHandler(UIApplication.shared.isIdleTimerDisabled, nil)
        case "brightness": brightness(args, replyHandler)
        case "share": share(args, replyHandler)
        case "openSettings":
            UIApplication.shared.open(URL(string: UIApplication.openSettingsURLString)!)
            replyHandler(true, nil)
        case "info": replyHandler(["bridge": 1, "calls": ["haptic", "battery", "location", "notify", "cancel", "keepAwake", "brightness", "share", "openSettings"]], nil)
        default: replyHandler(nil, "no native call \(name)")
        }
    }

    private func haptic(_ kind: String, _ reply: @escaping (Any?, String?) -> Void) {
        switch kind {
        case "success", "warning", "error":
            let g = UINotificationFeedbackGenerator()
            g.notificationOccurred(kind == "success" ? .success : kind == "warning" ? .warning : .error)
        case "selection":
            UISelectionFeedbackGenerator().selectionChanged()
        default:
            let style: UIImpactFeedbackGenerator.FeedbackStyle = kind == "light" ? .light : kind == "heavy" ? .heavy : kind == "rigid" ? .rigid : kind == "soft" ? .soft : .medium
            UIImpactFeedbackGenerator(style: style).impactOccurred()
        }
        reply(kind, nil)
    }

    private func battery(_ reply: @escaping (Any?, String?) -> Void) {
        let d = UIDevice.current
        d.isBatteryMonitoringEnabled = true
        let state: String
        switch d.batteryState {
        case .charging: state = "charging"
        case .full: state = "full"
        case .unplugged: state = "unplugged"
        default: state = "unknown"
        }
        // -1 when the system does not say (the simulator).
        let level: Any = d.batteryLevel < 0 ? NSNull() : Double(d.batteryLevel)
        reply(["level": level, "state": state, "low_power": ProcessInfo.processInfo.isLowPowerModeEnabled], nil)
    }

    private func location(_ reply: @escaping (Any?, String?) -> Void) {
        switch places.authorizationStatus {
        case .denied, .restricted: return reply(nil, "location is turned off for this app")
        default: break
        }
        waitingForPlace.append(reply)
        if places.authorizationStatus == .notDetermined {
            places.requestWhenInUseAuthorization()
        } else {
            places.requestLocation()
        }
    }

    func locationManagerDidChangeAuthorization(_ manager: CLLocationManager) {
        guard !waitingForPlace.isEmpty else { return }
        switch manager.authorizationStatus {
        case .authorizedWhenInUse, .authorizedAlways: manager.requestLocation()
        case .denied, .restricted: answerPlace(nil, "location is turned off for this app")
        default: break
        }
    }

    func locationManager(_ manager: CLLocationManager, didUpdateLocations locations: [CLLocation]) {
        guard let p = locations.last else { return }
        answerPlace([
            "lat": p.coordinate.latitude, "lon": p.coordinate.longitude, "accuracy": p.horizontalAccuracy,
            "altitude": p.altitude, "speed": p.speed, "course": p.course, "at": p.timestamp.timeIntervalSince1970 * 1000,
        ], nil)
    }

    func locationManager(_ manager: CLLocationManager, didFailWithError error: Error) {
        answerPlace(nil, "no location: \(error.localizedDescription)")
    }

    private func answerPlace(_ value: Any?, _ error: String?) {
        let waiting = waitingForPlace
        waitingForPlace = []
        for r in waiting { r(value, error) }
    }

    private func notify(_ args: [Any], _ reply: @escaping (Any?, String?) -> Void) {
        let title = args.first as? String ?? ""
        let body = args.count > 1 ? (args[1] as? String ?? "") : ""
        let seconds = args.count > 2 ? max(1, (args[2] as? Double) ?? 1) : 1
        let center = UNUserNotificationCenter.current()
        center.requestAuthorization(options: [.alert, .sound, .badge]) { ok, error in
            DispatchQueue.main.async {
                guard ok else { return reply(nil, error?.localizedDescription ?? "notifications are turned off for this app") }
                let content = UNMutableNotificationContent()
                content.title = title
                content.body = body
                content.sound = .default
                let id = UUID().uuidString
                let req = UNNotificationRequest(identifier: id, content: content, trigger: UNTimeIntervalNotificationTrigger(timeInterval: seconds, repeats: false))
                center.add(req) { error in
                    DispatchQueue.main.async { error == nil ? reply(id, nil) : reply(nil, error!.localizedDescription) }
                }
            }
        }
    }

    /// Takes back notifications that `notify` scheduled and that have not come yet: the ids it
    /// answered with, each an argument or a list of them. Answers how many it took back; an
    /// id it does not know (one that has come, another app's, anything not text) counts for
    /// nothing. Without it a program that changed or removed a reminder could not stop the
    /// one already scheduled (no FEEDBACK report: found building mobile/examples/calculator's
    /// reminders, 2026-12-10; branch main).
    private func cancel(_ args: [Any], _ reply: @escaping (Any?, String?) -> Void) {
        var ids: [String] = []
        for a in args {
            if let one = a as? String { ids.append(one) } else if let many = a as? [Any] { ids += many.compactMap { $0 as? String } }
        }
        let asked = Set(ids.prefix(1000))
        let center = UNUserNotificationCenter.current()
        center.getPendingNotificationRequests { pending in
            let found = pending.map { $0.identifier }.filter { asked.contains($0) }
            center.removePendingNotificationRequests(withIdentifiers: found)
            DispatchQueue.main.async { reply(found.count, nil) }
        }
    }

    private func brightness(_ args: [Any], _ reply: @escaping (Any?, String?) -> Void) {
        guard let screen = owner?.view.window?.windowScene?.screen else { return reply(nil, "no screen") }
        if let v = args.first as? Double { screen.brightness = CGFloat(min(1, max(0, v))) }
        reply(Double(screen.brightness), nil)
    }

    private func share(_ args: [Any], _ reply: @escaping (Any?, String?) -> Void) {
        guard let owner else { return reply(nil, "no screen") }
        let items: [Any] = args.compactMap { a in
            if let s = a as? String, let u = URL(string: s), u.scheme == "https" { return u }
            return a as? String
        }
        let sheet = UIActivityViewController(activityItems: items, applicationActivities: nil)
        sheet.completionWithItemsHandler = { activity, done, _, error in
            if let error { return reply(nil, error.localizedDescription) }
            reply(["shared": done, "to": activity?.rawValue as Any? ?? NSNull()], nil)
        }
        sheet.popoverPresentationController?.sourceView = owner.view
        owner.present(sheet, animated: true)
    }
}

/// The developer's own site, from app.toml's `site`: its pages stay in the web view and the
/// bridge answers them (FEEDBACK33.md, Q-410; branch feedback27-35-fixes). Only https, one
/// origin, written by the developer, never taken from a page.
let ownSite: String = {
    guard let s = Bundle.main.object(forInfoDictionaryKey: "QuilloSite") as? String, s.hasPrefix("https://"),
          let u = URL(string: s), let host = u.host else { return "" }
    return "https://\(host)\(u.port.map { ":\($0)" } ?? "")"
}()

/// Whether a page's origin is the program's own, `quillo://app`.
func programItself(_ o: WKSecurityOrigin) -> Bool {
    o.protocol == "quillo" && o.host == "app"
}

/// Whether a page's origin is the program's (`quillo://app`) or the developer's site.
func programOwns(_ o: WKSecurityOrigin) -> Bool {
    if programItself(o) { return true }
    guard !ownSite.isEmpty, let u = URL(string: ownSite) else { return false }
    return o.protocol == "https" && o.host == u.host && (o.port == 0 ? 443 : o.port) == (u.port ?? 443)
}
