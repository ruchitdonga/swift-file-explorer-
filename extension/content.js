// Swift file picker, content side. When an upload input is about to open
// the system dialog, ask Swift instead and hand the chosen files to the
// input as if they had been picked in the dialog.
//
// Shift+click (or Shift+Enter) opens the usual dialog. Folder uploads
// (webkitdirectory) always use the usual dialog. If Swift isn't set up,
// the usual dialog opens.
(() => {
  "use strict";
  let shift = false;
  addEventListener("pointerdown", (e) => (shift = e.shiftKey), true);
  addEventListener("keydown", (e) => (shift = e.shiftKey), true);

  function fileInput(e) {
    const t = e.composedPath ? e.composedPath()[0] : e.target;
    return t instanceof HTMLInputElement && t.type === "file" ? t : null;
  }

  function wanted(input) {
    return (
      input &&
      !input.disabled &&
      !input.webkitdirectory &&
      !input.hasAttribute("data-swift-native") &&
      !shift
    );
  }

  function take(e) {
    const input = fileInput(e);
    if (!wanted(input)) return;
    e.preventDefault();
    pick(input);
  }
  addEventListener("click", take, true);
  addEventListener("swift-pick", take, true);

  // The usual dialog (Swift missing or failed to start).
  function usual(input, why) {
    console.info("Swift file picker:", why);
    input.setAttribute("data-swift-native", "");
    try {
      input.click(); // this world's click, not the page's patched one
    } finally {
      input.removeAttribute("data-swift-native");
    }
  }

  function b64(s) {
    // Built-in decoder where the browser has it (Chrome 140+, Firefox 133+);
    // about 5x faster than the loop below.
    if (Uint8Array.fromBase64) return Uint8Array.fromBase64(s);
    const bin = atob(s);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }

  function deliver(input, files) {
    const dt = new DataTransfer();
    for (const f of input.multiple ? files : files.slice(0, 1)) dt.items.add(f);
    input.files = dt.files;
    input.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
    input.dispatchEvent(new Event("change", { bubbles: true }));
  }

  function pick(input) {
    let port;
    try {
      port = chrome.runtime.connect({ name: "swift-pick" });
    } catch (e) {
      // Extension reloaded or removed: the page still works normally.
      usual(input, String(e));
      return;
    }
    const files = [];
    let cur = null;
    let finished = false;
    port.onMessage.addListener((m) => {
      switch (m.type) {
        case "file":
          cur = { meta: m, parts: [] };
          break;
        case "chunk":
          if (cur) cur.parts.push(b64(m.data));
          break;
        case "end":
          if (cur) {
            files.push(
              new File(cur.parts, cur.meta.name, {
                type: cur.meta.mime || "",
                lastModified: cur.meta.modified || Date.now(),
              })
            );
          }
          cur = null;
          break;
        case "done":
          finished = true;
          deliver(input, files);
          port.disconnect();
          break;
        case "cancel":
          finished = true;
          input.dispatchEvent(new Event("cancel"));
          port.disconnect();
          break;
        case "error":
          finished = true;
          alert(m.message);
          port.disconnect();
          break;
        case "unavailable":
          finished = true;
          usual(input, m.message);
          break;
      }
    });
    port.onDisconnect.addListener(() => {
      if (!finished) usual(input, "Swift closed");
    });
    port.postMessage({
      type: "pick",
      multiple: input.multiple,
      accept: input.accept || "",
      site: location.hostname || location.protocol,
    });
  }
})();
