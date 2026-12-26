// A real Chrome upload button (like the ones on claude.ai), clicked for real.
import { spawn } from "node:child_process";
import { writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
// Usage: chrome.mjs <out> [hold] [folder]; hold: stay open 8 s afterwards.
const out = process.argv[2], hold = process.argv.includes("hold");
const folder = process.argv.includes("folder") ? "webkitdirectory" : "";
const dir = mkdtempSync(join(tmpdir(), "chr"));
const page = join(dir, "up.html");
writeFileSync(page, `<title>Upload</title><input id=f type=file multiple ${folder} style="position:fixed;left:20px;top:20px;width:300px;height:60px">`);
const chrome = spawn("C:/Program Files/Google/Chrome/Application/chrome.exe",
  [`--user-data-dir=${dir}`, "--remote-debugging-port=9333", "--no-first-run", "--no-default-browser-check", "file:///" + page.replaceAll("\\", "/")]);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let t;
for (let i = 0; i < 60 && !t; i++) {
  await sleep(500);
  try { t = (await (await fetch("http://127.0.0.1:9333/json")).json()).find((x) => x.title === "Upload"); } catch {}
}
if (!t) { writeFileSync(out, "NOCHROME"); chrome.kill(); process.exit(1); }
const ws = new WebSocket(t.webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let id = 0; const wait = new Map();
ws.onmessage = (m) => { const d = JSON.parse(m.data); wait.get(d.id)?.(d.result); };
const call = (method, params = {}) => new Promise((r) => { wait.set(++id, r); ws.send(JSON.stringify({ id, method, params })); });
await call("Page.bringToFront");
for (const type of ["mousePressed", "mouseReleased"])
  await call("Input.dispatchMouseEvent", { type, x: 60, y: 45, button: "left", clickCount: 1 });
let names = "";
for (let i = 0; i < (hold ? 80 : 40) && !names; i++) {
  await sleep(500);
  const r = await call("Runtime.evaluate", { expression: "[...document.getElementById('f').files].map(f=>f.name+':'+f.size).join('|')" });
  names = r?.result?.value ?? "";
}
writeFileSync(out, names || "NOTHING");
if (hold) await sleep(8000);
chrome.kill(); process.exit(0);
