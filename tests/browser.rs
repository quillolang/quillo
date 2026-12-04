//! Components in a real browser: headless Chrome loads tests/browser/app.qwe,
//! whose page script clicks, types and submits, then records what it saw.
//! Skipped when no Chrome is found (set QUILLO_CHROME to point at one).

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn chrome() -> Option<PathBuf> {
    support::chrome()
}

/// Serves `tests/browser/<app>`, loads it in headless Chrome (driven by
/// run.js over the DevTools protocol) and returns what the page script
/// recorded in `data-result`.
fn run_page(chrome: &Path, app: &str, port: u16) -> serde_json::Value {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    run_page_with(chrome, &dir.join(app), port, None)
}

/// Like `run_page`, for any program, with an optional test script that
/// run.js injects into the page.
fn run_page_with(chrome: &Path, app: &Path, port: u16, script: Option<&Path>) -> serde_json::Value {
    run_page_with_path(chrome, app, port, "/", script)
}

fn run_page_with_path(chrome: &Path, app: &Path, port: u16, path: &str, script: Option<&Path>) -> serde_json::Value {
    run_page_args(chrome, app, port, path, script, &[])
}

/// `quillo run app` with `args`, once it listens, and its port: on `port` 0 the one the system
/// picked, read from what it says; a port given, waited for and checked to be this server's.
fn serving(app: &Path, port: u16, args: &[&str]) -> (support::Guard, u16) {
    // QUILLO_TEST_BIN: another build's quillo, to tell a change's failure from one of the machine
    // (as tests/feedback61.rs; the sixteenth review of slice C, FEEDBACK88.md, Q-1380; branch
    // feedback86-89).
    let mut server = support::Guard::new(
        Command::new(std::env::var_os("QUILLO_TEST_BIN").unwrap_or_else(|| env!("CARGO_BIN_EXE_quillo").into()))
            .arg("run")
            .arg(app)
            .args(["--port", &port.to_string()])
            .args(args)
            .stdout(Stdio::null())
            .stderr(if port == 0 { Stdio::piped() } else { Stdio::null() })
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    if port == 0 {
        let port = support::port_in_stderr(&mut server.0, &app.display().to_string(), deadline);
        return (server, port);
    }
    while !support::listening(port) {
        assert!(Instant::now() < deadline, "server did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(support::listener_is(port, server.0.id()), "another process listens on {}", port);
    (server, port)
}

/// Like `run_page_with_path`, with options for the server. `port` 0 (as every test here gives
/// it): the system picks the port and the server says which, where a port picked here could be
/// taken by another process first (a shown bug in the tests; branch security).
fn run_page_args(chrome: &Path, app: &Path, port: u16, path: &str, script: Option<&Path>, args: &[&str]) -> serde_json::Value {
    // One Chrome at a time: several at once overload small CI machines.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let (server, port) = serving(app, port, args);
    let profile = std::env::temp_dir().join(format!("quillo-chrome-{}-{}", std::process::id(), port));
    let out = Command::new("node")
        .arg(dir.join("run.js"))
        .arg(chrome)
        .arg(format!("http://127.0.0.1:{}{}", port, path))
        .arg(&profile)
        // Generous: CI machines can be several times slower than a laptop.
        .arg("60000")
        .args(script)
        .output()
        .expect("node");
    drop(server);
    let _ = std::fs::remove_dir_all(&profile);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{}: {}", e, String::from_utf8_lossy(&out.stdout)))
}

/// Node 22 or later (run.js uses its built-in WebSocket).

fn node_available() -> bool {
    Command::new("node")
        .args(["-e", "process.exit(typeof WebSocket === 'function' ? 0 : 1)"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[test]
fn live_state_follows_changes_made_elsewhere() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let result = run_page(&chrome, "live.qwe", 0);
    let want = serde_json::json!({
        "before": ["first"],
        "noteArrived": true,
        "after": ["first", "from elsewhere"],
        "hitsArrived": true,
        "hits": "2",
        "note": "first",
        "noteFollowsId": true,
        "errors": []
    });
    assert_eq!(result, want);
}

#[test]
fn components_hydrate_react_and_call_the_server() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let result = run_page(&chrome, "app.qwe", 0);
    let want = serde_json::json!({
        "count": "7",
        "nestedStart": "1",
        "draftShown": "1 items, draft: second",
        "saved": true,
        "items": ["first", "second"],
        "inputCleared": "",
        "sameInput": true,
        "nestedAfter": "1",
        "errors": [],
        "waiting": []
    });
    assert_eq!(result, want);
}

/// tests/programs/scroll.qwe: 100,000 rows, loaded 200 at a time, with only the
/// visible rows and a buffer of 5 on each side in the page.
#[test]
fn infinite_scroll_renders_only_a_window_of_rows() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let r = run_page_with(
        &chrome,
        &root.join("tests/programs/scroll.qwe"),
        0,
        Some(&root.join("tests/browser/scroll.js")),
    );
    assert_eq!(r["errors"], serde_json::json!([]), "{}", r);
    assert_eq!(r["start"], serde_json::json!({ "rows": 20, "loaded": 200, "ids": [1, 20] }));
    assert_eq!(r["atRow100"]["ids"], serde_json::json!([96, 120]));
    assert_eq!(r["atRow100"]["rows"], 25);
    assert_eq!(r["loadedMore"], true);
    assert!(r["deep"]["loaded"].as_u64().unwrap() > 1000, "{}", r);
    assert_eq!(r["mostRowsAtOnce"], 25, "{}", r);
    assert_eq!(r["afterFailure"], serde_json::json!({ "failed": true, "stuckLoading": false }), "{}", r);
    assert_eq!(r["recovered"], true, "{}", r);
}

/// Components inside components: callbacks from child to parent, HTML
/// props (named slots), `children`, and each component's own state.
#[test]
fn components_compose() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("compose.qwe"), 0, Some(&dir.join("compose.js")));
    let want = serde_json::json!({
        "counts": ["2", "4"],
        "total": "Last change: 2",
        "log": ["apples 1", "apples 2"],
        "header": "<b>Details</b>",
        "closed": true,
        "reopened": "Last change: 2",
        "errors": []
    });
    assert_eq!(r, want);
}

/// Keyed rows moved, removed and inserted in place (the rows kept are the
/// same elements), classes and content switching, handlers innermost first,
/// and rows that follow what they read.
#[test]
fn keyed_lists_move_only_what_changed() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("lists.qwe"), 0, Some(&dir.join("lists.js")));
    let want = serde_json::json!({
        "swapped": ["item 5, item 2, item 3, item 4, item 1, item 6", [], true],
        "swapMoves": [2, 2],
        "removed": ["item 5, item 2, item 4, item 1, item 6", [], true],
        "removeMoves": [0, 1],
        "inserted": ["item 5, item 10, item 2, item 4, item 1, item 6", ["item 10"], true],
        "reversed": ["item 6, item 1, item 4, item 2, item 10, item 5", ["item 10"], true],
        "picked": ["", "picked", "", "", "", ""],
        "clicks": "row 1,list",
        "rich": ["<b>item 6</b>", "<b>item 1</b>"],
        "plain": ["item 6", "item 1"],
        "clicksAfter": "row 1,list,x:row 6,list",
        "errors": []
    });
    assert_eq!(r, want);
}

/// SVG inside other markup: what a component draws is SVG's, also what
/// loops and conditions add later; a <foreignObject> holds HTML again.
#[test]
fn svg_inside_html_draws() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("svg.qwe"), 0, Some(&dir.join("svg.js")));
    let want = serde_json::json!({ "svg": true, "allSvg": true, "rects": 4, "circle": true, "html": true, "cls": "on", "drawn": true, "errors": [] });
    assert_eq!(r, want);
}

/// A component that is a table's row or a select's option stays where it
/// is written (its root element is its island), and a number is written by
/// the server as the browser writes it: the page is taken up, not made again.
#[test]
fn table_rows_and_numbers_are_taken_up_as_written() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("tables.qwe"), 0, Some(&dir.join("tables.js")));
    let want = serde_json::json!({
        "server": { "top": ["aoff", "boff"], "sheet": ["xoff", "yoff"], "options": ["one", "two"], "score": "8 days, 80400000000000000000000 0" },
        "after": { "top": ["aoff", "bon"], "sheet": ["xon", "yoff", "zon"], "score": "8 days, 80400000000000000000000 1" },
        "wrapped": 0,
        "rows": 3,
        "remade": 0,
        "errors": [],
    });
    assert_eq!(r, want);
}

