// Writes src/web_map_data.rs: the browser's interfaces, their members and what each gives, for
// `quillo check` and the compiler (src/web_map.rs reads it), from two pinned data sets
// (FEEDBACK124.md, Q-2012, Q-2016 and Q-2018; branch feedback123-130):
//
//   @webref/idl               the Web IDL of the web platform's specifications
//                             (https://github.com/w3c/webref), MIT, Copyright (c) 2020 World Wide
//                             Web Consortium
//   @mdn/browser-compat-data  which browsers have each member
//                             (https://github.com/mdn/browser-compat-data), CC0-1.0
//
// Neither is in this repository, and nothing is fetched here or as Quillo is built: the two
// archives are downloaded by hand, and this script takes only the bytes whose SHA-512 is below.
//
//   npm pack @webref/idl@3.88.2 @mdn/browser-compat-data@8.1.13      # in an empty folder
//   node scripts/web-map.mjs webref-idl-3.88.2.tgz mdn-browser-compat-data-8.1.13.tgz
//   node scripts/web-map.mjs <idl.tgz> <bcd.tgz> --check   # say whether the file would change
//
// To move to newer data: change the versions and hashes here (`npm view <name>@<version>
// dist.integrity`), run it, and run `cargo test --lib web_map`, which holds what the check relies on.
//
// The archives are read in memory (gzip, then tar's headers): no file of theirs is written, and
// no code of theirs is run. The Web IDL is read by the small reader below, which knows the
// definitions and members the specifications use and stops at anything else.

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";
import { fileURLToPath } from "node:url";

const PINS = [
  { name: "@webref/idl", version: "3.88.2", sha512: "KhGnUrlPtDmiJVm5W1X+Ln6JXW1gdeKwTUBs2qtwQOXGg7XXUzhRv19WpKkBF3T4MIhj4T3fH1KyhC5WOx9Ojg==" },
  { name: "@mdn/browser-compat-data", version: "8.1.13", sha512: "g1JR8GXfzPYUt7VhVAFmA+/hi9YwrLVe1ZphkICGj99WntzAvRZz1Saycfv/7DKleDGKHY0pUonJhDDAf4JQiQ==" },
];

// The browsers a member is asked of, each a bit of `lacks`: the three engines and the two web
// views Quillo's phone apps run in.
const BROWSERS = ["chrome", "firefox", "safari", "webview_android", "webview_ios"];

// Interfaces whose members are not all in the Web IDL: a page's scripts add names to the window,
// and a style's properties are written in prose (they are added below from the compat data).
// An unknown member of one is said only when a known one is near it.
const NAMED_MORE = ["Window", "CSSStyleDeclaration"];

const args = process.argv.slice(2).filter((a) => !a.startsWith("--"));
const check = process.argv.includes("--check");
if (args.length !== 2) {
  console.error("usage: node scripts/web-map.mjs <webref-idl.tgz> <browser-compat-data.tgz> [--check]");
  process.exit(2);
}

/// The files of a `.tgz`, by name, after its hash is the pinned one.
function archive(file, pin) {
  const bytes = fs.readFileSync(file);
  const got = crypto.createHash("sha512").update(bytes).digest("base64");
  if (got !== pin.sha512) {
    console.error(`${file} is not ${pin.name}@${pin.version}: its SHA-512 is ${got}`);
    process.exit(2);
  }
  const tar = zlib.gunzipSync(bytes);
  const files = new Map();
  for (let at = 0; at + 512 <= tar.length; ) {
    const head = tar.subarray(at, at + 512);
    if (head.every((b) => b === 0)) break;
    const text = (from, to) => head.subarray(from, to).toString("latin1").replace(/\0.*$/s, "");
    const size = parseInt(text(124, 136).trim() || "0", 8);
    const kind = text(156, 157);
    const name = (text(345, 500) ? text(345, 500) + "/" : "") + text(0, 100);
    if (kind === "0" || kind === "") files.set(name, tar.subarray(at + 512, at + 512 + size));
    at += 512 + Math.ceil(size / 512) * 512;
  }
  return files;
}

