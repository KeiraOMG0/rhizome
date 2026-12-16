// Rhizome site: small progressive enhancements. Without this file the page works the same, with
// the full navigation shown and commands selectable by hand.
//  - a "Menu" button that folds the navigation on narrow screens
//  - a "Copy" button next to every command block (pre.cmdline)
//  - old links into the former one-page site (/#install, /#verify, ...) go to the new pages
//  - landing page: OS tabs on the quick start, the hero terminal typing itself out, an animated
//    root network behind the hero
//  - scroll reveals and a pointer spotlight on cards
// Motion only runs when the visitor has not asked for reduced motion; nothing is hidden or
// unreadable without this file.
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
  if (!reduceMotion) { reveals(); spotlight(); terminalTyping(); rootCanvas(); }
});

var reduceMotion = !!(window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches);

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

// Quick start: one tab per OS instead of three stacked blocks. The tab for the visitor's own OS
// is selected first. Without JavaScript all blocks stay visible with their labels.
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

// Blocks below the fold fade and rise into place as they scroll into view; siblings are staggered.
function reveals() {
  if (!("IntersectionObserver" in window)) return;
  var sel = "main .section-head, .uses > li, .grid > li, .steps > li, .faq > div, .install-card, .cmp-which > li, " +
    ".shots > li, .facts, .flow, .table-wrap, .news-line, .docs-groups > *, .callout, .next-step-row, .shot-wide, .two-col > *";
  var io = new IntersectionObserver(function (entries) {
    entries.forEach(function (e) {
      if (e.isIntersecting) { e.target.classList.add("in"); io.unobserve(e.target); }
    });
  }, { rootMargin: "0px 0px -6% 0px", threshold: 0.08 });
  var vh = window.innerHeight;
  Array.prototype.forEach.call(document.querySelectorAll(sel), function (el) {
    if (el.closest(".hero") || el.getBoundingClientRect().top < vh * 0.92) return;
    var i = Array.prototype.indexOf.call(el.parentNode.children, el);
    el.style.setProperty("--d", Math.min(i, 5) * 70 + "ms");
    el.classList.add("reveal");
    io.observe(el);
  });
}

// Cards light up under the pointer: the CSS reads --mx / --my.
function spotlight() {
  if (!(window.matchMedia && window.matchMedia("(hover: hover)").matches)) return;
  var sel = ".card, .uses > li, .cmp-which > li";
  document.addEventListener("pointermove", function (e) {
    var el = e.target.closest && e.target.closest(sel);
    if (!el) return;
    var r = el.getBoundingClientRect();
    el.style.setProperty("--mx", (e.clientX - r.left) + "px");
    el.style.setProperty("--my", (e.clientY - r.top) + "px");
  }, { passive: true });
}

// The hero terminal types its commands out once it is on screen; output lines appear whole.
// Screen readers get the full text from a hidden copy, and the box keeps its final height.
function terminalTyping() {
  var pre = document.querySelector(".hero .terminal pre");
  var code = pre && pre.querySelector("code");
  if (!code) return;
  var lines = code.innerHTML.split("\n");
  var copy = document.createElement("pre");
  copy.className = "visually-hidden";
  copy.textContent = code.textContent;
  pre.parentNode.appendChild(copy);
  pre.style.minHeight = pre.offsetHeight + "px";
  pre.setAttribute("aria-hidden", "true");
  var tab = pre.getAttribute("tabindex");
  pre.removeAttribute("tabindex");
  code.innerHTML = "";
  var caret = document.createElement("span");
  caret.className = "caret";
  var promptRe = /^(<span class="prompt">[^<]*<\/span>)(.*)$/;
  var run = function () {
    var i = 0;
    var next = function () {
      if (i >= lines.length) {
        code.appendChild(caret);
        pre.removeAttribute("aria-hidden");
        if (tab !== null) pre.setAttribute("tabindex", tab);
        copy.remove();
        return;
      }
      var line = lines[i++];
      var row = document.createElement("span");
      code.appendChild(row);
      if (i < lines.length) code.appendChild(document.createTextNode("\n"));
      var m = line.match(promptRe);
      if (!m) { row.innerHTML = line; setTimeout(next, line ? 70 : 140); return; }
      row.innerHTML = m[1];
      var text = document.createElement("span");
      row.appendChild(text);
      text.after(caret);
      var tmp = document.createElement("span");
      tmp.innerHTML = m[2];
      var cmd = tmp.textContent, k = 0;
      setTimeout(function type() {
        text.textContent = cmd.slice(0, ++k);
        if (k < cmd.length) setTimeout(type, 38 + Math.random() * 50);
        else setTimeout(function () { caret.remove(); next(); }, 380);
      }, 420);
    };
    next();
  };
  if (!("IntersectionObserver" in window)) return run();
  var io = new IntersectionObserver(function (es) {
    if (es[0].isIntersecting) { io.disconnect(); run(); }
  }, { threshold: 0.3 });
  io.observe(pre);
}

