// Tutti — the console page. It only draws and sends gestures; the audio is
// handled by the native engine behind /api.
"use strict";

const $ = (id) => document.getElementById(id);
const params = new URLSearchParams(location.search);
const KEY = params.get("k") || "";
const DEMO = params.has("demo");
const VIDEO_VIEW = params.get("view") === "video";   // the detached window that only shows the cameras
if (VIDEO_VIEW) document.body.classList.add("video-view");
if (params.has("still")) document.body.classList.add("still");   // no animation, for screenshots

// ───────────────────────── languages ─────────────────────────
// lang.js (built by tools/i18n.py from ui/i18n/*.json) holds every dictionary.
// Texts in the page carry a key: data-t (text), data-th (markup), data-tp
// (placeholder), data-tt (tooltip), data-te (text shown when a list is empty).

const LANGS = window.TUTTI_LANG || {};
const LANG_CODES = Object.keys(LANGS);
function pickLang() {
  let saved = null;
  try { saved = localStorage.getItem("tutti.lang"); } catch (e) {}
  for (const want of [params.get("lang"), saved, ...(navigator.languages || [navigator.language])]) {
    if (!want) continue;
    if (LANGS[want]) return want;
    const base = want.toLowerCase().split("-")[0];
    const hit = LANG_CODES.find((c) => c.toLowerCase().split("-")[0] === base);
    if (hit) return hit;
  }
  return LANGS.en ? "en" : LANG_CODES[0];
}
let lang = pickLang();
const t = (key, ...args) => {
  const s = (LANGS[lang] && LANGS[lang][key]) || (LANGS.en && LANGS.en[key]) || key;
  return s.replace(/\{(\d)\}/g, (_, i) => args[i]);
};
// Numbers with the language's decimal mark, always in Western digits.
const num = (n) => {
  try { return new Intl.NumberFormat(lang + "-u-nu-latn", { maximumFractionDigits: 1 }).format(n); } catch (e) { return String(Math.round(n * 10) / 10); }
};
// The engine answers in French; its known messages are found again by their
// French text and shown in the chosen language.
function engineText(msg) {
  const fr = LANGS.fr || {};
  for (const k in fr) {
    if (!k.startsWith("e_")) continue;
    const m = new RegExp("^" + fr[k].replace(/[.*+?^${}()|[\]\\]/g, "\\$&").replace(/\\\{\d\\\}/g, "(.*)") + "$").exec(msg);
    if (m) return t(k, ...m.slice(1));
  }
  return msg;
}
const INS_KEYS = ["ins_voice", "ins_guitar", "ins_bass", "ins_drums", "ins_keys", "ins_other", "track"];
const insLabel = (i) => t(INS_KEYS[i] || "ins_other");

function applyLang() {
  const root = document.documentElement;
  root.lang = lang;
  root.dir = lang === "ar" ? "rtl" : "ltr";
  root.classList.toggle("no-track", ["ar", "hi", "th", "zh", "ja", "ko"].includes(lang));   // scripts that letter-spacing breaks
  document.querySelectorAll("[data-t]").forEach((el) => { el.textContent = t(el.dataset.t); });
  document.querySelectorAll("[data-th]").forEach((el) => { el.innerHTML = t(el.dataset.th); });
  document.querySelectorAll("[data-tp]").forEach((el) => { el.placeholder = t(el.dataset.tp); });
  document.querySelectorAll("[data-tt]").forEach((el) => { el.title = t(el.dataset.tt); el.setAttribute("aria-label", el.title); });
  document.querySelectorAll("[data-te]").forEach((el) => { el.dataset.empty = t(el.dataset.te); });
}

// ───────────────────────── talking to the engine ─────────────────────────

