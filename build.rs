//! The commit a build is made from, for `quillo --version`: `QUILLO_COMMIT`
//! when whoever builds sets it, else what git says of this checkout ("hash,
//! date"); empty when neither knows (a source archive).

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

fn main() {
    let commit = std::env::var("QUILLO_COMMIT").ok().filter(|c| !c.is_empty()).or_else(|| {
        let hash = git(&["rev-parse", "--short=7", "HEAD"])?;
        Some(match git(&["show", "-s", "--format=%cs", "HEAD"]) {
            Some(date) => format!("{}, {}", hash, date),
            None => hash,
        })
    });
    // A source archive: `git archive` wrote the commit into COMMIT (.gitattributes'
    // export-subst), where a checkout has the placeholder (FEEDBACK31.md, Q-389; branch
    // feedback27-35-fixes).
    let commit = commit.or_else(|| {
        let text = std::fs::read_to_string("COMMIT").ok()?;
        let text = text.trim();
        (!text.is_empty() && !text.starts_with("$Format")).then(|| text.to_string())
    });
    println!("cargo:rerun-if-changed=COMMIT");
    println!("cargo:rustc-env=QUILLO_COMMIT={}", commit.unwrap_or_default());
    println!("cargo:rerun-if-env-changed=QUILLO_COMMIT");
    // Built again when HEAD moves: a commit, a checkout, a pull.
    if let (Some(dir), Some(common)) = (git(&["rev-parse", "--git-dir"]), git(&["rev-parse", "--git-common-dir"])) {
        println!("cargo:rerun-if-changed={}/HEAD", dir);
        if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
            let file = format!("{}/{}", common, branch);
            if std::path::Path::new(&file).exists() {
                println!("cargo:rerun-if-changed={}", file);
            }
        }
        let packed = format!("{}/packed-refs", common);
        if std::path::Path::new(&packed).exists() {
            println!("cargo:rerun-if-changed={}", packed);
        }
    }

    // Room after a macOS binary's load commands: `quillo build --binary` adds one there, of 152
    // bytes, and the linker left 80, so the last 72 went over the first function of the program
    // (FEEDBACK43.md, Q-2212; branch feedback43-drivers). 4 KB, in hexadecimal as ld reads it.
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "macos") {
        println!("cargo:rustc-link-arg-bins=-Wl,-headerpad,0x1000");
    }

    emit_vault_secret();
}

/// Emits `$OUT_DIR/vault_secret.rs` with two XOR shares for `quillo_vault::BuildSecret`.
/// Under `--features vault` in release builds, `QUILLO_PACKAGE_SECRET` is required unless
/// `QUILLO_ALLOW_DEV_SECRET=1` is set for local vault verification.
fn emit_vault_secret() {
    println!("cargo:rerun-if-env-changed=QUILLO_PACKAGE_SECRET");
    println!("cargo:rerun-if-env-changed=QUILLO_PACKAGE_SECRET_VERSION");
    println!("cargo:rerun-if-env-changed=QUILLO_ALLOW_DEV_SECRET");

    let out_dir = std::env::var_os("OUT_DIR").expect("OUT_DIR set by cargo");
    let dst = std::path::Path::new(&out_dir).join("vault_secret.rs");
    let vault_on = std::env::var_os("CARGO_FEATURE_VAULT").is_some();
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    let raw_secret = std::env::var("QUILLO_PACKAGE_SECRET").unwrap_or_default();

    let (version, key): (u32, [u8; 32]) = if !vault_on {
        (0, [0u8; 32])
    } else if raw_secret.trim().is_empty() {
        if release && std::env::var_os("QUILLO_ALLOW_DEV_SECRET").is_none() {
            panic!("QUILLO_PACKAGE_SECRET must be set when building release with `--features vault`");
        }
        (0, sha256_bytes(b"quillo-dev-vault-secret-v0"))
    } else {
        let ver = std::env::var("QUILLO_PACKAGE_SECRET_VERSION")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(1);
        let mut domain = b"quillo-build-secret-v1\0".to_vec();
        domain.extend_from_slice(raw_secret.trim().as_bytes());
        (ver, sha256_bytes(&domain))
    };

    let share_a = random_mask(version);
    let mut share_b = [0u8; 32];
    for i in 0..32 {
        share_b[i] = key[i] ^ share_a[i];
    }
    // Each half behind `black_box`: joined, they are the key, and both are known as the program is
    // compiled, so an optimiser that sees the join (across crates, as a release is built) could do
    // it there and leave the key itself in the binary (FEEDBACK136.md, Q-2241; branch lean-release).
    let code = format!(
        "pub fn build_secret() -> quillo_vault::BuildSecret {{\n\
         \tquillo_vault::BuildSecret {{\n\
         \t\tversion: {},\n\
         \t\tshare_a: std::hint::black_box({:?}),\n\
         \t\tshare_b: std::hint::black_box({:?}),\n\
         \t}}\n\
         }}\n",
        version, share_a, share_b
    );
    std::fs::write(&dst, code).expect("write vault_secret.rs");
}

/// The mask the build secret is split under: random bytes from the system. It was made of
/// the build's process id and the time, which whoever knows roughly when a release was built
/// can list (FEEDBACK121.md, Q-1957; branch feedback123-130). Small beside what Q-1958 says,
/// since both shares are in the binary whatever the mask is; a mask is still not a guess.
///
/// With no crate to ask (a build script's dependencies are built for every build), the bytes
/// come from the system's own device where there is one, and from the keys the standard
/// library draws from the system for its hash maps (two fresh 64-bit keys a thread, on every
/// system); the process id and the time are still mixed in, and are no longer all there is.
fn random_mask(version: u32) -> [u8; 32] {
    use std::hash::{BuildHasher, Hasher};
    let mut seed = format!("quillo-mask-v2:{}:{}:{:?}", version, std::process::id(), std::time::SystemTime::now()).into_bytes();
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut bytes = [0u8; 32];
        if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_ok() {
            seed.extend_from_slice(&bytes);
        }
    }
    // Each thread's keys are drawn anew from the system: four threads, 64 bits out of each.
    for i in 0..4u64 {
        let drawn = std::thread::spawn(move || {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(i);
            h.finish()
        });
        seed.extend_from_slice(&drawn.join().unwrap_or(0).to_le_bytes());
    }
    sha256_bytes(&seed)
}

fn sha256_bytes(input: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut msg = input.to_vec();
    let bit_len = (msg.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        let add = [a, b, c, d, e, f, g, hh];
        for i in 0..8 {
            h[i] = h[i].wrapping_add(add[i]);
        }
    }
    let mut out = [0u8; 32];
    for (i, w) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&w.to_be_bytes());
    }
    out
}
