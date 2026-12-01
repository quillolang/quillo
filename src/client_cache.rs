//! Cached client JS artifacts under `.quillo/client/` written by `quillo build` and loaded
//! automatically by `quillo run` (`Q-1534`, `Q-909`).

use crate::client::{self, bundle_for_states_with_chunks, hash_text, PageRef, RuntimeFile, RuntimePart};
use crate::error::QuilloError;
use crate::interp::Interp;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

const MANIFEST_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct ClientManifest {
    version: u32,
    quillo_version: String,
    runtime_sha256: String,
    base: String,
    source_hash: String,
    whole_bundle: String,
    runtime: Option<CachedRuntime>,
    recovery: Option<CachedFile>,
    devtools: Option<CachedFile>,
    chunks: HashMap<String, String>,
    bundles: Vec<CachedBundle>,
    all_states: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct CachedRuntimePart {
    hash: String,
    file: String,
    #[serde(default)]
    units: Vec<usize>,
}

#[derive(Serialize, Deserialize)]
struct CachedRuntime {
    hash: String,
    file: String,
    exported: Vec<String>,
    keep: Vec<bool>,
    #[serde(default)]
    parts: Vec<CachedRuntimePart>,
}

#[derive(Serialize, Deserialize)]
struct CachedFile {
    hash: String,
    file: String,
}

#[derive(Serialize, Deserialize)]
struct CachedBundle {
    roots_key: String,
    set_key: String,
    set: Vec<String>,
    hash: String,
    file: String,
    split: bool,
    #[serde(default)]
    rt_parts: Vec<String>,
    styles: Vec<String>,
    libs: Vec<String>,
    hints: String,
    t_keys: Option<Vec<String>>,
    states: Vec<String>,
}

struct RouteRow {
    label: String,
    detail: String,
    raw: usize,
    gzip: usize,
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn gzip_size(parts: &[&str]) -> usize {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    for p in parts {
        let _ = enc.write_all(p.as_bytes());
    }
    enc.finish().map_or(0, |v| v.len())
}

fn format_route_path(segs: &[crate::ast::Seg]) -> String {
    if segs.is_empty() {
        return "/".to_string();
    }
    let mut s = String::new();
    for seg in segs {
        s.push('/');
        match seg {
            crate::ast::Seg::Lit(l) => s.push_str(l),
            crate::ast::Seg::Param(name, ty, prefix) => {
                s.push_str(prefix);
                s.push(':');
                s.push_str(name);
                if let Some(t) = ty {
                    s.push('(');
                    s.push_str(t);
                    s.push(')');
                }
            }
            crate::ast::Seg::Rest(name) => {
                s.push('*');
                s.push_str(name);
            }
        }
    }
    s
}

/// Computes the deterministic cache key from Quillo version, runtime SHA-256, `--base`,
/// and every loaded source file's relative path + content SHA-256.
pub fn source_hash(it: &Interp) -> String {
    let canon_base = std::fs::canonicalize(it.src_dir()).unwrap_or_else(|_| it.src_dir().to_path_buf());
    let mut entries: Vec<(String, String)> = it
        .loaded
        .iter()
        .map(|p| {
            let rel = p
                .strip_prefix(&canon_base)
                .unwrap_or(p)
                .to_string_lossy()
                .replace('\\', "/");
            let file_sha = std::fs::read(p)
                .map(|b| sha256_hex(&b))
                .unwrap_or_else(|e| format!("err:{e}"));
            (rel, file_sha)
        })
        .collect();
    entries.sort();
    let mut h = Sha256::new();
    h.update(env!("CARGO_PKG_VERSION").as_bytes());
    h.update(b"\0");
    h.update(client::runtime_sha256().as_bytes());
    h.update(b"\0");
    h.update(it.base.as_bytes());
    h.update(b"\0");
    for (rel, fsha) in entries {
        h.update(rel.as_bytes());
        h.update(b"=");
        h.update(fsha.as_bytes());
        h.update(b"\n");
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn cache_dir(it: &Interp) -> PathBuf {
    it.src_dir().join(".quillo/client")
}

/// Writes `.quillo/client/` for a loaded program, prints the per-route size table,
/// and enforces `--max-js` if specified.
pub fn build_and_write(it: &Interp, max_js: Option<usize>) -> Result<(), String> {
    let dir = cache_dir(it);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("cannot clean {}: {}", dir.display(), e))?;
    }
    for sub in ["r", "d", "b", "c"] {
        std::fs::create_dir_all(dir.join(sub)).map_err(|e| format!("cannot create {}/{}: {}", dir.display(), sub, e))?;
    }

    let whole_js = it.client_js();
    let rt_opt = it.bundles.lock().unwrap_or_else(std::sync::PoisonError::into_inner).runtime.clone();
    let all_states = client::all_states(it);

    std::fs::write(dir.join("quillo.js"), whole_js.as_bytes())
        .map_err(|e| format!("cannot write {}/quillo.js: {}", dir.display(), e))?;

    let mut cached_runtime = None;
    let mut cached_recovery = None;
    let mut cached_devtools = None;
    let mut rt_raw = 0usize;
    let mut rt_str: Option<Arc<String>> = None;

    let mut rt_part_strs: HashMap<String, Arc<String>> = HashMap::new();

    if let Some(rt) = &rt_opt {
        let rt_rel = format!("r/{}.js", rt.hash);
        std::fs::write(dir.join(&rt_rel), rt.js.as_bytes())
            .map_err(|e| format!("cannot write {}/{}: {}", dir.display(), rt_rel, e))?;
        rt_raw = rt.js.len();
        rt_str = Some(rt.js.clone());
        let mut cached_parts = Vec::with_capacity(rt.parts.len());
        for p in &rt.parts {
            let p_rel = format!("r/{}.js", p.hash);
            std::fs::write(dir.join(&p_rel), p.js.as_bytes())
                .map_err(|e| format!("cannot write {}/{}: {}", dir.display(), p_rel, e))?;
            rt_part_strs.insert(p.hash.clone(), p.js.clone());
            let unit_indices: Vec<usize> = p.units.iter().enumerate().filter_map(|(i, &u)| u.then_some(i)).collect();
            cached_parts.push(CachedRuntimePart { hash: p.hash.clone(), file: p_rel, units: unit_indices });
        }
        cached_runtime = Some(CachedRuntime {
            hash: rt.hash.clone(),
            file: rt_rel,
            exported: rt.exported_sorted(),
            keep: rt.keep_slice().to_vec(),
            parts: cached_parts,
        });
        if let Some((rec_hash, rec_js)) = &rt.rec {
            let rec_rel = format!("r/{}.js", rec_hash);
            std::fs::write(dir.join(&rec_rel), rec_js.as_bytes())
                .map_err(|e| format!("cannot write {}/{}: {}", dir.display(), rec_rel, e))?;
            cached_recovery = Some(CachedFile { hash: rec_hash.clone(), file: rec_rel });
        }
        if let Some((tools_hash, tools_js)) = &rt.tools {
            let tools_rel = format!("d/{}.js", tools_hash);
            std::fs::write(dir.join(&tools_rel), tools_js.as_bytes())
                .map_err(|e| format!("cannot write {}/{}: {}", dir.display(), tools_rel, e))?;
            cached_devtools = Some(CachedFile { hash: tools_hash.clone(), file: tools_rel });
        }
    }

    let mut chunks_map: HashMap<String, String> = HashMap::new();
    let mut bundles_out: Vec<CachedBundle> = Vec::new();
    let mut seen_roots: HashMap<String, (String, bool, usize, usize)> = HashMap::new();
    let mut route_rows: Vec<RouteRow> = Vec::new();

    for r in it.routes.iter() {
        if r.method == crate::ast::GUARD_METHOD {
            continue;
        }
        let label = format!("{} {}", r.method, format_route_path(&r.path));
        if it.site.in_place {
            route_rows.push(RouteRow {
                label,
                detail: "quillo.js".to_string(),
                raw: whole_js.len(),
                gzip: gzip_size(&[whole_js.as_str()]),
            });
            continue;
        }
        let roots = client::route_component_roots(it, &r.body);
        if roots.is_empty() {
            route_rows.push(RouteRow {
                label,
                detail: "(none)".to_string(),
                raw: 0,
                gzip: 0,
            });
            continue;
        }
        let roots_key = roots.join(",");
        let (hash, split, raw, gz) = if let Some(cached) = seen_roots.get(&roots_key) {
            cached.clone()
        } else {
            let (bundle, states, chunks, lazy_key) = bundle_for_states_with_chunks(it, &roots, rt_opt.as_deref())
                .map_err(|e| e.to_string())?;
            for (ch_hash, ch_js) in chunks {
                if !chunks_map.contains_key(&ch_hash) {
                    let ch_rel = format!("c/{}.js", ch_hash);
                    std::fs::write(dir.join(&ch_rel), ch_js.as_bytes())
                        .map_err(|e| format!("cannot write {}/{}: {}", dir.display(), ch_rel, e))?;
                    chunks_map.insert(ch_hash, ch_rel);
                }
            }
            let b_hash = hash_text(&bundle.js);
            let b_rel = format!("b/{}.js", b_hash);
            std::fs::write(dir.join(&b_rel), bundle.js.as_bytes())
                .map_err(|e| format!("cannot write {}/{}: {}", dir.display(), b_rel, e))?;
            let part_refs: Vec<&str> = bundle
                .rt_parts
                .iter()
                .filter_map(|h| rt_part_strs.get(h).map(|s| s.as_str()))
                .collect();
            let parts_raw: usize = part_refs.iter().map(|s| s.len()).sum();
            let initial_raw = if bundle.split { rt_raw + parts_raw + bundle.js.len() } else { bundle.js.len() };
            let initial_gz = if bundle.split {
                let mut gz_parts: Vec<&str> = vec![rt_str.as_deref().map_or("", String::as_str)];
                gz_parts.extend(part_refs);
                gz_parts.push(&bundle.js);
                gzip_size(&gz_parts)
            } else {
                gzip_size(&[&bundle.js])
            };
            let mut set_key = bundle.set.join(",");
            if !lazy_key.is_empty() {
                set_key.push_str(";lazy=");
                set_key.push_str(&lazy_key);
            }
            bundles_out.push(CachedBundle {
                roots_key: roots_key.clone(),
                set_key,
                set: bundle.set,
                hash: b_hash.clone(),
                file: b_rel,
                split: bundle.split,
                rt_parts: bundle.rt_parts,
                styles: bundle.styles,
                libs: bundle.libs,
                hints: bundle.hints,
                t_keys: bundle.t_keys.map(|v| (*v).clone()),
                states: (*states).clone(),
            });
            let entry = (b_hash, bundle.split, initial_raw, initial_gz);
            seen_roots.insert(roots_key.clone(), entry.clone());
            entry
        };
        route_rows.push(RouteRow {
            label,
            detail: if split { format!("b/{hash}.js (+runtime)") } else { format!("b/{hash}.js") },
            raw,
            gzip: gz,
        });
    }

    let manifest = ClientManifest {
        version: MANIFEST_VERSION,
        quillo_version: env!("CARGO_PKG_VERSION").to_string(),
        runtime_sha256: client::runtime_sha256(),
        base: it.base.clone(),
        source_hash: source_hash(it),
        whole_bundle: "quillo.js".to_string(),
        runtime: cached_runtime,
        recovery: cached_recovery,
        devtools: cached_devtools,
        chunks: chunks_map.clone(),
        bundles: bundles_out,
        all_states: (*all_states).clone(),
    };
    let manifest_json = serde_json::to_string_pretty(&manifest)
        .map_err(|e| format!("cannot encode manifest: {e}"))?;
    std::fs::write(dir.join("manifest.json"), manifest_json)
        .map_err(|e| format!("cannot write {}/manifest.json: {}", dir.display(), e))?;

    let whole_gz = gzip_size(&[whole_js.as_str()]);
    println!("client bundles in {}:", dir.display());
    if let Some(rt) = &rt_opt {
        let rt_gz = gzip_size(&[rt.js.as_str()]);
        println!("  {:24} {:28} {:>8} B ({:>7} B gzip)", "shared runtime", format!("r/{}.js", rt.hash), rt.js.len(), rt_gz);
        for p in &rt.parts {
            println!("  {:24} {:28} {:>8} B ({:>7} B gzip)", "runtime part", format!("r/{}.js", p.hash), p.js.len(), gzip_size(&[p.js.as_str()]));
        }
        if let Some((rec_h, rec_js)) = &rt.rec {
            println!("  {:24} {:28} {:>8} B ({:>7} B gzip)", "lazy recovery", format!("r/{}.js", rec_h), rec_js.len(), gzip_size(&[rec_js.as_str()]));
        }
        if let Some((tools_h, tools_js)) = &rt.tools {
            println!("  {:24} {:28} {:>8} B ({:>7} B gzip)", "lazy devtools", format!("d/{}.js", tools_h), tools_js.len(), gzip_size(&[tools_js.as_str()]));
        }
    }
    for row in &route_rows {
        println!("  {:24} {:28} {:>8} B ({:>7} B gzip)", row.label, row.detail, row.raw, row.gzip);
    }
    for (h, rel) in &chunks_map {
        if let Ok(text) = std::fs::read_to_string(dir.join(rel)) {
            println!("  {:24} {:28} {:>8} B ({:>7} B gzip)", format!("lazy chunk {}", &h[..8.min(h.len())]), rel, text.len(), gzip_size(&[text.as_str()]));
        }
    }
    println!("  {:24} {:28} {:>8} B ({:>7} B gzip)", "whole bundle", "quillo.js", whole_js.len(), whole_gz);

    if let Some(limit) = max_js {
        for row in &route_rows {
            if row.raw > limit {
                return Err(format!(
                    "route {} initial JS is {} bytes (gzip {} bytes), exceeding --max-js {} bytes",
                    row.label, row.raw, row.gzip, limit
                ));
            }
        }
        if route_rows.is_empty() && whole_js.len() > limit {
            return Err(format!(
                "whole client bundle is {} bytes (gzip {} bytes), exceeding --max-js {} bytes",
                whole_js.len(), whole_gz, limit
            ));
        }
    }
    Ok(())
}

/// Attempts to load `.quillo/client/` into `it` if present and matching the current program.
/// Returns `Ok(true)` if loaded, `Ok(false)` to fall back to in-memory compilation, or `Err`
/// when `--no-build` is set and an existing `.quillo/client/` cache is stale or incomplete.
pub fn try_load_cached(it: &mut Interp) -> Result<bool, QuilloError> {
    if client::DEV.load(Ordering::Relaxed)
        || client::covering()
        || client::REBUILD_CLIENT_CACHE.load(Ordering::Relaxed)
    {
        return Ok(false);
    }
    let dir = cache_dir(it);
    if !dir.exists() {
        return Ok(false);
    }
    let no_build = crate::native::NO_BUILD.load(Ordering::Relaxed);
    let stale = |why: &str| -> Result<bool, QuilloError> {
        if no_build {
            Err(QuilloError::new(
                format!(".quillo/client is not up to date ({why}) under --no-build; run `quillo build` again"),
                0,
            ))
        } else {
            Ok(false)
        }
    };
    let manifest_bytes = match std::fs::read(dir.join("manifest.json")) {
        Ok(b) => b,
        Err(_) => return stale("missing manifest.json"),
    };
    let manifest: ClientManifest = match serde_json::from_slice(&manifest_bytes) {
        Ok(m) => m,
        Err(_) => return stale("invalid manifest.json"),
    };
    if manifest.version != MANIFEST_VERSION
        || manifest.quillo_version != env!("CARGO_PKG_VERSION")
        || manifest.runtime_sha256 != client::runtime_sha256()
        || manifest.base != it.base
        || manifest.source_hash != source_hash(it)
    {
        return stale("source or build version mismatch");
    }
    let whole_js = match std::fs::read_to_string(dir.join(&manifest.whole_bundle)) {
        Ok(s) => s,
        Err(_) => return stale("missing quillo.js"),
    };
    let runtime = if let Some(rt) = &manifest.runtime {
        let rt_js = match std::fs::read_to_string(dir.join(&rt.file)) {
            Ok(s) => Arc::new(s),
            Err(_) => return stale("missing cached runtime file"),
        };
        let rec = if let Some(f) = &manifest.recovery {
            match std::fs::read_to_string(dir.join(&f.file)) {
                Ok(s) => Some((f.hash.clone(), Arc::new(s))),
                Err(_) => return stale("missing cached recovery file"),
            }
        } else {
            None
        };
        let tools = if let Some(f) = &manifest.devtools {
            match std::fs::read_to_string(dir.join(&f.file)) {
                Ok(s) => Some((f.hash.clone(), Arc::new(s))),
                Err(_) => return stale("missing cached devtools file"),
            }
        } else {
            None
        };
        let mut loaded_parts = Vec::with_capacity(rt.parts.len());
        let unit_len = rt.keep.len();
        for p in &rt.parts {
            let p_js = match std::fs::read_to_string(dir.join(&p.file)) {
                Ok(s) => Arc::new(s),
                Err(_) => return stale("missing cached runtime part"),
            };
            let mut units = vec![false; unit_len];
            for &idx in &p.units {
                if idx < unit_len {
                    units[idx] = true;
                }
            }
            loaded_parts.push(RuntimePart { hash: p.hash.clone(), js: p_js, units });
        }
        Some(Arc::new(RuntimeFile::from_cached(
            rt.hash.clone(),
            rt_js,
            rec,
            tools,
            loaded_parts,
            rt.keep.clone(),
            rt.exported.clone(),
        )))
    } else {
        None
    };

    let mut bundles = client::Bundles::default();
    bundles.runtime = runtime;
    bundles.set_all_states(Arc::new(manifest.all_states));
    for (ch_hash, ch_rel) in &manifest.chunks {
        let ch_js = match std::fs::read_to_string(dir.join(ch_rel)) {
            Ok(s) => Arc::new(s),
            Err(_) => return stale("missing cached lazy chunk"),
        };
        bundles.insert_chunk(ch_hash.clone(), ch_js);
    }
    for b in manifest.bundles {
        let b_js = match std::fs::read_to_string(dir.join(&b.file)) {
            Ok(s) => Arc::new(s),
            Err(_) => return stale("missing cached page bundle"),
        };
        let page = PageRef {
            hash: b.hash,
            split: b.split,
            rt_parts: b.rt_parts,
            styles: b.styles,
            libs: b.libs,
            hints: b.hints,
            t_keys: b.t_keys.map(Arc::new),
            states: Arc::new(b.states),
        };
        bundles.restore_cached(b.set_key, b.roots_key, page, b_js);
    }
    it.client_js = Arc::new(whole_js);
    it.bundles = Arc::new(std::sync::Mutex::new(bundles));
    Ok(true)
}

/// Parses `--max-js` size (plain bytes or `KB` / `MB` / `K` / `M` suffix).
pub fn parse_byte_budget(s: &str) -> Result<usize, String> {
    let t = s.trim();
    if t.is_empty() {
        return Err("--max-js needs a byte size (for example `50000` or `64KB`)".to_string());
    }
    let lower = t.to_ascii_lowercase();
    let (num, mult) = if let Some(n) = lower.strip_suffix("kb") {
        (n, 1024usize)
    } else if let Some(n) = lower.strip_suffix("mb") {
        (n, 1024 * 1024)
    } else if let Some(n) = lower.strip_suffix('k') {
        (n, 1024usize)
    } else if let Some(n) = lower.strip_suffix('m') {
        (n, 1024 * 1024)
    } else if let Some(n) = lower.strip_suffix('b') {
        (n, 1)
    } else {
        (lower.as_str(), 1)
    };
    let base: usize = num.trim().parse().map_err(|_| format!("invalid --max-js byte size `{s}`"))?;
    base.checked_mul(mult).ok_or_else(|| format!("--max-js size `{s}` is too large"))
}