/// `http.*` from a component goes from the page, to another site that
/// allows it (CORS), and not to one that does not; a chosen file is sent as
/// it is. A variable named PUBLIC_... is written into the page.
#[test]
fn components_call_other_sites_from_the_page() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    std::env::set_var("PUBLIC_QUILLO_TEST_TOKEN", "pk_test_123");
    let r = run_page_with(&chrome, &dir.join("remote.qwe"), 0, Some(&dir.join("remote.js")));
    let want = serde_json::json!({
        "got": [200, true, { "from": "elsewhere", "n": 2 }],
        "refused": true,
        "sent": { "size": 11, "type": "text/plain", "text": "hello, file" },
        "token": "pk_test_123",
        "errors": [],
    });
    assert_eq!(r, want);
}

/// Attributes a component takes from data: a spread cannot add handlers,
/// whatever the key's case or `bind:`, nor replace an attribute written
/// out; a sandboxed frame's page follows the state; an SVG animation of an
/// href is given no javascript: URL.
#[test]
fn spread_attributes_from_data_stay_attributes() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("attrs.qwe"), 0, Some(&dir.join("attrs.js")));
    let want = serde_json::json!({
        "form": ["/login", "post"],
        "formAttrs": ["action", "href", "id", "method", "title"],
        "link": ["/ok", "window.clicked = 1", "kept"],
        "linkAttrs": ["action", "href", "id", "method", "onclick", "title"],
        "frame": "<p>second</p>",
        "anim": ["about:blank#blocked", "about:blank#blocked"],
        "ran": 0,
        "errors": []
    });
    assert_eq!(r, want);
}

/// `bind:value` with `@input`, and `bind:checked` with `@change`, on one
/// input in either order: the binding sets the state and the handler then
/// runs with it (FEEDBACK14.md, Q-094; branch feedback14-fixes).
#[test]
fn a_binding_and_a_handler_on_one_input_both_run() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("binds.qwe"), 0, Some(&dir.join("binds.js")));
    let want = serde_json::json!({ "text": "20000|asked about 20000|Ana|Ana|on|yes", "cleared": "", "errors": [] });
    assert_eq!(r, want);
}

/// `x={state}` on what a person changes (a text, a box, a choice, <details> and <dialog>, a
/// player's sound, place and speed) with nothing else setting it is two-way, both ways; a
/// handler of its own, `readonly` or a value that is not a state keeps it one way;
/// `onclick={...}` is `@click` (branch feedback40-43).
#[test]
fn an_input_held_to_a_state_and_nothing_else_is_two_way() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("implied.qwe"), 0, Some(&dir.join("implied.js")));
    let want = serde_json::json!({
        // qty, a number input: 3 typed is the number 3 (4 shown), not the text "3" ("31").
        "person": "Ana|on|whole|s|ABC|kept|2|open|closed|quiet|0.25|2|0.5|4",
        // The transform's own handler wins. `readonly`: a person cannot type there; a script
        // setting it changes the element only, and the state stays "kept" (the text above). An
        // input showing a `let` keeps what is typed, as before (nothing holds it, nothing reads it).
        "inputs": ["Ana", "ABC", "changed", "typed", false, "3"],
        "program": "Ana|on|whole|s|ABC|kept|2|open|closed|quiet|0.5|1.5|0.5|4",
        "player": [0.5, 1.5, true],
        "wild": [1, 0.0625],
        "errors": [],
    });
    assert_eq!(r, want);
}

/// A page loads its components' code when it is needed: not before someone
/// reaches for one (what they typed and clicked meanwhile is kept), and at
/// once for one that runs by itself. It resumes on the server's HTML: the
/// same elements, not made again.
#[test]
fn islands_load_their_code_when_it_is_needed() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("lazy.qwe"), 0, Some(&dir.join("lazy.js")));
    let want = serde_json::json!({ "idleLoads": false, "loadedOnFocus": true, "echo": "Ada", "clicked": "Go 1", "value": "Ada",
        "sameNodes": true, "remade": 0, "errors": [] });
    assert_eq!(r, want);
    let r = run_page_with_path(&chrome, &dir.join("lazy.qwe"), 0, "/clock", Some(&dir.join("lazy.js")));
    assert_eq!(r, serde_json::json!({ "clockRuns": true, "errors": [] }));
}

/// Mouse and pointer events made in a component before the page's code came
/// are kept, in order, and done again once it runs as they were made: where,
/// with which buttons and keys, and how many clicks. A click waits (a
/// checkbox is ticked then); a touch press whose finger is gone may still
/// capture its pointer (branch early-events).
#[test]
fn mouse_events_before_the_code_comes_are_done_again_as_made() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("early.qwe"), 0, Some(&dir.join("early.js")));
    let want = serde_json::json!({
        "before": false,
        "kept": 9,
        "boxWaits": false,
        "heard": "pointerdown touch; mousedown; pointerup; click 31 true 1; click 31 false 2; dblclick; contextmenu; auxclick 1; change true",
        "box": true,
        "errors": []
    });
    assert_eq!(r, want);
}

/// `ask` waits for an answer in a dialog on the page (a dangerous question
/// starting on "Cancel", Escape saying no); `notify` shows a note that goes.
#[test]
fn ask_waits_for_an_answer_and_notify_goes_by_itself() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("notices.qwe"), 0, Some(&dir.join("notices.js")));
    let want = serde_json::json!({ "dialog": "alertdialog", "title": "Delete", "focus": "q-cancel", "waits": "3", "after": "2", "gone": true,
        "toast": "Deleted", "toastGone": true, "escaped": "2", "focusBack": "del", "errors": [] });
    assert_eq!(r, want);
}

/// `highlight` colours code the same in the browser (as an editor types) as
/// on the server (posts' code blocks), for every language it knows.
#[test]
fn highlight_is_the_same_on_both_sides() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("highlight.qwe"), 0, Some(&dir.join("highlight.js")));
    let want = serde_json::json!({ "samples": 11, "same": true, "differ": [], "coloured": 10, "errors": [] });
    assert_eq!(r, want);
}

/// Components with the page's JavaScript: `@mount` and its cleanup, `js`
/// and `js_new`, and methods of a library's objects.
#[test]
fn components_call_the_pages_javascript() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("interop.qwe"), 0, Some(&dir.join("interop.js")));
    let want = serde_json::json!({
        "mounted": ["gauge 1", 1],
        "called": ["gauge 2", "4"],
        "again": ["gauge 3", 1],
        "removed": [false, ["gauge"]],
        "back": ["gauge 3", 2],
        "errors": []
    });
    assert_eq!(r, want);
}

/// Libraries by name (`use Gauge from libs-lib.js`; branch js-libraries): the
/// script loaded before the bundle, `Gauge.new`, `lib.double`, `lib.version`,
/// and what a wrong one says.
#[test]
fn components_use_libraries_by_name() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("libs.qwe"), 0, Some(&dir.join("libs.js")));
    // One script for both names, before the runtime and the bundle. Calling the
    // class without `.new` stops the handler, saying how to make one.
    // The wrong name's error value, shown, shows nothing and is said in the console (FEEDBACK81.md,
    // Q-1272, decided; branch feedback72-81): the page read `err("js_new: gauge is not defined ...")`.
    let near: String = "an error no statement took, shown in <Widget> as nothing: js_new: gauge is not defined on this page (did you mean Gauge?)".chars().take(120).collect();
    let want = serde_json::json!({
        "loaded": ["libs-lib.js", "_quillo", "_quillo"],
        "mounted": ["gauge 1", 1, "1.2.3"],
        "called": ["gauge 2", "4"],
        "near": "",
        "cls": "",
        "errors": [near, "Gauge is a class: make one with Gauge.new(...) (or js_new(\"Gauge\", ...))"]
    });
    assert_eq!(r, want);
}

/// ES modules by name (`use add with module from ...`; branch library-hints): what
/// they export is in the runtime and not on the page, a page waits for them, even a
/// slow one, and one that fails says so where its name is used.
#[test]
fn components_use_modules_by_name() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("modules.qwe"), 0, Some(&dir.join("modules.js")));
    let want = serde_json::json!({
        "early": false,
        "made": "3 4 8 hello ann 2.0.0 5 hello bo 10 2.0.0 late",
        "clicks": "1",
        "page": [],
        "add": "the page's",
        "scripts": ["_quillo", "_quillo"],
        "links": ["/modules-lib.js"],
        "nothing": "err(\"nothing: /modules-lib.js has no export `nothing`\")",
        "gone": "err(\"gone: /modules-missing.js did not load",
        "errors": []
    });
    assert_eq!(r, want);
}

