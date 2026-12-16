// Swift file picker: relays between a page's upload request (content.js)
// and Swift, which the browser starts as the native-messaging host
// "com.swift.picker". Nothing is stored and nothing goes to the network.
"use strict";

chrome.runtime.onConnect.addListener((tab) => {
  if (tab.name !== "swift-pick") return;
  let host;
  try {
    host = chrome.runtime.connectNative("com.swift.picker");
  } catch (e) {
    tab.postMessage({ type: "unavailable", message: String(e) });
    tab.disconnect();
    return;
  }
  let heard = false;
  let closed = false;
  host.onMessage.addListener((m) => {
    heard = true;
    if (!closed) tab.postMessage(m);
  });
  host.onDisconnect.addListener(() => {
    const err = chrome.runtime.lastError;
    if (!closed) {
      // No answer at all: Swift isn't set up (or failed to start), so the
      // page falls back to the usual dialog.
      if (!heard) {
        tab.postMessage({
          type: "unavailable",
          message: err ? err.message : "Swift did not answer",
        });
      }
      closed = true;
      tab.disconnect();
    }
  });
  tab.onMessage.addListener((m) => host.postMessage(m));
  tab.onDisconnect.addListener(() => {
    closed = true;
    try {
      host.disconnect();
    } catch (_) {}
  });
});
