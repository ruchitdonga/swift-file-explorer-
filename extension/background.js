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

// Downloads through Swift's download manager (Settings > Downloads). Swift
// decides: it takes a download only when it is switched on there and it can
// get the same file without your sign-in. Otherwise the browser goes on.
// Only the link and the size are passed on, never cookies.
function askSwift(url, size) {
  return new Promise((done) => {
    const m = { type: "download", url };
    if (size) m.size = size;
    try {
      chrome.runtime.sendNativeMessage("com.swift.picker", m, (r) => {
        void chrome.runtime.lastError; // Swift isn't set up
        done(!!r && r.type === "taken");
      });
    } catch (_) {
      done(false);
    }
  });
}

const BIG = 1024 * 1024; // smaller files are done before Swift has started

chrome.downloads.onCreated.addListener((d) => {
  const url = d.finalUrl || d.url;
  if (d.state !== "in_progress" || d.incognito || d.byExtensionId) return;
  if (!/^https?:/i.test(url) || !(d.totalBytes >= BIG)) return;
  chrome.downloads.pause(d.id, async () => {
    if (chrome.runtime.lastError) return; // already finished
    if (await askSwift(url, d.totalBytes)) {
      chrome.downloads.cancel(d.id, () => {
        void chrome.runtime.lastError;
        chrome.downloads.erase({ id: d.id }, () => void chrome.runtime.lastError);
      });
    } else {
      chrome.downloads.resume(d.id, () => void chrome.runtime.lastError);
    }
  });
});

chrome.runtime.onInstalled.addListener(() => {
  chrome.contextMenus.removeAll(() => {
    chrome.contextMenus.create({
      id: "swift-download",
      title: "Download with Swift",
      contexts: ["link", "image", "video", "audio"],
    });
  });
});

chrome.contextMenus.onClicked.addListener(async (info) => {
  const url = info.linkUrl || info.srcUrl || "";
  if (info.menuItemId !== "swift-download") return;
  if (/^magnet:/i.test(url)) {
    askSwift(url); // the browser can't get these itself
    return;
  }
  if (!/^https?:/i.test(url) || !(await askSwift(url))) {
    chrome.downloads.download({ url }, () => void chrome.runtime.lastError);
  }
});