/// The ways around the checks on the page's functions, tried in a real
/// page: none runs its text, and ordinary calls still work.
#[test]
fn the_ways_around_the_pages_checks_do_not_run_text() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("guard.qwe"), 0, Some(&dir.join("guard.js")));
    let want = serde_json::json!({
        "reflect": "refused",
        "parse": "refused",
        "adopt": "refused",
        "script": "refused",
        "svgscript": "refused",
        "setter": "refused",
        "wrapped": "refused",
        "target": "<b>made</b>",
        "pwned": null
    });
    assert_eq!(r, want);
}

/// Fine-grained updates: a component's code runs once; changing one row's
/// text changes that text and nothing else; a child does not run again when
/// its parent's other state changes; setting the same value does nothing.
#[test]
fn changes_touch_only_what_shows_them() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("fine.qwe"), 0, Some(&dir.join("fine.js")));
    let want = serde_json::json!({
        "start": { "parent": 1, "child": 1 },
        "edit": ["characterData"],
        "rows": ["a", "B", "c"],
        "sameRows": true,
        "childOnOther": [],
        "other": "1",
        "same": [],
        "label": ["characterData"],
        "child": "y",
        "runs": { "parent": 1, "child": 1 },
        "remade": 0,
        "errors": []
    });
    assert_eq!(r, want);
}

/// navigate() where nothing follows url() loads the page it names.
#[test]
fn navigate_without_a_single_page_app_loads_the_page() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("goto.qwe"), 0, Some(&dir.join("goto.js")));
    let want = serde_json::json!({ "path": "/results", "query": { "q": "rust & go", "page": "2" }, "reloaded": true, "errors": [] });
    assert_eq!(r, want);
}

/// A component sets fields of the page's objects: an element it kept from
/// @mount, and an event's element (`e.value = ""`), but not innerHTML.
#[test]
fn a_component_sets_fields_of_the_pages_objects() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("fields.qwe"), 0, Some(&dir.join("fields.js")));
    assert_eq!((&r["mounted"], &r["cleared"], &r["by_event"], &r["added"], &r["bad"]), (&"mounted".into(), &"".into(), &"".into(), &"51".into(), &"".into()), "{}", r);
    let errors = r["errors"].as_array().unwrap();
    assert!(errors.len() == 1 && errors[0].as_str().unwrap().contains("`innerHTML` is not set from Quillo code"), "{}", r);
}

/// A link to a route that writes, pointed at (so prefetched, and refused)
/// and then clicked, loads the page: Chrome's speculation rules keep a 2xx
/// prefetch for the click, and a 204 kept that way left the browser where
/// it was.
#[test]
fn a_refused_prefetch_does_not_stop_the_click() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("refused.qwe"), 0, Some(&dir.join("refused.js")));
    assert_eq!(r, serde_json::json!({ "path": "/thread", "views": 1 }));
}

/// On a page that reads url(), a spot on the page (`#target`) is gone to as
/// the browser goes there: scrolled into view and :target, with url().hash
/// following. From a link, from navigate("#target"), and from navigate() to
/// another page, once that page shows the spot.
#[test]
fn spots_on_a_page_are_gone_to_as_the_browser_would() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("hash.qwe"), 0, Some(&dir.join("hash.js")));
    let want = serde_json::json!({
        "link": { "at": true, "target": "target", "note": "/#target" },
        "back": { "hash": "", "note": "/#" },
        "same": { "at": true, "target": "target", "note": "/#target" },
        "other": { "at": true, "target": "deep", "note": "/other#deep" },
        "kept": true,
        "errors": []
    });
    assert_eq!(r, want);
}

/// markdown() in a component shows what the server makes of the text, as
/// it is typed.
#[test]
fn markdown_in_a_component_is_the_servers() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("markdown.qwe"), 0, Some(&dir.join("markdown.js")));
    assert_eq!(r["first"], "<p><strong>hi</strong> &lt;b&gt;x&lt;/b&gt;</p>\n", "{}", r);
    assert_eq!(r["same"], serde_json::json!([true, true, true, true]), "{}", r);
    let errors = r["errors"].as_array().unwrap();
    assert!(errors.len() == 1 && errors[0].as_str().unwrap().contains("`markdown` expects options as a map, got int"), "{}", r);
}

/// `cond && <markup>` keeps its elements while `cond` stays true: an input
/// in it keeps its focus and text as the page updates (FEEDBACK4.md, Q-041;
/// branch bank-fixes).
#[test]
fn and_in_markup_keeps_its_elements() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("and_markup.qwe"), 0, Some(&dir.join("and_markup.js")));
    assert_eq!(
        r,
        serde_json::json!({ "same": true, "focused": true, "value": "Grace", "typed": "Grace", "ticked": true, "closed": true, "errors": [] })
    );
}

/// A component's or view's `style` is its own: two that style `.title`
/// style only their own, the page's `.title` neither, and a component the
/// browser makes later has its style too, from the page's sheet
/// (FEEDBACK8.md, Q-067 and Q-068; branch feedback8-fixes).
#[test]
fn styles_are_their_components_own() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("styles.qwe"), 0, Some(&dir.join("styles.js")));
    assert_eq!(
        r,
        serde_json::json!({
            "server": ["rgb(200, 0, 0)", "rgb(0, 0, 200)", "rgb(0, 0, 0)", "rgb(0, 0, 0)"],
            "browser": ["rgb(0, 128, 0)", "700"],
            "sheets": ["/_quillo/s/H.css"],
            "errors": [],
            "remade": 0,
        })
    );
}

/// A textarea's text between its tags follows state once someone has typed
/// in it, and a text that never changes leaves what was typed alone.
#[test]
fn a_textarea_follows_the_text_between_its_tags() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("textarea.qwe"), 0, Some(&dir.join("textarea.js")));
    assert_eq!(
        r,
        serde_json::json!({
            "first": ["first", "from the server"],
            "typed": ["typed", "typed too"],
            "reset": ["reset", "typed too"],
            "errors": [],
            "remade": 0,
        })
    );
}

/// Links pointed at are prefetched: the page they lead to, slow to make, is
/// there when the link is followed.
#[test]
fn a_link_pointed_at_is_there_when_followed() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("prefetch.qwe"), 0, Some(&dir.join("prefetch.js")));
    assert_eq!(r, serde_json::json!({ "fast": true, "kept": true, "errors": [] }));
}

/// A link in a component pointed at: its page's state is there when it is followed, with
/// no `null` first and nothing asked for; never for a component already on the page, and
/// not after a call may have changed it (FEEDBACK22.md, Q-180; branch feedback22-fixes).
#[test]
fn a_link_in_a_component_pointed_at_starts_with_its_state() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("ahead.qwe"), 0, Some(&dir.join("ahead.js")));
    assert_eq!(r, serde_json::json!({
        "errors": [],
        "fetched": 1,
        "at_once": "2",
        "then": "2",
        "asked_for_items": 0,
        "both": ["stays", "made after"],
        "said": "touched",
        "after_a_call": "nothing yet",
        "after_a_call_then": "fresh",
        "not_ahead": 0,
    }));
}

/// Two clicks on a function marked `idempotent` are one call (FEEDBACK24.md, Q-196; branch
/// feedback24-fixes).
#[test]
fn two_clicks_on_an_idempotent_call_are_one() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("once.qwe"), 0, Some(&dir.join("once.js")));
    assert_eq!(r, serde_json::json!({
        "errors": [],
        "form": [1, "1"],
        "said": "form",
        "click": [2, "2"],
        "again": [3, "3"],
        "helper": [1, "4"],
        "plain": [2, "6"],
    }));
}

/// A page refused a place waits as it is told and says so (FEEDBACK24.md, Q-189; branch
/// feedback24-fixes).
#[test]
fn a_page_refused_live_data_waits_and_says_so() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("live_refused.qwe"), 0, Some(&dir.join("live_refused.js")));
    assert_eq!(r, serde_json::json!({
        "errors": [],
        "told_once": 1,
        "asked_at_most_five_times": true,
        "waits_as_told": true,
        "all_different": true,
    }));
}

/// `live({ every })` holds a loader to a gap, and still ends with the last change
/// (FEEDBACK24.md, Q-190; branch feedback24-fixes).
#[test]
fn a_loader_with_a_gap_refreshes_no_oftener() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("gap.qwe"), 0, Some(&dir.join("gap.js")));
    assert_eq!(r, serde_json::json!({ "errors": [], "refreshes_few": true, "ended_with_the_last": "10" }));
}