async function api(path, body) {
  if (DEMO) return demoApi(path, body);
  const r = await fetch(path, {
    method: body === undefined ? "GET" : "POST",
    headers: { "X-Tutti-Key": KEY, "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
    cache: "no-store",
  });
  if (!r.ok) throw new Error("HTTP " + r.status);
  return r.json();
}

// ───────────────────────── saved settings ─────────────────────────

const defaults = {
  name: "", instrument: 0, room: "", server: "",
  host: "", input: "", output: "", outPair: 0, buffer: 0, channel: 0, frame: 128, codec: "auto", echo: false, extras: [],
  camera: "", cameraLabel: "", facing: "user",
  rooms: {},          // protected rooms we hold the secret of: "server|room" -> { key, owner }
  inviteAsk: false,
};
let settings = { ...defaults };
try { settings = { ...defaults, ...JSON.parse(localStorage.getItem("tutti.settings") || "{}") }; } catch (e) {}
const save = () => { try { localStorage.setItem("tutti.settings", JSON.stringify(settings)); } catch (e) {} };

// ───────────────────────── room names and invitations ─────────────────────────

const ROOM_A = ["velours", "cuivre", "minuit", "indigo", "ambre", "safran", "boréal", "nacre", "braise", "orage", "sépia", "cobalt", "ivoire", "grenat"];
const ROOM_B = ["groove", "riff", "tempo", "swing", "refrain", "shuffle", "accord", "contretemps", "larsen", "bœuf", "chorus", "vamp", "break", "tutti"];
const pickWord = (list) => list[Math.floor(Math.random() * list.length)];
const randomRoom = () => `${pickWord(ROOM_B)}-${pickWord(ROOM_A)}-${10 + Math.floor(Math.random() * 90)}`;

// ── protected rooms ──
// A protected room has a random secret, made here by whoever creates it. It is
// kept on this device and travels only inside invitation links: "key=" hands
// the secret itself; "door=" only says where to knock, and the creator decides.
const roomId = (server, room) => server.trim().toLowerCase() + "|" + room.trim();
function newKey() {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}
let door = null;              // an invitation "with approval" being used: { server, room, door }

// Where an invitation sends people: the relay's public address when it has told us
// one, so that it works from anywhere; its local address rides along ("lan") for
// those in the same house, whose router may not let them go out and back in.
const isLoopback = (server) => /^(127\.|localhost|\[?::1)/i.test(server.trim());
function inviteServers(st) {
  const typed = isLoopback(st.server) ? "" : st.server;
  const main = st.relay_public || typed || st.relay_lan || st.server;
  const lan = st.relay_lan || typed;
  return { main, lan: lan && lan !== main ? lan : "" };
}
function inviteLink(st, ask) {
  const to = inviteServers(st);
  let q = `server=${encodeURIComponent(to.main)}&room=${encodeURIComponent(st.room)}`;
  if (to.lan) q += `&lan=${encodeURIComponent(to.lan)}`;
  if (st.secure) q += ask ? `&door=${encodeURIComponent(st.door)}` : `&key=${encodeURIComponent(st.key)}`;
  return "tutti://join?" + q;
}
const inviteText = (st, link) => {
  const to = inviteServers(st);
  return `${t("invite_msg")}\n${t("room")} : ${st.room}\n${t("server")} : ${to.main}\n${to.lan ? t("invite_lan", to.lan) + "\n" : ""}${link}`;
};
let altServer = "";           // the relay's local address, from the invitation in use

// Reads an invitation, whether it is the link or the whole message.
function parseInvite(text) {
  const link = /tutti:\/\/join\?([^\s]+)/i.exec(text);
  if (link) {
    const q = new URLSearchParams(link[1]);
    if (q.get("server") && q.get("room")) return { server: q.get("server"), room: q.get("room"), key: q.get("key") || "", door: q.get("door") || "", lan: q.get("lan") || "" };
  }
  const room = /salon\s*:\s*(.+)/i.exec(text), server = /serveur\s*:\s*(\S+)/i.exec(text);
  return room && server ? { server: server[1].trim(), room: room[1].trim() } : null;
}

function toast(text) {
  const t = $("toast");
  t.textContent = text; t.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => { t.hidden = true; }, 1800);
}

async function copyText(text) {
  try { await navigator.clipboard.writeText(text); return true; } catch (e) {}
  try { $("invite-text").select(); return document.execCommand("copy"); } catch (e) { return false; }
}

// ───────────────────────── the join screen ─────────────────────────

let channelCount = 1;
// The names the driver gives to its channels (ASIO only); empty otherwise.
let channelNames = [];
const channelLabel = (i) => (channelNames[i] ? `${i + 1} · ${channelNames[i]}` : t("input_n", i + 1));

function drawInstrumentPicker() {
  $("f-instrument").innerHTML = [0, 1, 2, 3, 4, 5].map((i) =>
    `<button type="button" role="radio" data-i="${i}" aria-checked="${i === settings.instrument}"><i class="led"></i><span>${escapeHtml(insLabel(i))}</span></button>`).join("");
}

// The two lists whose lines are written here, in the chosen language.
function drawFixedLists() {
  const ms = (samples) => num(samples / 48) + " ms";
  const keep = (el, saved) => el.options.length ? el.value : saved;
  fillSelect($("f-buffer"), [[0, t("driver_choice")], ...[32, 64, 128, 256, 480].map((n) => [n, `${n} ${t("smp")} · ${ms(n)}`])], keep($("f-buffer"), settings.buffer));
  fillSelect($("f-frame"), [[64, "frame_64"], [128, "frame_128"], [256, "frame_256"]].map(([n, k]) => [n, `${ms(n)} · ${t(k)}`]), keep($("f-frame"), settings.frame));
  fillSelect($("f-codec"), [["auto", t("codec_auto")], ["opus", t("codec_opus")], ["pcm", t("codec_pcm")]], keep($("f-codec"), settings.codec));
}

function setLang(code) {
  lang = code;
  try { localStorage.setItem("tutti.lang", code); } catch (e) {}
  applyLang();
  drawInstrumentPicker();
  drawFixedLists();
  loadDevices();
}

function fillSelect(el, items, value, first) {
  el.innerHTML = (first ? `<option value="">${first}</option>` : "") +
    items.map(([v, t]) => `<option value="${escapeHtml(v)}">${escapeHtml(t)}</option>`).join("");
  el.value = value;
  if (el.value !== String(value)) el.selectedIndex = 0;
}
const escapeHtml = (s) => String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

async function loadDevices() {
  let d;
  try {
    d = await api(`/api/devices?host=${encodeURIComponent(settings.host)}&input=${encodeURIComponent(settings.input)}&output=${encodeURIComponent(settings.output)}`);
  } catch (e) { return; }
  fillSelect($("f-host"), d.hosts.map((h) => [h, h]), settings.host, t("default"));
  fillSelect($("f-input"), d.inputs.map((h) => [h, h]), settings.input, t("default"));
  fillSelect($("f-output"), d.outputs.map((h) => [h, h]), settings.output, t("default"));
  channelCount = Math.max(1, d.channels || 1);
  channelNames = d.in_names || [];
  const chans = Array.from({ length: channelCount }, (_, i) => [i, channelLabel(i)]);
  fillSelect($("f-channel"), chans, Math.min(settings.channel, channelCount - 1));
  // A card with more than two outputs: which pair plays the mix.
  const pairs = Math.floor((d.out_channels || 0) / 2), outNames = d.out_names || [];
  $("f-outpair-field").hidden = pairs < 2;
  if (pairs < 2) settings.outPair = 0;
  else {
    const label = (n) => `${2 * n + 1}–${2 * n + 2}` + (outNames[2 * n] ? ` · ${outNames[2 * n]}${outNames[2 * n + 1] ? " / " + outNames[2 * n + 1] : ""}` : "");
    settings.outPair = Math.min(settings.outPair || 0, pairs - 1);
    fillSelect($("f-outpair"), Array.from({ length: pairs }, (_, n) => [n, label(n)]), settings.outPair);
  }
  renderExtras();
}

function renderExtras() {
  const box = $("f-extras");
  box.innerHTML = "";
  settings.extras.forEach((x, i) => {
    const row = document.createElement("div");
    row.className = "extra";
    row.innerHTML = `<select data-k="channel"></select><input data-k="name" maxlength="24" placeholder="${escapeHtml(t("extra_name_ph"))}"><select data-k="instrument"></select><button type="button" title="${escapeHtml(t("remove"))}">×</button>`;
    const [ch, name, ins, del] = row.children;
    fillSelect(ch, Array.from({ length: channelCount }, (_, n) => [n, channelLabel(n)]), Math.min(x.channel, channelCount - 1));
    fillSelect(ins, [0, 1, 2, 3, 4, 5].map((n) => [n, insLabel(n)]), x.instrument);
    name.value = x.name;
    ch.onchange = () => { x.channel = +ch.value; };
    ins.onchange = () => { x.instrument = +ins.value; };
    name.oninput = () => { x.name = name.value; };
    del.onclick = () => { settings.extras.splice(i, 1); renderExtras(); };
    box.appendChild(row);
  });
  $("add-extra").hidden = settings.extras.length >= Math.min(7, channelCount - 1);
}

function initJoin() {
  fillSelect($("f-lang"), LANG_CODES.map((c) => [c, LANGS[c]._name]), lang);
  $("f-lang").onchange = () => setLang($("f-lang").value);
  applyLang();
  drawInstrumentPicker();
  drawFixedLists();
  $("f-instrument").addEventListener("click", (e) => {
    const b = e.target.closest("button");
    if (!b) return;
    settings.instrument = +b.dataset.i;
    $("f-instrument").querySelectorAll("button").forEach((x) => x.setAttribute("aria-checked", x === b));
  });
  $("f-name").value = settings.name;
  $("f-room").value = settings.room || randomRoom();
  $("f-server").value = settings.server;
  $("f-echo").checked = settings.echo;
  $("f-host").onchange = () => { settings.host = $("f-host").value; settings.input = settings.output = ""; loadDevices(); };
  $("f-input").onchange = () => { settings.input = $("f-input").value; loadDevices(); };
  $("f-output").onchange = () => { settings.output = $("f-output").value; loadDevices(); };
  $("f-outpair").onchange = () => { settings.outPair = +$("f-outpair").value; };
  $("add-extra").onclick = () => {
    const used = [settings.channel, ...settings.extras.map((x) => x.channel)];
    let free = 0;
    while (used.includes(free) && free < channelCount - 1) free++;
    settings.extras.push({ channel: free, name: "", instrument: 1 });
    renderExtras();
  };
  $("dice").onclick = () => { $("f-room").value = randomRoom(); syncSecure(true); };
  $("f-room").addEventListener("input", () => syncSecure(true));
  $("f-server").addEventListener("input", () => syncSecure(true));
  $("knock-cancel").onclick = () => { send("/api/knock", { cancel: true }); $("knock-box").hidden = true; };
  $("f-invite").oninput = () => {
    const inv = parseInvite($("f-invite").value);
    if (!inv) return;
    applyInvite(inv);
    $("invited").open = false; $("f-invite").value = "";
    toast(t("invite_read"));
  };
  syncSecure(false);
  // An invitation link opened on this device (tutti://…) arrives in the page address.
  if (params.get("server") && params.get("room")) applyInvite({ server: params.get("server"), room: params.get("room"), key: params.get("key") || "", door: params.get("door") || "", lan: params.get("lan") || "" });
  $("form").addEventListener("submit", join);
  loadDevices();
}

// Fills the form from an invitation; a secret it carries is kept for this room.
function applyInvite(inv) {
  $("f-room").value = inv.room; $("f-server").value = inv.server;
  const id = roomId(inv.server, inv.room);
  door = null;
  altServer = /^[A-Za-z0-9.:-]{3,80}$/.test(inv.lan || "") && inv.lan !== inv.server ? inv.lan : "";
  if (/^[A-Za-z0-9_-]{22}$/.test(inv.key || "")) {
    // The same room, whichever of its two addresses we end up reaching it by.
    for (const at of [id, ...(altServer ? [roomId(altServer, inv.room)] : [])]) {
      if (!settings.rooms[at] || settings.rooms[at].key !== inv.key) settings.rooms[at] = { key: inv.key, owner: false };
    }
    save();
  } else if (/^~[0-9a-f]{16}$/.test(inv.door || "") && !settings.rooms[id]) {
    door = { server: inv.server.trim(), room: inv.room.trim(), door: inv.door };
  }
  syncSecure(false);
}

// The "protected" switch follows what we know of the room being typed.
function syncSecure(edited) {
  if (edited) { door = null; altServer = ""; }
  const known = settings.rooms[roomId($("f-server").value, $("f-room").value)];
  $("f-secure").checked = !!known || !!door;
  $("f-secure").disabled = !!door;
  const label = $("join-btn").querySelector("span");
  label.dataset.t = door ? "knock_btn" : "join";
  label.textContent = t(label.dataset.t);
  if (edited) $("knock-box").hidden = true;
}

// The invitation gave two addresses for the relay. If the public one stays silent
// (we are in the same house and the router does not loop back), use the local one.
function watchReach() {
  const alt = altServer;
  if (!alt || alt === settings.server) return;
  setTimeout(async () => {
    let st;
    try { st = await api("/api/state"); } catch (e) { return; }
    if (!st.joined || st.connected || altServer !== alt) return;
    altServer = "";
    await api("/api/leave", {}).catch(() => {});
    $("f-server").value = alt;
    $("form").requestSubmit();
  }, 4000);
}

// No secret in hand: ask the room's creator, and wait.
async function knock() {
  const btn = $("join-btn");
  btn.classList.add("busy");
  $("join-error").hidden = true;
  try {
    const r = await api("/api/knock", { server: door.server, door: door.door, name: $("f-name").value.trim() });
    if (!r.ok) throw new Error(r.error ? engineText(r.error) : t("e_connect"));
  } catch (err) {
    $("join-error").textContent = err.message === "Failed to fetch" ? t("e_engine") : err.message;
    $("join-error").hidden = false;
  }
  btn.classList.remove("busy");
}

function drawKnock(k) {
  const box = $("knock-box");
  if (!k) return;
  if (k.state === "admitted") {
    if (!door) return;
    settings.rooms[roomId(door.server, door.room)] = { key: k.key, owner: false };
    door = null;
    save();
    syncSecure(false);
    box.hidden = true;
    $("form").requestSubmit();
    return;
  }
  box.hidden = false;
  box.classList.toggle("over", k.state !== "waiting");
  // Nobody answered at the public address: knock once at the local one.
  if (k.state === "failed" && door && altServer && altServer !== door.server) {
    door = { ...door, server: altServer };
    $("f-server").value = altServer;
    altServer = "";
    knock();
    return;
  }
  $("knock-text").textContent = k.state === "waiting" ? t("knock_wait") : k.state === "denied" ? t("knock_denied") : engineText(k.error || "");
  $("knock-code").textContent = k.state === "waiting" ? t("knock_code", k.code) : "";
}

async function join(e) {
  e.preventDefault();
  if (door) { settings.name = $("f-name").value.trim(); save(); return knock(); }
  Object.assign(settings, {
    name: $("f-name").value.trim(), room: $("f-room").value.trim(), server: $("f-server").value.trim(),
    buffer: +$("f-buffer").value, frame: +$("f-frame").value, codec: $("f-codec").value || "auto", echo: $("f-echo").checked,
    channel: +($("f-channel").value || 0),
    outPair: $("f-outpair-field").hidden ? 0 : +($("f-outpair").value || 0),
  });
  // A protected room: the secret we hold, or a new one if we are creating the room.
  let secret = { key: "", owner: false };
  if ($("f-secure").checked) {
    const id = roomId(settings.server, settings.room);
    if (!settings.rooms[id]) settings.rooms[id] = { key: newKey(), owner: true };
    secret = settings.rooms[id];
  }
  save();
  const btn = $("join-btn");
  btn.classList.add("busy");
  $("join-error").hidden = true;
  try {
    const r = await api("/api/join", {
      key: secret.key, owner: !!secret.owner,
      // What we said of this room last time we were its master, if it was public.
      ...(!secret.key && settings.listed && settings.listed[roomId(settings.server, settings.room)] ? { room_public: true, room_about: settings.listed[roomId(settings.server, settings.room)].about } : {}),
      server: settings.server, room: settings.room, name: settings.name, echo: settings.echo,
      frame: settings.frame, codec: settings.codec, redundancy: true, host: settings.host, input: settings.input, output: settings.output,
      out_pair: settings.outPair || 0, buffer: settings.buffer,
      channels: [{ channel: settings.channel, name: "", instrument: settings.instrument },
                 ...settings.extras.map((x) => ({ channel: x.channel, name: x.name, instrument: x.instrument }))],
    });
    if (!r.ok) throw new Error(r.error ? engineText(r.error) : t("e_connect"));
    await refresh();
    watchReach();
  } catch (err) {
    $("join-error").textContent = err.message === "Failed to fetch" ? t("e_engine") : err.message;
    $("join-error").hidden = false;
  }
  btn.classList.remove("busy");
}

// The public directory: every relay declared public, and its public rooms.
async function drawDirectory() {
  const box = $("public-list");
  box.innerHTML = "";
  const note = (key) => { const p = document.createElement("p"); p.className = "pub-note"; p.textContent = t(key); box.append(p); };
  note("pub_loading");
  let r = null;
  try { r = await api("/api/directory"); } catch (e) {}
  box.innerHTML = "";
  if (!r || !r.ok) return note("pub_error");
  if (!r.relays.length) return note("pub_none");
  const el = (tag, cls, text) => { const x = document.createElement(tag); if (cls) x.className = cls; if (text != null) x.textContent = text; return x; };
  const address = (relay) => relay.host + (relay.port !== 4800 ? ":" + relay.port : "");
  const go = (relay, room) => {
    $("f-server").value = address(relay);
    if (room) $("f-room").value = room;
    $("f-secure").checked = false;
    door = null; altServer = "";
    $("public-sheet").hidden = true;
    if (!room) { $("f-room").focus(); return; }
    if (!$("f-name").value.trim()) { toast(t("pub_name_first")); $("f-name").focus(); return; }
    $("form").requestSubmit();
  };
  for (const relay of r.relays) {
    const card = el("section", "pub-relay");
    const head = el("header");
    head.append(el("b", "", relay.name || address(relay)), el("span", "pub-count", t("pub_relay_count", relay.musicians)));
    card.append(head);
    if (relay.about) card.append(el("p", "pub-about", relay.about));
    for (const room of relay.rooms) {
      const row = el("div", "pub-room");
      const text = el("div", "pub-text");
      text.append(el("b", "", room.name), el("span", "pub-count", t("pub_count", room.count)));
      if (room.about) text.append(el("p", "", room.about));
      const btn = el("button", "key send", t("pub_join"));
      btn.type = "button";
      btn.onclick = () => go(relay, room.name);
      row.append(text, btn);
      card.append(row);
    }
    if (!relay.rooms.length) card.append(el("p", "pub-note", t("pub_no_rooms")));
    const make = el("button", "key", t("pub_create"));
    make.type = "button";
    make.onclick = () => go(relay, "");
    card.append(make);
    box.append(card);
  }
}

// ───────────────────────── controls ─────────────────────────

// Fader position (0..1) <-> gain. 0 dB sits at three quarters of the travel, +6 dB at the top.
const posToGain = (p) => p <= 0.001 ? 0 : Math.pow(10, (p >= 0.75 ? (p - 0.75) / 0.25 * 6 : -60 * Math.pow(1 - p / 0.75, 1.7)) / 20);
const gainToPos = (g) => {
  if (g <= 0.001) return 0;
  const db = 20 * Math.log10(g);
  return db >= 0 ? Math.min(1, 0.75 + db / 6 * 0.25) : 0.75 * (1 - Math.pow(Math.min(60, -db) / 60, 1 / 1.7));
};
// Peak (linear) -> meter height, on a 54 dB scale.
const meterOf = (peak) => Math.max(0, Math.min(1, (20 * Math.log10(Math.max(peak, 1e-6)) + 54) / 54));

// A rotary control. `el` holds .knob and an <output>. Level dials run 0..1,
// pan dials -1..1 with a notch in the centre. Drag up or down, double-click to reset.
function makeDial(el, onChange, pan) {
  const knob = el.querySelector(".knob"), out = el.querySelector("output");
  const lo = pan ? -1 : 0, rest = pan ? 0 : 0.75;
  let start = null, value = rest;
  const show = (v) => {
    value = v;
    const p = pan ? (v + 1) / 2 : v;
    knob.style.setProperty("--p", p.toFixed(4));
    knob.style.setProperty("--s", (pan ? Math.min(0.5, p) : 0).toFixed(4));
    knob.style.setProperty("--e", (pan ? Math.max(0.5, p) : p).toFixed(4));
    if (pan) out.textContent = v === 0 ? t("pan_c") : t(v < 0 ? "pan_l" : "pan_r") + Math.round(Math.abs(v) * 100);
    else { const g = posToGain(v); out.textContent = g <= 0.001 ? "−∞" : (20 * Math.log10(g) >= 0.05 ? "+" : "") + (20 * Math.log10(g)).toFixed(0).replace("-", "−") + " dB"; }
  };
  knob.addEventListener("pointerdown", (e) => { start = { y: e.clientY, v: value }; knob.setPointerCapture(e.pointerId); });
  knob.addEventListener("pointermove", (e) => {
    if (!start) return;
    let v = Math.max(lo, Math.min(1, start.v + (start.y - e.clientY) / (pan ? 70 : 150)));
    if (pan && Math.abs(v) < 0.06) v = 0;
    show(v); onChange(v);
  });
  const stop = () => { start = null; };
  knob.addEventListener("pointerup", stop);
  knob.addEventListener("pointercancel", stop);
  knob.addEventListener("dblclick", () => { show(rest); onChange(rest); });
  show(rest);
  return { set: (v) => { if (!start && Math.abs(v - value) > 0.0005) show(v); } };
}
const dialHtml = (cls, label) => `<div class="dial ${cls}"><div class="knob"></div><output></output><label>${label}</label></div>`;

// ───────────────────────── the console ─────────────────────────

const strips = new Map();     // key -> { el, ... }
let levels = new Map();       // key -> displayed meter level (with fall-back)
const send = (path, body) => api(path, body).catch(() => {});

// One rack unit: a musician, one of our inputs, or the backing track.
function buildStrip(key, mine) {
  const el = document.createElement("div");
  el.className = "unit" + (mine ? " mine" : "");
  el.innerHTML = `
    <div class="id"><i class="led"></i><span class="kind"></span></div>
    <div class="head"></div>
    <div class="lcd-line name"></div>
    <div class="keys">${mine ? `<button class="key mute">${escapeHtml(t("mute_mine"))}</button>` : `<button class="key mute" title="${escapeHtml(t("mute"))}">M</button><button class="key solo" title="${escapeHtml(t("solo"))}">S</button>`}</div>
    ${mine ? "" : `<div class="dials">${dialHtml("level", escapeHtml(t("level")))}${dialHtml("pan", escapeHtml(t("pan")))}</div>`}
    <div class="meter"><i></i></div>
    <div class="stat"></div>`;
  const s = { el, mine, instrument: -1 };
  s.head = el.querySelector(".head");        // only holds the camera picture
  s.name = el.querySelector(".name");
  s.kind = el.querySelector(".kind");
  s.stat = el.querySelector(".stat");
  s.mute = el.querySelector(".key.mute");
  s.solo = el.querySelector(".key.solo");
  strips.set(key, s);
  return s;
}

function setInstrument(s, i) {
  if (s.instrument === i) return;
  s.instrument = i;
  s.kind.textContent = insLabel(i);
}

function setLevel(key, s, peak) {
  const now = meterOf(peak);
  const shown = Math.max(now, (levels.get(key) || 0) - 0.045);
  levels.set(key, shown);
  s.el.style.setProperty("--lvl", shown.toFixed(3));
}

function sync(container, items, keyOf, make) {
  const seen = new Set();
  items.forEach((item) => {
    const key = keyOf(item);
    seen.add(key);
    let s = strips.get(key);
    if (!s) { s = make(key, item); container.appendChild(s.el); }
    s.update(item);
  });
  for (const [key, s] of strips) {
    if (s.container === container && !seen.has(key)) { s.el.remove(); strips.delete(key); levels.delete(key); }
  }
}

function makeInput(key, x) {
  const s = buildStrip(key, true);
  s.container = $("mine-strips");
  s.mute.onclick = () => send("/api/input", { index: x.index, mute: !s.mute.classList.contains("on") });
  s.update = (x) => {
    setInstrument(s, x.instrument);
    s.name.textContent = x.name;
    s.mute.classList.toggle("on", x.mute);
    setLevel(key, s, x.mute ? 0 : x.peak);
    s.stat.textContent = t("input_n", x.channel + 1);
  };
  return s;
}

function makePeer(key, p) {
  const s = buildStrip(key, false);
  s.container = $("band-strips");
  const fader = makeDial(s.el.querySelector(".dial.level"), (pos) => send("/api/peer", { id: p.id, gain: posToGain(pos) }));
  const knob = makeDial(s.el.querySelector(".dial.pan"), (v) => send("/api/peer", { id: p.id, pan: v }), true);
  s.mute.onclick = () => send("/api/peer", { id: p.id, mute: !s.mute.classList.contains("on") });
  s.solo.onclick = () => send("/api/peer", { id: p.id, solo: !s.solo.classList.contains("on") });
  s.update = (p) => {
    setInstrument(s, p.instrument);
    s.name.textContent = p.mine ? p.name + " ↩" : p.name;
    s.mute.classList.toggle("on", p.mute);
    s.solo.classList.toggle("on", p.solo);
    fader.set(gainToPos(p.gain));
    knob.set(p.pan);
    setLevel(key, s, p.peak);
    showVideo(s, p);
    s.stat.textContent = t("buffer_stat", p.buffer_ms.toFixed(0));
    s.stat.className = "stat" + (p.buffer_ms > 40 ? " bad" : p.buffer_ms > 20 ? " warn" : "");
    s.stat.title = t("dropouts", p.underruns, p.lost_ms.toFixed(0));
  };
  return s;
}

// ── the tape deck: this client's backing track ──
const clock = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;
let deck = null, loader = null, loadError = "";

function drawDeck(track) {
  const box = $("deck-strips");
  if (!track) {
    if (deck) { deck.el.remove(); strips.delete("deck"); levels.delete("deck"); deck = null; }
    if (!loader) {
      loader = document.createElement("button");
      loader.className = "loader";
      loader.onclick = () => $("track-file").click();
      box.appendChild(loader);
    }
    if (!loader.classList.contains("busy")) {
      loader.innerHTML = `<b>+</b><span>${escapeHtml(t("load_track"))}</span>${loadError ? `<small>${escapeHtml(loadError)}</small>` : ""}`;
    }
    return;
  }
  if (loader) { loader.remove(); loader = null; }
  if (!deck) {
    deck = buildStrip("deck", false);
    deck.container = box;
    deck.el.classList.add("deck");
    deck.el.querySelector(".dial.pan").remove();
    deck.el.querySelector(".keys").innerHTML =
      `<button class="key play" title="${escapeHtml(t("play_pause"))}">▶</button><button class="key stop" title="${escapeHtml(t("rewind"))}">■</button><button class="key loop" title="${escapeHtml(t("loop"))}">↻</button><button class="key eject" title="${escapeHtml(t("eject"))}">✕</button>`;
    deck.el.insertAdjacentHTML("beforeend", '<span class="tapebar"><i></i></span>');
    const q = (c) => deck.el.querySelector(c);
    deck.fader = makeDial(q(".dial.level"), (pos) => send("/api/track", { gain: posToGain(pos) }));
    q(".play").onclick = () => send("/api/track", { action: q(".play").classList.contains("on") ? "pause" : "play" });
    q(".stop").onclick = () => send("/api/track", { action: "stop" });
    q(".loop").onclick = () => send("/api/track", { loop: !q(".loop").classList.contains("on") });
    q(".eject").onclick = () => send("/api/track", { action: "unload" });
    q(".tapebar").onclick = (e) => {
      const r = e.currentTarget.getBoundingClientRect();
      send("/api/track", { seek: (e.clientX - r.left) / r.width * deck.duration });
    };
    setInstrument(deck, 6);
    box.appendChild(deck.el);
  }
  deck.duration = track.duration;
  deck.name.textContent = track.name;
  deck.el.querySelector(".led").classList.toggle("on", track.playing);
  deck.el.querySelector(".play").classList.toggle("on", track.playing);
  deck.el.querySelector(".play").textContent = track.playing ? "❚❚" : "▶";
  deck.el.querySelector(".loop").classList.toggle("on", track.loop);
  deck.el.style.setProperty("--played", track.duration ? (track.pos / track.duration).toFixed(4) : 0);
  deck.fader.set(gainToPos(track.gain));
  setLevel("deck", deck, track.playing ? track.peak : 0);
  deck.stat.textContent = `${clock(track.pos)} / ${clock(track.duration)}`;
}

async function uploadTrack(file) {
  if (!file) return;
  loadError = "";
  loader.classList.add("busy");
  loader.innerHTML = `<b>…</b><span>${escapeHtml(t("transcoding"))}</span>`;
  try {
    let r;
    if (DEMO) r = demoApi("/api/track/load", { name: file.name });
    else r = await (await fetch("/api/track/load?name=" + encodeURIComponent(file.name), { method: "POST", headers: { "X-Tutti-Key": KEY }, body: file })).json();
    if (!r.ok) loadError = r.error ? engineText(r.error) : t("e_read");
  } catch (e) { loadError = t("e_read"); }
  if (loader) loader.classList.remove("busy");
  $("track-file").value = "";
}

// ── video: small pictures, sent apart from the sound ──
// The camera is read here, shrunk to a small JPEG a few times a second and
// handed to the engine, which sends it on its own channel. Nothing here can
// slow the audio down: if the network struggles, pictures are dropped.
const CAM_W = 256, CAM_H = 192, CAM_EVERY = 125;
let cam = null;

function stopCamera() {
  if (!cam) return;
  clearInterval(cam.timer);
  if (cam.stream) cam.stream.getTracks().forEach((t) => t.stop());
  if (cam.preview) cam.preview.remove();
  cam = null;
  dropTile(0);
  $("cam-select").hidden = true;
  $("v-flip").hidden = true;
  $("cam-btn").classList.remove("on");
}

// A camera that is not a real one (Windows' "phone link", OBS…): not what a musician wants by default.
const looksVirtual = (label) => /virtual|virtuel|phone|mobile|obs|link/i.test(label || "");

async function openCamera(deviceId) {
  const base = { width: { ideal: 320 }, height: { ideal: 240 }, frameRate: { ideal: 12 } };
  const ask = (video) => navigator.mediaDevices.getUserMedia({ audio: false, video });
  if (deviceId) {
    try { return await ask({ ...base, deviceId: { exact: deviceId } }); } catch (e) {}
  }
  return ask({ ...base, facingMode: { ideal: settings.facing === "environment" ? "environment" : "user" } });
}

// A phone has a camera on each side: one key swaps them, no list needed.
const isPhone = () => document.body.classList.contains("android");
// Which side the open camera really looks at (the phone may not have the one asked for).
function facingOf(stream) {
  try { return stream.getVideoTracks()[0].getSettings().facingMode || settings.facing; } catch (e) { return settings.facing; }
}

// Opens the camera the musician chose last time; failing that, a real one rather than a virtual one.
async function pickCamera() {
  if (isPhone()) {
    const phone = await openCamera("");
    let count = 2;
    try { count = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === "videoinput").length; } catch (e) {}
    $("cam-select").hidden = true;
    $("v-flip").hidden = count < 2;
    return phone;
  }
  let stream = await openCamera(settings.camera);
  const labelOf = (s) => (s.getVideoTracks()[0] || {}).label || "";
  const idOf = (s) => { try { return s.getVideoTracks()[0].getSettings().deviceId || ""; } catch (e) { return ""; } };
  let all = [];
  try { all = (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === "videoinput"); } catch (e) {}
  let better = null;
  if (settings.cameraLabel && labelOf(stream) !== settings.cameraLabel) better = all.find((d) => d.label === settings.cameraLabel);
  else if (!settings.cameraLabel && looksVirtual(labelOf(stream))) better = all.find((d) => d.label && !looksVirtual(d.label));
  if (better) {
    stream.getTracks().forEach((t) => t.stop());
    stream = await openCamera(better.deviceId);
  }
  const sel = $("cam-select");
  const current = idOf(stream);
  sel.innerHTML = all.map((d, i) => `<option value="${escapeHtml(d.deviceId)}">${escapeHtml(d.label || t("camera") + " " + (i + 1))}</option>`).join("");
  if (current) sel.value = current;
  sel.hidden = all.length < 2;
  return stream;
}