const idlFiles = archive(args[0], PINS[0]);
const bcdFiles = archive(args[1], PINS[1]);
const bcd = JSON.parse(bcdFiles.get("package/data.json").toString("utf8"));

// ---- the Web IDL's reader -------------------------------------------------------------------

function tokens(text) {
  const out = [];
  const re = /\s+|\/\/[^\n]*|\/\*[\s\S]*?\*\/|("[^"]*")|(\.\.\.)|(-?Infinity\b|-?[0-9][\w.+-]*)|([A-Za-z_][\w-]*)|([^\s])/g;
  for (let m; (m = re.exec(text)); ) {
    if (m[1] || m[2] || m[3] || m[4] || m[5]) out.push(m[0]);
  }
  return out;
}

// Sets, not objects: a token may be `constructor` or `toString`, which every object has.
const OPEN = new Set(["(", "[", "{", "<"]);
const CLOSE = new Set([")", "]", "}", ">"]);

/// The tokens from `at` up to the first `stop` that is in no bracket; where it is.
function until(toks, at, stop) {
  let depth = 0;
  let i = at;
  for (; i < toks.length; i++) {
    const t = toks[i];
    if (depth === 0 && stop.includes(t)) break;
    if (OPEN.has(t)) depth++;
    else if (CLOSE.has(t)) depth--;
  }
  if (i >= toks.length) throw new Error(`no ${stop.join(" or ")} after: ${toks.slice(at, at + 12).join(" ")}`);
  return [toks.slice(at, i), i];
}

/// `[A, B=(C,D)]` before a definition or a member: its text, and where what follows starts.
function extended(toks, at) {
  if (toks[at] !== "[") return ["", at];
  let depth = 0;
  let i = at;
  for (; i < toks.length; i++) {
    if (toks[i] === "[") depth++;
    else if (toks[i] === "]" && --depth === 0) break;
  }
  return [toks.slice(at + 1, i).join(" "), i + 1];
}

const WORDS = new Set(["unsigned", "unrestricted", "long", "short", "float", "double", "byte", "octet", "boolean", "bigint", "undefined", "any", "object", "symbol"]);

/// A type at `at`: `{ name, of: [types], nullable }` (a union's name is "or"), and where it ends.
function type(toks, at) {
  let i = at;
  while (toks[i] === "[") i = extended(toks, i)[1];
  let t;
  if (toks[i] === "(") {
    const of = [];
    i++;
    for (;;) {
      const [one, next] = type(toks, i);
      of.push(one);
      i = next;
      if (toks[i] === "or") i++;
      else if (toks[i] === ")") break;
      else throw new Error(`in a union: ${toks.slice(at, i + 1).join(" ")}`);
    }
    i++;
    t = { name: "or", of, nullable: false };
  } else if (WORDS.has(toks[i])) {
    const words = [];
    while (WORDS.has(toks[i])) words.push(toks[i++]);
    t = { name: words.join(" "), of: [], nullable: false };
  } else if (/^[A-Za-z_]/.test(toks[i] ?? "")) {
    t = { name: toks[i++].replace(/^_/, ""), of: [], nullable: false };
    if (toks[i] === "<") {
      i++;
      for (;;) {
        const [one, next] = type(toks, i);
        t.of.push(one);
        i = next;
        if (toks[i] === ",") i++;
        else if (toks[i] === ">") break;
        else throw new Error(`in ${t.name}<...>: ${toks.slice(at, i + 1).join(" ")}`);
      }
      i++;
    }
  } else {
    throw new Error(`no type at: ${toks.slice(at, at + 8).join(" ")}`);
  }
  if (toks[i] === "?") {
    t.nullable = true;
    i++;
  }
  return [t, i];
}