/// What differed between the server and the browser, and what stopped a page
/// (FEEDBACK25.md; branch feedback26-fixes).
#[test]
fn the_server_and_the_browser_agree() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("sides.qwe"), 0, Some(&dir.join("sides.js")));
    assert_eq!(r["differ"], serde_json::json!([]), "{}", r);
    assert_eq!(r["errors"], serde_json::json!([]), "{}", r);
    let v = &r["values"];
    assert_eq!(v["computed"], "12000000000000001", "{}", r);
    assert_eq!(v["last_digit"], 1);
    assert_eq!(v["huge"], "1000000000000000000000");
    assert_eq!(v["json_int"], "9007199254740993");
    assert_eq!(v["constructor"], 1);
    assert_eq!(v["local_fn"], 3);
    assert_eq!(v["sorted"], serde_json::json!([11, 12, 21]));
    for k in ["guard_dec", "guard_date", "guard_pattern", "guard_zone"] {
        assert_eq!(v[k], "caught", "{}", k);
    }
    assert_eq!(v["valid_zone"], serde_json::json!([true, false, true, false]));
    assert_eq!(v["valid_pattern"], serde_json::json!([true, false]));
    for k in ["filtered", "found", "any_of", "all_of", "counted", "message"] {
        assert_eq!(v[k], true, "{}", k);
    }
    assert_eq!(r["inner_gone"], true);
    assert_eq!(r["typed"], "hello");
    assert_eq!(r["field"], "hello");
    assert_eq!(r["cr"], 4);
}

/// Where Quillo meets the page: what compares, what waits, what a handler set by hand, and
/// the rows and timers around it (FEEDBACK28.md; branch feedback29-fixes).
#[test]
fn a_2xx_its_server_did_not_send_is_an_error_not_null() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("rpc_no_answer.qwe"), 0, Some(&dir.join("rpc_no_answer.js")));
    assert_eq!(r["first"], "value: real", "{}", r);
    let no = "err: server fn `question` answered something that is not its answer";
    for (k, tail) in [
        ("html", "(text/html; charset=utf-8, 20 characters)"),
        ("empty", "(no type, 0 characters)"),
        ("json_null", "(application/json, 4 characters)"),
        ("list", "(application/json, 3 characters)"),
        ("number", "(application/json, 2 characters)"),
        ("other", "(application/json, 7 characters)"),
        ("cut", "(application/json, 0 characters)"),
    ] {
        assert_eq!(r["seen"][k], format!("{} {}", no, tail), "{}: {}", k, r);
    }
    // An answer whose mark a proxy dropped, and what the server marks, are answers.
    assert_eq!(r["seen"]["ok_null"], "value: null", "{}", r);
    assert_eq!(r["seen"]["ok_text"], "value: x", "{}", r);
    assert_eq!(r["seen"]["marked"], "value: null", "{}", r);
    // The server's own, through the real server.
    assert_eq!(r["real"], "value: real", "{}", r);
    assert_eq!(r["nothing"], "value: null", "{}", r);
    assert_eq!(r["refused"], "err: no", "{}", r);
    for k in ["made", "early", "record", "blank"] {
        assert_eq!(r[k], "value: null", "{}: {}", k, r);
    }
    // A server fn's redirect is an error value that says so, not followed (FEEDBACK88.md, Q-1381;
    // branch feedback86-89: it was followed, and its page was not the call's answer).
    assert_eq!(r["moved"], "err: a server fn cannot redirect: return a value and navigate", "{}", r);
    // Cut short, it may have run: the same key goes again, and a new one after it is answered.
    assert_eq!(r["paid"], "value: me", "{}", r);
    assert_eq!(r["keys"][0], r["keys"][1], "{}", r);
    assert_ne!(r["keys"][1], r["keys"][2], "{}", r);
    // Every way out of a server fn says it is the server's.
    for k in ["ok", "err", "respond", "reply", "empty", "none", "live", "replayed"] {
        assert_eq!(r["marks"][k], "1", "{}: {}", k, r);
    }
    assert_eq!(r["marks"]["page"], serde_json::Value::Null, "a page is not marked: {}", r);
}

#[test]
fn a_files_style_reaches_a_component_first_shown_in_the_browser() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("file_style_late.qwe"), 0, Some(&dir.join("file_style_late.js")));
    assert_eq!(r["errors"], serde_json::json!([]), "{}", r);
    assert_eq!(r["badge"], "rgb(1, 2, 3)", "no style of its own: {}", r);
    assert_eq!(r["own"], "rgb(4, 5, 6)", "the file's, beside its own: {}", r);
    assert_eq!(r["mine"], "rgb(7, 8, 9)", "its own: {}", r);
}

#[test]
fn a_frame_or_player_with_a_listener_still_hears_its_load() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("src_heard.qwe"), 0, Some(&dir.join("src_heard.js")));
    assert_eq!(r["errors"], serde_json::json!([]), "{}", r);
    assert_eq!(r["after"], "1", "the listener written after src: {}", r);
    assert_eq!(r["before"], "1", "the listener written before src: {}", r);
}

#[test]
fn a_src_the_page_already_says_is_not_asked_for_again() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("src_once.qwe"), 0, Some(&dir.join("src_once.js")));
    assert_eq!(r["errors"], serde_json::json!([]), "{}", r);
    for k in ["lit", "held", "state", "tpl0", "pic", "row", "film"] {
        assert_eq!(r["seen"][k], 1, "{} on load: {}", k, r);
    }
    // A change still asks, once, and what differs from the page is still written.
    assert_ne!(r["clicked"], "0", "{}", r);
    assert_eq!(r["seen"]["tpl1"], 1, "{}", r);
    assert_eq!(r["tpl"], "/inner/tpl1", "{}", r);
    assert_eq!(r["seen"]["odd"], 2, "the server's value, then the browser's: {}", r);
}

#[test]
fn the_seam_with_the_page_holds() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("seam.qwe"), 0, Some(&dir.join("seam.js")));
    assert_eq!(r["errors"], serde_json::json!([]), "{}", r);
    assert_eq!(r["same"], "false true true 1 false false true true", "{}", r);
    assert_eq!(r["prop"], "str a!", "{}", r);
    assert_eq!(r["prop_plain"], "str b?", "{}", r);
    assert_eq!(r["late"], serde_json::json!(["", "stopped"]), "{}", r);
    assert_eq!(r["has"], serde_json::json!([true, true, false, true, false, [1, 2], ["a"], null]), "{}", r);
    assert_eq!(r["hand"], serde_json::json!(["translateX(5px)", true]), "{}", r);
    assert_eq!(r["same_text"], serde_json::json!(["translateX(5px)", true]), "{}", r);
    assert_eq!(r["new_text"], serde_json::json!(["translateX(5px)", "1", "red", true]), "{}", r);
    assert_eq!(r["flip"], serde_json::json!([true, false, true, "translateX(5px)"]), "{}", r);
    assert_eq!(r["muted"], serde_json::json!([true, false, true]), "{}", r);
    assert_eq!(r["closed_stays"], false, "{}", r);
    assert_eq!(r["empty_after_flip"], serde_json::json!([]), "{}", r);
    assert_eq!(r["fill"], serde_json::json!(["off"]), "{}", r);
    assert_eq!(r["flip_twice"], serde_json::json!([]), "{}", r);
    assert_eq!(r["cursor"], serde_json::json!([5, 2, 0, 3, 0, 2, "😀 @an"]), "{}", r);
    assert_eq!(r["after"], "ran", "{}", r);
    assert_eq!(r["tick"], "there", "{}", r);
    assert_eq!(r["gone"], "", "{}", r);
    assert_eq!(r["waits"], "done", "{}", r);
    assert_eq!(r["then"], "then null", "{}", r);
    assert_eq!(r["kept"], "made, went on", "{}", r);
    assert_eq!(r["bare"], "none", "{}", r);
    assert_eq!(r["ticks"], serde_json::json!([true, 0]), "{}", r);
}

/// A prerender runs nothing until it is shown, and then runs as any page (FEEDBACK22.md,
/// Q-178; branch feedback22-fixes).
#[test]
fn a_prerendered_page_starts_when_it_is_shown() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("prerender.qwe"), 0, Some(&dir.join("prerender.js")));
    assert_eq!(r, serde_json::json!({
        "held": { "text": "not yet", "calls": 0 },
        "shown": { "text": "ran", "calls": 1 },
        "errors": [],
    }));
}

