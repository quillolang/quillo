//! A phone app's bridge names each of its calls in three places (iOS:
//! mobile/ios/Quillo/App.swift; Android: mobile/android/.../Bridge.kt): the page's
//! `quilloNative`, the app's own `switch`/`when` that answers them, and the list `info`
//! gives a program. A call in one and not the others is a call a page has and the app
//! refuses, or one the app has and `info` denies. `cancel` joined them here. No FEEDBACK
//! report: found building mobile/examples/calculator's reminders, 2026-12-10 (iOS) and
//! 2026-12-11 (Android); branch main.

use std::collections::BTreeSet;

fn swift() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/mobile/ios/Quillo/App.swift")).unwrap()
}

fn kotlin() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/mobile/android/app/src/main/java/org/quillolang/app/Bridge.kt")).unwrap()
}

/// The `"name" ->` arms of Android's `when` that answers the page.
fn arms(src: &str) -> BTreeSet<String> {
    let at = src.find("when (m.optString(\"name\")) {").expect("Bridge.kt no longer has the bridge's when");
    let end = at + src[at..].find("else ->").unwrap();
    src[at..end].lines().filter_map(|l| l.trim().strip_prefix('"')).filter(|l| l.contains("\" ->")).map(|l| l.split('"').next().unwrap().to_string()).collect()
}

/// The quoted names between `open` and the first `close` after `marker`.
fn listed(src: &str, marker: &str, open: char, close: char) -> BTreeSet<String> {
    let at = src.find(marker).unwrap_or_else(|| panic!("the source no longer has {marker:?}"));
    let rest = &src[at + marker.len()..];
    let from = rest.find(open).unwrap();
    names(&rest[from..from + rest[from..].find(close).unwrap()])
}

/// The quoted names in the first `[...]` after `marker`.
fn list_after(src: &str, marker: &str) -> BTreeSet<String> {
    let at = src.find(marker).unwrap_or_else(|| panic!("App.swift no longer has {marker:?}"));
    let rest = &src[at + marker.len()..];
    let open = rest.find('[').unwrap();
    let close = open + rest[open..].find(']').unwrap();
    names(&rest[open..close])
}

fn names(text: &str) -> BTreeSet<String> {
    text.split('"').skip(1).step_by(2).map(str::to_string).collect()
}

/// The `case "name":` lines of the switch that answers the page.
fn cases(src: &str) -> BTreeSet<String> {
    let at = src.find("switch name {").expect("App.swift no longer has the bridge's switch");
    let end = at + src[at..].find("default:").unwrap();
    src[at..end].lines().filter_map(|l| l.trim().strip_prefix("case \"")).map(|l| l.split('"').next().unwrap().to_string()).collect()
}

#[test]
fn the_page_the_app_and_info_name_the_same_calls() {
    let src = swift();
    let page = list_after(&src, "const names =");
    let told = list_after(&src, "\"calls\":");
    let answered = cases(&src);
    assert_eq!(page, answered, "the page's quilloNative and the app's switch");
    // `info` is a call, and does not list itself.
    let mut with_info = told.clone();
    with_info.insert("info".to_string());
    assert_eq!(with_info, answered, "what info says and what the app answers");
    assert!(!told.contains("info"));
    // A handful at least, none empty, none twice in a list (a set would hide a repeat).
    assert!(answered.len() >= 9, "{answered:?}");
    assert!(answered.iter().all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphabetic())), "{answered:?}");
    let raw = &src[src.find("const names =").unwrap()..];
    let raw = &raw[..raw.find(']').unwrap()];
    assert_eq!(raw.matches('"').count(), page.len() * 2, "a name twice in the page's list");
}

#[test]
fn cancel_is_a_call_beside_notify() {
    let src = swift();
    for set in [list_after(&src, "const names ="), list_after(&src, "\"calls\":"), cases(&src)] {
        assert!(set.contains("notify") && set.contains("cancel"), "{set:?}");
    }
    // It takes back only what has not come: what has come stays in Notification Centre.
    let at = src.find("private func cancel(").expect("the cancel function");
    let body = &src[at..at + src[at..].find("\n    }\n").unwrap()];
    assert!(body.contains("removePendingNotificationRequests"), "{body}");
    assert!(!body.contains("removeDeliveredNotifications") && !body.contains("removeAllPendingNotificationRequests"), "{body}");
    // No permission is asked for to cancel: only `notify` asks.
    assert!(!body.contains("requestAuthorization"), "{body}");
}