async function startCamera() {
  const canvas = document.createElement("canvas");
  canvas.width = CAM_W; canvas.height = CAM_H;
  canvas.className = "cam";
  const ctx = canvas.getContext("2d");
  let stream = null, video = null;
  if (!params.has("fakecam")) {
    try { stream = await pickCamera(); } catch (e) { toast(t("cam_denied")); return; }
    video = document.createElement("video");
    video.muted = true; video.playsInline = true; video.srcObject = stream;
    await video.play().catch(() => {});
  }
  let busy = false, n = 0;
  const timer = setInterval(() => {
    if (video) {
      const w = video.videoWidth, h = video.videoHeight;
      if (!w || !h) return;
      // The largest 4:3 part of the picture, centred.
      const cw = Math.min(w, h * CAM_W / CAM_H), ch = cw * CAM_H / CAM_W;
      ctx.drawImage(video, (w - cw) / 2, (h - ch) / 2, cw, ch, 0, 0, CAM_W, CAM_H);
    } else {                                   // ?fakecam: a moving test card instead of a camera
      n++;
      ctx.fillStyle = `hsl(${n * 7 % 360} 60% 35%)`; ctx.fillRect(0, 0, CAM_W, CAM_H);
      ctx.fillStyle = "#fff"; ctx.font = "bold 44px sans-serif"; ctx.fillText(String(n % 1000), 70 + 30 * Math.sin(n / 5), 110);
    }
    if (busy) return;
    busy = true;
    canvas.toBlob((blob) => {
      if (!blob) { busy = false; return; }
      const myName = (current && current.inputs[0] && current.inputs[0].name) || settings.name;
      setTile(0, myName, URL.createObjectURL(blob), true);
      if (DEMO) { busy = false; demoTiles(blob); return; }
      fetch("/api/video", { method: "POST", headers: { "X-Tutti-Key": KEY }, body: blob }).catch(() => {}).finally(() => { busy = false; });
    }, "image/jpeg", 0.55);
  }, CAM_EVERY);
  // Only the front camera is shown as a mirror.
  const back = !!stream && isPhone() && facingOf(stream) === "environment";
  $("vpanel").classList.toggle("back", back);
  canvas.classList.toggle("back", back);
  cam = { stream, timer, preview: canvas };
  const mine = strips.get("in0");
  if (mine) mine.head.appendChild(canvas);     // see yourself in your own strip
  $("cam-btn").classList.add("on");
}

