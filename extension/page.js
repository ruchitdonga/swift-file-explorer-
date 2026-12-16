// Swift file picker, page side. Pages often open their upload dialog with
// input.click() or input.showPicker() on an input that is hidden or not
// even in the document; those calls never reach content.js as a real
// click. This routes them to content.js (which asks Swift) and falls back
// to the original call when content.js doesn't take it (Shift held, Swift
// missing). It changes nothing else on the page.
(() => {
  "use strict";
  const P = HTMLInputElement.prototype;
  const click = P.click;
  const showPicker = P.showPicker;

  function route(input) {
    if (!(input instanceof HTMLInputElement) || input.type !== "file") return false;
    if (input.hasAttribute("data-swift-native")) return false;
    if (!input.isConnected) {
      // content.js only sees elements in the document.
      input.style.display = "none";
      (document.body || document.documentElement).appendChild(input);
    }
    const ev = new CustomEvent("swift-pick", {
      bubbles: true,
      cancelable: true,
      composed: true,
    });
    input.dispatchEvent(ev);
    return ev.defaultPrevented; // content.js took it
  }

  P.click = function () {
    if (route(this)) return;
    return click.call(this);
  };
  if (showPicker) {
    P.showPicker = function () {
      if (route(this)) return;
      return showPicker.call(this);
    };
  }
})();