/// One member's tokens (its `;` taken off) as what it adds to its interface.
function member(toks) {
  let i = 0;
  let ext = "";
  while (toks[i] === "[") {
    const [one, next] = extended(toks, i);
    ext += one + " ";
    i = next;
  }
  toks = toks.slice(i);
  // `[PutForwards=href] readonly attribute Location location`: setting it sets another, so it is
  // set (`window.location = "/next"`); `[Replaceable]` and `[LegacyLenientSetter]` take a set too.
  const settable = /\b(PutForwards|Replaceable|LegacyLenientSetter)\b/.test(ext);
  if (toks.length === 0) return [];
  if (toks[0] === "const") {
    const [t, next] = type(toks, 1);
    return [{ kind: "const", name: toks[next], type: t, readonly: true, static: true }];
  }
  if (toks[0] === "constructor") return [{ kind: "constructor" }];
  const lead = [];
  i = 0;
  // These come first; an operation of such a name has its type before it. (What follows may
  // open with `(`: `getter (RadioNodeList or Element) (DOMString name)`.)
  while (["static", "stringifier", "inherit", "readonly", "getter", "setter", "deleter", "legacycaller", "async"].includes(toks[i]) && toks[i + 1] !== undefined) lead.push(toks[i++]);
  const isStatic = lead.includes("static");
  if (toks[i] === "attribute") {
    const [t, next] = type(toks, i + 1);
    if (next !== toks.length - 1) throw new Error(`attribute: ${toks.join(" ")}`);
    const out = [{ kind: "attribute", name: toks[next].replace(/^_/, ""), type: t, readonly: lead.includes("readonly") && !settable, static: isStatic }];
    if (lead.includes("stringifier")) out.push({ kind: "operation", name: "toString", type: { name: "DOMString", of: [], nullable: false }, static: false });
    return out;
  }
  const op = (name, t) => ({ kind: "operation", name, type: t ?? { name: "any", of: [], nullable: false }, static: false });
  const likes = { iterable: ["entries", "forEach", "keys", "values"], maplike: ["entries", "forEach", "get", "has", "keys", "values"], setlike: ["entries", "forEach", "has", "keys", "values"] };
  const like = toks[i] === "async_iterable" ? "iterable" : toks[i];
  if (Object.hasOwn(likes, like) && toks[i + 1] === "<") {
    const isAsync = lead.includes("async") || toks[i] === "async_iterable";
    const out = (isAsync ? ["entries", "keys", "values"] : likes[like]).map((n) => op(n));
    if (like !== "iterable") {
      out.push({ kind: "attribute", name: "size", type: { name: "unsigned long", of: [], nullable: false }, readonly: true, static: false });
      if (!lead.includes("readonly")) out.push(...(like === "maplike" ? ["set", "clear", "delete"] : ["add", "clear", "delete"]).map((n) => op(n)));
    }
    return out;
  }
  if (toks.length === 1 && toks[0] === "stringifier") return [op("toString", { name: "DOMString", of: [], nullable: false })];
  // An operation: its type, a name unless it is a getter, setter or deleter without one, `(`.
  const [t, next] = type(toks, i);
  const named = toks[next] !== "(";
  const open = named ? next + 1 : next;
  if (toks[open] !== "(" || toks[toks.length - 1] !== ")") throw new Error(`operation: ${toks.join(" ")}`);
  const out = [];
  if (named) out.push({ kind: "operation", name: toks[next].replace(/^_/, ""), type: t, static: isStatic });
  if (lead.includes("stringifier")) out.push(op("toString", { name: "DOMString", of: [], nullable: false }));
  if (lead.includes("getter") || lead.includes("setter") || lead.includes("deleter")) {
    // By a name (`storage.theme`, `form.email`) and not by a number.
    const [first] = type(toks, open + 1);
    if (["DOMString", "USVString", "ByteString", "CSSOMString"].includes(first.name)) out.push({ kind: "named" });
  }
  return out;
}

