// Signs a release's manifest (FEEDBACK117.md, Q-1874; branch feedback117).
//
// A release's archives are built by CI, each with a `.sha256` beside it. That hash comes from
// the same place as the archive, so it says the download is whole and nothing about who made
// it. This writes `SHA256SUMS` (a first line that names the release, then each archive's
// SHA-256 as `shasum -a 256` writes it) and signs it twice with the offline keys, which are
// never in a repository and never in CI:
//
//   SHA256SUMS.sig        Ed25519
//   SHA256SUMS.mldsa.sig  ML-DSA-65 (FIPS 204)
//
// `quillo build --binary --target` takes a runner only when both hold (src/signed.rs has the
// public halves; src/binary.rs checks). It is the one manual step of a release, after
// .github/workflows/release.yml has uploaded every archive:
//
//   node scripts/sign-release.mjs 0.8.30 --upload
//
// downloads the release's archives with `gh`, checks each against CI's `.sha256`, writes and
// signs the manifest, checks its own signatures, and uploads the three files.
//
//   node scripts/sign-release.mjs 0.8.30 --dir DIR
//
// signs the archives already in DIR and writes the three files there (nothing is downloaded
// or uploaded). With `--own-keys`, for a mirror that serves builds of its own: the keys are
// not held to Quillo's, and the value for `QUILLO_RELEASE_KEY` is printed.
//
// KEY_ED25519 names the Ed25519 private key (default ~/.config/quillo/release-signing.pem),
// KEY_MLDSA65 the ML-DSA-65 one (default ~/.config/quillo/release-mldsa65.pem); both PKCS#8
// PEM. Needs Node 24.7 or later (ML-DSA).
//
// These are the releases' own keys, from 0.9.4: not the two that sign the plugin catalog
// (tools/sign-catalog.mjs of the website), which signed the releases up to 0.9.3 as well
// (FEEDBACK117.md, Q-1873 and Q-1874, the user's decision 14 of 2026-12-15; branch
// feedback123-130). The catalog's keys are refused here, as any key Quillo does not check a
// release with.
import { execFileSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const REPO = "quillolang/quillo";
const fail = (why) => {
    console.error(`sign-release: ${why}`);
    process.exit(1);
};

const args = process.argv.slice(2);
const flag = (name) => {
    const at = args.indexOf(name);
    if (at < 0) return false;
    args.splice(at, 1);
    return true;
};
const value = (name) => {
    const at = args.indexOf(name);
    if (at < 0) return null;
    const v = args[at + 1];
    if (v === undefined) fail(`${name} needs a value`);
    args.splice(at, 2);
    return v;
};
const upload = flag("--upload");
const ownKeys = flag("--own-keys");
const dirGiven = value("--dir");
if (args.length !== 1 || !/^v?\d+\.\d+\.\d+(\.\d+)?$/.test(args[0])) {
    fail("which release? `node scripts/sign-release.mjs 0.8.30 --upload`, or `... 0.8.30 --dir DIR`");
}
const version = args[0].replace(/^v/, "");
const tag = `v${version}`;
if (upload && dirGiven) fail("--upload signs what the release has: leave out --dir");

// The keys, and that they are the ones Quillo checks with.
const keyOf = (file, kind) => {
    let key;
    try {
        key = crypto.createPrivateKey(fs.readFileSync(file));
    } catch (e) {
        fail(`${file} is not a private key this Node reads (${e.code || e.message}); ML-DSA needs Node 24.7 or later`);
    }
    if (key.asymmetricKeyType !== kind) fail(`${file} is a ${key.asymmetricKeyType} key, not ${kind}`);
    return key;
};
const edKey = keyOf(process.env.KEY_ED25519 || path.join(os.homedir(), ".config/quillo/release-signing.pem"), "ed25519");
const mlKey = keyOf(process.env.KEY_MLDSA65 || path.join(os.homedir(), ".config/quillo/release-mldsa65.pem"), "ml-dsa-65");
const raw = (key, bytes) => crypto.createPublicKey(key).export({ type: "spki", format: "der" }).subarray(-bytes).toString("base64url");
const edPub = raw(edKey, 32);
const mlPub = raw(mlKey, 1952);
if (!ownKeys) {
    const builtIn = fs.readFileSync(path.join(here, "src/signed.rs"), "utf8").match(/const RELEASE_ED25519_KEYS: &\[&str\] = &\[([^\]]*)\]/);
    const edKnown = builtIn ? [...builtIn[1].matchAll(/"([^"]+)"/g)].map((m) => m[1]) : [];
    const mlKnown = fs.readFileSync(path.join(here, "src/keys/quillo-release-mldsa65.pub"), "utf8").trim();
    if (!edKnown.includes(edPub)) fail(`the Ed25519 key is not one Quillo checks a release with (its public half is ${edPub}; the releases' key is not the catalog's)`);
    if (mlPub !== mlKnown) fail("the ML-DSA-65 key is not the one Quillo checks a release with (src/keys/quillo-release-mldsa65.pub; the releases' key is not the catalog's)");
}

