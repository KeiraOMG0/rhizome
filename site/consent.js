// Opt-in, first-party statistics for this site (privacy.html explains them). OFF by default:
// nothing is sent until the visitor presses "Yes" in the banner (or on privacy.html). The choice
// is kept in this browser's localStorage under "rz-stats" ("yes" / "no"); no cookies.
// What is sent (only with "yes"): the page path, the referring site's domain (not the full
// URL), the device class from the window width, and the kind of link clicked
// (download / GitHub / docs / issues / copy). The server keeps daily totals only.
(function () {
  "use strict";
  var KEY = "rz-stats";
  var store = {
    get: function () {
      try { return localStorage.getItem(KEY); } catch (e) { return null; }
    },
    set: function (v) {
      try { localStorage.setItem(KEY, v); } catch (e) { /* private mode: ask again next time */ }
    },
  };

  function send(ev) {
    if (store.get() !== "yes") return;
    var body = JSON.stringify(ev);
    if (navigator.sendBeacon) navigator.sendBeacon("/api/e", new Blob([body], { type: "text/plain" }));
    else fetch("/api/e", { method: "POST", body: body, keepalive: true, credentials: "omit" }).catch(function () {});
  }

  function view() {
    var ref = "";
    try {
      if (document.referrer) {
        var h = new URL(document.referrer).hostname;
        if (h !== location.hostname) ref = h;
      }
    } catch (e) { /* no referrer */ }
    var w = window.innerWidth || 1024;
    send({ t: "view", p: location.pathname.toLowerCase().slice(0, 60), r: ref, d: w < 700 ? "mobile" : w < 1100 ? "tablet" : "desktop" });
  }

  function kind(a) {
    var href = a.getAttribute("href") || "";
    if (/\/releases/.test(href)) return "download";
    if (/\/issues/.test(href)) return "issues";
    if (/\/blob\/|\/tree\//.test(href)) return "docs";
    if (/github\.com\/KeiraOMG0\/rhizome\/?$/.test(href)) return "github";
    return null;
  }

  document.addEventListener("click", function (e) {
    if (store.get() !== "yes") return;
    var t = e.target;
    var where = t.closest && t.closest("section[id], header, footer");
    var place = where ? (where.id || where.tagName.toLowerCase()) : "page";
    var btn = t.closest && t.closest("button.copy, [data-copy], .copy-btn");
    if (btn) return send({ t: "click", n: "copy-" + place });
    var a = t.closest && t.closest("a[href]");
    var k = a && kind(a);
    if (k) send({ t: "click", n: k + "-" + place });
  }, true);

  function banner() {
    var b = document.createElement("div");
    b.className = "consent";
    b.setAttribute("role", "region");
    b.setAttribute("aria-label", "Statistics choice");
    b.innerHTML =
      '<p>Help improve Rhizome with <strong>anonymous visit statistics</strong>? Off unless you say yes; ' +
      'no cookies, nothing sold or shared. <a href="privacy.html#statistics">What is counted</a></p>' +
      '<div class="consent-actions"><button type="button" class="btn btn-primary" data-v="yes">Yes, count my visit</button>' +
      '<button type="button" class="btn btn-ghost" data-v="no">No thanks</button></div>';
    b.addEventListener("click", function (e) {
      var v = e.target.closest && e.target.closest("button[data-v]");
      if (!v) return;
      choose(v.getAttribute("data-v"));
      b.remove();
    });
    document.body.appendChild(b);
  }

  function choose(v) {
    var was = store.get();
    store.set(v);
    if (v === "yes" && was !== "yes") view();
    document.dispatchEvent(new CustomEvent("rz-stats-change", { detail: v }));
  }

  // The privacy page's switch (elements with data-stats-choice="yes|no", and [data-stats-state]).
  function wireChoice() {
    var state = document.querySelectorAll("[data-stats-state]");
    var paint = function () {
      var v = store.get();
      for (var i = 0; i < state.length; i++) state[i].textContent = v === "yes" ? "on (you said yes)" : v === "no" ? "off (you said no)" : "off (you have not chosen)";
    };
    var btns = document.querySelectorAll("[data-stats-choice]");
    for (var i = 0; i < btns.length; i++) {
      btns[i].hidden = false;
      btns[i].addEventListener("click", function (e) {
        choose(e.currentTarget.getAttribute("data-stats-choice"));
        var bn = document.querySelector(".consent");
        if (bn) bn.remove();
        paint();
      });
    }
    paint();
  }

  function start() {
    wireChoice();
    var v = store.get();
    if (v === "yes") view();
    else if (v === null && !document.querySelector("[data-no-banner]")) banner();
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start);
  else start();
})();
