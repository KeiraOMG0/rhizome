// Rhizome site: small progressive enhancements. Without this file the page works the same, with
// the full navigation shown and commands selectable by hand.
//  - a "Menu" button that folds the navigation on narrow screens
//  - a "Copy" button next to every command block (pre.cmdline)
//  - old links into the former one-page site (/#install, /#verify, ...) go to the new pages
// Loaded from <head> without defer so the "js" class is on <html> before the first paint (the
// folded menu then causes no layout shift); everything else waits for DOMContentLoaded.
"use strict";
document.documentElement.classList.add("js");

// Legacy section ids -> the page (and anchor) that now holds that section. Landing page only, and
// only when the landing has no element with that id. Exception "faq": the landing keeps a short
// FAQ teaser under that id, but old /#faq links meant the full FAQ, so it always redirects.
// scripts/site_check.py reads this table and checks that every target exists.
var LEGACY = {
  // legacy-redirects-start
  "features": "/features", "features-title": "/features", "legend-title": "/features#maturity",
  "how": "/features#how", "screenshots": "/features#screenshots", "docs": "/docs",
  "install": "/install", "install-title": "/install", "oneline": "/install#oneline",
  "providers": "/install#providers", "providers-title": "/install#providers",
  "unsigned": "/install#unsigned", "verify": "/install#verify",
  "safety": "/safety", "safety-title": "/safety",
  "faq": "/faq", "faq-title": "/faq", "faq-noroot": "/faq#faq-noroot"
  // legacy-redirects-end
};
var LEGACY_FORCE = { "faq": true, "faq-title": true };
var legacyRedirect = function () {
  var id = location.hash.slice(1);
  if (!/^\/(index(\.html)?)?$/.test(location.pathname) || !Object.prototype.hasOwnProperty.call(LEGACY, id)) return;
  if (LEGACY_FORCE[id] || !document.getElementById(id)) location.replace(LEGACY[id]);
};
document.addEventListener("DOMContentLoaded", legacyRedirect);
window.addEventListener("hashchange", legacyRedirect);

document.addEventListener("DOMContentLoaded", function () {
  // Navigation disclosure (WAI-ARIA disclosure pattern).
  var nav = document.querySelector(".site-nav");
  var btn = nav && nav.querySelector(".nav-toggle");
  var list = document.getElementById("nav-list");
  if (btn && list) {
    var setOpen = function (open) {
      btn.setAttribute("aria-expanded", String(open));
      list.classList.toggle("open", open);
    };
    var isOpen = function () { return btn.getAttribute("aria-expanded") === "true"; };
    btn.addEventListener("click", function () { setOpen(!isOpen()); });
    list.addEventListener("click", function (e) { if (e.target.closest("a")) setOpen(false); });
    document.addEventListener("keydown", function (e) {
      if (e.key === "Escape" && isOpen()) { setOpen(false); btn.focus(); }
    });
    document.addEventListener("click", function (e) { if (isOpen() && !nav.contains(e.target)) setOpen(false); });
    nav.addEventListener("focusout", function (e) {
      if (isOpen() && e.relatedTarget && !nav.contains(e.relatedTarget)) setOpen(false);
    });
  }

  // Copy buttons.
  var blocks = document.querySelectorAll("pre.cmdline");
  if (!blocks.length) return;
  var status = document.createElement("p");
  status.className = "visually-hidden";
  status.setAttribute("role", "status");
  document.body.appendChild(status);
  var announce = function (msg) {
    status.textContent = "";
    setTimeout(function () { status.textContent = msg; }, 50);
  };

  Array.prototype.forEach.call(blocks, function (pre) {
    var wrap = document.createElement("div");
    wrap.className = "copy-wrap";
    pre.parentNode.insertBefore(wrap, pre);
    wrap.appendChild(pre);

    var b = document.createElement("button");
    b.type = "button";
    b.className = "copy-btn";
    var label = document.createElement("span");
    label.textContent = "Copy";
    var hidden = document.createElement("span");
    hidden.className = "visually-hidden";
    hidden.textContent = " command";
    b.appendChild(label);
    b.appendChild(hidden);
    wrap.appendChild(b);

    var timer = 0;
    b.addEventListener("click", function () {
      var text = pre.textContent.trim();
      var done = function (ok) {
        if (!ok) {
          var range = document.createRange();
          range.selectNodeContents(pre);
          var sel = window.getSelection();
          sel.removeAllRanges();
          sel.addRange(range);
        }
        label.textContent = ok ? "Copied" : "Selected";
        announce(ok ? "Command copied to the clipboard" : "Command selected, press Control C or Command C to copy");
        clearTimeout(timer);
        timer = setTimeout(function () { label.textContent = "Copy"; }, 2000);
      };
      if (navigator.clipboard && window.isSecureContext) {
        navigator.clipboard.writeText(text).then(function () { done(true); }, function () { done(false); });
      } else {
        done(false);
      }
    });
  });
});
