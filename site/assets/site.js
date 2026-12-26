// Language, download links and the console preview. No dependency.
(function () {
  "use strict";
  const root = document.documentElement;
  const texts = window.TUTTI_TEXTS || {};
  const known = ["fr"].concat(Object.keys(texts));
  const all = (sel) => Array.from(document.querySelectorAll(sel));

  /* ───── language: ?lang=, then the last choice, then the browser ───── */
  function firstLanguage() {
    const asked = new URLSearchParams(location.search).get("lang");
    if (known.includes(asked)) return asked;
    try { const kept = localStorage.getItem("tutti-lang"); if (known.includes(kept)) return kept; } catch (e) { /* storage refused */ }
    return (navigator.language || "fr").toLowerCase().startsWith("fr") ? "fr" : "en";
  }
  let lang = firstLanguage();
  root.lang = lang;
  if (lang !== "fr") {              // no flash of French before the page is translated
    root.classList.add("wait");
    setTimeout(() => root.classList.remove("wait"), 1500);
  }

  const french = new Map();         // what the pages were written with
  const slots = [["data-i18n", (el) => el.innerHTML, (el, v) => { el.innerHTML = v; }]]
    .concat(["aria-label", "content"].map((a) => ["data-i18n-" + a, (el) => el.getAttribute(a), (el, v) => el.setAttribute(a, v)]));

  function translate(to) {
    lang = to;
    root.lang = to;
    for (const [attr, read, write] of slots) for (const el of all("[" + attr + "]")) {
      const key = el.getAttribute(attr);
      if (!french.has(attr + key)) french.set(attr + key, read(el));
      const text = to === "fr" ? french.get(attr + key) : texts[to][key];
      if (text != null) write(el, text);
    }
    all("[data-lang]").forEach((b) => b.setAttribute("aria-pressed", String(b.dataset.lang === to)));
    fillDownloads();
    root.classList.remove("wait");
  }

  /* ───── downloads: everything comes from config.js ───── */
  function fillDownloads() {
    const c = window.TUTTI_SITE;
    const short = c.version.split(".").slice(0, 2).join(".");
    const fill = (s) => s.replaceAll("{repo}", c.repo).replaceAll("{tag}", c.tag).replaceAll("{version}", c.version).replaceAll("{short}", short);
    all("[data-version]").forEach((el) => { el.textContent = short; });
    all("[data-version-full]").forEach((el) => { el.textContent = c.version; });
    all("[data-provisional]").forEach((el) => { el.hidden = !c.repo.includes(".invalid"); });
    for (const [id, f] of Object.entries(c.files)) {
      all(`[data-file="${id}"]`).forEach((a) => {
        a.hidden = !f.ready;
        if (f.ready) a.href = fill(f.url || "{repo}/releases/download/{tag}/" + f.name);
        // Counted as a download by the visit counter (no personal data: the file's name only).
        a.dataset.umamiEvent = "download";
        a.dataset.umamiEventFile = fill(f.name);
      });
      all(`[data-soon="${id}"], [data-unless="${id}"]`).forEach((el) => { el.hidden = f.ready; });
      all(`[data-if="${id}"]`).forEach((el) => { el.hidden = !f.ready; });
      all(`[data-name="${id}"]`).forEach((el) => {
        el.textContent = fill(f.name);
        if (el.classList.contains("fname")) el.hidden = !f.ready;
      });
    }
  }

  function markSystem() {
    const ua = navigator.userAgent;
    const os = /Android/.test(ua) ? "android" : /iPhone|iPad/.test(ua) || (/Mac OS X/.test(ua) && navigator.maxTouchPoints > 1) ? "" : /Windows/.test(ua) ? "windows" : /Mac OS X/.test(ua) ? "macos" : /Linux/.test(ua) ? "linux" : "";
    all("[data-os]").forEach((el) => el.classList.toggle("yours", el.dataset.os === os));
  }

  /* ───── the console preview: levels, mute and solo ───── */
  function console_() {
    const demo = document.getElementById("demo");
    if (!demo) return;
    const out = demo.querySelector("[data-out]");
    const units = all("#demo .unit").map((el) => ({ el, base: +el.dataset.level, now: +el.dataset.level, mute: false, solo: false }));
    const show = () => {
      const solo = units.some((u) => u.solo);
      let sum = 0;
      for (const u of units) {
        const heard = !u.mute && (!solo || u.solo);
        u.el.style.setProperty("--lvl", u.now.toFixed(2));
        u.el.classList.toggle("silent", !heard);
        if (heard) sum += u.now * u.now;
      }
      out.style.setProperty("--lvl", Math.min(0.95, Math.sqrt(sum) * 0.68).toFixed(2));
    };
    for (const u of units) for (const what of ["mute", "solo"]) {
      const b = u.el.querySelector("." + what);
      b.addEventListener("click", () => { u[what] = !u[what]; b.setAttribute("aria-pressed", String(u[what])); show(); });
    }
    show();
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    let seen = true, beat = 0;
    new IntersectionObserver((e) => { seen = e[e.length - 1].isIntersecting; }).observe(demo);
    setInterval(() => {
      if (!seen || document.hidden) return;
      beat++;
      units.forEach((u, i) => {
        const hit = beat % (4 + i) === 0;
        u.now = hit ? Math.min(0.96, u.base + 0.12 + Math.random() * 0.2) : Math.max(0.08, u.now * 0.86 + u.base * 0.06 * Math.random());
      });
      show();
    }, 95);
  }

  document.addEventListener("DOMContentLoaded", () => {
    translate(lang);
    markSystem();
    console_();
    all("[data-lang]").forEach((b) => b.addEventListener("click", () => {
      try { localStorage.setItem("tutti-lang", b.dataset.lang); } catch (e) { /* storage refused */ }
      translate(b.dataset.lang);
    }));
  });
})();