/// A component's translations: the server's locale and text, then the same
/// plural rules in the browser.
#[test]
fn components_translate_in_the_browser() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with_path(&chrome, &dir.join("i18n.qwe"), 0, "/?lang=ru", Some(&dir.join("i18n.js")));
    let want = serde_json::json!({
        "seen": ["1 товар", "2 товара", "3 товара", "4 товара", "5 товаров"],
        "button": "Добавить",
        "locale": "ru",
        "errors": []
    });
    assert_eq!(r, want);
}

/// Composition where the fast paths are: a layout with named slots, views
/// with children around keyed loops, components keeping their state in
/// kept rows, nested loops, spread attributes and SVG.
#[test]
fn composition_survives_kept_rows() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("slots.qwe"), 0, Some(&dir.join("slots.js")));
    let want = serde_json::json!({
        "layout": ["Groups", "<a href=\"/about\">About</a>"],
        "start": [
            { "title": "fruit", "footer": "<em>2 items</em>", "open": "tallies open", "tallies": ["apple=0/1", "pear=0/3"], "badges": ["1", "3!"], "radii": ["1", "3"] },
            { "title": "veg", "footer": "<em>1 items</em>", "open": "tallies", "tallies": ["leek=0/2"], "badges": ["2"], "radii": ["2"] }
        ],
        "after": [
            { "title": "fruits", "footer": "<em>2 items</em>", "open": "tallies", "tallies": ["apple=0/3", "pear=2/3"], "badges": ["3!", "3!"], "radii": ["3", "3"] },
            { "title": "veg", "footer": "<em>2 items</em>", "open": "tallies open", "tallies": ["leek=0/2", "kale=0/1"], "badges": ["2", "1"], "radii": ["2", "1"] }
        ],
        "summary": ["fruits=0", "veg=1"],
        "samePear": true,
        "shared": [["apple=0/3", "pear=2/3"], ["apple=0/3", "pear=0/3"]],
        "sharedAfter": [[["apple=0/5", "pear=3/3"], ["5!", "3!"]], [["apple=1/5", "pear=0/3"], ["5!", "3!"]]],
        "unshared": [[["apple=0/5"], ["5!"]], [["leek=0/2"], ["2"]]],
        "spread": ["extra", "1"],
        "svg": "http://www.w3.org/2000/svg",
        "errors": []
    });
    assert_eq!(r, want);
}

/// tests/programs/compose.qwe, clicked through.
#[test]
fn composition_example_works() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let r = run_page_with(
        &chrome,
        &root.join("tests/programs/compose.qwe"),
        0,
        Some(&root.join("tests/browser/compose-example.js")),
    );
    let want = serde_json::json!({
        "counts": ["2", "2", "0", "10"],
        "sum": "4",
        "log": ["Crates → 10", "Pears → 2", "Apples → 2", "Apples → 1"],
        "header": "▾ Recent changes (4)",
        "collapsed": true,
        "errors": []
    });
    assert_eq!(r, want);
}

/// tests/programs/layout.qwe: a JSON-described page, edited live in the browser.
#[test]
fn json_layout_renders_and_follows_edits() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let r = run_page_with(
        &chrome,
        &root.join("tests/programs/layout.qwe"),
        0,
        Some(&root.join("tests/browser/layout.js")),
    );
    let want = serde_json::json!({
        "serverTextarea": true,
        "stats": ["128", "4", "3021"],
        "trendClass": "stat up",
        "link": { "href": "#restock", "cls": "button", "title": "Order more", "text": "Restock" },
        "unknown": "Unknown block “chart”",
        "counter": "10",
        "afterEdit": ["Orders ▲", "Returns ▼", "Visitors", "Refunds ▼"],
        "error": true,
        "replaced": "OnlyHi",
        "errors": []
    });
    assert_eq!(r, want);
}

/// tests/programs/spa.qwe: links, Back and Forward change pages without reloads,
/// and state (the cart) survives.
#[test]
fn single_page_app_navigates_without_reloading() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let r = run_page_with(
        &chrome,
        &root.join("tests/programs/spa.qwe"),
        0,
        Some(&root.join("tests/browser/spa.js")),
    );
    let want = serde_json::json!({
        "start": ["/", "Welcome"],
        "products": ["/products", "Products", "Products"],
        "product": ["/products/2", "Notebook"],
        "cart": "Cart: 2 (€24)",
        "back": ["/products", "Products"],
        "forward": ["/products/2", "Notebook"],
        "about": ["/about", "About"],
        "cartKept": "2",
        "missing": ["/products/99", "Not found"],
        "noReload": true,
        "errors": []
    });
    assert_eq!(r, want);
}

/// tests/programs/index.qwe mounts every example; the SPA works under /spa.
#[test]
fn mounted_single_page_app_stays_under_its_prefix() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let r = run_page_with_path(
        &chrome,
        &root.join("tests/programs/index.qwe"),
        0,
        "/spa",
        Some(&root.join("tests/browser/mounted.js")),
    );
    let want = serde_json::json!({
        "list": ["/spa/products", "Products"],
        "product": ["/spa/products/2", "Notebook"],
        "cart": "1",
        "back": "/spa/products",
        "noReload": true,
        "errors": []
    });
    assert_eq!(r, want);
}

/// tests/programs/index.qwe: tabs switch examples without reloading the page.
#[test]
fn example_gallery_tabs_switch_without_reloading() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let r = run_page_with_path(&chrome, &root.join("tests/programs/index.qwe"), 0, "/", Some(&root.join("tests/browser/gallery.js")));
    let want = serde_json::json!({
        "start": ["/", "Todo", "/todo"],
        "shop": ["/?ex=spa", "Shop", "/spa"],
        "layout": ["/?ex=layout", "JSON layout", "/layout"],
        "about": "A page described as JSON, with a live editor.",
        "back": ["/?ex=spa", "Shop", "/spa"],
        "external": "_blank",
        "noReload": true,
        "errors": []
    });
    assert_eq!(r, want);
}

/// tests/programs/spa.qwe: stock is live data; the cart reserves and returns it.
#[test]
fn shop_stock_updates_live_and_the_cart_reserves_it() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let r = run_page_with(&chrome, &root.join("tests/programs/spa.qwe"), 0, Some(&root.join("tests/browser/spa-live.js")));
    let want = serde_json::json!({
        "before": "10 in stock",
        "liveArrived": true,
        "penBefore": "Only 1 left",
        "penAfter": ["Sold out", true, true],
        "cartLink": "Cart: 1 (€58)",
        "penReturned": 1,
        "penPage": "Only 1 left",
        "checkout": ["Thank you! 1 item ordered.", "0"],
        "callWhileManyWait": true,
        "allFramesLive": true,
        "errors": []
    });
    assert_eq!(r, want);
}

/// tests/programs/life.qwe: the browser computes the same generations as the
/// server, and `every` runs the game only while it plays.
#[test]
fn game_of_life_runs_in_the_browser() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let r = run_page_with(&chrome, &root.join("tests/programs/life.qwe"), 0, Some(&root.join("tests/browser/life.js")));
    let want = serde_json::json!({
        "start": ["0", "36"],
        "one": "39",
        "thirty": ["30", "41"],
        "speed": "25/s",
        "played": true,
        "stopped": true,
        "flipped": true,
        "cleared": ["0", true, true],
        "cells": 1536,
        "errors": []
    });
    assert_eq!(r, want);
}

/// tests/programs/storm.qwe: storms that mount and unmount components with timers,
/// live data and url() leave nothing behind: no removed component still
/// referenced, no timer running, the page back to its size.
#[test]
fn a_state_storm_leaves_nothing_behind() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut r = run_page_with(&chrome, &root.join("tests/programs/storm.qwe"), 0, Some(&root.join("tests/browser/storm.js")));
    // Reported for information; varies from run to run.
    r.as_object_mut().unwrap().remove("heapGrowthKB");
    let want = serde_json::json!({
        "start": ["12", 12],
        "stormed": true,
        "componentsSeen": true,
        "removedButAlive": 0,
        "timersRunning": 0,
        "sameNodes": true,
        "heapGrowthUnder1MB": true,
        "errors": []
    });
    assert_eq!(r, want);
}

#[test]
fn pages_read_streams_as_they_come() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let result = run_page(&chrome, "streams.qwe", 0);
    let want = serde_json::json!({
        "progressDone": true,
        "names": "progress,progress,progress",
        "replyDone": true,
        "replySteps": true,
        "ticking": true,
        "tickerStopped": true,
        "errors": []
    });
    assert_eq!(result, want);
}