const defs = { interface: new Map(), mixin: new Map(), namespace: new Map() };
const partials = [];
const includes = [];
const typedefs = new Map();
const enums = new Set();
const others = new Set(); // dictionaries, callbacks and callback interfaces: values with no members here

function body(toks, at) {
  // `{ member; member; }`: each member's tokens.
  if (toks[at] !== "{") throw new Error(`no { at: ${toks.slice(at, at + 6).join(" ")}`);
  const members = [];
  let i = at + 1;
  while (toks[i] !== "}") {
    const [one, end] = until(toks, i, [";"]);
    members.push(one);
    i = end + 1;
  }
  return [members, i + 1];
}

for (const [name, bytes] of [...idlFiles].sort(([a], [b]) => (a < b ? -1 : 1))) {
  if (!name.endsWith(".idl")) continue;
  const toks = tokens(bytes.toString("utf8"));
  let i = 0;
  try {
    while (i < toks.length) {
      let ext;
      [ext, i] = extended(toks, i);
      let partial = false;
      if (toks[i] === "partial") {
        partial = true;
        i++;
      }
      const word = toks[i];
      if (word === "interface" || word === "namespace") {
        const kind = word === "namespace" ? "namespace" : toks[i + 1] === "mixin" ? "mixin" : "interface";
        i += kind === "mixin" ? 2 : 1;
        const def = { name: toks[i++], kind, ext, parent: null, members: [] };
        if (toks[i] === ":") {
          def.parent = toks[i + 1];
          i += 2;
        }
        let raw;
        [raw, i] = body(toks, i);
        for (const m of raw) def.members.push(...member(m));
        if (toks[i] !== ";") throw new Error(`no ; after ${def.name}`);
        i++;
        if (partial) partials.push(def);
        else if (defs[kind].has(def.name)) throw new Error(`${def.name} twice`);
        else defs[kind].set(def.name, def);
      } else if (word === "dictionary" || (word === "callback" && toks[i + 1] === "interface")) {
        i += word === "callback" ? 2 : 1;
        others.add(toks[i]);
        const [, open] = until(toks, i, ["{"]);
        const [, end] = body(toks, open);
        i = end + 1;
      } else if (word === "enum") {
        enums.add(toks[i + 1]);
        i = until(toks, i, [";"])[1] + 1;
      } else if (word === "callback") {
        others.add(toks[i + 1]);
        i = until(toks, i, [";"])[1] + 1;
      } else if (word === "typedef") {
        const [t, next] = type(toks, i + 1);
        typedefs.set(toks[next], t);
        if (toks[next + 1] !== ";") throw new Error(`typedef ${toks[next]}`);
        i = next + 2;
      } else if (toks[i + 1] === "includes") {
        includes.push([toks[i], toks[i + 2]]);
        i += 4;
      } else {
        throw new Error(`what is this: ${toks.slice(i, i + 8).join(" ")}`);
      }
    }
  } catch (e) {
    console.error(`${name}: ${e.message} (at token ${i}: ${toks.slice(Math.max(0, i - 6), i + 6).join(" ")})`);
    process.exit(1);
  }
}

// ---- partials and mixins into their interfaces; what the window has -------------------------

for (const p of partials) {
  const into = defs[p.kind].get(p.name);
  if (!into) throw new Error(`partial ${p.kind} ${p.name} has no ${p.kind}`);
  into.members.push(...p.members);
}
for (const [to, mixin] of includes) {
  const into = defs.interface.get(to);
  const from = defs.mixin.get(mixin);
  if (!into || !from) throw new Error(`${to} includes ${mixin}: one is not there`);
  into.members.push(...from.members);
}

/// `[Exposed=Window]`, `[Exposed=(Window,Worker)]`, `[Exposed=*]`: a page has it. One with no
/// such word (a namespace of old) has it too.
function onAPage(ext) {
  const m = /Exposed\s*=\s*(\([^)]*\)|\*|\w+)/.exec(ext);
  return !m || m[1] === "*" || m[1].replace(/[()\s]/g, "").split(",").includes("Window");
}

