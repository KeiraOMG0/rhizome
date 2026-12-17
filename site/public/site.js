// Rhizome site: small progressive enhancements. Without this file the page works the same, with
// the full navigation shown and commands selectable by hand.
//  - a "Menu" button that folds the navigation on narrow screens
//  - a "Copy" button next to every command block (pre.cmdline)
//  - old links into the former one-page site (/#install, /#verify, ...) go to the new pages
//  - one tab per operating system instead of stacked blocks (landing page and /install)
// There is no scripted motion; the few transitions are in style.css and stop under reduced motion.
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
  "how": "/features#how", "screenshots": "/screenshots", "docs": "/docs",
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

  osTabs();
  copyButtons();
});

// Copy buttons next to every command block.
function copyButtons() {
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
        b.classList.toggle("copied", ok);
        announce(ok ? "Command copied to the clipboard" : "Command selected, press Control C or Command C to copy");
        clearTimeout(timer);
        timer = setTimeout(function () { label.textContent = "Copy"; b.classList.remove("copied"); }, 2000);
      };
      if (navigator.clipboard && window.isSecureContext) {
        navigator.clipboard.writeText(text).then(function () { done(true); }, function () { done(false); });
      } else {
        done(false);
      }
    });
  });
}

// Install commands: one tab per OS instead of stacked blocks (every .os-group). The tab for the
// visitor's own OS is selected first; the groups list Windows, macOS, then Linux. Without JavaScript all blocks stay visible with their labels.
function osTabs() {
  var groups = [];
  Array.prototype.forEach.call(document.querySelectorAll(".qs-os"), function (el) {
    if (groups.indexOf(el.parentNode) < 0) groups.push(el.parentNode);
  });
  var ua = (navigator.userAgentData && navigator.userAgentData.platform) || navigator.platform || navigator.userAgent || "";
  var mine = /win/i.test(ua) ? 0 : /mac|iphone|ipad/i.test(ua) ? 1 : /linux|x11|cros/i.test(ua) ? 2 : 0;
  groups.forEach(function (parent, g) {
    var panels = Array.prototype.filter.call(parent.children, function (c) { return c.classList.contains("qs-os"); });
    if (panels.length < 2) return;
    var list = document.createElement("div");
    list.className = "os-tabs";
    list.setAttribute("role", "tablist");
    list.setAttribute("aria-label", "Operating system");
    var tabs = panels.map(function (panel, i) {
      var name = panel.querySelector(".qs-os-label strong");
      var t = document.createElement("button");
      t.type = "button";
      t.id = "os-tab-" + g + "-" + i;
      t.setAttribute("role", "tab");
      t.textContent = name ? name.textContent : "Option " + (i + 1);
      panel.id = panel.id || "os-panel-" + g + "-" + i;
      panel.setAttribute("role", "tabpanel");
      panel.setAttribute("aria-labelledby", t.id);
      t.setAttribute("aria-controls", panel.id);
      list.appendChild(t);
      return t;
    });
    var select = function (n, focus) {
      tabs.forEach(function (t, i) {
        var on = i === n;
        t.setAttribute("aria-selected", String(on));
        t.tabIndex = on ? 0 : -1;
        panels[i].hidden = !on;
      });
      if (focus) tabs[n].focus();
    };
    tabs.forEach(function (t, i) {
      t.addEventListener("click", function () { select(i, false); });
      t.addEventListener("keydown", function (e) {
        var n = e.key === "ArrowRight" ? (i + 1) % tabs.length : e.key === "ArrowLeft" ? (i + tabs.length - 1) % tabs.length
          : e.key === "Home" ? 0 : e.key === "End" ? tabs.length - 1 : -1;
        if (n >= 0) { e.preventDefault(); select(n, true); }
      });
    });
    parent.insertBefore(list, panels[0]);
    parent.classList.add("tabbed");
    select(Math.min(mine, panels.length - 1), false);
  });
}