/// The program for the channel tests, listening for UDP on `udp`.
fn channels_program(udp: u16) -> PathBuf {
    let d = std::env::temp_dir().join(format!("quillo-channels-{}-{}", std::process::id(), udp));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let src = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser/channels.qwe")).unwrap();
    std::fs::write(d.join("channels.qwe"), src.replace("UDP_PORT", &udp.to_string())).unwrap();
    d.join("channels.qwe")
}

/// Pages on a channel hear each other (through the server's handler), the
/// server's broadcasts, and UDP packets the server is sent; a channel whose
/// `join` says no gets nothing; a page that leaves is out.
fn channels_work(args: &[&str], via: &str) {
    let Some(chrome) = chrome() else { return };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let app = channels_program(udp);
    // Readings, as a device would send them, while the page runs.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let sender = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let mut n = 0;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                n += 1;
                let _ = s.send_to(format!("reading {}", n).as_bytes(), ("127.0.0.1", udp));
                std::thread::sleep(Duration::from_millis(100));
            }
        })
    };
    let r = run_page_args(&chrome, &app, 0, "/", Some(&root.join("tests/browser/channels.js")), args);
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    sender.join().unwrap();
    assert_eq!(r["via"], via, "{}", r);
    assert_eq!(r["viaFrame"], via, "{}", r);
    for k in ["bothGot", "bigGot", "serverGot", "udpGot", "orderKept"] {
        assert_eq!(r[k], true, "{}: {}", k, r);
    }
    assert_eq!(r["vip"], "0", "a page the channel refused got its broadcast: {}", r);
    assert_eq!(r["peersBefore"], 2, "{}", r);
    assert_eq!(r["peersAfter"], 1, "{}", r);
    assert_eq!(r["who"], "ana", "the handler did not see the page's session: {}", r);
    assert_eq!(r["errors"], serde_json::json!([]), "{}", r);
}

#[test]
fn channels_over_webtransport() {
    channels_work(&[], "webtransport");
}

#[test]
fn channels_over_a_websocket_without_webtransport() {
    channels_work(&["--no-wt"], "websocket");
}

/// Streams a test picture and a tone to `video` and `audio` as RTP, as a
/// camera would (with a keyframe every `gop` frames); `None` without ffmpeg.
fn ffmpeg_rtp(video: u16, audio: u16, gop: u32) -> Option<std::process::Child> {
    Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-re"])
        .args(["-f", "lavfi", "-i", "testsrc=size=640x360:rate=30", "-f", "lavfi", "-i", "sine=frequency=440"])
        .args(["-map", "0:v", "-c:v", "libx264", "-tune", "zerolatency", "-profile:v", "baseline", "-pix_fmt", "yuv420p"])
        .args(["-g", &gop.to_string(), "-f", "rtp", &format!("rtp://127.0.0.1:{}", video)])
        .args(["-map", "1:a", "-c:a", "libopus", "-f", "rtp", &format!("rtp://127.0.0.1:{}", audio)])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

/// RTP from ffmpeg plays in `<quillo-media>`: video drawn, audio decoded,
/// and a page that comes in the middle of a long gap between keyframes
/// starts at once, from the frames the server kept.
fn media_plays(args: &[&str], via: &str) {
    let Some(chrome) = chrome() else { return };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let free_udp = || std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let (video, audio) = (free_udp(), free_udp());
    let d = std::env::temp_dir().join(format!("quillo-media-{}-{}", std::process::id(), video));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let src = std::fs::read_to_string(root.join("tests/browser/media.qwe")).unwrap();
    std::fs::write(d.join("media.qwe"), src.replace("VIDEO_PORT", &video.to_string()).replace("AUDIO_PORT", &audio.to_string())).unwrap();
    // A keyframe every 10 s, from when the server listens; the page comes
    // 3 s after it.
    let mut ff = None;
    let r = run_page_args_late(&chrome, &d.join("media.qwe"), 0, &root.join("tests/browser/media.js"), args, Duration::from_secs(3), || {
        ff = ffmpeg_rtp(video, audio, 300);
        ff.is_some()
    });
    let Some(mut ff) = ff else {
        support::require("ffmpeg with libx264 and libopus");
        return;
    };
    let _ = ff.kill();
    let _ = ff.wait();
    let Some(r) = r else { return };
    assert_eq!(r["via"], via, "{}", r);
    assert_eq!(r["state"], "playing", "{}", r);
    assert!(r["video"].as_u64().unwrap_or(0) >= 45, "too few frames decoded: {}", r);
    assert!(r["liveFrames"].as_u64().unwrap_or(0) >= 20, "frames stopped coming: {}", r);
    assert!(r["audio"].as_u64().unwrap_or(0) > 0, "no audio decoded: {}", r);
    assert_eq!(r["width"], 640, "{}", r);
    assert!(r["colors"].as_u64().unwrap_or(0) > 10, "the picture is blank: {}", r);
    assert!(r["firstFrameMs"].as_u64().unwrap_or(99_999) < 2500, "the first frame took too long: {}", r);
    assert_eq!(r["errors"], serde_json::json!([]), "{}", r);
}

/// Like `run_page_args`, with `start` called once the server listens, and
/// the page loaded `late` after; `None` when `start` says it could not.
fn run_page_args_late(chrome: &Path, app: &Path, port: u16, script: &Path, args: &[&str], late: Duration, start: impl FnOnce() -> bool) -> Option<serde_json::Value> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let (server, port) = serving(app, port, args);
    if !start() {
        return None;
    }
    std::thread::sleep(late);
    let profile = std::env::temp_dir().join(format!("quillo-chrome-{}-{}", std::process::id(), port));
    let out = Command::new("node")
        .arg(dir.join("run.js"))
        .arg(chrome)
        .arg(format!("http://127.0.0.1:{}/", port))
        .arg(&profile)
        .arg("60000")
        .arg(script)
        .output()
        .expect("node");
    drop(server);
    let _ = std::fs::remove_dir_all(&profile);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    Some(serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{}: {}", e, String::from_utf8_lossy(&out.stdout))))
}

#[test]
fn media_over_webtransport() {
    media_plays(&[], "webtransport");
}

#[test]
fn media_over_a_websocket_without_webtransport() {
    media_plays(&["--no-wt"], "websocket");
}

/// Decimals and ints past 2^53 cross to the page and back with their type:
/// props, state, a server fn's arguments and answer.
#[test]
fn decimals_cross_to_the_page_and_back() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("decimals.qwe"), 0, Some(&dir.join("decimals.js")));
    let want = serde_json::json!({
        "server": ["25.00", "9007199254740994", "dec int"],
        "added": "25.10",
        "taxed": "2.01",
        "back": "dec 25.10 int 9007199254740993 1.50",
        "big": "9007199254740994",
        "errors": []
    });
    assert_eq!(r, want);
}

/// Two components of one name, each from its file, on one page: renamed in the bundle
/// as on the server (FEEDBACK19.md, Q-154; branch feedback19-fixes).
#[test]
fn two_files_with_one_component_name_work_side_by_side() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("modules/main.qwe"), 0, Some(&dir.join("modules/drive.js")));
    let want = serde_json::json!({
        "server": ["red 1", "blue 10"],
        "after": ["red 2", "blue 11"],
        "remade": 0,
        "errors": []
    });
    assert_eq!(r, want);
}

/// `bit` and `filled` come with a page that uses them: its bundle holds only
/// what the page needs, which a run of the whole runtime would not show
/// (FEEDBACK19.md, Q-151 and Q-153; branch feedback19-fixes).
#[test]
fn bits_and_filled_work_in_a_page_as_on_the_server() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with(&chrome, &dir.join("bits.qwe"), 0, Some(&dir.join("bits.js")));
    let want = serde_json::json!({
        "server": ["48", "4611686018427387904", "1", "anonymous"],
        "flipped": "12",
        "top": "4611686018427387904",
        "remade": 0,
        "errors": []
    });
    assert_eq!(r, want);
}