// Shows the newest picture of a musician in the head of the strip, and in the video panel.
async function showVideo(s, p) {
  if (!p.video) {
    if (s.camImg) { URL.revokeObjectURL(s.camImg.src); s.camImg.remove(); s.camImg = null; s.videoSeq = 0; dropTile(p.id); }
    return;
  }
  if (p.video === s.videoSeq || s.videoBusy || DEMO) return;
  s.videoBusy = true;
  try {
    const r = await fetch("/api/video?id=" + p.id, { headers: { "X-Tutti-Key": KEY }, cache: "no-store" });
    if (r.ok) {
      const url = URL.createObjectURL(await r.blob());
      if (!s.camImg) { s.camImg = document.createElement("img"); s.camImg.className = "cam"; s.camImg.alt = ""; s.head.appendChild(s.camImg); }
      const old = s.camImg.src;
      s.camImg.src = url;
      setTile(p.id, p.name, url, false);
      if (old) setTimeout(() => URL.revokeObjectURL(old), 500);
      s.videoSeq = p.video;
    }
  } catch (e) {}
  s.videoBusy = false;
}

// ── the video panel: every camera of the room, larger ──
// A floating thumbnail over the console that one tap enlarges to the whole
// screen; on a computer it can also live in a window of its own.
const tiles = new Map();      // musician id (0 = me) -> { el, img, owns }
let videoWindowOpen = false;

