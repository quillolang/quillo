// Generates (or checks) src/client/runtime.graph and src/client/runtime.min.js from
// src/client/runtime.js using Acorn + eslint-scope for exact lexical scope reachability,
// write tracking (Q-1530), and per-unit local identifier mangling + compaction (Q-1533).
//
//   node scripts/runtime-graph.mjs           # writes runtime.graph and runtime.min.js
//   node scripts/runtime-graph.mjs --check   # exits non-zero if either file is stale

import crypto from "node:crypto";
import fs from "node:fs";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const __dirname = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(__dirname, "..");

function loadAstLibs() {
  const candidates = [];
  if (process.env.QUILLO_AST_NODE_MODULES) candidates.push(process.env.QUILLO_AST_NODE_MODULES);
  candidates.push(path.join(root, "node_modules"), path.join(__dirname, "node_modules"));
  const npxDir = path.join(os.homedir(), ".npm/_npx");
  if (fs.existsSync(npxDir)) {
    for (const d of fs.readdirSync(npxDir)) {
      candidates.push(path.join(npxDir, d, "node_modules"));
    }
  }
  for (const dir of candidates) {
    const a = path.join(dir, "acorn"), e = path.join(dir, "eslint-scope");
    if (fs.existsSync(a) && fs.existsSync(e)) {
      return { acorn: require(a), escope: require(e) };
    }
  }
  throw new Error("cannot find `acorn` and `eslint-scope` in node_modules or ~/.npm/_npx (set QUILLO_AST_NODE_MODULES)");
}

// Mirrors src/client.rs `name_len` and `declared_by` verbatim so unit boundaries match Rust 1-to-1.
function nameLen(s, dollar) {
  let i = 0;
  for (const ch of s) {
    if (!(/[\p{L}\p{N}_]/u.test(ch) || (dollar && ch === "$"))) break;
    i += ch.length;
  }
  return i;
}

function declaredBy(line) {
  if (!line.length) return null;
  const ch = line[0];
  let prefixes;
  if (ch === "a") prefixes = ["async function "];
  else if (ch === "f") prefixes = ["function "];
  else if (ch === "c") prefixes = ["class ", "const "];
  else if (ch === "l") prefixes = ["let "];
  else if ((ch === "B" || ch === "W") && line[1] === ".") {
    const n = nameLen(line.slice(2), false);
    return n > 0 ? line.slice(0, 2 + n) : null;
  } else return null;
  for (const p of prefixes) {
    if (line.startsWith(p)) {
      const rest = line.slice(p.length);
      const n = nameLen(rest, true);
      return n > 0 ? rest.slice(0, n) : null;
    }
  }
  return null;
}

function splitMultiDeclNames(firstLine) {
  if (!(firstLine.startsWith("let ") || firstLine.startsWith("const "))) return [];
  const out = [];
  let depth = 0, quote = null;
  for (let k = 0; k < firstLine.length; k++) {
    const c = firstLine[k];
    if (quote) { if (c === quote) quote = null; continue; }
    if (c === '"' || c === "'" || c === "`") quote = c;
    else if (c === "(" || c === "[" || c === "{") depth++;
    else if (c === ")" || c === "]" || c === "}") depth--;
    else if (c === ";" && depth === 0) break;
    else if (c === "," && depth === 0) {
      const rest = firstLine.slice(k + 1).trimStart();
      const n = nameLen(rest, true);
      if (n > 0 && rest.slice(n).trimStart().startsWith("=")) out.push(rest.slice(0, n));
    }
  }
  return out;
}

const rtPath = path.join(root, "src/client/runtime.js");
const graphPath = path.join(root, "src/client/runtime.graph");
const minPath = path.join(root, "src/client/runtime.min.js");
const rawBytes = fs.readFileSync(rtPath);
const sha256 = crypto.createHash("sha256").update(rawBytes).digest("hex");
const raw = rawBytes.toString("utf8");
const rawLines = raw.split("\n");
// Keep exact trailing empty line rule matching Rust `.lines()`
if (raw.endsWith("\n")) rawLines.pop();

