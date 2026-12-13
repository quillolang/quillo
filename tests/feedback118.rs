//! FEEDBACK118.md: `ask` and `notify` in the browser's top layer (Q-1890 to Q-1893), so that no
//! `z-index` of the page's and no open modal covers them.
//! Under `--watch`, the same for the box that says a save did not load (Q-1894), and a save
//! that keeps an open popover open (Q-1895).
//!
//! Each case runs in headless Chrome with real clicks and keys, sent by tests/browser/run.js as
//! DevTools commands (`data-cdp`): a click made by script reaches a button that is covered or out
//! of reach, and a person's does not. What lies on top is asked of `elementFromPoint`.

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use support::temp_dir;

/// A program of one file, removed when the test ends.
struct App(PathBuf);

impl App {
    fn new(name: &str, src: &str) -> App {
        let d = temp_dir(&format!("feedback118-{}", name));
        std::fs::write(d.join("main.qwe"), src).unwrap();
        App(d)
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The quillo that serves these pages: this build's, or the one QUILLO_TEST_BIN names (main's,
/// say, to see a test fail there).
fn quillo() -> PathBuf {
    std::env::var_os("QUILLO_TEST_BIN").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_quillo")))
}

/// Fails unless `quillo check` passes the program in `dir`, under a deadline.
fn checked(dir: &Path) {
    let mut child = Command::new(quillo()).arg("check").arg(dir.join("main.qwe")).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("the check did not end");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let o = child.wait_with_output().unwrap();
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
}

/// The page script around `body`. Once the runtime has started, `body` runs with:
/// `$` (the first element a selector finds), `tick`, `wait(f)` (what f() gives once it holds,
/// false after 5 s), `onTop(el)` (the point at its centre is the element or inside it),
/// `press(el or [x, y])` (a real click), `key(name, shift)` (a real key), `shown(el)` (its
/// computed style), `text(sel)`, and `vw()` and `vh()`: the page's room inside its scrollbars,
/// which is where a fixed box is laid out. `innerWidth` counts a scrollbar that takes room (15 px
/// on Linux and Windows, none on a Mac), so a long page's boxes were measured 15 px off there.
/// What it returns is the result, with the errors the runtime reported.
fn script(body: &str) -> String {
    format!(
        r#"(async () => {{
  const tick = (ms) => new Promise((r) => setTimeout(r, ms));
  for (let i = 0; i < 300 && !(window[Symbol.for("quillo")] || {{}}).booted; i++) await tick(30);
  const $ = (s) => document.querySelector(s);
  const text = (s) => $(s) && $(s).textContent;
  const shown = (e) => getComputedStyle(e);
  const vw = () => document.documentElement.clientWidth, vh = () => document.documentElement.clientHeight;
  const wait = async (f, ms = 5000) => {{ const end = Date.now() + ms; while (Date.now() < end) {{ try {{ const v = f(); if (v) return v; }} catch (_) {{}} await tick(20); }} return false; }};
  const cdp = async (cmds) => {{ document.body.setAttribute("data-cdp", JSON.stringify(cmds)); while (document.body.hasAttribute("data-cdp")) await tick(10); }};
  const mid = (e) => {{ const r = e.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; }};
  const onTop = (e) => {{ const [x, y] = mid(e); const h = document.elementFromPoint(x, y); return h !== null && (h === e || e.contains(h)); }};
  const press = async (e) => {{
    const [x, y] = Array.isArray(e) ? e : mid(e);
    await cdp([["Input.dispatchMouseEvent", {{ type: "mousePressed", x, y, button: "left", buttons: 1, clickCount: 1 }}],
      ["Input.dispatchMouseEvent", {{ type: "mouseReleased", x, y, button: "left", buttons: 0, clickCount: 1 }}]]);
    await tick(80);
  }};
  const CODES = {{ Escape: 27, Tab: 9, Enter: 13 }};
  const key = async (name, shift) => {{
    const k = {{ key: name, code: name, windowsVirtualKeyCode: CODES[name], modifiers: shift ? 8 : 0 }};
    await cdp([["Input.dispatchKeyEvent", Object.assign({{ type: "keyDown" }}, k, name === "Enter" ? {{ text: "\r" }} : {{}})], ["Input.dispatchKeyEvent", Object.assign({{ type: "keyUp" }}, k)]]);
    await tick(80);
  }};
  let out;
  try {{ out = await (async () => {{
{body}
  }})(); }} catch (e) {{ out = {{ exception: String((e && e.stack) || e) }}; }}
  out.errors = window.__quilloErrors;
  document.body.dataset.result = JSON.stringify(out);
}})();"#
    )
}

/// `src` served, and `body` run at each of `paths`, in a page that has the focus as a window's
/// does: what each gave back. None without Chrome.
fn in_pages(name: &str, src: &str, paths: &[&str], body: &str) -> Option<Vec<serde_json::Value>> {
    let app = App::new(name, src);
    checked(&app.0);
    let Some(chrome) = support::chrome() else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return None;
    };
    // One Chrome at a time: several at once overload small machines.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut _server = support::Guard::new(
        Command::new(quillo()).arg("run").arg(app.0.join("main.qwe")).args(["--port", "0"]).current_dir(&app.0).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap(),
    );
    let port = support::port_in_stderr(&mut _server.0, name, Instant::now() + Duration::from_secs(20));
    std::fs::write(app.0.join("t.js"), script(body)).unwrap();
    let run = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser/run.js");
    let mut got = Vec::new();
    for path in paths {
        // run.js ends itself 10 s after its own deadline, whatever Chrome does.
        let out = Command::new("node")
            .env("QUILLO_PAGE_FOCUS", "1")
            .env("QUILLO_PAGE_CDP", "1")
            .arg(&run)
            .arg(&chrome)
            .arg(format!("http://127.0.0.1:{}{}", port, path))
            .arg(app.0.join("profile"))
            .arg("60000")
            .arg(app.0.join("t.js"))
            .output()
            .expect("node");
        assert!(out.status.success(), "{}: {}", path, String::from_utf8_lossy(&out.stderr));
        got.push(serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{}: {}", e, String::from_utf8_lossy(&out.stdout))));
    }
    Some(got)
}

fn in_page(name: &str, src: &str, body: &str) -> Option<serde_json::Value> {
    in_pages(name, src, &["/"], body).map(|mut v| v.remove(0))
}

/// The rules four of the apps in `app/` give the notices (bank, cms, forum, pm), with the
/// numbers the report measured under.
const APPS_CSS: &str = ".q-backdrop { position: fixed; inset: 0; background: rgb(0 0 0 / .45); display: grid; place-items: center; z-index: 50 } .q-dialog { background: white; padding: 1rem } .q-toasts { position: fixed; right: 1rem; bottom: 1rem; display: grid; gap: .5rem; z-index: 60 } .q-toast { background: white; padding: .5rem }";

