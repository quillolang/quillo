// A plugin registry on this machine with a key of its own. It serves the catalog the file
// `which` in its folder names: `today` (the plugin at 1.0.1, signed now) or `yesterday` (the
// plugin at 1.0.0, signed a day ago), each with its signature.
//   node registry.mjs <folder>     writes <folder>/port and <folder>/key (the public key, base64url)
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";

const dir = process.argv[2];
const { publicKey, privateKey } = crypto.generateKeyPairSync("ed25519");
const now = Math.floor(Date.now() / 1000);
const plugin = (v) => Buffer.from(`//! Says hi.\n//! version: ${v}\n//!\npub fn hi() -> String { "hi".into() }\n`);
const catalog = (v, issued) =>
    Buffer.from(JSON.stringify({ format: 1, kind: "plugins", issued, plugins: [{ name: "hi", title: "Hi", version: v, summary: "Says hi.", group: "Text",
        sha256: crypto.createHash("sha256").update(plugin(v)).digest("hex"), file: "/plugins/files/hi.qwer", example: "/plugins/files/hi.qwe", files: [] }] }));
const served = { today: ["1.0.1", now], yesterday: ["1.0.0", now - 86400] };

const server = http.createServer((req, res) => {
    const [version, issued] = served[fs.readFileSync(path.join(dir, "which"), "utf8").trim()];
    const index = catalog(version, issued);
    const body = { "/plugins/index.json": index, "/plugins/index.json.sig": Buffer.from(crypto.sign(null, index, privateKey).toString("base64url") + "\n"), "/plugins/files/hi.qwer": plugin(version) }[req.url];
    res.writeHead(body ? 200 : 404, { "content-length": body ? body.length : 0 });
    res.end(body);
});
server.listen(0, "127.0.0.1", () => {
    fs.writeFileSync(path.join(dir, "key"), publicKey.export({ type: "spki", format: "der" }).subarray(-32).toString("base64url"));
    fs.writeFileSync(path.join(dir, "port"), String(server.address().port));
});