function setTile(id, name, url, owns) {
  let tl = tiles.get(id);
  if (!tl) {
    const el = document.createElement("figure");
    el.className = "vtile" + (id === 0 ? " me" : "");
    el.innerHTML = `<img alt=""><figcaption></figcaption>`;
    tl = { el, img: el.querySelector("img"), cap: el.querySelector("figcaption"), owns };
    $("vgrid").insertBefore(el, id !== 0 && tiles.has(0) ? tiles.get(0).el : null);
    tiles.set(id, tl);
    showPanel();
  }
  const old = tl.img.src;
  tl.img.src = url;
  if (tl.cap.textContent !== name) tl.cap.textContent = name || "";
  if (owns && old) setTimeout(() => URL.revokeObjectURL(old), 500);
}

function dropTile(id) {
  const tl = tiles.get(id);
  if (!tl) return;
  if (tl.owns && tl.img.src) URL.revokeObjectURL(tl.img.src);
  tl.el.remove();
  tiles.delete(id);
  showPanel();
}

function clearTiles() { [...tiles.keys()].forEach(dropTile); }

function showPanel() {
  const panel = $("vpanel");
  panel.hidden = !VIDEO_VIEW && (tiles.size === 0 || videoWindowOpen);
  panel.dataset.count = Math.min(tiles.size, 9);
  if (panel.hidden) panel.classList.remove("full");
}