const units = [];
const byName = new Map();
const prodLines = [];
let charOff = 0;
for (let i = 0; i < rawLines.length; i++) {
  const line = rawLines[i];
  const dev = line.trimEnd().endsWith("// dev");
  const pl = dev ? "" : line;
  prodLines.push(pl);
  if (!dev) {
    const name = declaredBy(line);
    if (name !== null) {
      const idx = units.length;
      units.push({ idx, startLine: i + 1, name, isLet: line.startsWith("let "), startOff: charOff });
      byName.set(name, idx);
      for (const extra of splitMultiDeclNames(line)) {
        if (!byName.has(extra)) byName.set(extra, idx);
      }
    }
  }
  charOff += pl.length + 1;
}

const unitAtLine = (line) => {
  let lo = 0, hi = units.length - 1, r = -1;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (units[mid].startLine <= line) { r = mid; lo = mid + 1; }
    else hi = mid - 1;
  }
  return r;
};

const { acorn, escope } = loadAstLibs();
const prodText = prodLines.join("\n");
const ast = acorn.parse(prodText, { ecmaVersion: "latest", sourceType: "script", ranges: true, locations: true });
const sm = escope.analyze(ast, { ecmaVersion: 2022, sourceType: "script" });
const glob = sm.globalScope;

const preDeps = new Set();
const unitDeps = units.map(() => new Set());
const unitRefs = units.map(() => new Set());
const unitWrites = units.map(() => new Set());
const nodeToScope = new Map();
for (const sc of sm.scopes) {
  if (sc.block && !nodeToScope.has(sc.block)) nodeToScope.set(sc.block, sc);
}

const addNameRef = (posLine, name) => {
  const u = unitAtLine(posLine);
  const target = byName.get(name);
  if (target === undefined) return;
  if (u < 0) {
    preDeps.add(target);
  } else {
    if (target !== u) unitDeps[u].add(target);
    if (!name.includes(".")) unitRefs[u].add(name);
  }
};

for (const sc of sm.scopes) {
  for (const ref of sc.references) {
    if (ref.resolved && ref.resolved.scope !== glob) continue;
    const line = ref.identifier.loc.start.line;
    const name = ref.identifier.name;
    addNameRef(line, name);
    if (ref.isWrite() && !ref.init && ref.resolved && ref.resolved.scope === glob) {
      const u = unitAtLine(line);
      if (u >= 0 && !name.includes(".")) unitWrites[u].add(name);
    }
  }
}

function walkMemberBW(node, currentScope) {
  if (!node || typeof node !== "object") return;
  const sc = nodeToScope.get(node) || currentScope;
  if (
    node.type === "MemberExpression" &&
    !node.computed &&
    node.object.type === "Identifier" &&
    (node.object.name === "B" || node.object.name === "W") &&
    node.property.type === "Identifier"
  ) {
    // Check that object resolves cleanly to global scope (not shadowed)
    let shadowed = false;
    for (let s = sc; s && s !== glob; s = s.upper) {
      if (s.set && s.set.has(node.object.name)) { shadowed = true; break; }
    }
    if (!shadowed) {
      addNameRef(node.loc.start.line, `${node.object.name}.${node.property.name}`);
    }
  }
  for (const key of Object.keys(node)) {
    if (key === "loc" || key === "range") continue;
    const child = node[key];
    if (Array.isArray(child)) {
      for (const item of child) if (item && typeof item.type === "string") walkMemberBW(item, sc);
    } else if (child && typeof child.type === "string") {
      walkMemberBW(child, sc);
    }
  }
}
walkMemberBW(ast, glob);

const numSort = (s) => [...s].sort((a, b) => a - b).join(",");
const strSort = (s) => [...s].sort().join(",");

// ---- Local scope mangling + compaction (Q-1533) --------------------------

const RESERVED = new Set([
  "await", "break", "case", "catch", "class", "const", "continue", "debugger", "default",
  "delete", "do", "else", "enum", "export", "extends", "false", "finally", "for", "function",
  "if", "implements", "import", "in", "instanceof", "interface", "let", "new", "null",
  "package", "private", "protected", "public", "return", "static", "super", "switch",
  "this", "throw", "true", "try", "typeof", "var", "void", "while", "with", "yield",
  "arguments", "eval", "undefined", "NaN", "Infinity", "async", "of",
]);
const IDENT_FIRST = "etnrisoaudlcpmhgfvbkywxjqz_$ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const IDENT_NEXT = IDENT_FIRST + "0123456789";