#[test]
fn android_names_the_same_calls_in_its_three_places_and_as_ios() {
    let src = kotlin();
    let page = listed(&src, "const names =", '[', ']');
    let told = listed(&src, "val CALLS = listOf", '(', ')');
    let answered = arms(&src);
    assert_eq!(page, answered, "the page's quilloNative and the app's when");
    let mut with_info = told.clone();
    with_info.insert("info".to_string());
    assert_eq!(with_info, answered, "what info says and what the app answers");
    assert!(!told.contains("info"));
    assert!(answered.len() >= 9, "{answered:?}");
    let raw = &src[src.find("const names =").unwrap()..];
    let raw = &raw[..raw.find(']').unwrap()];
    assert_eq!(raw.matches('"').count(), page.len() * 2, "a name twice in the page's list");
    // Every call Android answers, iOS answers too (iOS has more: the camera's and others).
    let ios = cases(&swift());
    let only_android: Vec<_> = answered.difference(&ios).collect();
    assert!(only_android.is_empty(), "calls Android has and iOS does not: {only_android:?}");
}

#[test]
fn android_cancel_takes_back_only_what_has_not_come() {
    let src = kotlin();
    assert!(arms(&src).contains("cancel") && arms(&src).contains("notify"));
    let body = |name: &str| {
        let at = src.find(&format!("private fun {name}(")).unwrap_or_else(|| panic!("the {name} function"));
        src[at..at + src[at..].find("\n    }\n").unwrap()].to_string()
    };
    let (cancel, notify) = (body("cancel"), body("notify"));
    // The alarm is one shot, so the system forgets it once it has gone off, and cancel
    // looks it up without making one, by the same flags (found on the emulator: without
    // FLAG_ONE_SHOT in the lookup nothing was ever found).
    assert!(notify.contains("FLAG_ONE_SHOT") && !notify.contains("FLAG_UPDATE_CURRENT"), "{notify}");
    assert!(cancel.contains("FLAG_NO_CREATE") && cancel.contains("FLAG_ONE_SHOT") && cancel.contains("FLAG_IMMUTABLE"), "{cancel}");
    assert!(cancel.contains("am.cancel(pi)"), "{cancel}");
    // Shown notifications stay, and no permission is asked for to cancel.
    assert!(!cancel.contains("NotificationManager") && !cancel.contains("cancelAll") && !cancel.contains("activity.ask"), "{cancel}");
    // No more than 1000 ids a call, as on iOS.
    assert!(cancel.contains("1000"), "{cancel}");
}

#[test]
fn the_helpers_read_lists_as_written() {
    assert_eq!(listed(r#"x val CALLS = listOf("p", "q") ("r")"#, "val CALLS = listOf", '(', ')'), names(r#"["p","q"]"#));
    assert_eq!(arms("when (m.optString(\"name\")) {\n \"a\" -> x(\"z\")\n  \"b\" -> {\n else -> y }"), names(r#"["a","b"]"#));
    assert_eq!(names(r#"["a", "b"]"#), ["a", "b"].iter().map(|s| s.to_string()).collect());
    assert_eq!(names("[]"), BTreeSet::new());
    assert_eq!(names(r#"["one"]"#).len(), 1);
    assert_eq!(list_after(r#"x const names = ["p", "q"]; ["r"]"#, "const names ="), names(r#"["p","q"]"#));
    assert_eq!(cases("switch name {\n case \"a\": x()\n  case \"b\":\n default: y }"), names(r#"["a","b"]"#));
}

/// Both shells take answers in parts and sleep until the program has a message, and Android's
/// answers for a web view whose process has ended, which ends the app when nothing does
/// (FEEDBACK111.md, Q-1751, Q-1754 and Q-1757; branch phone-stream). What they do with it was
/// run on a simulator and an emulator; here, that no edit goes back to the calls that answer
/// whole, or to looking once a second.
#[test]
fn the_shells_take_parts_and_sleep_until_there_is_a_message() {
    let main = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/mobile/android/app/src/main/java/org/quillolang/app/MainActivity.kt")).unwrap();
    let (ios, bridge) = (swift(), kotlin());
    assert!(ios.contains("quillo_answer_read(") && !ios.contains("quillo_request("));
    assert!(main.contains("Quillo.answerRead(") && !main.contains("Quillo.request("));
    assert_eq!(ios.matches("quillo_bridge_next(").count(), 1);
    assert!(ios.contains("quillo_bridge_next(UInt32.max)"));
    assert_eq!(bridge.matches("Quillo.bridgeNext(").count(), 1);
    assert!(bridge.contains("Quillo.bridgeNext(Int.MAX_VALUE)"));
    assert!(main.contains("override fun onRenderProcessGone("));
}