/// A page whose `<head>` holds `css`, around `body`'s components and markup.
fn page(css: &str, components: &str, markup: &str) -> String {
    format!("let page_css = \"{}\"\n{}\nroute GET / = <html><head><style>{{raw(page_css)}}</style></head><body>{}</body></html>\n", css, components, markup)
}

/// What the tests read of an open question: `d` is the `<dialog>`.
const OPEN: &str = r#"const d = await wait(() => $("dialog.q-backdrop")); await tick(120);"#;

/// A page script, with `@OPEN@` for the lines above.
fn js(body: &str) -> String {
    body.replace("@OPEN@", OPEN)
}

mod q1890 {
    use super::*;

    /// The report's page: a drawer at `z-index: 1000`, over the apps' `.q-backdrop` at 50.
    const DRAWER: &str = r#"component App() {
    state answer = "none"
    <main>
        <div id="drawer" style="position: fixed; inset: 0 0 0 auto; width: 60vw; background: #eef; z-index: 1000">
            <button id="go" onclick={() => { answer = ask("Delete?") ? "yes" : "no" }}>Delete</button>
            <p id="answer">{answer}</p>
        </div>
    </main>
}"#;

    #[test]
    fn a_question_is_above_a_higher_z_index_and_its_ok_takes_a_click() {
        let Some(r) = in_page(
            "drawer",
            &page(APPS_CSS, DRAWER, "<App/>"),
            &js(r##"await press($("#go"));
  @OPEN@
  const out = { modal: d.matches(":modal"), okOnTop: onTop($(".q-ok")), cancelOnTop: onTop($(".q-cancel")), role: d.getAttribute("role"),
    described: text("#" + d.getAttribute("aria-describedby")), inHost: d.parentNode.id, box: !!$("dialog.q-backdrop > .q-dialog") };
  await press($(".q-ok"));
  out.answer = await wait(() => text("#answer") !== "none" && text("#answer"));
  out.gone = await wait(() => !$("dialog.q-backdrop"));
  out.focusBack = document.activeElement.id;
  return out;"##),
        ) else {
            return;
        };
        let want = serde_json::json!({ "modal": true, "okOnTop": true, "cancelOnTop": true, "role": "alertdialog", "described": "Delete?", "inHost": "q-notices", "box": true,
            "answer": "yes", "gone": true, "focusBack": "go", "errors": [] });
        assert_eq!(r, want);
    }

    /// The apps' look is kept: the dim covers the window and is the page's colour, and the box is
    /// at its centre, as the `<div>` was.
    #[test]
    fn the_apps_rules_lay_the_question_out_as_before() {
        let Some(r) = in_page(
            "look",
            &page(APPS_CSS, DRAWER, "<App/>"),
            &js(r##"$("#go").click();
  @OPEN@
  const b = d.getBoundingClientRect(), x = $(".q-dialog").getBoundingClientRect(), s = shown(d);
  return { covers: [b.left, b.top, b.width, b.height].join() === [0, 0, vw(), vh()].join(), dim: s.backgroundColor, display: s.display,
    centred: Math.abs(x.left + x.width / 2 - vw() / 2) < 1 && Math.abs(x.top + x.height / 2 - vh() / 2) < 1,
    boxBack: shown($(".q-dialog")).backgroundColor, plain: $(".q-dialog").classList.contains("q-plain"), border: s.borderTopWidth, pad: s.paddingTop };"##),
        ) else {
            return;
        };
        let want = serde_json::json!({ "covers": true, "dim": "rgba(0, 0, 0, 0.45)", "display": "grid", "centred": true, "boxBack": "rgb(255, 255, 255)", "plain": false,
            "border": "0px", "pad": "0px", "errors": [] });
        assert_eq!(r, want);
    }
}

mod q1891 {
    use super::*;

    /// A modal `<dialog>` of the page's own, as the UI kit's Modal, Sheet and Lightbox are, with
    /// a button in it that asks.
    const MODAL: &str = r#"component App() {
    state answer = "none"
    state asked = 0
    <main>
        <dialog id="m" style="width: 90vw; height: 90vh" @mount={(el) => { el.showModal() }}>
            <button id="go" onclick={() => { asked += 1; answer = ask("Delete?", { title: "Sure" }) ? "yes" : "no" }}>Delete</button>
            <p id="answer">{answer}</p><p id="asked">{asked}</p>
        </dialog>
    </main>
}"#;

    #[test]
    fn a_question_from_inside_a_modal_is_on_top_and_answers_to_a_click() {
        let Some(r) = in_page(
            "modal",
            &page(APPS_CSS, MODAL, "<App/>"),
            &js(r##"await press($("#go"));
  @OPEN@
  const out = { okOnTop: onTop($(".q-ok")), focus: document.activeElement.className, labelled: text("#" + d.getAttribute("aria-labelledby")) };
  await press($(".q-cancel"));
  out.no = await wait(() => text("#answer") !== "none" && text("#answer"));
  out.modalStays = $("#m").matches(":modal");
  out.focusBack = document.activeElement.id;
  await wait(() => !$("dialog.q-backdrop"));
  await press($("#go"));
  await wait(() => $("dialog.q-backdrop"));
  await tick(120);
  await press($(".q-ok"));
  out.yes = await wait(() => text("#answer") === "yes" && "yes");
  out.asked = text("#asked");
  out.modalStill = $("#m").matches(":modal");
  return out;"##),
        ) else {
            return;
        };
        let want = serde_json::json!({ "okOnTop": true, "focus": "q-ok", "labelled": "Sure", "no": "no", "modalStays": true, "focusBack": "go", "yes": "yes", "asked": "2",
            "modalStill": true, "errors": [] });
        assert_eq!(r, want);
    }

    /// The keyboard is the browser's own: Tab stays between the question's two buttons, Escape
    /// says no and leaves the page's modal open, and Enter presses the button that has the focus.
    #[test]
    fn the_keyboard_stays_in_the_question_and_escape_says_no() {
        let Some(r) = in_page(
            "keys",
            &page(APPS_CSS, MODAL, "<App/>"),
            &js(r##"await press($("#go"));
  @OPEN@
  const focus = () => document.activeElement.className || document.activeElement.id || document.activeElement.localName;
  const out = { tabs: [focus()] };
  await key("Tab", true);
  out.tabs.push(focus());
  await key("Tab");
  out.tabs.push(focus());
  // A page's script cannot move the focus out either: the rest is out of reach.
  $("#go").focus();
  out.tabs.push(focus());
  await key("Escape");
  out.escaped = await wait(() => text("#answer") !== "none" && text("#answer"));
  out.modalStays = $("#m").matches(":modal");
  out.focusBack = document.activeElement.id;
  await wait(() => !$("dialog.q-backdrop"));
  await press($("#go"));
  await wait(() => $("dialog.q-backdrop"));
  await tick(120);
  await key("Enter");
  out.entered = await wait(() => text("#answer") === "yes" && "yes");
  out.asked = text("#asked");
  return out;"##),
        ) else {
            return;
        };
        let want = serde_json::json!({ "tabs": ["q-ok", "q-cancel", "q-ok", "q-ok"], "escaped": "no", "modalStays": true, "focusBack": "go", "entered": "yes", "asked": "2",
            "errors": [] });
        assert_eq!(r, want);
    }
}

mod q1893 {
    use super::*;

    /// A long page with no rule for Quillo's notices, as clinic, coop, shifts and stays ship.
    const BARE: &str = r#"component App() {
    state answer = "none"
    state asked = 0
    <main>
        <button id="go" onclick={() => { asked += 1; answer = ask("Sure?") ? "yes" : "no" }}>Go</button>
        <p id="answer">{answer}</p><p id="asked">{asked}</p>
        <div style="height: 3000px">a long page</div>
    </main>
}"#;

    #[test]
    fn with_no_rule_of_the_pages_the_question_is_a_box_on_a_dim_and_covers_the_page() {
        let Some(r) = in_page(
            "bare",
            &page("", BARE, "<App/>"),
            &js(r##"await press($("#go"));
  @OPEN@
  const x = $(".q-dialog").getBoundingClientRect(), s = shown(d), b = shown($(".q-dialog"));
  const out = { scrolled: Math.round(scrollY), covered: document.elementFromPoint(5, 5) === d, display: s.display, dim: s.backgroundColor,
    centred: Math.abs(x.left + x.width / 2 - vw() / 2) < 1 && Math.abs(x.top + x.height / 2 - vh() / 2) < 1,
    plain: $(".q-dialog").classList.contains("q-plain"), read: b.backgroundColor !== "rgba(0, 0, 0, 0)" && b.backgroundColor !== b.color,
    sheets: document.adoptedStyleSheets.length, styles: document.querySelectorAll("style").length };
  // The page behind is out of reach: a click on its button does not ask a second time.
  await press([5, 5]);
  out.backdrop = await wait(() => text("#answer") !== "none" && text("#answer"));
  out.asked = text("#asked");
  await wait(() => !$("dialog.q-backdrop"));
  // A second question adds no second sheet.
  await press($("#go"));
  await wait(() => $("dialog.q-backdrop"));
  await tick(120);
  await press($(".q-ok"));
  out.second = await wait(() => text("#answer") === "yes" && "yes");
  out.sheetsAfter = document.adoptedStyleSheets.length;
  return out;"##),
        ) else {
            return;
        };
        let want = serde_json::json!({ "scrolled": 0, "covered": true, "display": "grid", "dim": "rgba(0, 0, 0, 0.45)", "centred": true, "plain": true, "read": true, "sheets": 1,
            "styles": 1, "backdrop": "no", "asked": "1", "second": "yes", "sheetsAfter": 1, "errors": [] });
        assert_eq!(r, want);
    }

    /// Any rule of the page's wins over Quillo's own, with no `!important`: the UI kit's
    /// `dialog-top` place pads the backdrop, another page draws a border on it.
    #[test]
    fn a_rule_of_the_pages_wins_over_quillos_own() {
        let css = ".q-backdrop { display: flex; align-items: flex-start; justify-content: center; padding-top: 10vh; background: rgb(10 20 30 / .5); border: 3px solid rgb(1, 2, 3) } .q-dialog { background: rgb(200, 201, 202); padding: 7px }";
        let Some(r) = in_page(
            "wins",
            &page(css, BARE, "<App/>"),
            &js(r##"await press($("#go"));
  @OPEN@
  const s = shown(d), b = d.getBoundingClientRect(), x = $(".q-dialog").getBoundingClientRect();
  return { display: s.display, pad: Math.abs(parseFloat(s.paddingTop) - innerHeight * 0.1) < 0.5 || s.paddingTop, dim: s.backgroundColor, border: s.borderTopWidth,
    covers: [b.left, b.top, b.width, b.height].join() === [0, 0, vw(), vh()].join(), top: Math.round(x.top) === Math.round(innerHeight * 0.1) + 3,
    plain: $(".q-dialog").classList.contains("q-plain"), boxPad: shown($(".q-dialog")).paddingTop, boxBack: shown($(".q-dialog")).backgroundColor, okOnTop: onTop($(".q-ok")) };"##),
        ) else {
            return;
        };
        let want = serde_json::json!({ "display": "flex", "pad": true, "dim": "rgba(10, 20, 30, 0.5)", "border": "3px", "covers": true, "top": true, "plain": false,
            "boxPad": "7px", "boxBack": "rgb(200, 201, 202)", "okOnTop": true, "errors": [] });
        assert_eq!(r, want);
    }

    /// Quillo's plain box is for a box the page left alone. One the page gave a colour (text on
    /// the dim, say) keeps the page's look; one that only inherits the backdrop's is plain.
    #[test]
    fn the_plain_box_is_only_for_a_box_the_page_left_alone() {
        let src = format!(
            "{}\nroute GET / = <html><head><style>{{raw(\".q-dialog {{ color: rgb(250, 250, 250) }}\")}}</style></head><body><App/></body></html>\nroute GET /b = <html><head><style>{{raw(\".q-backdrop {{ color: rgb(250, 250, 250); background: rgb(0 0 0 / .8) }}\")}}</style></head><body><App/></body></html>\n",
            BARE
        );
        let Some(r) = in_pages(
            "alone",
            &src,
            &["/", "/b"],
            &js(r##"$("#go").click();
  @OPEN@
  const b = shown($(".q-dialog"));
  return { plain: $(".q-dialog").classList.contains("q-plain"), back: b.backgroundColor, color: b.color, dim: shown(d).backgroundColor };"##),
        ) else {
            return;
        };
        assert_eq!(r[0], serde_json::json!({ "plain": false, "back": "rgba(0, 0, 0, 0)", "color": "rgb(250, 250, 250)", "dim": "rgba(0, 0, 0, 0.45)", "errors": [] }));
        assert_eq!(r[1]["plain"], true, "{}", r[1]);
        assert_eq!(r[1]["dim"], "rgba(0, 0, 0, 0.8)", "{}", r[1]);
        assert_ne!(r[1]["back"], "rgba(0, 0, 0, 0)", "{}", r[1]);
        assert_ne!(r[1]["back"], r[1]["color"], "{}", r[1]);
        assert_eq!(r[1]["errors"], serde_json::json!([]), "{}", r[1]);
    }

    /// Under a policy that refuses inline styles the sheet still applies, and nothing is refused.
    #[test]
    fn a_policy_that_refuses_inline_styles_lets_the_sheet_through() {
        let src = format!("site_headers({{ \"content-security-policy\": \"default-src 'self'\" }})\n{}\nroute GET / = <html><body><App/></body></html>\n", BARE);
        let Some(r) = in_page(
            "csp",
            &src,
            &js(r##"const refused = [];
  document.addEventListener("securitypolicyviolation", (e) => refused.push(e.violatedDirective));
  await press($("#go"));
  @OPEN@
  const out = { display: shown(d).display, dim: shown(d).backgroundColor, plain: $(".q-dialog").classList.contains("q-plain"), covered: document.elementFromPoint(5, 5) === d };
  await press($(".q-ok"));
  out.answer = await wait(() => text("#answer") !== "none" && text("#answer"));
  out.refused = refused;
  return out;"##),
        ) else {
            return;
        };
        let want = serde_json::json!({ "display": "grid", "dim": "rgba(0, 0, 0, 0.45)", "plain": true, "covered": true, "answer": "yes", "refused": [], "errors": [] });
        assert_eq!(r, want);
    }

    /// A browser with no constructed sheets (Safari before 16.4) gets the same rules in a
    /// `<style>`, once.
    #[test]
    fn a_browser_with_no_constructed_sheets_gets_a_style_element() {
        let Some(r) = in_page(
            "nosheet",
            &page("", BARE, "<App/>"),
            &js(r##"window.CSSStyleSheet = function () { throw new TypeError("Illegal constructor"); };
  const mine = () => [...document.querySelectorAll("style")].filter((s) => s.textContent.includes(":where(dialog.q-backdrop)")).length;
  await press($("#go"));
  @OPEN@
  const out = { styles: mine(), display: shown(d).display, plain: $(".q-dialog").classList.contains("q-plain"), covered: document.elementFromPoint(5, 5) === d };
  await press($(".q-ok"));
  out.answer = await wait(() => text("#answer") !== "none" && text("#answer"));
  await wait(() => !$("dialog.q-backdrop"));
  await press($("#go"));
  await wait(() => $("dialog.q-backdrop"));
  out.stylesAfter = mine();
  return out;"##),
        ) else {
            return;
        };
        let want = serde_json::json!({ "styles": 1, "display": "grid", "plain": true, "covered": true, "answer": "yes", "stylesAfter": 1, "errors": [] });
        assert_eq!(r, want);
    }
}

mod edges {
    use super::*;

    /// A question the page's own script closes says no, once, and the handler goes on.
    #[test]
    fn a_question_closed_by_the_pages_script_says_no_once() {
        let Some(r) = in_page(
            "closed",
            &page(
                APPS_CSS,
                r#"component App() {
    state answers = []
    <main>
        <button id="go" onclick={() => { answers = answers + [ask("Sure?") ? "yes" : "no"] }}>Go</button>
        <p id="answers">{join(answers, ",")}</p>
    </main>
}"#,
                "<App/>",
            ),
            &js(r##"$("#go").click();
  @OPEN@
  d.close();
  await tick(300);
  const out = { closed: text("#answers"), gone: !$("dialog.q-backdrop") };
  // And one answered as it closes is not answered twice: OK, then the browser's `close`.
  $("#go").click();
  await wait(() => $("dialog.q-backdrop"));
  await tick(120);
  await press($(".q-ok"));
  await tick(300);
  out.then = text("#answers");
  return out;"##),
        ) else {
            return;
        };
        assert_eq!(r, serde_json::json!({ "closed": "no", "gone": true, "then": "no,yes", "errors": [] }));
    }

    /// The words are text, whatever they hold, in any script; a dangerous question starts on
    /// Cancel, which Enter then presses.
    #[test]
    fn the_words_are_text_and_a_dangerous_question_starts_on_cancel() {
        let Some(r) = in_page(
            "words",
            &page(
                APPS_CSS,
                r#"component App() {
    state answer = "none"
    <main>
        <button id="go" onclick={() => { answer = ask("<img src=x onerror=\"window.pwned = 1\">", { title: "削除 ✓", ok: "Sí", cancel: "لا", tone: "danger" }) ? "yes" : "no" }}>Go</button>
        <p id="answer">{answer}</p>
    </main>
}"#,
                "<App/>",
            ),
            &js(r##"await press($("#go"));
  @OPEN@
  const out = { message: text(".q-message"), title: text(".q-title"), ok: text(".q-ok"), cancel: text(".q-cancel"), img: !!$(".q-dialog img"), pwned: window.pwned === undefined,
    tone: $(".q-dialog").className, focus: document.activeElement.className };
  await key("Enter");
  out.answer = await wait(() => text("#answer") !== "none" && text("#answer"));
  return out;"##),
        ) else {
            return;
        };
        let want = serde_json::json!({ "message": "<img src=x onerror=\"window.pwned = 1\">", "title": "削除 ✓", "ok": "Sí", "cancel": "لا", "img": false, "pwned": true,
            "tone": "q-dialog q-danger", "focus": "q-cancel", "answer": "no", "errors": [] });
        assert_eq!(r, want);
    }

    /// Two questions, one after the other from one handler: each waits its turn, and the focus is
    /// back on the button at the end.
    #[test]
    fn two_questions_in_one_handler_wait_their_turn() {
        let Some(r) = in_page(
            "two",
            &page(
                APPS_CSS,
                r#"component App() {
    state answer = "none"
    <main>
        <button id="go" onclick={() => { let a = ask("One?"); let b = ask("Two?"); answer = str(a) + "," + str(b) }}>Go</button>
        <p id="answer">{answer}</p>
    </main>
}"#,
                "<App/>",
            ),
            &js(r##"await press($("#go"));
  @OPEN@
  const out = { first: text(".q-message"), open: document.querySelectorAll("dialog.q-backdrop:modal").length };
  await press($(".q-ok"));
  await wait(() => text("dialog.q-backdrop:modal .q-message") === "Two?");
  out.second = text("dialog.q-backdrop:modal .q-message");
  await press($("dialog.q-backdrop:modal .q-cancel"));
  out.answer = await wait(() => text("#answer") !== "none" && text("#answer"));
  out.gone = await wait(() => !$("dialog.q-backdrop"));
  out.focusBack = document.activeElement.id;
  return out;"##),
        ) else {
            return;
        };
        assert_eq!(r, serde_json::json!({ "first": "One?", "open": 1, "second": "Two?", "answer": "true,false", "gone": true, "focusBack": "go", "errors": [] }));
    }
}

mod q1892 {
    use super::*;

    /// A modal `<dialog>` of the page's own with a button that shows a note, as a Save in the
    /// UI kit's Modal does; `#bye` shows one and takes the dialog away in the same handler.
    const MODAL: &str = r#"component App() {
    state gone = false
    state n = 0
    <main>
        {gone ? <p id="none">closed</p> : <dialog id="m" style="width: 90vw; height: 90vh" @mount={(el) => { el.showModal() }}>
            <button id="note" onclick={() => { n += 1; notify("Saved " + str(n), { seconds: 30 }) }}>Save</button>
            <button id="bye" onclick={() => { notify("Saved and closed", { seconds: 30 }); gone = true }}>Save and close</button>
            <button id="ask" onclick={() => { n += ask("Sure?") ? 10 : 100 }}>Ask</button>
            <p id="n">{n}</p>
        </dialog>}
    </main>
}"#;

    fn modal_page(css: &str, notices: &str) -> String {
        format!(
            "let page_css = \"{}\"\n{}\nroute GET / = <html><head><style>{{raw(page_css)}}</style></head><body data-notices=\"{}\"><App/></body></html>\n",
            css, MODAL, notices
        )
    }

    #[test]
    fn a_note_in_a_modal_is_on_top_and_its_close_takes_a_click() {
        let Some(r) = in_page(
            "note",
            &modal_page(APPS_CSS, "dialog-center toasts-bottom-left"),
            r##"await press($("#note"));
  await wait(() => $(".q-toast"));
  await tick(120);
  const l = $(".q-toasts"), b = l.getBoundingClientRect();
  const out = { closeOnTop: onTop($(".q-close")), inModal: $("#m").contains(l), holder: l.parentNode.className, holderBox: shown(l.parentNode).display,
    open: l.matches(":popover-open"), corner: [Math.round(vw() - b.right), Math.round(vh() - b.bottom)], plain: l.classList.contains("q-plain"),
    box: [shown(l).borderTopWidth, shown(l).paddingTop, shown(l).backgroundColor].join(" "), text: text(".q-toast .q-message") };
  await press($(".q-close"));
  out.gone = await wait(() => !$(".q-toast"));
  // The last note gone, the list and its holder leave the page's dialog.
  out.left = await wait(() => !$(".q-toasts") && !$("#m .q-notices"));
  out.modalStays = $("#m").matches(":modal");
  return out;"##,
        ) else {
            return;
        };
        let want = serde_json::json!({ "closeOnTop": true, "inModal": true, "holder": "q-notices dialog-center toasts-bottom-left", "holderBox": "contents", "open": true,
            "corner": [16, 16], "plain": false, "box": "0px 0px rgba(0, 0, 0, 0)", "text": "Saved 1", "gone": true, "left": true, "modalStays": true, "errors": [] });
        assert_eq!(r, want);
    }

    /// The note of a Save that closes its dialog is not taken away with it: closed by `close()`,
    /// or taken out of the page in the handler that showed the note.
    #[test]
    fn a_note_stays_when_its_modal_closes_or_is_taken_away() {
        let Some(r) = in_pages(
            "stays",
            &modal_page(APPS_CSS, "dialog-center toasts-bottom-right"),
            &["/", "/?bye"],
            r##"const out = {};
  if (location.search === "?bye") await press($("#bye"));
  else {
    await press($("#note"));
    await wait(() => $(".q-toast"));
    await tick(120);
    out.inModal = $("#m").contains($(".q-toasts"));
    $("#m").close();
  }
  await wait(() => $(".q-toast") && $(".q-toasts").parentNode.id === "q-notices");
  await tick(120);
  const l = $(".q-toasts");
  Object.assign(out, { home: l.parentNode.id, open: l.matches(":popover-open"), closeOnTop: onTop($(".q-close")), holders: document.querySelectorAll(".q-notices").length,
    text: text(".q-toast .q-message"), modal: !!$("dialog:modal") });
  await press($(".q-close"));
  out.gone = await wait(() => !$(".q-toast"));
  return out;"##,
        ) else {
            return;
        };
        assert_eq!(
            r[0],
            serde_json::json!({ "inModal": true, "home": "q-notices", "open": true, "closeOnTop": true, "holders": 1, "text": "Saved 1", "modal": false, "gone": true, "errors": [] })
        );
        assert_eq!(
            r[1],
            serde_json::json!({ "home": "q-notices", "open": true, "closeOnTop": true, "holders": 1, "text": "Saved and closed", "modal": false, "gone": true, "errors": [] })
        );
    }

    /// A question asked while notes are shown takes them in, so their close still takes a click,
    /// and gives them back to the page's dialog when it is answered.
    #[test]
    fn notes_follow_a_question_and_come_back_after_it() {
        let Some(r) = in_page(
            "follow",
            &modal_page(APPS_CSS, "dialog-center toasts-bottom-right"),
            r##"await press($("#note"));
  await press($("#note"));
  await wait(() => document.querySelectorAll(".q-toast").length === 2);
  await press($("#ask"));
  const d = await wait(() => $("dialog.q-backdrop"));
  await wait(() => d.contains($(".q-toasts")));
  await tick(120);
  const out = { inQuestion: d.contains($(".q-toasts")), notes: document.querySelectorAll(".q-toast").length, closeOnTop: onTop($(".q-close")), okOnTop: onTop($(".q-ok")) };
  // A click on a note does not answer the question.
  await press($(".q-close"));
  out.oneLeft = await wait(() => document.querySelectorAll(".q-toast").length === 1);
  out.waits = text("#n");
  await press($(".q-ok"));
  out.answered = await wait(() => text("#n") === "12" && "12");
  await wait(() => !$("dialog.q-backdrop"));
  await tick(120);
  const l = $(".q-toasts");
  Object.assign(out, { back: $("#m").contains(l), open: l.matches(":popover-open"), closeAgain: onTop($(".q-close")), kept: text(".q-toast .q-message") });
  return out;"##,
        ) else {
            return;
        };
        let want = serde_json::json!({ "inQuestion": true, "notes": 2, "closeOnTop": true, "okOnTop": true, "oneLeft": true, "waits": "2", "answered": "12", "back": true,
            "open": true, "closeAgain": true, "kept": "Saved 2", "errors": [] });
        assert_eq!(r, want);
    }

    /// The UI kit lays the notes out by the host's place (`.q-notices.toasts-bottom-left
    /// .q-toasts`): the holder in a modal has the host's classes, so the place holds there too.
    #[test]
    fn the_hosts_place_holds_inside_a_modal() {
        let kit = ".q-notices .q-toasts { position: fixed; top: 0; right: 0; display: flex; flex-direction: column; gap: 8px; width: min(400px, 100%); padding: 16px } .q-notices.toasts-bottom-left .q-toasts { top: auto; right: auto; bottom: 0; left: 0 } .q-notices .q-toast { background: white }";
        let Some(r) = in_page(
            "place",
            &modal_page(kit, "dialog-center toasts-bottom-left"),
            r##"await press($("#note"));
  await wait(() => $(".q-toast"));
  await tick(120);
  const b = $(".q-toasts").getBoundingClientRect(), s = shown($(".q-toasts"));
  return { inModal: $("#m").contains($(".q-toasts")), rect: [b.left, Math.round(vh() - b.bottom), b.width].join(), pad: s.paddingTop, display: s.display,
    closeOnTop: onTop($(".q-close")), plain: $(".q-toasts").classList.contains("q-plain") || $(".q-toast").classList.contains("q-plain") };"##,
        ) else {
            return;
        };
        assert_eq!(r, serde_json::json!({ "inModal": true, "rect": "0,0,432", "pad": "16px", "display": "flex", "closeOnTop": true, "plain": false, "errors": [] }));
    }
}

mod notes {
    use super::*;

    /// A page with a dialog it opens later, a drawer above everything, and notes.
    const LATER: &str = r#"component App() {
    state n = 0
    <main>
        <button id="note" onclick={() => { n += 1; notify("Note " + str(n), { title: "<b>T</b> ✓", tone: "success", seconds: 30 }) }}>Note</button>
        <button id="quick" onclick={() => { notify("Quick", { seconds: 0.3 }) }}>Quick</button>
        <button id="ask" onclick={() => { n += ask("Sure?") ? 10 : 100 }}>Ask</button>
        <p id="n">{n}</p>
        <dialog id="m" style="width: 50vw; height: 50vh"><p>later</p></dialog>
        <div style="height: 3000px">a long page</div>
    </main>
}"#;

    fn later_page(css: &str, body_attrs: &str) -> String {
        format!("let page_css = \"{}\"\n{}\nroute GET / = <html><head><style>{{raw(page_css)}}</style></head><body{}><App/></body></html>\n", css, LATER, body_attrs)
    }

    #[test]
    fn a_note_is_above_a_higher_z_index() {
        let css = format!("{} #cover {{ position: fixed; inset: 0 0 0 30vw; background: #eef; z-index: 1000 }}", APPS_CSS);
        let src = later_page(&css, "").replace("<main>", "<main><div id=\"cover\"></div>");
        let Some(r) = in_page(
            "above",
            &src,
            r##"$("#note").click();
  await wait(() => $(".q-toast"));
  await tick(120);
  const out = { closeOnTop: onTop($(".q-close")), covered: document.elementFromPoint(vw() - 200, 200) === $("#cover"), title: text(".q-toast .q-title"),
    bold: !!$(".q-toast b b"), tone: $(".q-toast").className.split(" ").slice(0, 2).join(" "), home: $(".q-toasts").parentNode.id };
  await press($(".q-close"));
  out.gone = await wait(() => !$(".q-toast"));
  return out;"##,
        ) else {
            return;
        };
        let want = serde_json::json!({ "closeOnTop": true, "covered": true, "title": "<b>T</b> ✓", "bold": false, "tone": "q-toast q-success", "home": "q-notices", "gone": true,
            "errors": [] });
        assert_eq!(r, want);
    }

    /// A modal the page opens after a note is shown takes the note in; one closed gives it back.
    #[test]
    fn a_modal_opened_after_a_note_takes_the_note_in() {
        let Some(r) = in_page(
            "after",
            &later_page(APPS_CSS, ""),
            r##"$("#note").click();
  await wait(() => $(".q-toast"));
  const out = { before: $(".q-toasts").parentNode.id };
  $("#m").showModal();
  out.moved = await wait(() => $("#m").contains($(".q-toasts")));
  await tick(120);
  out.closeOnTop = onTop($(".q-close"));
  out.open = $(".q-toasts").matches(":popover-open");
  $("#m").close();
  out.back = await wait(() => $(".q-toasts").parentNode.id === "q-notices");
  await tick(120);
  out.closeAgain = onTop($(".q-close"));
  out.holders = document.querySelectorAll(".q-notices").length;
  await press($(".q-close"));
  out.gone = await wait(() => !$(".q-toast"));
  return out;"##,
        ) else {
            return;
        };
        let want = serde_json::json!({ "before": "q-notices", "moved": true, "closeOnTop": true, "open": true, "back": true, "closeAgain": true, "holders": 1, "gone": true,
            "errors": [] });
        assert_eq!(r, want);
    }

    /// With no rule of the page's, the notes are plain boxes in the corner the host's place
    /// names (top right when the page names none), on a page of any length.
    #[test]
    fn with_no_rule_of_the_pages_notes_are_plain_in_the_hosts_corner() {
        let src = format!(
            "{}\nroute GET / = <html><body><App/></body></html>\nroute GET /bl = <html><body data-notices=\"dialog-center toasts-bottom-left\"><App/></body></html>\nroute GET /bc = <html><body data-notices=\"dialog-center toasts-bottom-center\"><App/></body></html>\nroute GET /tl = <html><body data-notices=\"dialog-center toasts-top-left\"><App/></body></html>\n",
            LATER
        );
        let Some(r) = in_pages(
            "plain",
            &src,
            &["/", "/bl", "/bc", "/tl"],
            r##"$("#note").click();
  await wait(() => $(".q-toast"));
  await tick(120);
  const l = $(".q-toasts"), b = l.getBoundingClientRect(), t = shown($(".q-toast"));
  const out = { plain: [l.classList.contains("q-plain"), $(".q-toast").classList.contains("q-plain")].join(), scrolled: Math.round(scrollY),
    sides: [Math.round(b.top), Math.round(vw() - b.right), Math.round(vh() - b.bottom), Math.round(b.left)],
    centred: Math.abs(b.left + b.width / 2 - vw() / 2) < 1, read: t.backgroundColor !== "rgba(0, 0, 0, 0)" && t.backgroundColor !== t.color, closeOnTop: onTop($(".q-close")) };
  await press($(".q-close"));
  out.gone = await wait(() => !$(".q-toast"));
  return out;"##,
        ) else {
            return;
        };
        let side = |v: &serde_json::Value, i: usize| v["sides"][i].as_i64().unwrap();
        for v in &r {
            assert_eq!(v["plain"], "true,true", "{}", v);
            assert_eq!(v["scrolled"], 0, "{}", v);
            assert_eq!(v["read"], true, "{}", v);
            assert_eq!(v["closeOnTop"], true, "{}", v);
            assert_eq!(v["gone"], true, "{}", v);
            assert_eq!(v["errors"], serde_json::json!([]), "{}", v);
        }
        // 1em is 16 px on these pages.
        assert_eq!((side(&r[0], 0), side(&r[0], 1)), (16, 16), "top right: {}", r[0]);
        assert_eq!((side(&r[1], 2), side(&r[1], 3)), (16, 16), "bottom left: {}", r[1]);
        assert_eq!((side(&r[2], 2), r[2]["centred"].as_bool()), (16, Some(true)), "bottom centre: {}", r[2]);
        assert_eq!((side(&r[3], 0), side(&r[3], 3)), (16, 16), "top left: {}", r[3]);
    }

    /// A scrollbar that takes room (Linux and Windows; here the page's own 15 px one, so that a
    /// Mac measures it too): the question covers the page's room beside it and is centred in
    /// that room, and the notes keep their 1em from the room's edge, not from the window's.
    #[test]
    fn a_scrollbar_that_takes_room_is_outside_the_question_and_the_notes() {
        let Some(r) = in_page(
            "bar",
            &later_page("::-webkit-scrollbar { width: 15px; background: silver }", ""),
            &js(r##"const out = { bar: innerWidth - vw() };
  $("#note").click();
  await wait(() => $(".q-toast"));
  await tick(120);
  const l = $(".q-toasts").getBoundingClientRect();
  Object.assign(out, { note: [Math.round(l.top), Math.round(vw() - l.right)], closeOnTop: onTop($(".q-close")) });
  $("#ask").click();
  @OPEN@
  const b = d.getBoundingClientRect(), x = $(".q-dialog").getBoundingClientRect();
  Object.assign(out, { covers: [b.left, b.top, b.width, b.height].join() === [0, 0, vw(), vh()].join(), scrolled: Math.round(scrollY),
    centred: Math.abs(x.left + x.width / 2 - vw() / 2) < 1 && Math.abs(x.top + x.height / 2 - vh() / 2) < 1, okOnTop: onTop($(".q-ok")) });
  await press($(".q-ok"));
  out.answered = await wait(() => text("#n") === "11" && "11");
  return out;"##),
        ) else {
            return;
        };
        let want = serde_json::json!({ "bar": 15, "note": [16, 16], "closeOnTop": true, "covers": true, "scrolled": 0, "centred": true, "okOnTop": true, "answered": "11",
            "errors": [] });
        assert_eq!(r, want);
    }

    /// A page that placed the notes its own way keeps it: by a side of the list, which is then
    /// in the top layer, or by a host it took out of the page's flow, where the list stays the
    /// `<div>` in the host that it was; and a note the page gave a colour is not Quillo's
    /// plain box.
    #[test]
    fn notes_the_page_placed_or_coloured_are_left_as_the_page_made_them() {
        let src = format!(
            "{}\nroute GET / = <html><head><style>{{raw(\".q-toasts {{ left: 40px }} .q-toast {{ color: rgb(1, 2, 3) }}\")}}</style></head><body><App/></body></html>\nroute GET /host = <html><head><style>{{raw(\".q-notices {{ position: fixed; left: 40px; top: 50px }}\")}}</style></head><body><App/></body></html>\n",
            LATER
        );
        let Some(r) = in_pages(
            "placed",
            &src,
            &["/", "/host"],
            r##"$("#note").click();
  await wait(() => $(".q-toast"));
  await tick(120);
  const l = $(".q-toasts"), b = l.getBoundingClientRect();
  const out = { list: l.classList.contains("q-plain"), note: $(".q-toast").classList.contains("q-plain"), left: Math.round(b.left), top: Math.round(b.top), closeOnTop: onTop($(".q-close")),
    popover: l.getAttribute("popover"), home: l.parentNode.id };
  // A modal that opens: the list in the top layer goes in, the one in the host's flow stays.
  $("#m").showModal();
  await tick(250);
  out.inModal = $("#m").contains(l);
  $("#m").close();
  await tick(250);
  out.notes = document.querySelectorAll("#q-notices .q-toast").length;
  return out;"##,
        ) else {
            return;
        };
        assert_eq!(
            r[0],
            serde_json::json!({ "list": false, "note": false, "left": 40, "top": 0, "closeOnTop": true, "popover": "manual", "home": "q-notices", "inModal": true, "notes": 1,
                "errors": [] })
        );
        assert_eq!(
            r[1],
            serde_json::json!({ "list": false, "note": true, "left": 40, "top": 50, "closeOnTop": true, "popover": null, "home": "q-notices", "inModal": false, "notes": 1,
                "errors": [] })
        );
    }

    /// Once the notes are gone nothing is watched: a modal that opens moves nothing, and the
    /// next note starts over, in the modal.
    #[test]
    fn nothing_is_watched_once_the_notes_are_gone() {
        let Some(r) = in_page(
            "watch",
            &later_page(APPS_CSS, ""),
            r##"const O = window.MutationObserver;
  let watching = 0;
  window.MutationObserver = class extends O { observe(...a) { watching = 1; return super.observe(...a); } disconnect() { watching = 0; return super.disconnect(); } };
  const out = { before: watching };
  $("#quick").click();
  await wait(() => $(".q-toast"));
  out.during = watching;
  out.gone = await wait(() => !$(".q-toasts"));
  out.after = watching;
  $("#m").showModal();
  await tick(200);
  out.nothingMoved = !$(".q-toasts") && !$("#m .q-notices");
  $("#note").click();
  out.inModal = await wait(() => $("#m").contains($(".q-toasts")));
  out.again = watching;
  out.notes = document.querySelectorAll(".q-toast").length;
  return out;"##,
        ) else {
            return;
        };
        let want = serde_json::json!({ "before": 0, "during": 1, "gone": true, "after": 0, "nothingMoved": true, "inModal": true, "again": 1, "notes": 1, "errors": [] });
        assert_eq!(r, want);
    }

    /// A browser with no popovers (Safari before 17) shows the notes as it did: in the host, and
    /// nothing fails.
    #[test]
    fn a_browser_with_no_popovers_shows_the_notes_in_the_host() {
        let Some(r) = in_page(
            "nopop",
            &later_page(APPS_CSS, ""),
            r##"delete HTMLElement.prototype.showPopover;
  $("#note").click();
  await wait(() => $(".q-toast"));
  await tick(120);
  const out = { home: $(".q-toasts").parentNode.id, text: text(".q-toast .q-message"), has: "showPopover" in $(".q-toasts") };
  $(".q-close").click();
  out.gone = await wait(() => !$(".q-toast"));
  return out;"##,
        ) else {
            return;
        };
        assert_eq!(r, serde_json::json!({ "home": "q-notices", "text": "Note 1", "has": false, "gone": true, "errors": [] }));
    }
}

mod watch {
    use super::*;

    /// Routes a page under `--watch` tells the test with: the page fetches `/ready` when it is
    /// set, and the test then saves the edit.
    const READY: &str = "let ready = false\nroute GET /ready {\n    ready = true\n    \"ok\"\n}\nroute GET /was-ready = ready\n";

    /// `src` served with `--watch` and `body` run at `/`; once the page has fetched `/ready`,
    /// `edited` is saved over the program. What the page gave back. None without Chrome.
    fn in_watch(name: &str, src: &str, edited: &str, body: &str) -> Option<serde_json::Value> {
        let app = App::new(name, &format!("{}{}", READY, src));
        checked(&app.0);
        let Some(chrome) = support::chrome() else {
            eprintln!("skipping: needs Chrome and Node 22 or later");
            return None;
        };
        static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let mut _server = support::Guard::new(
            Command::new(quillo())
                .arg("run")
                .arg(app.0.join("main.qwe"))
                .args(["--port", "0", "--watch"])
                .current_dir(&app.0)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let port = support::port_in_stderr(&mut _server.0, name, Instant::now() + Duration::from_secs(20));
        std::fs::write(app.0.join("t.js"), script(body)).unwrap();
        let run = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser/run.js");
        let (profile, t) = (app.0.join("profile"), app.0.join("t.js"));
        let page = std::thread::spawn(move || {
            Command::new("node")
                .env("QUILLO_PAGE_FOCUS", "1")
                .env("QUILLO_PAGE_CDP", "1")
                .arg(&run)
                .arg(&chrome)
                .arg(format!("http://127.0.0.1:{}/", port))
                .arg(profile)
                .arg("60000")
                .arg(t)
                .output()
                .expect("node")
        });
        let end = Instant::now() + Duration::from_secs(40);
        while support::send(port, "GET", "/was-ready", &[], "").body != "true" {
            assert!(Instant::now() < end && !page.is_finished(), "the page did not say it was ready");
            std::thread::sleep(Duration::from_millis(30));
        }
        std::fs::write(app.0.join("main.qwe"), format!("{}{}", READY, edited)).unwrap();
        let out = page.join().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        Some(serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{}: {}", e, String::from_utf8_lossy(&out.stdout))))
    }

    /// A page with a dialog: open as a modal from the start at `<App now={true}/>`.
    const PAGE: &str = r#"component App(now: bool) {
    state n = 0
    <main>
        <dialog id="m" style="width: 80vw; height: 80vh" @mount={(el) => { if now { el.showModal() } }}>
            <button id="b" onclick={() => { n += 1 }}>{n}</button>
        </dialog>
        <p id="v">one</p>
    </main>
}
"#;

    /// What the tests read of the box that says a save did not load: its × is on top when the
    /// point at its centre is the box (the × is in the box's shadow tree).
    const BOX: &str = r##"const box = await wait(() => $("quillo-error"), 30000);
  await tick(200);
  const x = box.shadowRoot.querySelector("button");
  const xOnTop = () => { const [px, py] = mid(x); return document.elementFromPoint(px, py) === box; };"##;

    // Q-1894: the box was behind a modal the page had open, and its × took no click.
    #[test]
    fn a_save_that_does_not_load_is_said_over_an_open_modal() {
        let src = format!("{}route GET / = <html><body><App now={{true}}/></body></html>\n", PAGE);
        let Some(r) = in_watch(
            "over",
            &src,
            &src.replace("{n}</button>", "{nope}</button>"),
            &r##"window.__kept = 1;
  await fetch("/ready");
  @BOX@
  const out = { inModal: $("#m").contains(box), open: box.matches(":popover-open"), xOnTop: xOnTop(), says: box.shadowRoot.querySelector("pre").textContent.includes("nope") };
  await press(x);
  out.closed = await wait(() => !$("quillo-error"));
  out.modalStays = $("#m").matches(":modal");
  out.kept = window.__kept === 1;
  return out;"##
                .replace("@BOX@", BOX),
        ) else {
            return;
        };
        let want = serde_json::json!({ "inModal": true, "open": true, "xOnTop": true, "says": true, "closed": true, "modalStays": true, "kept": true, "errors": [] });
        assert_eq!(r, want);
    }

    /// With no modal the box is the page's own, over any `z-index`; it goes into a modal that
    /// opens while it stands, and comes back out when that closes.
    #[test]
    fn the_box_follows_a_modal_that_opens_and_closes() {
        let src = format!(
            "{}route GET / = <html><body><div style=\"position: fixed; inset: 0; z-index: 2147483647; background: #eef\"></div><App now={{false}}/></body></html>\n",
            PAGE
        );
        let Some(r) = in_watch(
            "follows",
            &src,
            &src.replace("{n}</button>", "{nope}</button>"),
            &r##"await fetch("/ready");
  @BOX@
  const out = { home: box.parentNode.localName, open: box.matches(":popover-open"), xOnTop: xOnTop() };
  $("#m").showModal();
  out.wentIn = await wait(() => $("#m").contains(box) && box.matches(":popover-open"));
  await tick(150);
  out.xInModal = xOnTop();
  $("#m").close();
  out.cameOut = await wait(() => box.parentNode === document.documentElement && box.matches(":popover-open"));
  await tick(150);
  out.xAfter = xOnTop();
  // A modal taken out of the page while the box is in it: the box is not lost with it.
  $("#m").showModal();
  out.inAgain = await wait(() => $("#m").contains(box) && box.matches(":popover-open"));
  $("#m").remove();
  out.survived = await wait(() => box.parentNode === document.documentElement && box.matches(":popover-open"));
  await tick(150);
  out.xAtLast = xOnTop();
  await press(x);
  out.closed = await wait(() => !$("quillo-error"));
  return out;"##
                .replace("@BOX@", BOX),
        ) else {
            return;
        };
        let want = serde_json::json!({ "home": "html", "open": true, "xOnTop": true, "wentIn": true, "xInModal": true, "cameOut": true, "xAfter": true, "inAgain": true, "survived": true, "xAtLast": true, "closed": true,
            "errors": [] });
        assert_eq!(r, want);
    }

    // Q-1895: a save swapped into the page closed an open popover.
    #[test]
    fn a_save_keeps_an_open_popover_open_and_a_closed_one_closed() {
        let src = r#"component Menu() {
    state n = 0
    <nav>
        <button popovertarget="p">Menu</button>
        <div id="p" popover="manual"><button id="b" onclick={() => { n += 1 }}>{n}</button></div>
        <div id="q" popover>never opened</div>
        <p id="v">one</p>
    </nav>
}
route GET / = <html><body><Menu/></body></html>
"#;
        let Some(r) = in_watch(
            "popover",
            src,
            &src.replace(">one</p>", ">two</p>"),
            r##"window.__kept = 1;
  $("#p").showPopover();
  $("#b").click();
  await tick(60);
  await fetch("/ready");
  const out = { swapped: await wait(() => text("#v") === "two", 30000) };
  await tick(150);
  Object.assign(out, { open: $("#p").matches(":popover-open"), other: $("#q").matches(":popover-open"), state: text("#b"), kept: window.__kept === 1, onTop: onTop($("#b")) });
  return out;"##,
        ) else {
            return;
        };
        let want = serde_json::json!({ "swapped": true, "open": true, "other": false, "state": "1", "kept": true, "onTop": true, "errors": [] });
        assert_eq!(r, want);
    }
}