function* shortNames() {
  for (const ch of IDENT_FIRST) yield ch;
  for (const a of IDENT_FIRST) {
    for (const b of IDENT_NEXT) yield a + b;
  }
  for (let i = 0; ; i++) yield `_${i}`;
}

// Track shorthand property keys (`{ x }` -> `{ x: a }`)
const shorthandKeys = new Set();
function collectShorthand(node) {
  if (!node || typeof node !== "object") return;
  if (node.type === "Property" && node.shorthand && node.key && node.key.range) {
    shorthandKeys.add(`${node.key.range[0]}:${node.key.range[1]}`);
  }
  for (const key of Object.keys(node)) {
    if (key === "loc" || key === "range") continue;
    const child = node[key];
    if (Array.isArray(child)) {
      for (const item of child) if (item && typeof item.type === "string") collectShorthand(item);
    } else if (child && typeof child.type === "string") {
      collectShorthand(child);
    }
  }
}
collectShorthand(ast);

// Build child-scope tree & per-unit scope guards
const childScopes = new Map(sm.scopes.map((s) => [s, []]));
for (const sc of sm.scopes) {
  if (sc.upper && childScopes.has(sc.upper)) childScopes.get(sc.upper).push(sc);
}
const subtreeCache = new Map();
function subtreeScopes(sc) {
  let list = subtreeCache.get(sc);
  if (!list) {
    list = [sc];
    for (const ch of childScopes.get(sc) || []) list.push(...subtreeScopes(ch));
    subtreeCache.set(sc, list);
  }
  return list;
}

const depthOf = (sc) => {
  let d = 0;
  for (let s = sc; s; s = s.upper) d++;
  return d;
};

const unitUnsafeMangle = new Set();
for (const sc of sm.scopes) {
  const u = sc.block && sc.block.loc ? unitAtLine(sc.block.loc.start.line) : -1;
  if (u < 0) continue;
  if (sc.type === "with") unitUnsafeMangle.add(u);
  for (const r of sc.references) {
    if (r.identifier.name === "eval" && !r.resolved) unitUnsafeMangle.add(u);
  }
}

const varNewName = new Map();
const scopeBlockedBase = new Set([...RESERVED, ...byName.keys()]);
const sortedScopes = sm.scopes.filter((s) => s !== glob).sort((a, b) => depthOf(a) - depthOf(b));

for (const sc of sortedScopes) {
  const u = sc.block && sc.block.loc ? unitAtLine(sc.block.loc.start.line) : -1;
  if (u < 0 || unitUnsafeMangle.has(u)) continue;
  const blocked = new Set(scopeBlockedBase);
  const sub = subtreeScopes(sc);
  const scDepth = depthOf(sc);
  for (const s2 of sub) {
    for (const ref of s2.references) {
      const target = ref.resolved;
      if (!target || target.scope === glob) {
        blocked.add(ref.identifier.name);
      } else if (depthOf(target.scope) < scDepth) {
        blocked.add(varNewName.get(target) || target.name);
      }
    }
  }
  const vars = sc.variables.filter(
    (v) =>
      v.defs.length > 0 &&
      v.name !== "arguments" &&
      v.name !== "eval" &&
      !v.defs.some((d) => d.type === "ClassName") &&
      !(v.defs.some((d) => d.kind === "var") && sc.variableScope === glob),
  );
  vars.sort((a, b) => (b.references.length + b.defs.length) - (a.references.length + a.defs.length));
  const used = new Set();
  const gen = shortNames();
  for (const v of vars) {
    let cand = gen.next().value;
    while (blocked.has(cand) || used.has(cand)) cand = gen.next().value;
    used.add(cand);
    varNewName.set(v, cand);
  }
}