function initPanel() {
  const panel = $("vpanel");
  $("v-size").onclick = () => panel.classList.toggle("full");
  $("v-title").onclick = () => panel.classList.toggle("min");
  $("vgrid").onclick = () => { if (!VIDEO_VIEW) { panel.classList.remove("min"); panel.classList.toggle("full"); } };
  // On a computer, the native shell can open the cameras in their own window.
  const canPop = !!(window.ipc && window.ipc.postMessage) && !VIDEO_VIEW;
  $("v-pop").hidden = !canPop;
  $("v-pop").onclick = () => window.ipc.postMessage("video");
  $("v-flip").onclick = () => {
    settings.facing = settings.facing === "environment" ? "user" : "environment";
    save();
    stopCamera();
    startCamera();
  };
  $("cam-select").onchange = () => {
    const sel = $("cam-select");
    settings.camera = sel.value;
    settings.cameraLabel = sel.options[sel.selectedIndex] ? sel.options[sel.selectedIndex].textContent : "";
    save();
    stopCamera();
    startCamera();
  };
  showPanel();
}

// The detached window: it asks the engine who has a picture and shows them all.
async function videoLoop() {
  try {
    const r = await (await fetch("/api/videos", { headers: { "X-Tutti-Key": KEY }, cache: "no-store" })).json();
    const seen = new Set();
    for (const v of r.tiles || []) {
      seen.add(v.id);
      const tl = tiles.get(v.id);
      if (tl && tl.seq === v.video) continue;
      const img = await fetch("/api/video?id=" + v.id, { headers: { "X-Tutti-Key": KEY }, cache: "no-store" });
      if (!img.ok) continue;
      setTile(v.id, v.name, URL.createObjectURL(await img.blob()), true);
      tiles.get(v.id).seq = v.video;
    }
    [...tiles.keys()].filter((id) => !seen.has(id)).forEach(dropTile);
  } catch (e) {}
  setTimeout(videoLoop, 90);
}

// ?demo&fakecam: two more musicians with a picture, to look at the panel.
function demoTiles(blob) {
  ["Léa", "Max"].forEach((name, i) => setTile(101 + i, name, URL.createObjectURL(blob), true));
}

// ── the room's chat ──
let chatSeen = 0, chatRead = 0, current = null;

function drawChat(lines) {
  const last = lines.length ? lines[lines.length - 1].seq : 0;
  if (last !== chatSeen) {
    chatSeen = last;
    const box = $("chat-lines");
    box.innerHTML = lines.map((l) => `<li class="${l.mine ? "mine" : ""}">${l.mine ? "" : `<b>${escapeHtml(l.name)}</b>`}<span>${escapeHtml(l.text)}</span></li>`).join("");
    box.scrollTop = box.scrollHeight;
  }
  if (!$("chat").hidden) chatRead = chatSeen;
  const unread = lines.filter((l) => l.seq > chatRead && !l.mine).length;
  $("chat-badge").hidden = unread === 0;
  $("chat-badge").textContent = unread;
}

function initTalk() {
  $("cam-btn").onclick = () => { if (cam) stopCamera(); else startCamera(); };
  $("chat-btn").onclick = () => { $("chat").hidden = !$("chat").hidden; if (!$("chat").hidden) { chatRead = chatSeen; $("chat-text").focus(); } };
  $("chat-close").onclick = () => { $("chat").hidden = true; };
  $("chat-form").addEventListener("submit", (e) => {
    e.preventDefault();
    const text = $("chat-text").value.trim();
    if (text) send("/api/say", { text });
    $("chat-text").value = "";
  });
  const canShare = () => !!(window.TuttiHost && window.TuttiHost.share);
  // Writes the invitation: the message, and the same link as a picture to scan.
  const drawInvite = async () => {
    if (!current) return;
    const ask = !!(current.secure && current.owner && $("invite-ask").checked);
    const link = inviteLink(current, ask);
    $("invite-text").value = inviteText(current, link);
    const qr = $("invite-qr");
    try {
      const r = DEMO ? null : await fetch("/api/qr?text=" + encodeURIComponent(link), { headers: { "X-Tutti-Key": KEY }, cache: "no-store" });
      if (!r || !r.ok) throw 0;
      const old = qr.src;
      qr.src = URL.createObjectURL(await r.blob());
      qr.hidden = false;
      if (old) URL.revokeObjectURL(old);
    } catch (e) { qr.hidden = true; }
  };
  $("invite").onclick = () => {
    if (!current) return;
    $("invite-ask-row").hidden = !(current.secure && current.owner);
    $("invite-ask").checked = !!settings.inviteAsk;
    drawInvite();
    $("invite-sheet").hidden = false;
  };
  // ── the public directory: relays and rooms open to everyone ──
  $("public-btn").onclick = () => { $("public-sheet").hidden = false; drawDirectory(); };
  $("update-btn").onclick = askUpdate;
  $("upd-check").onclick = () => { $("upd-check").disabled = true; $("upd-checked").textContent = t("upd_checking"); api("/api/update", { check: true }).catch(() => {}); };
  $("public-refresh").onclick = drawDirectory;
  $("public-close").onclick = () => { $("public-sheet").hidden = true; };
  // ── the room's master lists it in the directory, or not ──
  $("room-btn").onclick = () => {
    if (!current) return;
    const can = current.room_master && current.relay_listed && !current.secure;
    $("room-note").textContent = current.secure ? t("room_protected") : !current.relay_listed ? t("room_relay_private") : !current.room_master ? t("room_not_master") : "";
    $("room-note").hidden = can;
    $("room-public").checked = !!current.room_listed;
    $("room-about").value = current.room_about || "";
    $("room-public").disabled = $("room-about").disabled = !can;
    $("room-save").hidden = !can;
    $("room-sheet").hidden = false;
  };
  $("room-close").onclick = () => { $("room-sheet").hidden = true; };
  $("room-save").onclick = async () => {
    const wish = { public: $("room-public").checked, about: $("room-about").value.trim() };
    const id = roomId(settings.server, settings.room);
    settings.listed = settings.listed || {};
    if (wish.public) settings.listed[id] = wish; else delete settings.listed[id];
    save();
    await api("/api/room", wish);
    $("room-sheet").hidden = true;
  };
  $("invite-ask").onchange = () => { settings.inviteAsk = $("invite-ask").checked; save(); drawInvite(); };
  $("invite-close").onclick = () => { $("invite-sheet").hidden = true; };
  $("invite-copy").onclick = async () => {
    if (canShare()) { window.TuttiHost.share($("invite-text").value); $("invite-sheet").hidden = true; return; }   // Android share sheet
    const ok = await copyText($("invite-text").value);
    toast(t(ok ? "invite_copied" : "select_to_copy"));
    if (ok) $("invite-sheet").hidden = true;
  };
}

