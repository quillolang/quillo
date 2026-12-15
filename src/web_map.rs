//! The browser's own interfaces and their members, for `quillo check` and the compiler: what
//! `document` is, what `document.querySelector` gives, whether `location.origin` can be set,
//! whether `navigator.clipboard.writeText` gives a Promise, and which browsers lack
//! `navigator.share` (FEEDBACK124.md, Q-2012, Q-2016 and Q-2018; branch feedback123-130).
//!
//! The table is `web_map_data.rs`, written by `scripts/web-map.mjs` from the Web IDL of the
//! specifications and MDN's compat data, and read here only: nothing of it reaches a page, and
//! nothing is looked up unless a program names one of the browser's roots.

#[path = "web_map_data.rs"]
mod data;

use data::{BY_NAME, FACTORIES, IFACES, MEMBERS, NAMES};

/// One of the table's interfaces or namespaces (`Document`, `Storage`, `console`).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Iface(u16);

/// What kind of member a name is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Attribute,
    Operation,
    Constant,
}

/// The plain value a member gives, where it gives none of the table's interfaces.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Plain {
    /// A union, a dictionary, a callback: nothing this table says.
    Unknown,
    Text,
    Number,
    Bool,
    Nothing,
    Any,
    List,
}

/// A member of an interface, its own or one it has from an interface above it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Member {
    pub(crate) name: &'static str,
    /// The interface it is written in (`Node` for `document.appendChild`).
    pub(crate) of: Iface,
    ty: u16,
    flags: u16,
}

const NONE: u16 = 0xffff;

fn name_at(at: u32) -> &'static str {
    let (start, len) = ((at >> 8) as usize, (at & 0xff) as usize);
    &NAMES[start..start + len]
}

/// The rows of `BY_NAME` for one member's name: each interface that writes a member of that
/// name, in the interfaces' order. A member read of a value is then one look-up and a walk up the
/// few interfaces above it, where reading the list of each interface below it cost the check of a
/// page-heavy program three times what it had cost; the table has the order already, so no check
/// makes a list (FEEDBACK124.md, Q-2016; branch feedback123-130).
fn named(name: &str) -> &'static [(u32, u16, u16)] {
    let from = BY_NAME.partition_point(|row| name_at(row.0) < name);
    match BY_NAME.get(from) {
        // (One name is one place in `NAMES`: its rows have the same number.)
        Some(first) if name_at(first.0) == name => &BY_NAME[from..from + BY_NAME[from..].iter().take_while(|row| row.0 == first.0).count()],
        _ => &[],
    }
}

/// The interface or namespace of that name, by its exact letters (`Document`, not `document`).
pub(crate) fn iface(name: &str) -> Option<Iface> {
    IFACES.binary_search_by(|row| name_at(row.0).cmp(name)).ok().map(|i| Iface(i as u16))
}

/// `Window`, which the roots are read from (`document` is its `document`).
pub(crate) fn window() -> Iface {
    Iface(data::WINDOW)
}

/// The class a name makes with `.new(...)`: the interface of that name, or the one a second name
/// makes (`Image`, an `HTMLImageElement`). Whether it has a constructor is `is_class`.
pub(crate) fn class(name: &str) -> Option<Iface> {
    match iface(name) {
        Some(i) => (!i.is_namespace()).then_some(i),
        None => FACTORIES.binary_search_by(|row| row.0.cmp(name)).ok().map(|i| Iface(FACTORIES[i].1)),
    }
}

/// What a root written in small letters is: `document` is the window's `document`, a
/// `Document`; `console` is the namespace of that name. None for a class's name (`URL`: see
/// `iface`) and for what is no root.
pub(crate) fn object(name: &str) -> Option<Iface> {
    match window().member(name) {
        Some(m) if m.kind() == Kind::Attribute => m.gives(),
        Some(_) => None,
        None => iface(name).filter(|i| i.is_namespace()),
    }
}