const all = [...defs.interface.values(), ...defs.namespace.values()].filter((d) => onAPage(d.ext));
all.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
const index = new Map(all.map((d, i) => [d.name, i]));
// `[LegacyWindowAlias=SVGRect] interface DOMRect`: an older name some specifications still write.
const aliases = new Map();
for (const d of all) {
  const m = /LegacyWindowAlias\s*=\s*(\([^)]*\)|\w+)/.exec(d.ext);
  if (m) for (const a of m[1].replace(/[()\s]/g, "").split(",")) aliases.set(a, d.name);
}
if (all.length >= 0xffff) throw new Error("more interfaces than a u16 names");

const PRIM = { none: 0, str: 1, num: 2, bool: 3, undefined: 4, any: 5, list: 6 };
// `CSSOMString` is said in prose (CSSOM: one of the two strings), not as a typedef.
const STRINGS = new Set(["DOMString", "USVString", "ByteString", "CSSOMString"]);
const NUMBERS = new Set(["byte", "octet", "short", "unsigned short", "long", "unsigned long", "long long", "unsigned long long", "float", "unrestricted float", "double", "unrestricted double", "bigint"]);

/// What a member's type gives: an interface of the table's, or a kind of plain value; whether it
/// is a Promise (then the rest is what it settles to) and whether it may be null.
function gives(t, depth = 0) {
  if (depth > 32) throw new Error("a typedef names itself");
  const plain = (prim) => ({ iface: null, prim, promise: false, nullable: t.nullable });
  if (t.name === "Promise") {
    const inner = t.of[0] ? gives(t.of[0], depth + 1) : { iface: null, prim: PRIM.any, nullable: false };
    return { ...inner, promise: true };
  }
  if (t.name === "or") {
    const parts = t.of.map((p) => gives(p, depth + 1));
    // (A Promise or the thing itself is neither surely: where what a member gives is sure, a
    // call of it is not waited for; FEEDBACK124.md, Q-2017; branch feedback123-130.)
    const same = parts.every((p) => p.iface === parts[0].iface && p.prim === parts[0].prim && p.promise === parts[0].promise);
    return {
      iface: same ? parts[0].iface : null,
      prim: same ? parts[0].prim : PRIM.none,
      promise: parts.every((p) => p.promise),
      nullable: t.nullable || parts.some((p) => p.nullable),
    };
  }
  if (typedefs.has(t.name)) {
    const inner = gives(typedefs.get(t.name), depth + 1);
    return { ...inner, nullable: inner.nullable || t.nullable };
  }
  // `WindowProxy` is said in prose (HTML: what a script holds of a window): the window.
  if (t.name === "WindowProxy") return { iface: "Window", prim: PRIM.none, promise: false, nullable: t.nullable };
  if (index.has(t.name)) return { iface: t.name, prim: PRIM.none, promise: false, nullable: t.nullable };
  if (aliases.has(t.name) && index.has(aliases.get(t.name))) return { iface: aliases.get(t.name), prim: PRIM.none, promise: false, nullable: t.nullable };
  if (STRINGS.has(t.name) || enums.has(t.name)) return plain(PRIM.str);
  if (NUMBERS.has(t.name)) return plain(PRIM.num);
  if (t.name === "boolean") return plain(PRIM.bool);
  if (t.name === "undefined") return plain(PRIM.undefined);
  if (t.name === "any" || t.name === "object") return plain(PRIM.any);
  if (["sequence", "FrozenArray", "ObservableArray"].includes(t.name)) return plain(PRIM.list);
  if (t.name === "record" || t.name === "symbol" || others.has(t.name) || defs.interface.has(t.name) || defs.mixin.has(t.name)) return plain(PRIM.none);
  // JavaScript's own, which the Web IDL names without defining.
  if (/^(ArrayBuffer|SharedArrayBuffer|DataView|(Big)?(Int|Uint|Float)\d+(Clamped)?Array)$/.test(t.name)) return plain(PRIM.none);
  throw new Error(`a type nothing defines: ${t.name}`);
}