let masterFader, monitorDial, ghost, outLevel = 0;

function initDesk() {
  masterFader = makeDial($("master-fader"), (pos) => send("/api/mix", { master: posToGain(pos) }));
  monitorDial = makeDial($("monitor-dial"), (pos) => send("/api/mix", { monitor: posToGain(pos) }));
  $("track-file").onchange = () => uploadTrack($("track-file").files[0]);
  $("leave").onclick = async () => { await send("/api/leave", {}); refresh(); };
  $("jitter-auto").onchange = () => {
    const auto = $("jitter-auto").checked;
    $("jitter-manual").hidden = auto;
    send("/api/mix", { jitter_auto: auto, jitter_ms: +$("jitter-ms").value });
  };
  $("jitter-ms").oninput = () => {
    $("jitter-out").textContent = $("jitter-ms").value + " ms";
    send("/api/mix", { jitter_ms: +$("jitter-ms").value });
  };
}

function drawDesk(st) {
  $("room-tape").textContent = st.room;
  $("room-tape").classList.toggle("secure", !!st.secure);
  // Shown where it means something: on a public relay, in a room that is not protected.
  $("room-btn").hidden = !st.relay_listed || !!st.secure;
  $("room-btn").textContent = t(st.room_listed ? "room_public" : "room_private");
  $("room-btn").classList.toggle("on", !!st.room_listed);
  $("room-btn").title = st.room_about || "";
  drawKnocks(st.knocks || []);
  $("link").classList.toggle("on", st.connected);
  $("link-text").textContent = t(st.connected ? "online" : "connecting");

  sync($("mine-strips"), st.inputs, (x) => "in" + x.index, makeInput);
  sync($("band-strips"), st.peers, (p) => "p" + p.id, makePeer);
  drawDeck(st.track);
  current = st;
  drawChat(st.chat || []);

  if (st.peers.length === 0) {
    if (!ghost) {
      ghost = document.createElement("div");
      ghost.className = "unit empty";
      $("band-strips").appendChild(ghost);
    }
    ghost.textContent = st.connected
      ? t("alone") : t("searching");
  } else if (ghost) { ghost.remove(); ghost = null; }

  masterFader.set(gainToPos(st.master));
  monitorDial.set(gainToPos(st.monitor || 0));
  if (document.activeElement !== $("jitter-auto") && $("jitter-auto").checked !== st.jitter_auto) {
    $("jitter-auto").checked = st.jitter_auto;
    $("jitter-manual").hidden = st.jitter_auto;
  }
  outLevel = Math.max(meterOf(st.out_peak), outLevel - 0.045);
  $("out-meter").style.setProperty("--lvl", outLevel.toFixed(3));

  // Latency: our card and packets, the network, the receive buffer, the card again.
  const buffers = st.peers.map((p) => p.buffer_ms);
  const buffer = buffers.length ? buffers.reduce((a, b) => a + b, 0) / buffers.length : 0;
  const known = st.rtt_ms != null;
  const total = st.in_ms + st.frame_ms + (st.rtt_ms || 0) + buffer + st.out_ms;
  $("lcd-ms").textContent = known ? Math.round(total) : "––";
  $("lcd-label").textContent = t(st.echo ? "latency_echo" : "latency");
  $("comfort").style.setProperty("--at", Math.min(100, total / 75 * 100) + "%");
  $("lcd-rtt").textContent = known ? st.rtt_ms.toFixed(1) + " ms " + t("roundtrip") : "–";
  $("lcd-card").textContent = `${st.in_ms.toFixed(1)} + ${st.out_ms.toFixed(1)} ms`;
  $("lcd-frame").textContent = st.codec === "pcm" ? "PCM " + st.frame_ms.toFixed(1) + " ms" : "Opus " + st.kbps + "k";
  $("lcd-frame").title = (+st.frame_ms.toFixed(1)) + " ms";
  $("lcd-host").textContent = st.host;
}

// ───────────────────────── updates ─────────────────────────

// A new version is out: the join screen says so. One click fetches it and starts
// the program again; where the program cannot replace itself, the click opens the file.
let updateLink = "";
let updateDrawn = "";
function drawUpdate(u) {
  const band = $("update-band");
  if (!band) return;
  // The state is polled several times a second: the page is touched only when it changes.
  const print = JSON.stringify(u || null) + lang;
  if (print === updateDrawn) return;
  updateDrawn = print;
  u = u || {};
  const out = !!(u.latest && u.mode), busy = u.phase === "busy" || u.phase === "done";
  band.hidden = !out;
  if (out) {
    updateLink = u.link || "";
    $("update-text").textContent = u.phase === "failed" ? t("upd_failed") : busy ? t("upd_busy") : t("upd_available", u.latest);
    $("update-btn").textContent = u.mode === "auto" ? t("upd_do") : t("upd_get");
    $("update-btn").hidden = busy;
  }
  // During a rehearsal: a discreet sign only, the update waits for the end of the session.
  $("upd-chip").hidden = !out;
  $("upd-chip").textContent = out ? t("upd_available", u.latest) : "";

  // The drawer: where this copy stands, the last check, and what was installed here.
  const when = (at) => new Date(at * 1000).toLocaleString(lang, { dateStyle: "medium", timeStyle: "short" });
  $("upd-led").classList.toggle("on", !out && !u.error && !!u.checked);
  $("upd-led").classList.toggle("warn", out);
  $("upd-state").textContent = busy ? t("upd_busy") : out ? t("upd_available", u.latest) : `Tutti ${u.current || ""}` + (u.checked && !u.error ? ` · ${t("upd_uptodate")}` : "");
  const notes = $("upd-notes");
  notes.hidden = !(out && (u.notes || []).length);
  notes.innerHTML = (u.notes || []).map((n) => `<li>${escapeHtml(n)}</li>`).join("");
  $("upd-checked").textContent = u.checking ? t("upd_checking") : u.error ? t("upd_check_failed") : u.checked ? t("upd_checked", when(u.checked)) : t("upd_never");
  $("upd-checked").classList.toggle("bad", !u.checking && !!u.error);
  $("upd-check").hidden = !u.watching;
  $("upd-check").disabled = !!u.checking || busy;
  const past = u.history || [];
  $("upd-history").innerHTML = past.length
    ? past.map((p) => `<li${p.ok ? "" : ' class="bad"'}><b>${escapeHtml(p.from)} → ${escapeHtml(p.to)}</b><span>${escapeHtml(when(p.at))}${p.ok ? "" : " · " + escapeHtml(t("upd_hist_failed"))}</span>${p.detail ? `<small>${escapeHtml(p.detail)}</small>` : ""}</li>`).join("")
    : `<li class="none">${escapeHtml(t("upd_history_none"))}</li>`;
}
function askUpdate() {
  // On a phone the browser fetches the file, and Android asks before installing it.
  if (window.TuttiHost && window.TuttiHost.open && updateLink) { try { window.TuttiHost.open(updateLink); } catch (e) {} return; }
  $("update-btn").hidden = true;
  $("update-text").textContent = t("upd_busy");
  api("/api/update", {}).catch(() => {});
}

// ───────────────────────── main loop ─────────────────────────

let joined = null;