// Collect edits grouped by unit index
const unitEdits = units.map(() => new Map());
for (const [v, shortName] of varNewName.entries()) {
  const pushId = (ident) => {
    if (!ident || !ident.range || !ident.loc) return;
    const u = unitAtLine(ident.loc.start.line);
    if (u < 0) return;
    const key = `${ident.range[0]}:${ident.range[1]}`;
    if (unitEdits[u].has(key)) return;
    const replacement = shorthandKeys.has(key) ? `${ident.name}: ${shortName}` : shortName;
    unitEdits[u].set(key, { start: ident.range[0], end: ident.range[1], text: replacement });
  };
  for (const d of v.defs) pushId(d.name);
  for (const r of v.references) pushId(r.identifier);
}

// Mirrors Rust `compact_js` in src/client.rs
function afterKeyword(code) {
  const t = code.trimEnd();
  const m = t.match(/[A-Za-z0-9_$]+$/);
  const w = m ? m[0] : "";
  return w === "return" || w === "typeof" || w === "case" || w === "in" || w === "of" || w === "delete" || w === "void" || w === "throw" || w === "new" || w === "else" || w === "do" || w === "yield" || w === "await";
}

function compactJs(js) {
  let out = "";
  const len = js.length;
  let i = 0;
  const templates = [];
  let prev = "\n";
  let space = false;
  let lineNonws = false;
  const isWord = (ch) => {
    if (!ch) return false;
    const code = ch.charCodeAt(0);
    return (code >= 48 && code <= 57) || (code >= 65 && code <= 90) || (code >= 97 && code <= 122) || code === 95 || code === 36 || code >= 128;
  };
  const emitSep = (next) => {
    if (
      space &&
      ((isWord(prev) && isWord(next)) ||
        (prev === "+" && next === "+") ||
        (prev === "-" && next === "-") ||
        (prev === "/" && (next === "/" || next === "*")) ||
        (prev >= "0" && prev <= "9" && next === "."))
    ) {
      out += " ";
    }
  };
  while (i < len) {
    const top = templates.length ? templates[templates.length - 1] : undefined;
    if (top === null) {
      const c = js[i];
      if (c === "\\" && i + 1 < len) {
        out += js.slice(i, i + 2);
        i += 2;
        prev = "x";
        continue;
      }
      if (c === "`") {
        out += "`";
        templates.pop();
        prev = "`";
        space = false;
        lineNonws = true;
        i += 1;
        continue;
      }
      if (c === "$" && i + 1 < len && js[i + 1] === "{") {
        out += "${";
        templates[templates.length - 1] = 0;
        prev = "{";
        space = false;
        lineNonws = true;
        i += 2;
        continue;
      }
      out += c;
      if (c === "\n") { lineNonws = false; prev = "\n"; }
      else { lineNonws = true; prev = c; }
      i += 1;
      continue;
    } else if (typeof top === "number" && js[i] === "}") {
      out += "}";
      if (top === 0) templates[templates.length - 1] = null;
      else templates[templates.length - 1] = top - 1;
      prev = "}";
      space = false;
      lineNonws = true;
      i += 1;
      continue;
    } else if (typeof top === "number" && js[i] === "{") {
      out += "{";
      templates[templates.length - 1] = top + 1;
      prev = "{";
      space = false;
      lineNonws = true;
      i += 1;
      continue;
    }
    const c = js[i];
    if (c === "\r") {
      i += 1;
    } else if (c === "\n") {
      if (lineNonws && prev !== ";" && prev !== "{" && prev !== ",") {
        out += "\n";
        prev = "\n";
      }
      space = false;
      lineNonws = false;
      i += 1;
    } else if (c === " " || c === "\t") {
      if (lineNonws) space = true;
      i += 1;
    } else if (c === "/" && i + 1 < len && js[i + 1] === "/") {
      i += 2;
      while (i < len && js[i] !== "\n") i += 1;
    } else if (c === "/" && i + 1 < len && js[i + 1] === "*") {
      let nl = false;
      i += 2;
      while (i + 1 < len && !(js[i] === "*" && js[i + 1] === "/")) {
        if (js[i] === "\n") nl = true;
        i += 1;
      }
      i = Math.min(i + 2, len);
      if (nl && lineNonws && prev !== ";" && prev !== "{" && prev !== ",") {
        out += "\n";
        prev = "\n";
        space = false;
        lineNonws = false;
      } else if (lineNonws) {
        space = true;
      }
    } else if (c === '"' || c === "'") {
      emitSep(c);
      const start = i;
      i += 1;
      while (i < len && js[i] !== c) i += js[i] === "\\" ? 2 : 1;
      if (i < len) i += 1;
      out += js.slice(start, i);
      prev = c;
      space = false;
      lineNonws = true;
    } else if (c === "`") {
      emitSep("`");
      out += "`";
      templates.push(null);
      prev = "`";
      space = false;
      lineNonws = true;
      i += 1;
    } else if (
      c === "/" &&
      ("(=,:[!&|?{};+-%<>~^".includes(prev) || prev === "*" || prev === "\n" || afterKeyword(out))
    ) {
      emitSep("/");
      const start = i;
      i += 1;
      let cls = false;
      while (i < len && (cls || js[i] !== "/")) {
        if (js[i] === "\\" && i + 1 < len) { i += 2; continue; }
        if (js[i] === "[") cls = true;
        else if (js[i] === "]") cls = false;
        i += 1;
      }
      if (i < len) i += 1;
      out += js.slice(start, i);
      prev = "/";
      space = false;
      lineNonws = true;
    } else {
      emitSep(c);
      out += c;
      prev = c;
      space = false;
      lineNonws = true;
      i += 1;
    }
  }
  if (out.length && !out.endsWith("\n") && prev !== ";" && prev !== "}") out += "\n";
  return out;
}