// Hero background: roots grow down from the top edge and branch; once grown, small pulses travel
// along them. Drawn on a canvas behind the hero text, fainter on the text side. Pauses when the
// hero is off screen or the tab is hidden. The static SVG stays when this does not run.
function rootCanvas() {
  var hero = document.querySelector(".hero");
  if (!hero || !window.HTMLCanvasElement) return;
  var canvas = document.createElement("canvas");
  canvas.className = "hero-canvas";
  canvas.setAttribute("aria-hidden", "true");
  var ctx = canvas.getContext("2d");
  if (!ctx) return;
  hero.insertBefore(canvas, hero.firstChild);
  hero.classList.add("has-canvas");
  var off = document.createElement("canvas");
  var octx = off.getContext("2d");
  var color = getComputedStyle(document.documentElement).getPropertyValue("--accent").trim() || "#3ccf72";
  var W = 0, H = 0, dpr = 1, segs = [], paths = [], drawn = 0, t0 = 0, visible = true, raf = 0, pulses = [];
  var rnd = function (a, b) { return a + Math.random() * (b - a); };

  var build = function () {
    segs = []; paths = []; drawn = 0; pulses = [];
    var seeds = Math.max(3, Math.round(W / 260));
    var grow = function (x, y, ang, width, t, depth) {
      var pts = [[x, y, t]];
      var len = rnd(14, 22);
      var steps = Math.round(rnd(18, 40) - depth * 6);
      for (var s = 0; s < steps; s++) {
        ang += rnd(-0.32, 0.32) + (Math.PI / 2 - ang) * 0.06;
        var nx = x + Math.cos(ang) * len, ny = y + Math.sin(ang) * len;
        t += len * 4;
        segs.push({ x1: x, y1: y, x2: nx, y2: ny, t: t, w: Math.max(0.6, width * (1 - s / (steps * 1.4))) });
        x = nx; y = ny; pts.push([x, y, t]);
        if (y > H + 20 || x < -40 || x > W + 40) break;
        if (depth < 3 && Math.random() < 0.09 - depth * 0.02) grow(x, y, ang + (Math.random() < 0.5 ? -1 : 1) * rnd(0.5, 1.1), width * 0.62, t, depth + 1);
      }
      if (pts.length > 4) paths.push(pts);
    };
    for (var i = 0; i < seeds; i++) {
      var x = (i + 0.5) * (W / seeds) + rnd(-60, 60);
      grow(x, -10, Math.PI / 2 + rnd(-0.5, 0.5), rnd(1.6, 2.4), rnd(0, 1200), 0);
    }
    segs.sort(function (a, b) { return a.t - b.t; });
    octx.setTransform(dpr, 0, 0, dpr, 0, 0);
    octx.clearRect(0, 0, W, H);
  };
  var fade = function (x) { return W < 960 ? 0.55 : 0.25 + 0.75 * Math.min(1, x / W * 1.4); };
  var resize = function () {
    var r = hero.getBoundingClientRect();
    if (Math.abs(r.width - W) < 2 && Math.abs(r.height - H) < 2) return;
    W = r.width; H = r.height; dpr = Math.min(window.devicePixelRatio || 1, 2);
    canvas.width = off.width = Math.round(W * dpr);
    canvas.height = off.height = Math.round(H * dpr);
    build();
    t0 = performance.now();
  };
  var frame = function (now) {
    raf = 0;
    if (!visible || document.hidden) return;
    var t = (now - t0) * 1.0;
    octx.strokeStyle = color; octx.lineCap = "round";
    while (drawn < segs.length && segs[drawn].t <= t) {
      var s = segs[drawn++];
      octx.globalAlpha = 0.22 * fade(s.x2);
      octx.lineWidth = s.w;
      octx.beginPath(); octx.moveTo(s.x1, s.y1); octx.lineTo(s.x2, s.y2); octx.stroke();
    }
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.drawImage(off, 0, 0);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    // Growing tips glow; once grown, pulses run down random roots.
    if (drawn < segs.length) {
      ctx.fillStyle = color;
      for (var k = Math.max(0, drawn - 12); k < drawn; k++) {
        ctx.globalAlpha = 0.5 * fade(segs[k].x2);
        ctx.beginPath(); ctx.arc(segs[k].x2, segs[k].y2, 1.6, 0, 6.283); ctx.fill();
      }
    } else if (paths.length) {
      if (pulses.length < 6 && Math.random() < 0.03) pulses.push({ p: paths[(Math.random() * paths.length) | 0], i: 0, f: 0 });
      pulses = pulses.filter(function (q) {
        q.f += 0.35;
        while (q.f >= 1) { q.f -= 1; q.i++; }
        if (q.i >= q.p.length - 1) return false;
        var a = q.p[q.i], b = q.p[q.i + 1];
        var x = a[0] + (b[0] - a[0]) * q.f, y = a[1] + (b[1] - a[1]) * q.f;
        var g = ctx.createRadialGradient(x, y, 0, x, y, 10);
        g.addColorStop(0, color); g.addColorStop(1, "transparent");
        ctx.globalAlpha = 0.8 * fade(x);
        ctx.fillStyle = g;
        ctx.beginPath(); ctx.arc(x, y, 10, 0, 6.283); ctx.fill();
        return true;
      });
    }
    ctx.globalAlpha = 1;
    raf = requestAnimationFrame(frame);
  };
  var start = function () { if (!raf) raf = requestAnimationFrame(frame); };
  resize();
  start();
  var rt = 0;
  window.addEventListener("resize", function () { clearTimeout(rt); rt = setTimeout(function () { resize(); start(); }, 200); });
  document.addEventListener("visibilitychange", start);
  if ("IntersectionObserver" in window) {
    new IntersectionObserver(function (es) { visible = es[0].isIntersecting; start(); }).observe(hero);
  }
}