/// Under `--watch` the console says what the server's log would, and for a visitor it stays
/// the message alone (FEEDBACK21.md, Q-173; branch feedback20-fixes).
#[test]
fn an_error_in_a_page_names_its_place_in_development_only() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let (app, script) = (dir.join("placed.qwe"), dir.join("placed.js"));
    let r = run_page_args(&chrome, &app, 0, "/", Some(&script), &["--watch"]);
    let said = r["said"][0].as_str().unwrap_or_else(|| panic!("{}", r));
    // With its numbers (FEEDBACK108.md, Q-1637; branch feedback107-109).
    assert!(said.contains("placed.qwe:2: division by zero: `7 / 0`: an int `/` by 0 is an error, so test `d != 0` first\n  in inner, called at "), "{}", said);
    assert!(said.contains("placed.qwe:3\n  in share, called at "), "{}", said);
    assert!(said.contains("placed.qwe:7"), "{}", said);
    assert!(said.ends_with("<the error>"), "{}", said);
    let r = run_page_args(&chrome, &app, 0, "/", Some(&script), &[]);
    // With its component, event and element (FEEDBACK108.md, Q-1693; branch feedback107-109).
    assert_eq!(r["said"], serde_json::json!(["quillo: in <Pay>, onclick on <button id=\"go\">: division by zero: `7 / 0`: an int `/` by 0 is an error, so test `d != 0` first (run with --watch for the .qwe line)"]));
}

/// A `server fn` that fails as it runs: under `--watch` the page's error value and the console say
/// why and where, as a route's page does; for a visitor, only that it failed (FEEDBACK64.md,
/// Q-933; branch feedback64).
#[test]
fn a_failed_server_fn_says_why_in_development_only() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let (app, script) = (dir.join("rpc_failed.qwe"), dir.join("rpc_failed.js"));
    // The error value shown shows nothing, and the console says it where the page said it
    // (FEEDBACK81.md, Q-1272, decided; branch feedback72-81): the page read `err("...")`.
    let r = run_page_args(&chrome, &app, 0, "/", Some(&script), &["--watch"]);
    assert_eq!(r["value"], "", "{}", r);
    let said = r["said"].as_array().unwrap_or_else(|| panic!("{}", r));
    // Said once, where the page shows it, naming the state that holds it and the request
    // (FEEDBACK108.md, Q-1688 and Q-1694; branch feedback107-109).
    assert!(said.len() == 1 && said[0].as_str().is_some_and(|s| s.starts_with("quillo: state `val` of <Counter> holds an error, shown as nothing: server fn `down` failed (500, request ") && s.contains("rpc_failed.qwe:3: division by zero") && s.ends_with("\n  in down; give a value for it with `??`, or show something else with `is_err` or `match` <the error>")), "{}", r);
    let r = run_page_args(&chrome, &app, 0, "/", Some(&script), &[]);
    assert_eq!(r["value"], "", "{}", r);
    let said = r["said"].as_array().unwrap_or_else(|| panic!("{}", r));
    // The call, its status and request, the server's text hidden (FEEDBACK108.md, Q-1688; branch
    // feedback107-109).
    assert!(said.len() == 1 && said[0].as_str().is_some_and(|s| s.starts_with("quillo: an error no statement took, shown in <Counter> as nothing: server fn `down` failed (500, request ") && s.ends_with("): its error is in the server's log (give a value for it with `??`, or show something else with `is_err` or `match`)") && !s.contains("division") && !s.contains("rpc_failed.qwe")), "{}", r);
}

/// What a developer tool hears, as `quillo:devtools` events, once the page asks with
/// `<html data-quillo-devtools="1">`, and what it may ask; nothing at all on a page that does
/// not ask (FEEDBACK42.md, Part C; branch feedback40-43). Also: a component inside another
/// whose text a script changed is made again, not left empty with "quillo: text".
#[test]
fn a_developer_tool_hears_what_happens() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let (app, script) = (dir.join("devtools.qwe"), dir.join("devtools.js"));
    for dev in [true, false] {
        let r = run_page_args(&chrome, &app, 0, "/", Some(&script), if dev { &["--watch"] } else { &[] });
        assert!(r["exception"].is_null(), "{}", r);
        let heard = r["heard"].as_array().unwrap();
        let of = |t: &str| heard.iter().filter(|m| m["type"] == t).collect::<Vec<_>>();
        let first = |t: &str, f: &dyn Fn(&serde_json::Value) -> bool| of(t).into_iter().find(|m| f(m)).cloned().unwrap_or_else(|| panic!("no {} in {}", t, r));
        assert_eq!(heard[0], serde_json::json!({ "type": "hello", "protocol": 1, "version": env!("CARGO_PKG_VERSION"), "dev": dev, "base": "" }));
        let panel = first("component", &|m| m["name"] == "Panel");
        assert_eq!(panel["parent"], serde_json::Value::Null);
        assert_eq!(panel["state"], serde_json::json!({ "count": 0, "show": false, "price": 12.5, "items": [], "got": [], "answer": "" }));
        let id = panel["id"].clone();
        assert_eq!(first("component", &|m| m["props"]["label"] == "kept")["parent"], id);
        // Made in the browser, then gone.
        let made = first("component", &|m| m["props"]["label"] == "made");
        assert_eq!(made["parent"], id);
        assert!(of("gone").iter().any(|m| m["id"] == made["id"]), "{}", r);
        assert!(of("state").iter().any(|m| m["id"] == id && m["name"] == "count" && m["value"] == 1), "{}", r);
        // Made again: what differed, under --watch.
        let remade = first("remade", &|m| m["name"] == "Said");
        assert_eq!(remade.get("makes").is_some(), dev, "{}", remade);
        assert_eq!(r["said"], "as written");
        assert_eq!(first("live", &|_| true)["loads"], serde_json::json!([{ "id": id, "name": "Panel" }]));
        let call = |n: &str| first("call", &|m| m["name"] == n);
        assert_eq!((call("add_note")["ok"].clone(), call("add_note")["value"].clone(), call("add_note")["live"].clone()), (true.into(), 1.into(), false.into()));
        assert_eq!(call("notes")["live"], true);
        assert_eq!((call("refuse")["ok"].clone(), call("refuse")["failed"].clone(), call("refuse")["value"].clone()), (false.into(), false.into(), serde_json::json!({ "$quillo_err": "no" })));
        assert!(of("channel").iter().any(|m| m["dir"] == "out" && m["value"]["text"] == "hello"), "{}", r);
        assert!(of("channel").iter().any(|m| m["dir"] == "in" && m["value"]["text"] == "hello"), "{}", r);
        assert!(of("channel").iter().any(|m| m["channel"] == "vip" && m["joined"] == false), "{}", r);
        let error = first("error", &|m| m["message"].as_str().unwrap().contains("JSON"));
        assert_eq!(error["place"].as_str().map_or(false, |p| p.contains("devtools.qwe:45: ")), dev, "{}", error);
        assert_eq!(r["errors"].as_array().unwrap().len(), 1, "{}", r);
        // The asks: list, where (and its mark moving), set under --watch only, and what is wrong.
        let answers = r["answers"].as_array().unwrap();
        let ok = |n: i64| answers.iter().find(|a| a["id"] == n).map(|a| a["ok"].clone()).unwrap_or_else(|| panic!("no answer {} in {}", n, r));
        assert_eq!((ok(1), ok(2), ok(3), ok(4), ok(5), ok(6)), (true.into(), true.into(), false.into(), dev.into(), false.into(), false.into()));
        // The page's state: said when set, listed, set by the tool under --watch only (FEEDBACK68.md).
        assert_eq!((ok(7), ok(8)), (dev.into(), false.into()));
        assert!(of("global").iter().any(|m| m["name"] == "theme" && m["value"] == "dark"), "{}", r);
        assert_eq!(of("global").last().map(|m| m["value"].clone()), Some(serde_json::json!(if dev { "blue" } else { "dark" })), "{}", r);
        assert_eq!(r["theme"], if dev { "blue" } else { "dark" });
        assert_eq!((r["marked"].clone(), r["unmarked"].clone()), (true.into(), true.into()));
        assert_eq!(r["shown"], if dev { "41" } else { "2" });
        assert!(answers.iter().any(|a| a["id"].is_null() && a["ok"] == true), "{}", r);
    }
    // A page that does not ask hears nothing, and is not answered.
    let r = run_page_args(&chrome, &app, 0, "/plain", Some(&script), &[]);
    assert_eq!((r["heard"].clone(), r["answers"].clone()), (serde_json::json!([]), serde_json::json!([])), "{}", r);
}

