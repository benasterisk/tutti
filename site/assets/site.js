// Language, download links and the console preview. No dependency.
(function () {
  "use strict";
  const root = document.documentElement;
  const texts = window.TUTTI_TEXTS = window.TUTTI_TEXTS || {};
  const all = (sel) => Array.from(document.querySelectorAll(sel));
  // The languages of the application, in its order. French is written in the pages;
  // each of the others is a dictionary in lang/, loaded when it is chosen.
  const LANGS = [["en", "English"], ["fr", "Français"], ["es", "Español"], ["de", "Deutsch"], ["pt-BR", "Português (Brasil)"], ["it", "Italiano"],
    ["nl", "Nederlands"], ["sv", "Svenska"], ["pl", "Polski"], ["ru", "Русский"], ["uk", "Українська"], ["tr", "Türkçe"], ["ar", "العربية"],
    ["hi", "हिन्दी"], ["zh", "简体中文"], ["ja", "日本語"], ["ko", "한국어"], ["th", "ไทย"], ["vi", "Tiếng Việt"], ["id", "Bahasa Indonesia"]];
  const codes = LANGS.map((l) => l[0]);
  const match = (want) => {
    if (!want) return null;
    const w = String(want).toLowerCase(), base = w.split("-")[0];
    return codes.find((c) => c.toLowerCase() === w) || codes.find((c) => c.toLowerCase().split("-")[0] === base) || null;
  };

  /* ───── language: ?lang=, then the last choice, then the browser ───── */
  function firstLanguage() {
    let kept = null;
    try { kept = localStorage.getItem("tutti-lang"); } catch (e) { /* storage refused */ }
    for (const want of [new URLSearchParams(location.search).get("lang"), kept].concat(navigator.languages || [navigator.language])) {
      const hit = match(want);
      if (hit) return hit;
    }
    return "en";
  }
  let lang = firstLanguage();
  root.lang = lang;
  if (lang !== "fr") {              // no flash of French before the page is translated
    root.classList.add("wait");
    setTimeout(() => root.classList.remove("wait"), 2500);
  }
  // Fetches a dictionary once; a failure leaves the page in French rather than empty.
  const loading = {};
  function load(code) {
    if (code === "fr" || texts[code]) return Promise.resolve();
    return loading[code] || (loading[code] = new Promise((done) => {
      const s = document.createElement("script");
      s.src = "lang/" + code + ".js";
      s.onload = s.onerror = () => done();
      document.head.appendChild(s);
    }));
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
      const text = to === "fr" || !texts[to] || texts[to][key] == null ? french.get(attr + key) : texts[to][key];
      if (text != null) write(el, text);
    }
    root.dir = to === "ar" ? "rtl" : "ltr";
    root.classList.toggle("no-track", ["ar", "hi", "th", "zh", "ja", "ko"].includes(to));
    all(".lang-select").forEach((sel) => { sel.value = to; sel.setAttribute("aria-label", sel.parentElement.getAttribute("aria-label") || ""); });
    fillDownloads();
    root.classList.remove("wait");
    document.dispatchEvent(new CustomEvent("tutti-lang"));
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
    // The language list, the same on every page.
    all(".langs").forEach((box) => {
      const sel = document.createElement("select");
      sel.className = "lang-select";
      sel.setAttribute("aria-label", box.getAttribute("aria-label") || "Langue");
      for (const [code, name] of LANGS) {
        const o = document.createElement("option");
        o.value = code; o.textContent = name; o.lang = code;
        sel.appendChild(o);
      }
      sel.value = lang;
      sel.addEventListener("change", () => {
        const to = sel.value;
        try { localStorage.setItem("tutti-lang", to); } catch (e) { /* storage refused */ }
        load(to).then(() => translate(to));
      });
      box.replaceChildren(sel);
    });
    load(lang).then(() => translate(lang));
    markSystem();
    console_();
  });
})();