// ---- which browsers lack a member -----------------------------------------------------------

/// The bits of `BROWSERS` that say they do not have what `compat` is about. A browser that says
/// nothing, or has it behind a setting only, or had it and took it out, counts as said.
function lacks(compat) {
  const support = compat?.__compat?.support;
  if (!support) return 0;
  let bits = 0;
  BROWSERS.forEach((b, i) => {
    const said = support[b];
    if (said === undefined) return;
    const each = Array.isArray(said) ? said : [said];
    if (each.some((s) => s.version_added === null || s.version_added === undefined || s.version_added === "mirror")) return;
    const has = each.some((s) => s.version_added && !s.version_removed && !s.flags);
    if (!has) bits |= 1 << i;
  });
  return bits;
}

// A browser may have a member one interface up or down from where the specification now writes
// it (`cssFloat`: on `CSSStyleDeclaration` in Chrome, on `CSSStyleProperties` in Firefox and
// Safari), and the compat data follows the browser. So a member is lacking only where every
// interface of its line that the data has it under says so.
const below = new Map(all.map((d) => [d.name, []]));
for (const d of all) if (d.parent !== null && below.has(d.parent)) below.get(d.parent).push(d.name);
function line(name) {
  const out = [];
  for (let up = name, n = 0; up && n < 64; up = defs.interface.get(up)?.parent ?? null, n++) out.push(up);
  for (let i = 0, down = [...below.get(name)]; i < down.length; i++) {
    out.push(down[i]);
    down.push(...below.get(down[i]));
  }
  return out;
}
function memberLacks(ifaceLine, key) {
  let bits = (1 << BROWSERS.length) - 1;
  let found = false;
  for (const i of ifaceLine) {
    const entry = bcd.api[i]?.[key];
    if (entry?.__compat) {
      found = true;
      bits &= lacks(entry);
    }
  }
  return found ? bits : 0;
}

const KIND = { attribute: 0, operation: 1, const: 2 };
const FLAG = { readonly: 1 << 2, static: 1 << 3, promise: 1 << 4, nullable: 1 << 5 };
const IFACE = { class: 1, namespace: 2, named: 4 };

/// Members the standard's text lets be null and a page's own code always finds: its code runs once
/// the document has its root, head and body, and a page always has a parent (itself, at the top).
/// (FEEDBACK124.md, Q-2016; branch feedback123-130.)
const ALWAYS_THERE = new Set(["Document.body", "Document.documentElement", "Document.head", "Window.parent"]);

const names = new Map();
let blob = "";
function nameRef(s) {
  if (!/^[\x21-\x7e]+$/.test(s) || s.length > 255) throw new Error(`a name the table cannot hold: ${JSON.stringify(s)}`);
  if (!names.has(s)) {
    names.set(s, blob.length);
    blob += s;
  }
  return (names.get(s) << 8) | s.length;
}