const preambleEnd = units.length ? units[0].startOff : prodText.length;
const preambleMin = compactJs(prodText.slice(0, preambleEnd));
const unitMins = units.map((u, idx) => {
  const endOff = idx + 1 < units.length ? units[idx + 1].startOff : prodText.length;
  const edits = [...unitEdits[idx].values()].sort((a, b) => a.start - b.start);
  let mangled = "";
  let pos = u.startOff;
  for (const e of edits) {
    if (e.start < pos || e.end > endOff) {
      throw new Error(`out-of-unit edit at unit ${u.name}: ${e.start}..${e.end} not in ${u.startOff}..${endOff}`);
    }
    mangled += prodText.slice(pos, e.start) + e.text;
    pos = e.end;
  }
  mangled += prodText.slice(pos, endOff);
  return compactJs(mangled);
});

const assembledCheck = preambleMin + unitMins.join("");
acorn.parse(assembledCheck, { ecmaVersion: "latest", sourceType: "script" });

const minLines = [
  `# sha256 ${sha256}`,
  `# units ${units.length}`,
  `P ${Buffer.byteLength(preambleMin, "utf8")}`,
  preambleMin,
];
for (let i = 0; i < units.length; i++) {
  const bytes = Buffer.byteLength(unitMins[i], "utf8");
  minLines.push(`U ${i} ${bytes}\n${unitMins[i]}`);
}
const minOut = minLines.join("\n") + "\n";

const out = [
  `# sha256 ${sha256}`,
  `# units ${units.length}`,
  `P ${numSort(preDeps)}`,
  ...units.map((u) => `U ${u.idx} ${u.startLine} ${u.name} ${numSort(unitDeps[u.idx])}|${strSort(unitRefs[u.idx])}|${strSort(unitWrites[u.idx])}`),
  "",
].join("\n");

if (process.argv.includes("--check")) {
  const existing = fs.existsSync(graphPath) ? fs.readFileSync(graphPath, "utf8") : "";
  if (existing !== out) {
    console.error("src/client/runtime.graph is out of date; run `node scripts/runtime-graph.mjs`");
    process.exit(1);
  }
  const existingMin = fs.existsSync(minPath) ? fs.readFileSync(minPath, "utf8") : "";
  if (existingMin !== minOut) {
    console.error("src/client/runtime.min.js is out of date; run `node scripts/runtime-graph.mjs`");
    process.exit(1);
  }
  console.log(`runtime.graph + runtime.min.js OK (${units.length} units)`);
} else {
  fs.writeFileSync(graphPath, out);
  fs.writeFileSync(minPath, minOut);
  console.log(`wrote src/client/runtime.graph (${out.length} B) and src/client/runtime.min.js (${minOut.length} B, assembled=${assembledCheck.length} B)`);
}