/// Under `--watch` the runtime keeps to a scope of its own, as in production: the page's own
/// `function report()` stays the page's, a script loaded later with a `function run()` stops
/// no component, and `window` gets the names production gives it (FEEDBACK42.md, Q-481; branch
/// feedback40-43).
#[test]
fn in_development_the_runtime_and_the_page_keep_their_own_names() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let (app, script) = (dir.join("scoped/main.qwe"), dir.join("scoped.js"));
    let dev = run_page_args(&chrome, &app, 0, "/", Some(&script), &["--watch"]);
    let prod = run_page_args(&chrome, &app, 0, "/", Some(&script), &[]);
    for r in [&dev, &prod] {
        assert_eq!(r["report"], "the page's own report", "{}", r);
        assert_eq!(r["second"], "tally 2", "{}", r);
        assert_eq!(r["errors"], serde_json::json!([]), "{}", r);
    }
    // The same names on `window`: none of Quillo's, as they are under one key (Q-486).
    assert_eq!(dev["globals"], prod["globals"]);
    assert_eq!(dev["globals"], serde_json::json!(["__quilloErrors", "run"]), "{}", dev);
}

#[test]
fn in_development_components_come_in_files_of_their_own_mapped_to_their_lines() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let app = dir.join("devmode/main.qwe");
    let source = dir.join("devmode/ui/counter.qwe").canonicalize().unwrap();
    // The system picks the port and the server says which, as in `run_page_args` (branch
    // security).
    let mut server = Command::new(env!("CARGO_BIN_EXE_quillo"))
        .arg("run")
        .arg(&app)
        .args(["--port", "0", "--watch"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let port = support::port_in_stderr(&mut server, "devmode/main.qwe", Instant::now() + Duration::from_secs(10));
    let profile = std::env::temp_dir().join(format!("quillo-chrome-{}-{}", std::process::id(), port));
    // A breakpoint on `count += 1` (line 7), as an editor sets it, through the maps.
    let out = Command::new("node")
        .arg(dir.join("sourcemap.js"))
        .arg(&chrome)
        .arg(format!("http://127.0.0.1:{}/", port))
        .arg(&profile)
        .arg(&source)
        .arg("7")
        .output()
        .expect("node");
    let _ = server.kill();
    let _ = server.wait();
    let _ = std::fs::remove_dir_all(&profile);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let r: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let scripts: Vec<String> = r["scripts"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect();
    let files: Vec<&str> = scripts.iter().filter_map(|s| s.strip_prefix("/_quillo/src/")).map(|s| s.split_once('/').unwrap().1).collect();
    assert_eq!(files, vec!["quillo.js", "ui/counter.qwe/label.js", "ui/counter.qwe/Counter.js", "boot.js"]);
    assert!(r["breakpointIn"].as_str().unwrap().ends_with("/ui/counter.qwe/Counter.js"), "{}", r);
    assert_eq!(r["stoppedAt"], 7, "{}", r);
    assert!(r["stops"].as_array().unwrap().iter().all(|l| l == 7), "{}", r);
    assert_eq!(r["sourcesContent"], true);
    assert_eq!(r["text"], "count: 6");
}

/// The browser's side of FEEDBACK28 (Q-415 to Q-420), FEEDBACK30 and FEEDBACK35 (Q-428 to Q-431):
/// each fact the same on both sides, handlers that do not pause, failed places emptied, a
/// state that holds its prop resumed, styles from a map, ask in Spanish and files in a list
/// (branch feedback27-35-fixes).
#[test]
fn the_edges_of_feedback30_hold_in_the_browser() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser");
    let r = run_page_with_path(&chrome, &dir.join("edges30.qwe"), 0, "/?lang=es", Some(&dir.join("edges30.js")));
    assert_eq!(r["errors"].as_array().map(|e| e.iter().filter(|x| !x.as_str().unwrap_or("").contains("date.format")).count()), Some(0), "{}", r);
    assert_eq!(r["server"], r["browser"], "{}", r);
    assert_eq!(r["server"][0], "0 mensajes", "{}", r);
    assert_eq!(r["server"][1], "1 mensaje", "{}", r);
    assert_eq!(r["server"][2], "1 mensaje", "{}", r);
    assert_eq!(r["server"][3], "1.5 mensajes", "{}", r);
    assert_eq!(r["server"][4], "1000000 de mensajes", "{}", r);
    assert_eq!(r["keys"], "2", "{}", r);
    assert_eq!(r["sums"], serde_json::json!(["2,4,6", "2,4,6"]), "{}", r);
    assert_eq!(r["child"], "2026-11-01", "{}", r);
    assert_eq!(r["rec"], "err", "{}", r);
    assert_eq!(r["due"], "", "{}", r);
    assert_eq!((r["copy"].as_u64(), r["copy_more"].as_u64()), (Some(20), Some(21)), "{}", r);
    assert_eq!(r["style"], serde_json::json!(["rgb(255, 0, 0)", "20px", "3px", "rgb(0, 0, 255)"]), "{}", r);
    assert_eq!(r["scripted"], serde_json::json!([1, "it's \"quoted\""]), "{}", r);
    // The table's word, and the program's own translation where it has one (Q-377).
    assert_eq!(r["ask"], serde_json::json!(["Aceptar", "Volver", "no"]), "{}", r);
    let fails: Vec<String> = r["fails"].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect();
    for want in [
        "the form is \"NFC\", \"NFD\", \"NFKC\" or \"NFKD\", got \"NFX\"",
        "expects a form (\"NFC\", \"NFD\", \"NFKC\" or \"NFKD\") as argument 2, got int",
        "digits are `{ min, max }`, not `most`",
        "min 3 is more than max 1",
        "max is an int",
        "expects an int or `{ min, max }` as argument 3",
        "repeated is \"earlier\" or \"later\"",
        "skipped is \"later\", \"earlier\" or \"error\"",
        "the options are repeated and skipped, not `when`",
        "expects options as a map as argument 4",
    ] {
        assert!(fails.iter().any(|f| f.contains(want)), "{}: {:?}", want, fails);
    }
    assert!(r["away"].as_str().unwrap().starts_with("http: no answer from 127.0.0.1:9: it may not allow this page (CORS)"), "{}", r);
    assert_eq!(r["pic"], "IMG", "{}", r);
    assert_eq!(r["up"], serde_json::json!(["xray.png", ["xray.png", "notes \"v2\".txt"], ["xray.png", "notes \"v2\".txt"], "xray.png", [4, 6]]), "{}", r);
    assert_eq!(r["tick"], serde_json::json!([true, true, true, "on", true, false, "off"]), "{}", r);
    assert_eq!(r["field"], serde_json::json!([true, true, "ab"]), "{}", r);
    assert_eq!(r["remade"], 0, "{}", r);
}

#[test]
fn deferred_lazy_component_esm_chunk_loads_when_opened() {
    let Some(chrome) = chrome().filter(|_| node_available()) else {
        eprintln!("skipping: needs Chrome and Node 22 or later");
        return;
    };
    let dir = support::temp_dir("lazy-chunk-browser");
    let items: String = (0..30).map(|i| format!("<li class=\"row-item-{i}\">Row entry number {i}: deferred heavy section content</li>")).collect();
    let app = dir.join("main.qwe");
    std::fs::write(
        &app,
        format!(
            r#"component Heavy() {{
    state count = 0
    <section id="heavy"><ul>{items}</ul><button id="hbtn" @click={{() => {{ count += 1 }}}}>{{count}}</button></section>
}}
component Host() {{
    state open = false
    <div><button id="open" @click={{() => {{ open = true }}}}>open</button>{{open ? <Heavy/> : null}}</div>
}}
route GET / = <html><body><Host/></body></html>
"#
        ),
    ).unwrap();
    let script = dir.join("test.js");
    std::fs::write(
        &script,
        r#"(async () => {
  const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));
  for (let i = 0; i < 200 && !(window[Symbol.for("quillo")] || {}).booted; i++) await tick(20);
  const before = performance.getEntriesByType("resource").some((r) => r.name.includes("/_quillo/c/"));
  document.getElementById("open").click();
  for (let i = 0; i < 200 && !document.getElementById("hbtn"); i++) await tick(20);
  const afterOpen = performance.getEntriesByType("resource").some((r) => r.name.includes("/_quillo/c/"));
  document.getElementById("hbtn").click();
  await tick(40);
  const out = { before, afterOpen, count: document.getElementById("hbtn") && document.getElementById("hbtn").textContent, errors: window.__quilloErrors || [] };
  document.body.setAttribute("data-result", JSON.stringify(out));
})();"#,
    ).unwrap();
    let r = run_page_with(&chrome, &app, 0, Some(&script));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(r, serde_json::json!({ "before": false, "afterOpen": true, "count": "1", "errors": [] }), "{}", r);
}
