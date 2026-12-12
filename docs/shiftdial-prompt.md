Make ShiftDial work when the active file manager is **Swift** (a Rust file explorer I use instead of Windows Explorer), not only Windows Explorer. Keep everything that works with Explorer working exactly as it does now.

## Why it doesn't work today

Swift is not Explorer, so the usual ways of reading Explorer's state find nothing:

- Swift's windows are **not** in `Shell.Application().Windows()` / `IShellWindows`, and they are not `CabinetWClass` windows.
- Swift draws its own UI (egui), so UI Automation can't see its file list or address bar.
- `explorer.exe /select,<path>` opens Explorer, not Swift.

Process name: `swift.exe`. Window title starts with `Swift`.

## What Swift offers instead: a local named pipe

Pipe: `\\.\pipe\swift-explorer` (local clients only; same Windows user, no admin needed).

One request per connection: connect, write **one line** ending in `\n`, read **one line** of JSON, close. Commands:

| Request | Reply |
|---|---|
| `ping` | `{"app":"swift","protocol":1,"pid":1234}` |
| `state` | `{"app":"swift","protocol":1,"pid":1234,"hwnd":198372,"folder":"C:\\Users\\me\\Docs","focused":"C:\\Users\\me\\Docs\\a.txt","selected":["C:\\Users\\me\\Docs\\a.txt","C:\\Users\\me\\Docs\\b.pdf"]}` |
| `open <absolute path>` | `{"ok":true}`. A folder opens in the active tab; a file opens its folder with the file selected. Swift comes to the front. |
| `newtab <absolute path>` | Same, in a new tab. |

- `folder` is `null` for virtual places (Home, Recycle Bin, search results). `focused` can be `null`; `selected` can be `[]`.
- `hwnd` is Swift's top-level window handle as a decimal integer. Compare it with the foreground window to know Swift is the active app.
- Errors look like `{"ok":false,"error":"..."}`.
- If the pipe doesn't exist, Swift isn't running: fall back silently.
- Use a short timeout (1 s connect, 3 s read) so ShiftDial never hangs.
- Paths are JSON strings with backslashes escaped; parse with a real JSON parser.

Quick manual test in PowerShell while Swift is open:

```powershell
$p = New-Object System.IO.Pipes.NamedPipeClientStream('.', 'swift-explorer', [System.IO.Pipes.PipeDirection]::InOut)
$p.Connect(1000)
$w = New-Object System.IO.StreamWriter($p); $w.AutoFlush = $true
$r = New-Object System.IO.StreamReader($p)
$w.WriteLine('state'); $r.ReadLine()
$p.Dispose()
```

Also note: in Swift, Ctrl+C on selected files puts them on the clipboard as CF_HDROP, the same as Explorer. If ShiftDial gets files by sending Ctrl+C and reading the clipboard, that path should already work. If it doesn't, check how it decides the foreground window is a file manager.

## What to do

1. Find every place ShiftDial:
   - decides "the foreground window is a file manager" (e.g. checks for `CabinetWClass`, `explorer.exe`, or `IShellWindows`);
   - reads the current folder or the selected files from Explorer;
   - opens or reveals a path in Explorer (e.g. `explorer.exe /select,...`).
2. Add a small Swift client module, in ShiftDial's language, that implements `ping`, `state`, `open` and `newtab` over the pipe as described above, with timeouts and no exceptions leaking out.
3. Treat Swift as a file manager when the foreground window belongs to `swift.exe`. Confirm it by comparing the foreground HWND with `hwnd` from `state`. Then use `state` for the folder and selection.
4. When the user's file manager is Swift, reveal and open paths with `open` / `newtab`; otherwise keep using Explorer. If ShiftDial has settings, add a "Preferred file manager: Explorer / Swift / Auto" option (Auto = whichever is in the foreground; if neither, Swift when its pipe answers `ping`).
5. Keep Explorer behaviour unchanged. Don't require admin rights. Don't add heavy dependencies; the language's standard pipe/JSON support is enough.
6. Add tests for the JSON parsing and the "is the foreground window Swift?" logic (mock the pipe; don't depend on Swift running). Then test by hand with Swift open: select files in Swift, trigger ShiftDial, and check it acts on exactly those files.
7. Tell me which ShiftDial features now work with Swift and which still don't, and why.
