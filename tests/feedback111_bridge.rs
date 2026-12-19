//! FEEDBACK111 (the phone runtime with no server), the bridge's side: what a page that ended with
//! no `pagehide` left open is closed once the next page says it is there (Q-1754), and what waits
//! to go to the page has a bound (Q-1757). What the shell's script says of its page is tested in
//! Chrome, in tests/feedback123_phone_page.rs. Branch phone-finish.

mod support;

use quillo::embed::{bridge_message, Outbox, Program};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(30);

struct Page {
    p: Program,
    said: mpsc::Receiver<serde_json::Value>,
    to: Arc<dyn Fn(String) + Send + Sync>,
}

impl Page {
    fn says(&self, m: serde_json::Value) {
        bridge_message(&self.p, &m.to_string(), self.to.clone());
    }

    fn open(&self, id: u64) {
        self.says(serde_json::json!({ "op": "open", "id": id, "url": "quillo://app/_quillo/live?since=0&t=notes" }));
        self.until("opened", id);
    }

    /// Waits for `op` of connection `id`; another closed meanwhile is a failure.
    fn until(&self, op: &str, id: u64) {
        self.all(op, &[id]);
    }

    fn all(&self, op: &str, ids: &[u64]) {
        let (end, mut left) = (Instant::now() + WAIT, ids.to_vec());
        while !left.is_empty() {
            let m = self.said.recv_timeout(end.saturating_duration_since(Instant::now())).unwrap_or_else(|_| panic!("no {op} for {left:?}"));
            let id = m["id"].as_u64().unwrap();
            if m["op"] == op && left.contains(&id) {
                left.retain(|l| *l != id);
            } else {
                assert_ne!(m["op"], "closed", "{m} while waiting for {op} of {left:?}");
            }
        }
    }

    /// Nothing is closed for a while.
    fn none_closed(&self) {
        let end = Instant::now() + Duration::from_millis(400);
        while let Ok(m) = self.said.recv_timeout(end.saturating_duration_since(Instant::now())) {
            assert_ne!(m["op"], "closed", "{m}");
        }
    }
}

/// A page's numbers, as the script makes them: its own part, then a count.
fn base(page: u64) -> u64 {
    page << 20
}

// One test: the bridge's connections are the process's.
#[test]
fn q1754_the_next_page_closes_what_a_page_that_died_left_open() {
    let root = support::temp_dir("f111-bridge");
    std::fs::create_dir_all(root.join("bundle")).unwrap();
    std::fs::write(root.join("bundle/main.qwe"), "route GET / = \"hi\"\n").unwrap();
    let p = Program::open(&root.join("bundle"), &root.join("data"), "", "{}", "mobile").unwrap();
    let (tx, said) = mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    let page = Page { p, said, to: Arc::new(move |m| tx.lock().unwrap().send(serde_json::from_str(&m).unwrap()).unwrap_or(())) };

    let here = |n: u64| page.says(serde_json::json!({ "op": "page", "id": base(n) }));
    here(7);
    page.open(base(7) + 1);
    page.open(base(7) + 2);
    // Said twice by one page (Back to it): what it has stays.
    here(7);
    page.none_closed();

    // The page after it, with the largest number a page can have: the two are closed.
    let last = (1 << 31) - 1;
    here(last);
    page.all("closed", &[base(7) + 1, base(7) + 2]);
    page.open(base(last) + 1);
    page.none_closed();

    // One the page before was still opening as it ended: closed as it is made, the window's kept.
    page.says(serde_json::json!({ "op": "open", "id": base(7) + 3, "url": "quillo://app/_quillo/live?since=0&t=notes" }));
    page.until("closed", base(7) + 3);
    page.none_closed();

    here(9);
    page.until("closed", base(last) + 1);
    // Back to the first page as it was: it is the window's again, and opens as before.
    here(7);
    page.open(base(7) + 4);
    page.none_closed();
    page.p.stop();
}

#[test]
fn q1757_what_waits_for_the_page_has_a_bound() {
    let soon = Duration::from_millis(50);
    let o = Arc::new(Outbox::new());
    assert_eq!(o.take(Duration::ZERO), None);
    assert_eq!(o.take(soon), None);
    for m in ["one", "", "héé 山"] {
        o.put(m.into());
    }
    assert_eq!([o.take(soon), o.take(soon), o.take(soon), o.take(soon)], [Some("one".into()), Some("".into()), Some("héé 山".into()), None]);

    // `n` messages of `len` bytes fit; one more waits until one is taken, and comes last.
    let bound = |n: usize, len: usize| {
        for _ in 0..n {
            o.put("a".repeat(len));
        }
        let (tx, put) = mpsc::channel();
        let theirs = o.clone();
        let t = std::thread::spawn(move || {
            theirs.put("b".into());
            tx.send(()).unwrap();
        });
        assert!(put.recv_timeout(Duration::from_millis(300)).is_err(), "{n} of {len} bytes left room for one more");
        assert_eq!(o.take(WAIT).map(|m| m.len()), Some(len));
        put.recv_timeout(WAIT).expect("room was made");
        t.join().unwrap();
        for _ in 1..n {
            assert_eq!(o.take(WAIT).map(|m| m.len()), Some(len));
        }
        assert_eq!(o.take(WAIT).as_deref(), Some("b"));
        assert_eq!(o.take(Duration::ZERO), None);
    };
    bound(1024, 1);
    bound(2, 8 << 20);
    // Larger than all it holds: alone, not never.
    bound(1, (16 << 20) + 1);

    // One that waits for a message is woken by it, not by its time.
    let theirs = o.clone();
    let t = std::thread::spawn(move || theirs.take(Duration::from_secs(600)));
    std::thread::sleep(soon);
    o.put("woken".into());
    assert_eq!(t.join().unwrap().as_deref(), Some("woken"));
}
