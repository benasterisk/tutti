// Reviews (stored and moderated by Isso, on this server), the contact form (sent by
// e-mail) and nothing else. Everything goes to this site's own address.
(function () {
  "use strict";
  const $ = (id) => document.getElementById(id);
  const lang = () => document.documentElement.lang === "fr" ? "fr" : "en";
  const T = {
    fr: { count1: "1 avis", count: "{n} avis", sending: "Envoi…", invalid: "Remplissez tous les champs (au moins dix caractères de texte).",
          reviewOk: "Merci ! Votre avis sera publié après vérification.", reviewErr: "L’avis n’a pas pu être envoyé. Réessayez dans quelques minutes.",
          tooFast: "Vous venez déjà d’envoyer un avis : attendez un moment avant le suivant.",
          sent: "Merci ! Votre message est parti.", sendErr: "Le message n’a pas pu être envoyé. Réessayez plus tard." },
    en: { count1: "1 review", count: "{n} reviews", sending: "Sending…", invalid: "Fill in every field (at least ten characters of text).",
          reviewOk: "Thank you! Your review will be published after a check.", reviewErr: "The review could not be sent. Try again in a few minutes.",
          tooFast: "You have just sent a review: wait a moment before the next one.",
          sent: "Thank you! Your message has been sent.", sendErr: "The message could not be sent. Try again later." },
  };
  const t = (key) => T[lang()][key];
  const el = (tag, cls, text) => { const n = document.createElement(tag); if (cls) n.className = cls; if (text != null) n.textContent = text; return n; };
  const stars = (rating) => "★".repeat(Math.round(rating)) + "☆".repeat(5 - Math.round(rating));

  // ── published reviews ──
  // Isso has no rating field: the rating is the first line of the text, as five stars.
  let reviews = [], shown = 6;
  async function load() {
    try {
      const r = await fetch("/reviews/?plain=1&limit=100&uri=" + encodeURIComponent("/"));
      if (!r.ok) return;
      reviews = ((await r.json()).replies || []).filter((c) => c.mode === 1 && c.text).map((c) => {
        const m = /^\s*([★☆]{5})\s*([\s\S]*)$/.exec(c.text);
        return { rating: m ? (m[1].match(/★/g) || []).length : 0, text: (m ? m[2] : c.text).trim(), author: c.author || "—", created: c.created };
      }).sort((a, b) => b.created - a.created);
    } catch (e) { /* the reviews are a bonus: the page works without them */ }
    draw();
  }
  function draw() {
    const rated = reviews.filter((r) => r.rating > 0);
    const avg = rated.length ? rated.reduce((s, r) => s + r.rating, 0) / rated.length : 0;
    const count = reviews.length === 1 ? t("count1") : t("count").replace("{n}", reviews.length);
    if ($("rv-avg")) {
      $("rv-avg").textContent = avg ? avg.toLocaleString(lang(), { minimumFractionDigits: 1, maximumFractionDigits: 1 }) + " / 5" : "–";
      $("rv-avg-stars").textContent = avg ? stars(avg) : "";
      $("rv-count").textContent = count;
    }
    if ($("rv-strip")) $("rv-strip").hidden = reviews.length === 0;
    if ($("rv-summary")) $("rv-summary").hidden = reviews.length === 0;
    if ($("rv-empty")) $("rv-empty").hidden = reviews.length > 0;
    const list = $("rv-list");
    if (!list) return;
    list.replaceChildren(...reviews.slice(0, shown).map((r) => {
      const card = el("article", "rv-card");
      if (r.rating) { const s = el("div", "rv-stars", stars(r.rating)); s.setAttribute("aria-label", r.rating + "/5"); card.appendChild(s); }
      card.appendChild(el("p", "rv-text", r.text));          // textContent: never markup
      const meta = el("p", "rv-meta");
      meta.append(el("b", "", r.author), " · ", new Date(r.created * 1000).toLocaleDateString(lang(), { year: "numeric", month: "long" }));
      card.appendChild(meta);
      return card;
    }));
    $("rv-more").hidden = reviews.length <= shown;
  }

  // ── a form: checks, the hidden field robots fill in, the status line ──
  function wire(form, statusId, send) {
    if (!form) return;
    const status = $(statusId), button = form.querySelector("button[type=submit]");
    const say = (key, cls) => { status.textContent = key ? t(key) : ""; status.className = "rv-status" + (cls ? " " + cls : ""); };
    form.addEventListener("submit", async (event) => {
      event.preventDefault();
      form.classList.add("tried");
      if (!form.checkValidity()) { say("invalid", "err"); return; }
      const data = new FormData(form);
      button.disabled = true;
      say("sending", "");
      // A robot filled the hidden field: answer as if it had worked, send nothing.
      const result = data.get("website") ? "ok" : await send(data).catch(() => "err");
      button.disabled = false;
      if (result === "ok") { form.reset(); form.classList.remove("tried"); }
      say(result === "ok" ? form.dataset.ok : result === "fast" ? "tooFast" : form.dataset.err, result === "ok" ? "ok" : "err");
    });
  }

  document.addEventListener("DOMContentLoaded", () => {
    load();
    if ($("rv-more")) $("rv-more").addEventListener("click", () => { shown += 12; draw(); });
    document.querySelectorAll("[data-lang]").forEach((b) => b.addEventListener("click", () => setTimeout(draw, 0)));

    const review = $("rv-form");
    if (review) { review.dataset.ok = "reviewOk"; review.dataset.err = "reviewErr"; }
    wire(review, "rv-status", async (data) => {
      const rating = parseInt(data.get("rating"), 10);
      const r = await fetch("/reviews/new?uri=" + encodeURIComponent("/"), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ text: stars(rating) + "\n\n" + String(data.get("text")).trim(), author: String(data.get("author")).trim(), email: null, website: null, title: "Tutti" }),
      });
      if (r.ok && window.umami) window.umami.track("review-sent", { rating });
      return r.ok ? "ok" : r.status === 403 ? "fast" : "err";
    });

    const contact = $("ct-form");
    if (contact) { contact.dataset.ok = "sent"; contact.dataset.err = "sendErr"; }
    wire(contact, "ct-status", async (data) => {
      const r = await fetch(contact.getAttribute("action"), { method: "POST", body: new URLSearchParams(data), redirect: "manual" });
      // The mailer answers exactly "OK" once the message is handed to the mail server.
      const ok = r.ok && (await r.text()).trim() === "OK";
      if (ok && window.umami) window.umami.track("contact-sent");
      return ok ? "ok" : "err";
    });
  });
})();
