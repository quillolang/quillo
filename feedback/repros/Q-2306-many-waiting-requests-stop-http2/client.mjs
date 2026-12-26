import http2 from "node:http2";
const open = () => http2.connect(`http://127.0.0.1:${process.argv[2]}`);
const get = (c, p) => new Promise((r) => { const s = c.request({ ":path": p }); let b = ""; s.on("data", (d) => (b += d)); s.on("end", () => r(b)); s.on("error", () => r("")); s.end(); });
const wait = (ms) => new Promise((r) => setTimeout(r, ms));
const v = open();
for (let i = 0; i < 5; i++) {
  const c = open();
  for (let k = 0; k < 120; k++) { const s = c.request({ ":path": "/ticks" }); s.on("error", () => {}); s.resume(); s.end(); }
}
await wait(2500);
console.log("another page:", await Promise.race([get(v, "/ping"), wait(5000).then(() => "no answer in 5 s")]));
process.exit(0);