const ifaceRows = [];
const memberRows = [];
// Each member by its name: what a look-up by name reads, with no list to make when a check starts.
const byNameRows = [];
for (const d of all) {
  const api = bcd.api[d.name];
  // Several of one name (an operation with more than one form, an attribute a partial repeats):
  // one member, with what all of them agree on.
  const byName = new Map();
  let flags = d.kind === "namespace" ? IFACE.namespace : 0;
  for (const m of d.members) {
    if (m.kind === "constructor") flags |= IFACE.class;
    else if (m.kind === "named") flags |= IFACE.named;
    else {
      const g = gives(m.type);
      const one = { kind: m.kind, readonly: !!m.readonly, static: !!m.static || d.kind === "namespace", ...g };
      if (ALWAYS_THERE.has(`${d.name}.${m.name}`)) one.nullable = false;
      const had = byName.get(m.name);
      if (!had) byName.set(m.name, one);
      else {
        if (had.iface !== one.iface || had.prim !== one.prim || had.promise !== one.promise) {
          had.iface = null;
          had.prim = PRIM.none;
        }
        had.promise = had.promise && one.promise;
        had.nullable = had.nullable || one.nullable;
        had.readonly = had.readonly && one.readonly;
        if (had.kind !== one.kind) had.kind = "operation";
      }
    }
  }
  if (NAMED_MORE.includes(d.name)) flags |= IFACE.named;
  if (d.name === "CSSStyleDeclaration") {
    // A style's properties, as a program writes them (`el.style.backgroundColor`): each a text.
    for (const [prop, compat] of Object.entries(bcd.css.properties)) {
      if (!/^-?[a-z][a-z0-9-]*$/.test(prop) || prop === "custom-property") continue;
      const camel = prop.replace(/^-/, "").replace(/-([a-z0-9])/g, (_, c) => c.toUpperCase());
      if (!byName.has(camel)) byName.set(camel, { kind: "attribute", readonly: false, static: false, iface: null, prim: PRIM.str, promise: false, nullable: false, lacks: lacks(compat) });
    }
    if (!byName.has("cssFloat")) byName.set("cssFloat", { kind: "attribute", readonly: false, static: false, iface: null, prim: PRIM.str, promise: false, nullable: false });
  }
  const first = memberRows.length;
  const ifaceLine = line(d.name);
  for (const name of [...byName.keys()].sort()) {
    const m = byName.get(name);
    const missing = m.lacks ?? memberLacks(ifaceLine, m.static && d.kind !== "namespace" ? `${name}_static` : name);
    const f = KIND[m.kind] | (m.readonly ? FLAG.readonly : 0) | (m.static ? FLAG.static : 0) | (m.promise ? FLAG.promise : 0) | (m.nullable ? FLAG.nullable : 0) | (m.prim << 6) | (missing << 9);
    byNameRows.push([name, index.get(d.name), memberRows.length - first]);
    memberRows.push(`(${nameRef(name)}, ${m.iface === null ? 0xffff : index.get(m.iface)}, ${f})`);
  }
  if (memberRows.length - first > 0xffff) throw new Error(`${d.name} has more members than a u16 counts`);
  const parent = d.parent === null ? 0xffff : index.get(d.parent);
  if (parent === undefined) throw new Error(`${d.name}'s parent ${d.parent} is not on a page`);
  ifaceRows.push(`(${nameRef(d.name)}, ${parent}, ${flags | (lacks(api) << 3)}, ${first}, ${memberRows.length - first})`);
}
if (blob.length >= 1 << 24) throw new Error("the names are longer than 24 bits address");
byNameRows.sort(([a, i], [b, j]) => (a < b ? -1 : a > b ? 1 : i - j));

// `[LegacyFactoryFunction=Image(...)] interface HTMLImageElement`: a second name a class is made by.
const factories = [];
for (const d of all) {
  for (const m of d.ext.matchAll(/LegacyFactoryFunction\s*=\s*(\w+)/g)) factories.push([m[1], index.get(d.name)]);
}
factories.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
if (new Set(factories.map(([n]) => n)).size !== factories.length || factories.some(([n]) => index.has(n))) throw new Error("a factory's name is taken");

// ---- the file -------------------------------------------------------------------------------