async function refresh() {
  let st;
  try { st = await api("/api/state"); } catch (e) { return; }
  document.body.classList.toggle("android", st.platform === "android");
  $("hint-android").hidden = st.platform !== "android";
  drawUpdate(st.update);
  if (st.joined !== joined) {
    joined = st.joined;
    // Android keeps the app alive in the background only while a rehearsal is on.
    if (window.TuttiHost && window.TuttiHost.session) { try { window.TuttiHost.session(!!joined); } catch (e) {} }
    $("join").hidden = joined;
    $("desk").hidden = !joined;
    if (!joined) { strips.forEach((s) => s.el.remove()); strips.clear(); levels.clear(); deck = null; stopCamera(); clearTiles(); drawKnocks([]); $("invite-sheet").hidden = true; $("chat").hidden = true; chatSeen = chatRead = 0; $("chat-lines").innerHTML = ""; }
  }
  if (joined) { drawDesk(st); videoWindowOpen = !!st.video_window; showPanel(); }
  else drawKnock(st.knock);
}

// Those waiting at the door of our protected room: the creator lets them in, or not.
let knockShown = "";
function drawKnocks(list) {
  const sig = list.map((k) => k.id + ":" + k.code + ":" + k.name).join("|");
  if (sig === knockShown) return;
  knockShown = sig;
  const box = $("knocks");
  box.innerHTML = "";
  list.forEach((k) => {
    const row = document.createElement("div");
    row.className = "knock";
    const text = document.createElement("p");
    text.textContent = t("knock_ask", k.name || "?", k.code);
    row.appendChild(text);
    [["refuse", false], ["accept", true]].forEach(([key, accept]) => {
      const b = document.createElement("button");
      b.className = "key" + (accept ? " send" : "");
      b.textContent = t(key);
      b.onclick = () => { send("/api/admit", { id: k.id, accept }); row.remove(); };
      row.appendChild(b);
    });
    box.appendChild(row);
  });
}

async function loop() {
  await refresh();
  setTimeout(loop, joined ? 60 : 1000);
}

// ───────────────────────── demo (page opened with ?demo) ─────────────────────────
// A fake engine, to look at the console without sound card or server.

const demo = { joined: params.get("demo") !== "join", t: 0, master: 1, chat: [
  { seq: 1, name: "Léa", text: "On reprend au pont ?", mine: false },
  { seq: 2, name: "Mika", text: "Oui, je lance la piste dans 10 s.", mine: true },
  { seq: 3, name: "Max", text: "Un poil plus lent pour moi 🙏", mine: false },
], peers: [
  { id: 1, name: "Léa", instrument: 0 }, { id: 2, name: "Sam", instrument: 1 }, { id: 3, name: "Jo", instrument: 2 },
  { id: 4, name: "Max", instrument: 3 }, { id: 5, name: "Inès", instrument: 4 }, { id: 6, name: "Ordi", instrument: 5 },
].map((p) => ({ ...p, gain: 1, pan: 0, mute: false, solo: false })) };

function demoApi(path, body) {
  if (path.startsWith("/api/devices")) return { hosts: ["ASIO", "WASAPI"], inputs: ["GCS-5"], outputs: ["GCS-5"], channels: 6, in_names: ["CH 1", "CH 2", "INST", "SOUND PAD", "USB L", "USB R"], out_channels: 4, out_names: ["MAIN L", "MAIN R", "USB L", "USB R"] };
  if (path === "/api/join") { demo.joined = true; demo.me = body; return { ok: true }; }
  if (path === "/api/leave") { demo.joined = false; return { ok: true }; }
  if (path === "/api/room") { demo.room = body; return { ok: true }; }
  if (path === "/api/directory") return { ok: true, relays: [
    { host: "203.0.113.7", port: 4800, name: "Le Garage", about: "Rock et blues, tous niveaux. Le relais tourne le soir.", musicians: 5, rooms: [
      { name: "boeuf-du-jeudi", about: "Blues en mi, entrez quand vous voulez", count: 3 },
      { name: "reprises-pop", about: "On travaille des reprises, guitaristes bienvenus", count: 2 }] },
    { host: "198.51.100.24", port: 4810, name: "", about: "", musicians: 0, rooms: [] } ] };
  if (path === "/api/knock") { demo.knock = body && body.cancel ? null : { state: "waiting", code: "0453" }; return { ok: true }; }
  if (path === "/api/admit") { demo.admitted = true; return { ok: true }; }
  if (path === "/api/peer") { Object.assign(demo.peers.find((p) => p.id === body.id), body); return { ok: true }; }
  if (path === "/api/mix") { if (body.master != null) demo.master = body.master; if (body.monitor != null) demo.monitor = body.monitor; if (body.jitter_auto != null) demo.jauto = body.jitter_auto; return { ok: true }; }
  if (path === "/api/input") { demo.inMute = body.mute; return { ok: true }; }
  if (path === "/api/say") { demo.chat.push({ seq: demo.chat.length + 1, name: "Mika", text: body.text, mine: true }); return { ok: true }; }
  if (path === "/api/track/load") { demo.track = { name: body.name.replace(/\.[^.]+$/, "").slice(0, 22), pos: 0, duration: 214, playing: false, loop: false, gain: 1 }; return { ok: true }; }
  if (path === "/api/track") {
    const t = demo.track; if (!t) return { ok: true };
    if (body.action === "unload") { demo.track = null; return { ok: true }; }
    if (body.action === "play") t.playing = true;
    if (body.action === "pause") t.playing = false;
    if (body.action === "stop") { t.playing = false; t.pos = 0; }
    if (body.loop != null) t.loop = body.loop;
    if (body.gain != null) t.gain = body.gain;
    if (body.seek != null) t.pos = body.seek;
    return { ok: true };
  }
  if (!demo.joined) return { joined: false, platform: params.get("platform") || "desktop", knock: demo.knock || null };
  demo.t += 0.06;
  const beat = (f, ph) => Math.pow(Math.max(0, Math.sin(demo.t * f + ph)), 6);
  if (demo.track && demo.track.playing) demo.track.pos = (demo.track.pos + 0.06) % demo.track.duration;
  if (params.get("demo") === "track" && demo.track === undefined) demo.track = { name: "Blues en La", pos: 71, duration: 214, playing: true, loop: true, gain: 1 };
  const me = demo.me || { name: "Mika", channels: [{ channel: 0, instrument: 1 }, { channel: 1, name: "Tom", instrument: 2 }] };
  return {
    chat: demo.chat, server: "tutti.exemple.fr",
    track: demo.track ? { ...demo.track, peak: 0.1 + beat(4, 1) * 0.4 } : null,
    joined: true, platform: params.get("platform") || "desktop", connected: true, room: "local", echo: false,
    relay_public: "203.0.113.7", relay_lan: "192.168.1.199", relay_listed: true, room_master: true, room_listed: !!(demo.room && demo.room.public), room_about: demo.room ? demo.room.about : "",
    secure: params.get("demo") === "knock", owner: true, key: "q83vEjRWeJCrze8SNFZ4kA", door: "~d8a9af6a3b031aa0",
    knocks: params.get("demo") === "knock" && !demo.admitted ? [{ id: 9, name: "Léa", code: "0453" }] : [],
    host: "ASIO", rtt_ms: 11.8 + Math.sin(demo.t) * 0.6, in_ms: 1.3, out_ms: 1.3, frame_ms: 5, codec: "auto", kbps: 112,
    master: demo.master, out_peak: 0.3 + beat(5, 0) * 0.4, monitor: demo.monitor || 0, jitter_auto: demo.jauto !== false, jitter_ms: 8,
    inputs: me.channels.map((c, i) => ({ index: i, name: c.name || me.name || "Mika", channel: c.channel, instrument: c.instrument, mute: i === 0 && !!demo.inMute, peak: 0.05 + beat(3 + i, i) * 0.5 })),
    peers: demo.peers.map((p, i) => ({ ...p, mine: false, peak: 0.02 + beat(2.2 + i * 0.7, i * 1.3) * (0.35 + i * 0.1), buffer_ms: 5 + i * 1.5 + Math.sin(demo.t + i), reserve_ms: 4, underruns: 0, lost_ms: 0 })),
  };
}

if (VIDEO_VIEW) {
  applyLang();
  initPanel();
  videoLoop();
} else {
  initJoin();
  initDesk();
  initTalk();
  initPanel();
  loop();
}
