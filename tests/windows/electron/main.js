// A small Electron app (as the Claude, Discord or Slack apps are) that asks
// for files in every way such apps do. Mode and result file come from the
// environment.
const { app, BrowserWindow, dialog } = require("electron");
const fs = require("fs");
const mode = process.env.UP_MODE, out = process.env.UP_OUT;
const done = (v) => fs.writeFileSync(out, JSON.stringify(v) || "NOTHING");
app.setPath("userData", process.env.UP_DATA);
app.whenReady().then(async () => {
  const again = process.argv.includes("again");
  const w = new BrowserWindow({ title: "ElectronApp", show: true });
  w.on("page-title-updated", (e) => e.preventDefault());
  w.maximize();
  for (const e of ["minimize", "hide", "restore"]) w.on(e, () => fs.appendFileSync(out + ".events", e + "\n"));
  await w.loadURL("data:text/html,<h1>Upload</h1><input type=file multiple id=f><input type=file webkitdirectory id=d>");
  if (again) return done(["restarted"]);
  await new Promise((r) => setTimeout(r, 2500));
  if (mode === "restart") { app.relaunch({ args: process.argv.slice(1).concat("again") }); return app.exit(0); }
  if (mode === "input" || mode === "inputfolder") {
    const id = mode === "input" ? "f" : "d";
    const names = await w.webContents.executeJavaScript(
      `new Promise(r => { const e = document.getElementById("${id}"); e.onchange = () => r([...e.files].map(f => f.name)); e.oncancel = () => r(["cancelled"]); e.click(); })`, true);
    return done(names);
  }
  const o = { properties: [mode.includes("folder") ? "openDirectory" : "openFile"] };
  const r = mode.startsWith("loose") ? await dialog.showOpenDialog(o) : await dialog.showOpenDialog(w, o);
  done(r.filePaths);
});
app.on("window-all-closed", () => app.quit());