// The archives.
const dir = dirGiven ? path.resolve(dirGiven) : fs.mkdtempSync(path.join(os.tmpdir(), "sign-release-"));
if (!dirGiven) {
    execFileSync("gh", ["release", "download", tag, "--repo", REPO, "--dir", dir, "--pattern", "*.tar.gz", "--pattern", "*.zip", "--pattern", "*.sha256"], { stdio: ["ignore", "inherit", "inherit"] });
}
const sha256 = (file) => crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const archives = fs
    .readdirSync(dir)
    .filter((f) => f.endsWith(".tar.gz") || f.endsWith(".zip"))
    .sort();
if (archives.length === 0) fail(`no archive (.tar.gz, .zip) in ${dir}`);
const lines = [`# quillo ${version} release`];
for (const name of archives) {
    if (/\s/.test(name)) fail(`an archive's name has a space in it: ${JSON.stringify(name)}`);
    if (!name.includes(`-${tag}-`)) fail(`${name} is not an archive of ${tag}`);
    const hash = sha256(path.join(dir, name));
    // What CI wrote beside it, where it is there: a download that differs is not signed.
    const beside = path.join(dir, `${name}.sha256`);
    if (fs.existsSync(beside)) {
        const said = fs.readFileSync(beside, "utf8").trim().split(/\s+/)[0].toLowerCase();
        if (said !== hash) fail(`${name} is not what its .sha256 says (${said}, and the file is ${hash})`);
    } else if (!dirGiven) {
        fail(`${name} has no .sha256 in the release`);
    }
    lines.push(`${hash}  ${name}`);
}
const manifest = Buffer.from(lines.join("\n") + "\n");

// Signed, and checked as Quillo will check it before anything is written.
const edSig = crypto.sign(null, manifest, edKey);
const mlSig = crypto.sign(null, manifest, mlKey);
if (!crypto.verify(null, manifest, crypto.createPublicKey(edKey), edSig) || !crypto.verify(null, manifest, crypto.createPublicKey(mlKey), mlSig)) {
    fail("a signature just made does not verify: nothing was written");
}
// Base64, one line, as `openssl base64 -d -A` reads it: a reader can check by hand.
const files = { SHA256SUMS: manifest, "SHA256SUMS.sig": edSig.toString("base64") + "\n", "SHA256SUMS.mldsa.sig": mlSig.toString("base64") + "\n" };
for (const [name, bytes] of Object.entries(files)) fs.writeFileSync(path.join(dir, name), bytes);
console.log(`signed ${archives.length} archive${archives.length === 1 ? "" : "s"} of ${tag}: ${Object.keys(files).join(", ")} in ${dir}`);
if (ownKeys) console.log(`QUILLO_RELEASE_KEY=${edPub},${mlPub}`);

if (upload) {
    execFileSync("gh", ["release", "upload", tag, ...Object.keys(files).map((f) => path.join(dir, f)), "--repo", REPO, "--clobber"], { stdio: ["ignore", "inherit", "inherit"] });
    console.log(`uploaded to ${REPO} ${tag}`);
    fs.rmSync(dir, { recursive: true, force: true });
}