impl Iface {
    fn row(self) -> &'static (u32, u16, u8, u32, u16) {
        &IFACES[self.0 as usize]
    }

    pub(crate) fn name(self) -> &'static str {
        name_at(self.row().0)
    }

    /// The interface it has its other members from (`Node` for `Document`).
    pub(crate) fn parent(self) -> Option<Iface> {
        (self.row().1 != NONE).then(|| Iface(self.row().1))
    }

    /// Made with `.new(...)`: it has a constructor.
    pub(crate) fn is_class(self) -> bool {
        self.row().2 & 1 != 0
    }

    /// `console`, `CSS`: no values of it, its members are called on its name.
    pub(crate) fn is_namespace(self) -> bool {
        self.row().2 & 2 != 0
    }

    /// It has members by name that no table lists (`localStorage.theme`, `form.email`, a
    /// page script's `window.gtag`): a name it does not list may still be there.
    pub(crate) fn has_named(self) -> bool {
        self.above().any(|i| i.row().2 & 4 != 0)
    }

    /// The browsers that say they do not have it, by `BROWSERS`' names.
    pub(crate) fn lacks(self) -> impl Iterator<Item = &'static str> {
        browsers(self.row().2 >> 3)
    }

    /// Whether any of them says so.
    pub(crate) fn lacks_any(self) -> bool {
        self.row().2 >> 3 != 0
    }

    /// Itself and each interface above it, nearest first. A table whose parents went round
    /// would end at the table's length.
    pub(crate) fn above(self) -> impl Iterator<Item = Iface> {
        let mut next = Some(self);
        let mut left = IFACES.len();
        std::iter::from_fn(move || {
            let now = next?;
            left = left.checked_sub(1)?;
            next = now.parent();
            Some(now)
        })
    }

    fn own(self) -> &'static [(u32, u16, u16)] {
        let (first, count) = (self.row().3 as usize, self.row().4 as usize);
        &MEMBERS[first..first + count]
    }

    /// The member of that name, its own before one from above.
    pub(crate) fn member(self, name: &str) -> Option<Member> {
        self.member_of(named(name))
    }

    /// The nearest of `rows`, one name's, that this interface has: its own, or from above.
    fn member_of(self, rows: &[(u32, u16, u16)]) -> Option<Member> {
        if rows.is_empty() {
            return None;
        }
        self.above().find_map(|of| rows.binary_search_by_key(&of.0, |row| row.1).ok().map(|i| of.own_at(rows[i].2)))
    }

    /// Its own member at that place.
    fn own_at(self, place: u16) -> Member {
        let m = &self.own()[place as usize];
        Member { name: name_at(m.0), of: self, ty: m.1, flags: m.2 }
    }

    /// The interfaces that have this one above them (`HTMLInputElement` for `Element`).
    pub(crate) fn below(self) -> impl Iterator<Item = Iface> {
        (0..IFACES.len() as u16).map(Iface).filter(move |i| *i != self && i.above().any(|a| a == self))
    }

    /// The members of that name a value held as this interface may have: its own or the nearest
    /// from above; where it has none, each one written in an interface below it (what
    /// `document.querySelector` gives is an `Element`, and the `<input>` it found has `value`).
    pub(crate) fn may_have(self, name: &str) -> Vec<Member> {
        let rows = named(name);
        match self.member_of(rows) {
            Some(m) => vec![m],
            None => rows.iter().map(|row| (Iface(row.1), row.2)).filter(|(of, _)| of.above().any(|a| a == self)).map(|(of, place)| of.own_at(place)).collect(),
        }
    }

    /// The names of the members written in this interface itself.
    pub(crate) fn own_names(self) -> impl Iterator<Item = &'static str> {
        self.own().iter().map(|row| name_at(row.0))
    }

    /// Every member's name, its own and those from above (one name may come twice).
    pub(crate) fn member_names(self) -> impl Iterator<Item = &'static str> {
        self.above().flat_map(|of| of.own().iter().map(|row| name_at(row.0)))
    }
}

impl Member {
    pub(crate) fn kind(&self) -> Kind {
        match self.flags & 3 {
            0 => Kind::Attribute,
            1 => Kind::Operation,
            _ => Kind::Constant,
        }
    }

    /// An attribute that is not set (`location.origin`), or a constant.
    pub(crate) fn readonly(&self) -> bool {
        self.flags & 4 != 0
    }

    /// Read or called on the class's name (`URL.canParse`), not on a value of it.
    pub(crate) fn is_static(&self) -> bool {
        self.flags & 8 != 0
    }

    /// It gives a Promise; `gives` and `plain` are then what that settles to.
    pub(crate) fn promise(&self) -> bool {
        self.flags & 16 != 0
    }

    pub(crate) fn nullable(&self) -> bool {
        self.flags & 32 != 0
    }

    /// The interface of what it gives: an attribute's value, an operation's result.
    pub(crate) fn gives(&self) -> Option<Iface> {
        (self.ty != NONE).then_some(Iface(self.ty))
    }