function wrapped(rows, per) {
  const lines = [];
  for (let i = 0; i < rows.length; i += per) lines.push("    " + rows.slice(i, i + per).join(", ") + ",");
  return lines.join("\n");
}
const blobLines = [];
for (let i = 0; i < blob.length; i += 100) blobLines.push(`    "${blob.slice(i, i + 100)}",`);
if (/["\\]/.test(blob)) throw new Error("a name needs escaping");

const out = `// @generated by scripts/web-map.mjs: do not edit; change the script and run it.
//
// The browser's interfaces and members (FEEDBACK124.md, Q-2012, Q-2016, Q-2018; branch
// feedback123-130), from:
//   ${PINS[0].name}@${PINS[0].version}  sha512-${PINS[0].sha512}
//   ${PINS[1].name}@${PINS[1].version}  sha512-${PINS[1].sha512}
//
// The names and types are from the Web IDL of the web platform's specifications as collected by
// webref (https://github.com/w3c/webref), MIT License, Copyright (c) 2020 World Wide Web
// Consortium: "Permission is hereby granted, free of charge, to any person obtaining a copy of
// this software and associated documentation files (the "Software"), to deal in the Software
// without restriction, including without limitation the rights to use, copy, modify, merge,
// publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to
// whom the Software is furnished to do so, subject to the following conditions: The above
// copyright notice and this permission notice shall be included in all copies or substantial
// portions of the Software. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
// EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR
// A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE
// LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS
// IN THE SOFTWARE."
// Which browsers lack a member, and a style's property names, are from MDN's browser-compat-data
// (https://github.com/mdn/browser-compat-data), CC0-1.0.

/// The browsers a member's \`lacks\` bits are about, bit 0 first.
pub(super) const BROWSERS: [&str; ${BROWSERS.length}] = [${BROWSERS.map((b) => `"${b}"`).join(", ")}];

/// The row of \`Window\`, which every root is read from.
pub(super) const WINDOW: u16 = ${index.get("Window")};

/// Every name, end to end: a row names one by \`(start << 8) | length\`.
pub(super) const NAMES: &str = concat!(
${blobLines.join("\n")}
);

/// An interface or a namespace, in the order of its name: its name, its parent's row (0xffff:
/// none), its flags (1: made with \`.new\`; 2: a namespace; 4: has members by name that are not
/// listed; from bit 3: the browsers that lack it), and its own members' first row and count.
pub(super) static IFACES: [(u32, u16, u8, u32, u16); ${ifaceRows.length}] = [
${wrapped(ifaceRows, 6)}
];

/// A class made by a second name (\`Image.new()\` is an \`HTMLImageElement\`), in the order of
/// that name: the name and its interface's row.
pub(super) static FACTORIES: [(&str, u16); ${factories.length}] = [${factories.map(([n, i]) => `("${n}", ${i})`).join(", ")}];

/// A member, in the order of its name within its interface: its name, the row of the interface
/// it gives (0xffff: none of them), and its flags (bits 0-1: 0 an attribute, 1 an operation, 2 a
/// constant; 4: read-only; 8: static; 16: gives a Promise, and the rest is what that settles to;
/// 32: may be null; bits 6-8: the plain value it gives, 1 text, 2 a number, 3 a boolean, 4
/// nothing, 5 anything, 6 a list; from bit 9: the browsers that lack it).
pub(super) static MEMBERS: [(u32, u16, u16); ${memberRows.length}] = [
${wrapped(memberRows, 8)}
];

/// Every member again, in the order of its name and then of its interface's row: its name, its
/// interface's row, and its place among that interface's own members.
pub(super) static BY_NAME: [(u32, u16, u16); ${byNameRows.length}] = [
${wrapped(byNameRows.map(([n, i, own]) => `(${nameRef(n)}, ${i}, ${own})`), 8)}
];
`;

const file = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "src", "web_map_data.rs");
const had = fs.existsSync(file) ? fs.readFileSync(file, "utf8") : "";
console.log(`${all.length} interfaces and namespaces, ${memberRows.length} members, ${names.size} names in ${blob.length} bytes`);
if (check) {
  console.log(had === out ? "src/web_map_data.rs is what this data gives" : "src/web_map_data.rs would change");
  process.exit(had === out ? 0 : 1);
}
fs.writeFileSync(file, out);
console.log(`wrote ${path.relative(process.cwd(), file)} (${out.length} bytes)`);