    pub(crate) fn plain(&self) -> Plain {
        match (self.flags >> 6) & 7 {
            1 => Plain::Text,
            2 => Plain::Number,
            3 => Plain::Bool,
            4 => Plain::Nothing,
            5 => Plain::Any,
            6 => Plain::List,
            _ => Plain::Unknown,
        }
    }

    /// The browsers that say they do not have it, by `BROWSERS`' names.
    pub(crate) fn lacks(&self) -> impl Iterator<Item = &'static str> {
        browsers((self.flags >> 9) as u8)
    }

    /// Whether any of them says so.
    pub(crate) fn lacks_any(&self) -> bool {
        self.flags >> 9 != 0
    }
}

fn browsers(bits: u8) -> impl Iterator<Item = &'static str> {
    data::BROWSERS.iter().enumerate().filter(move |(i, _)| bits & (1 << i) != 0).map(|(_, b)| *b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(of: &str, name: &str) -> Member {
        iface(of).unwrap_or_else(|| panic!("no {}", of)).member(name).unwrap_or_else(|| panic!("{} has no {}", of, name))
    }

    /// No interface or namespace has a member `then`: what one of them gives is no Promise and
    /// nothing a wait would take for one, which is what lets a call that gives one go unwaited
    /// (`check::js_gives_no_promise`; FEEDBACK124.md, Q-2017; branch feedback123-130).
    #[test]
    fn nothing_in_the_table_has_a_then() {
        assert!(named("then").is_empty());
        assert!((0..IFACES.len()).all(|i| Iface(i as u16).member("then").is_none() && Iface(i as u16).may_have("then").is_empty()));
        // (The look-up finds what is there: a name beside it in the letters' order.)
        assert!(!named("text").is_empty() && !named("timeout").is_empty());
    }

    /// What the look-ups rest on: names in order, and every row naming rows that are there.
    #[test]
    fn the_table_is_in_order_and_whole() {
        assert!(IFACES.len() > 1000 && MEMBERS.len() > 9000, "{} {}", IFACES.len(), MEMBERS.len());
        assert!(NAMES.is_ascii());
        let name_ok = |at: u32| ((at >> 8) as usize + (at & 0xff) as usize) <= NAMES.len() && at & 0xff != 0;
        let mut counted = 0;
        for (i, row) in IFACES.iter().enumerate() {
            assert!(name_ok(row.0));
            assert!(i == 0 || name_at(IFACES[i - 1].0) < name_at(row.0), "{}", name_at(row.0));
            assert!(row.1 == NONE || (row.1 as usize) < IFACES.len());
            assert_eq!(row.3 as usize, counted, "{}", name_at(row.0));
            counted += row.4 as usize;
            let own = Iface(i as u16).own();
            for (j, m) in own.iter().enumerate() {
                assert!(name_ok(m.0));
                assert!(j == 0 || name_at(own[j - 1].0) < name_at(m.0), "{}.{}", name_at(row.0), name_at(m.0));
                assert!(m.1 == NONE || (m.1 as usize) < IFACES.len());
                assert!(m.2 & 3 != 3 && (m.2 >> 6) & 7 != 7 && m.2 >> 14 == 0);
            }
            // No interface is above itself.
            assert!(Iface(i as u16).above().count() < 16, "{}", name_at(row.0));
        }
        assert_eq!(counted, MEMBERS.len());
        // The same members by name: each row is a member that is there, of that name, and the
        // rows are in the order a look-up reads them in.
        assert_eq!(BY_NAME.len(), MEMBERS.len());
        for (i, row) in BY_NAME.iter().enumerate() {
            assert!((row.1 as usize) < IFACES.len());
            let own = Iface(row.1).own();
            assert_eq!(own[row.2 as usize].0, row.0, "{}", name_at(row.0));
            let before = i.checked_sub(1).map(|j| &BY_NAME[j]);
            assert!(before.is_none_or(|b| (name_at(b.0), b.1) < (name_at(row.0), row.1)), "{}", name_at(row.0));
            // One name, one place in `NAMES`.
            assert!(before.is_none_or(|b| (b.0 == row.0) == (name_at(b.0) == name_at(row.0))));
        }
        // A name before the first, after the last, and between two: no rows.
        for none in ["", "!", "zzzz", "querySelecter", "QuerySelector"] {
            assert!(named(none).is_empty(), "{}", none);
        }
        assert_eq!(named("querySelector").len(), 3);
        assert_eq!(data::BROWSERS, ["chrome", "firefox", "safari", "webview_android", "webview_ios"]);
    }

    #[test]
    fn an_interface_is_found_by_its_exact_name() {
        for n in ["Document", "Window", "Storage", "URL", "HTMLElement", "console", "CSS", "ANGLE_instanced_arrays", "XSLTProcessor"] {
            assert_eq!(iface(n).map(Iface::name), Some(n));
        }
        for n in ["document", "DOCUMENT", "Documen", "Documentt", "", "Document ", "Dôcument", "Math", "JSON", "Uint8Array", "WorkerGlobalScope", "EventInit", "EventListener"] {
            assert_eq!(iface(n), None, "{}", n);
        }
    }

    #[test]
    fn each_root_object_is_what_the_window_has() {
        for (root, of) in [
            ("window", "Window"),
            ("document", "Document"),
            ("navigator", "Navigator"),
            ("location", "Location"),
            ("history", "History"),
            ("screen", "Screen"),
            ("localStorage", "Storage"),
            ("sessionStorage", "Storage"),
            ("console", "console"),
            ("performance", "Performance"),
            ("indexedDB", "IDBFactory"),
            ("caches", "CacheStorage"),
            ("customElements", "CustomElementRegistry"),
            ("visualViewport", "VisualViewport"),
        ] {
            assert_eq!(object(root).map(Iface::name), Some(of), "{}", root);
        }
        // Every object `quillo check` takes as a root is one here.
        for root in crate::check::BROWSER_OBJECTS {
            assert!(object(root).is_some(), "{}", root);
        }
        // A function of the window's, a text, a class, a namespace that is no root's spelling,
        // and what is nothing.
        for n in ["alert", "name", "URL", "Document", "CSS", "innerWidth", "nothing", ""] {
            assert_eq!(object(n).filter(|i| !i.is_namespace()), None, "{}", n);
        }
        assert_eq!(object("CSS").map(Iface::name), Some("CSS"));
    }

    /// The class roots of the check's list that the Web IDL does not define are JavaScript's own
    /// data (the typed arrays and buffers): held here so that a change of either list is seen.
    #[test]
    fn the_class_roots_without_an_interface_are_javascripts_own() {
        let mut without: Vec<&str> = crate::check::BROWSER_GLOBALS.iter().copied().filter(|n| n.starts_with(|c: char| c.is_ascii_uppercase()) && crate::check::browser_root(n) && class(n).is_none() && iface(n).is_none()).collect();
        without.sort();
        // `NodeFilter` is a callback with constants, which the table does not hold.
        assert_eq!(without, ["ArrayBuffer", "BigInt64Array", "BigUint64Array", "DataView", "Float16Array", "Float32Array", "Float64Array", "Int16Array", "Int32Array", "Int8Array", "NodeFilter", "SharedArrayBuffer", "Uint16Array", "Uint32Array", "Uint8Array", "Uint8ClampedArray"]);
        for n in ["URL", "URLSearchParams", "AbortController", "Headers", "FormData", "Blob", "File", "FileReader", "WebSocket", "EventSource", "BroadcastChannel", "IntersectionObserver", "ResizeObserver", "MutationObserver", "TextEncoder", "TextDecoder", "Image", "Audio", "CustomEvent", "Event"] {
            assert!(crate::check::browser_root(n), "{}", n);
            assert!(class(n).is_some_and(Iface::is_class), "{}", n);
        }
    }

    #[test]
    fn a_member_says_what_it_is_and_what_it_gives() {
        let q = member("Document", "querySelector");
        assert_eq!((q.kind(), q.gives().map(Iface::name), q.nullable(), q.promise(), q.is_static()), (Kind::Operation, Some("Element"), true, false, false));
        assert_eq!(q.of.name(), "Document");
        // From above: `Node`'s and `EventTarget`'s, and the nearest one of a name.
        assert_eq!(member("Document", "appendChild").of.name(), "Node");
        assert_eq!(member("HTMLInputElement", "addEventListener").of.name(), "EventTarget");
        assert_eq!(member("HTMLInputElement", "value").plain(), Plain::Text);
        let body = member("Document", "body");
        // (Not one that may be null: a page's own code runs once the document has its body.)
        assert_eq!((body.kind(), body.gives().map(Iface::name), body.nullable(), body.readonly()), (Kind::Attribute, Some("HTMLElement"), false, false));
        assert!(!member("Document", "documentElement").nullable() && !member("Document", "head").nullable() && !member("Window", "parent").nullable());
        assert!(member("Document", "activeElement").nullable() && member("Window", "top").nullable() && member("Node", "parentNode").nullable());
        // Read-only and not.
        assert!(member("Location", "origin").readonly() && !member("Location", "href").readonly());
        assert!(member("Window", "document").readonly() && !member("Window", "name").readonly());
        assert!(member("Document", "documentElement").readonly());
        // A Promise, and what it settles to.
        let w = member("Clipboard", "writeText");
        assert_eq!((w.promise(), w.plain(), w.gives()), (true, Plain::Nothing, None));
        let r = member("Clipboard", "readText");
        assert_eq!((r.promise(), r.plain()), (true, Plain::Text));
        let open = member("CacheStorage", "open");
        assert_eq!((open.promise(), open.gives().map(Iface::name)), (true, Some("Cache")));
        assert!(!member("Storage", "getItem").promise() && member("Storage", "getItem").nullable());
        assert_eq!(member("Storage", "getItem").plain(), Plain::Text);
        // Plain values.
        assert_eq!(member("Window", "innerWidth").plain(), Plain::Number);
        assert_eq!(member("Navigator", "onLine").plain(), Plain::Bool);
        assert_eq!(member("Navigator", "languages").plain(), Plain::List);
        assert_eq!(member("Storage", "clear").plain(), Plain::Nothing);
        assert_eq!(member("History", "state").plain(), Plain::Any);
        // A chain: document.documentElement.dataset, navigator.clipboard, an element's style.
        assert_eq!(member("Document", "documentElement").gives().map(Iface::name), Some("Element"));
        assert_eq!(member("HTMLElement", "dataset").gives().map(Iface::name), Some("DOMStringMap"));
        assert_eq!(member("Navigator", "clipboard").gives().map(Iface::name), Some("Clipboard"));
        // A style is a `CSSStyleProperties`, which has its properties from `CSSStyleDeclaration`.
        assert_eq!(member("HTMLElement", "style").gives().map(Iface::name), Some("CSSStyleProperties"));
        assert_eq!(member("CSSStyleProperties", "backgroundColor").of.name(), "CSSStyleDeclaration");
        assert_eq!(member("Window", "getComputedStyle").gives().map(Iface::name), Some("CSSStyleProperties"));
        assert_eq!(member("Window", "localStorage").gives().map(Iface::name), Some("Storage"));
        assert_eq!(member("Window", "window").gives().map(Iface::name), Some("Window"));
        // Static members, a constant, a namespace's function.
        assert!(member("URL", "canParse").is_static() && !member("URL", "href").is_static());
        assert_eq!((member("Node", "ELEMENT_NODE").kind(), member("Node", "ELEMENT_NODE").readonly()), (Kind::Constant, true));
        assert!(member("console", "log").is_static() && member("console", "log").kind() == Kind::Operation);
        // What is not there, by a near name, another case, and nothing.
        let document = iface("Document").unwrap();
        for n in ["querySelecter", "queryselector", "QuerySelector", "", "querySelector ", "body.x"] {
            assert!(document.member(n).is_none(), "{}", n);
        }
        assert!(document.member_names().any(|n| n == "querySelector") && document.member_names().any(|n| n == "addEventListener"));
    }

    #[test]
    fn classes_namespaces_and_members_by_name() {
        for n in ["URL", "URLSearchParams", "AbortController", "Headers", "FormData", "Blob", "WebSocket", "Event", "CustomEvent", "Document"] {
            assert!(iface(n).unwrap().is_class(), "{}", n);
        }
        for n in ["Navigator", "Location", "History", "Storage", "Window", "Element", "Node", "console", "CSSStyleDeclaration"] {
            assert!(!iface(n).unwrap().is_class(), "{}", n);
        }
        assert!(iface("console").unwrap().is_namespace() && iface("CSS").unwrap().is_namespace() && !iface("Document").unwrap().is_namespace());
        // Members by a name no table lists: a storage's keys, a data set's, the window's (a
        // page's scripts), a form's controls (from above too: `HTMLFormElement` has its own), a
        // style's properties.
        for n in ["Storage", "DOMStringMap", "Window", "HTMLFormElement", "CSSStyleDeclaration", "Document"] {
            assert!(iface(n).unwrap().has_named(), "{}", n);
        }
        for n in ["Navigator", "Location", "History", "Element", "HTMLElement", "URL", "Clipboard", "console"] {
            assert!(!iface(n).unwrap().has_named(), "{}", n);
        }
        // A class by a second name, and what is none: a namespace, a root object, nothing.
        assert_eq!(class("Image").map(Iface::name), Some("HTMLImageElement"));
        assert_eq!(class("Audio").map(Iface::name), Some("HTMLAudioElement"));
        assert_eq!(class("Option").map(Iface::name), Some("HTMLOptionElement"));
        assert_eq!(class("URL").map(Iface::name), Some("URL"));
        assert_eq!(member("URL", "href").name, "href");
        for n in ["console", "CSS", "document", "image", "Imag", "Images", ""] {
            assert_eq!(class(n), None, "{}", n);
        }
        assert_eq!(iface("HTMLInputElement").unwrap().above().map(Iface::name).collect::<Vec<_>>(), ["HTMLInputElement", "HTMLElement", "Element", "Node", "EventTarget"]);
        assert_eq!(iface("EventTarget").unwrap().parent(), None);
    }

    #[test]
    fn a_member_of_an_interface_below_is_one_a_value_may_have() {
        let element = iface("Element").unwrap();
        // Its own, and one from above: that one alone.
        assert_eq!(element.may_have("id").iter().map(|m| m.of.name()).collect::<Vec<_>>(), ["Element"]);
        assert_eq!(element.may_have("appendChild").iter().map(|m| m.of.name()).collect::<Vec<_>>(), ["Node"]);
        // None of its own: each interface below that writes one, an `<input>`'s and others'.
        let value: Vec<&str> = element.may_have("value").iter().map(|m| m.of.name()).collect();
        assert!(value.contains(&"HTMLInputElement") && value.contains(&"HTMLSelectElement") && value.len() > 5, "{:?}", value);
        assert!(element.may_have("value").iter().all(|m| !m.is_static()));
        // A style is every kind of element's, and the same thing in each.
        let style = element.may_have("style");
        assert!(style.len() >= 2 && style.iter().all(|m| m.gives().map(Iface::name) == Some("CSSStyleProperties")), "{:?}", style);
        // No element has it, nor anything else.
        for n in ["vlaue", "", "Value", "querySelecter"] {
            assert!(element.may_have(n).is_empty(), "{}", n);
        }
        assert!(iface("Navigator").unwrap().may_have("value").is_empty());
        // Below: every element, and nothing that is not one.
        let below: Vec<&str> = element.below().map(Iface::name).collect();
        assert!(below.contains(&"HTMLElement") && below.contains(&"HTMLInputElement") && below.contains(&"SVGSVGElement"), "{}", below.len());
        assert!(!below.contains(&"Element") && !below.contains(&"Node") && !below.contains(&"Document") && !below.contains(&"Text"));
        assert_eq!(iface("HTMLInputElement").unwrap().below().count(), 0);
        assert!(iface("EventTarget").unwrap().below().count() > 300);
    }

    #[test]
    fn a_styles_properties_are_its_members() {
        for n in ["backgroundColor", "color", "display", "cssFloat", "gridTemplateColumns", "cssText", "setProperty"] {
            assert!(iface("CSSStyleDeclaration").unwrap().member(n).is_some(), "{}", n);
        }
        assert_eq!(member("CSSStyleDeclaration", "backgroundColor").plain(), Plain::Text);
        assert!(!member("CSSStyleDeclaration", "backgroundColor").readonly());
        for n in ["background-color", "colour", "custom-property", "--x"] {
            assert!(iface("CSSStyleDeclaration").unwrap().member(n).is_none(), "{}", n);
        }
    }

    #[test]
    fn the_browsers_that_lack_a_member_are_named() {
        // In every one of the five.
        assert_eq!(member("Document", "querySelector").lacks().count(), 0);
        assert_eq!(member("Storage", "getItem").lacks().count(), 0);
        assert_eq!(iface("Document").unwrap().lacks().count(), 0);
        // Desktop Firefox has `navigator.share` behind a setting only, and Android's web view
        // does not have it.
        assert_eq!(member("Navigator", "share").lacks().collect::<Vec<_>>(), ["firefox", "webview_android"]);
        // Web Serial: no Safari, and neither phone's web view.
        assert_eq!(member("Navigator", "serial").lacks().collect::<Vec<_>>(), ["safari", "webview_android", "webview_ios"]);
        assert!(iface("Serial").unwrap().lacks().any(|b| b == "safari"));
        // A member the compat data says nothing of lacks nowhere.
        assert_eq!(member("CSSStyleDeclaration", "cssFloat").lacks().count(), 0);
    }
}
