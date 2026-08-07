//! The control surface — what someone in the house uses, served at `/`.
//!
//! Deliberately separate from the configurator at `/ui`. They are different jobs: this one is
//! for turning a light on, and it should be usable one-handed on a phone by someone who has
//! never heard of a proxy. Nothing here configures anything.
//!
//! It is one file with no build step, because the thing a resident opens should not depend on
//! a bundler having been run.
//!
//! ponytail: polls `/project` on a timer rather than holding a websocket. A house is not a
//! high-frequency system, and there is no reconnection logic to fail.

pub const HTML: &str = r#"<!doctype html>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<title>Juno</title>
<style>
  :root {
    color-scheme: dark;
    --bg:#0b0c0f; --card:#16181d; --line:#242832; --text:#eceef3; --dim:#868d9c;
    --on:#5ad18e; --accent:#6ea8ff; --warm:#ffb02e;
  }
  * { box-sizing:border-box; -webkit-tap-highlight-color:transparent; }
  body { margin:0; background:var(--bg); color:var(--text);
         font:15px/1.5 ui-sans-serif,-apple-system,"Segoe UI",sans-serif;
         padding:0 0 40px; }
  header { position:sticky; top:0; background:rgba(11,12,15,.92); backdrop-filter:blur(8px);
           padding:16px 18px 12px; border-bottom:1px solid var(--line); z-index:5; }
  h1 { font-size:19px; margin:0; letter-spacing:.01em; }
  .sub { color:var(--dim); font-size:12.5px; margin-top:2px; }
  .rooms { display:flex; gap:7px; overflow-x:auto; padding:12px 18px 0; }
  .rooms button { flex:none; background:var(--card); border:1px solid var(--line);
                  color:var(--dim); padding:7px 14px; border-radius:99px; font:inherit;
                  font-size:13.5px; cursor:pointer; }
  .rooms button.on { color:var(--text); border-color:var(--accent); }
  main { padding:14px 18px 0; display:grid; gap:12px;
         grid-template-columns:repeat(auto-fill,minmax(310px,1fr)); }
  .card { background:var(--card); border:1px solid var(--line); border-radius:14px; padding:15px 16px; }
  .top { display:flex; align-items:center; gap:10px; }
  .name { font-weight:600; flex:1; }
  .state { color:var(--dim); font-size:13px; font-variant-numeric:tabular-nums; }
  .dot { width:9px; height:9px; border-radius:50%; background:#3d4350; flex:none; transition:.25s; }
  .dot.lit { background:var(--on); box-shadow:0 0 11px var(--on); }
  .row { display:flex; gap:8px; flex-wrap:wrap; margin-top:12px; }
  button.b { background:#20242d; border:1px solid var(--line); color:var(--text);
             border-radius:9px; padding:8px 13px; font:inherit; font-size:13.5px; cursor:pointer; }
  button.b:hover { border-color:var(--dim); }
  button.b.pri { background:var(--accent); border-color:var(--accent); color:#05070c; font-weight:600; }
  button.b:disabled { opacity:.5; }
  input[type=range] { width:100%; margin-top:14px; accent-color:var(--accent); height:26px; }
  .apps { display:grid; grid-template-columns:repeat(auto-fill,minmax(96px,1fr)); gap:7px; margin-top:12px; }
  .apps button { background:#20242d; border:1px solid var(--line); color:var(--text);
                 border-radius:10px; padding:11px 6px; font:inherit; font-size:12.5px;
                 cursor:pointer; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
  .apps button:hover { border-color:var(--accent); }
  .apps button.now { border-color:var(--on); color:var(--on); }
  .empty { color:var(--dim); padding:26px 18px; }
  .err { color:#ff6b6b; padding:0 18px; font-size:13px; }
  a.cfg { color:var(--dim); text-decoration:none; font-size:12.5px; float:right; }
  a.cfg:hover { color:var(--text); }
</style>

<header>
  <a class="cfg" href="/ui">Configure →</a>
  <h1>Juno</h1>
  <div class="sub" id="sub">connecting…</div>
</header>
<div class="rooms" id="rooms"></div>
<p class="err" id="err"></p>
<main id="devices"></main>

<script>
let PROJECT = null, ROOM = null, BUSY = null, LAST = "";
const esc = s => String(s ?? "").replace(/[&<>"]/g, c => ({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;"}[c]));

async function call(binding, command, args) {
  BUSY = binding + command;
  try {
    const r = await fetch("/call", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ name: "device_command",
                             arguments: { device: String(binding), command, args: args || {} } }),
    }).then(r => r.json());
    document.getElementById("err").textContent = r.error || "";
  } catch (e) {
    document.getElementById("err").textContent = String(e);
  } finally { BUSY = null; }
  await load();
}

/** Pull the parameter values a command offers, e.g. launch_app(app=Netflix|YouTube). */
function choices(sig, param) {
  const inside = sig.slice(sig.indexOf("(") + 1, sig.lastIndexOf(")"));
  const found = inside.split(",").find(p => p.trim().startsWith(param + "="));
  if (!found) return [];
  return found.split("=")[1].split("|").filter(Boolean);
}

function has(b, name) { return b.commands.some(c => c.name === name); }
function sig(b, name) { return b.commands.find(c => c.name === name)?.signature ?? ""; }

function lit(b) {
  return /^on\b/.test(b.state) || b.state === "detected" ||
         (b.kind === "media_player" && b.state !== "—");
}

function light(b) {
  const level = (b.state.match(/on (\d+)%/) || [])[1];
  return `
    <div class="card">
      <div class="top">
        <span class="dot ${lit(b) ? "lit" : ""}"></span>
        <span class="name">${esc(b.name)}</span>
        <span class="state">${esc(b.state)}</span>
      </div>
      <div class="row">
        <button class="b ${lit(b) ? "" : "pri"}" onclick="call(${b.id},'off')">Off</button>
        <button class="b ${lit(b) ? "pri" : ""}" onclick="call(${b.id},'on')">On</button>
        ${has(b, "toggle") ? `<button class="b" onclick="call(${b.id},'toggle')">Toggle</button>` : ""}
      </div>
      ${has(b, "set_level") ? `
        <input type="range" min="0" max="100" value="${level ?? 0}"
               onchange="call(${b.id},'set_level',{level:+this.value})">` : ""}
    </div>`;
}

function media(b) {
  const apps = choices(sig(b, "launch_app"), "app");
  return `
    <div class="card">
      <div class="top">
        <span class="dot ${lit(b) ? "lit" : ""}"></span>
        <span class="name">${esc(b.name)}</span>
        <span class="state">${esc(b.state)}</span>
      </div>
      ${apps.length ? `<div class="apps">${apps.map(a => `
        <button class="${b.state === a ? "now" : ""}"
                onclick="call(${b.id},'launch_app',{app:${JSON.stringify(a)}})">${esc(a)}</button>`
      ).join("")}</div>` : ""}
      <div class="row">
        ${has(b, "play") ? `<button class="b" onclick="call(${b.id},'play')">Play</button>` : ""}
        ${has(b, "pause") ? `<button class="b" onclick="call(${b.id},'pause')">Pause</button>` : ""}
        ${["up","down","left","right","select","back","home"].filter(() => has(b, "dpad"))
          .map(k => `<button class="b" onclick="call(${b.id},'dpad',{key:'${k}'})">${k}</button>`).join("")}
      </div>
    </div>`;
}

function screen(b) {
  return `
    <div class="card">
      <div class="top">
        <span class="dot ${lit(b) ? "lit" : ""}"></span>
        <span class="name">${esc(b.name)}</span>
        <span class="state">${esc(b.state)}</span>
      </div>
      <div class="row">
        <button class="b" onclick="call(${b.id},'off')">Off</button>
        <button class="b" onclick="call(${b.id},'on')">On</button>
        ${has(b, "volume_down") ? `<button class="b" onclick="call(${b.id},'volume_down')">Vol −</button>` : ""}
        ${has(b, "volume_up") ? `<button class="b" onclick="call(${b.id},'volume_up')">Vol +</button>` : ""}
        ${has(b, "mute_toggle") ? `<button class="b" onclick="call(${b.id},'mute_toggle')">Mute</button>` : ""}
      </div>
    </div>`;
}

function climate(b) {
  const temp = (b.state.match(/([\d.]+)°C/) || [])[1];
  return `
    <div class="card">
      <div class="top">
        <span class="name">${esc(b.name)}</span>
        <span class="state">${esc(b.state)}</span>
      </div>
      ${has(b, "set_heat_setpoint") ? `
      <div class="row">
        <button class="b" onclick="call(${b.id},'set_heat_setpoint',{celsius:${(+(temp||20)-0.5).toFixed(1)}})">−</button>
        <button class="b" onclick="call(${b.id},'set_heat_setpoint',{celsius:${(+(temp||20)+0.5).toFixed(1)}})">+</button>
      </div>` : ""}
    </div>`;
}

function readonly(b) {
  return `
    <div class="card">
      <div class="top">
        <span class="dot ${lit(b) ? "lit" : ""}"></span>
        <span class="name">${esc(b.name)}</span>
        <span class="state">${esc(b.state)}</span>
      </div>
    </div>`;
}

function render(force) {
  if (!PROJECT) return;
  // Redrawing the whole surface on every poll throws away whatever someone is doing —
  // a half-dragged slider, a button under a finger. Only redraw when something changed.
  const fingerprint = JSON.stringify([ROOM, PROJECT.rooms.map(r => [r.id, r.title, r.bindings]),
    PROJECT.devices.flatMap(d => d.bindings.map(b => [b.id, b.name, b.state,
      b.commands.map(c => c.signature)]))]);
  if (!force && fingerprint === LAST) return;
  LAST = fingerprint;

  const rooms = PROJECT.rooms;
  if (ROOM === null && rooms.length) ROOM = rooms[0].id;

  document.getElementById("rooms").innerHTML = rooms.map(r =>
    `<button class="${r.id === ROOM ? "on" : ""}" onclick="ROOM=${r.id};render(true)">${esc(r.title)}</button>`
  ).join("");

  const room = rooms.find(r => r.id === ROOM);
  const all = PROJECT.devices.flatMap(d => d.bindings);
  const here = room ? all.filter(b => room.bindings.includes(b.id)) : [];

  document.getElementById("sub").textContent =
    `${PROJECT.devices.length} devices · ${rooms.length} rooms`;

  // A control surface should not show something it cannot control; a device with no
  // commands is information, and is drawn as such.
  document.getElementById("devices").innerHTML = here.length === 0
    ? `<p class="empty">Nothing in this room yet. <a href="/ui" style="color:var(--accent)">Add a device →</a></p>`
    : here.map(b =>
        b.kind === "light" || b.kind === "switch" ? light(b)
        : b.kind === "media_player" ? media(b)
        : b.kind === "tv" || b.kind === "receiver" ? screen(b)
        : b.kind === "thermostat" ? climate(b)
        : readonly(b)
      ).join("");
}

async function load() {
  try {
    PROJECT = await (await fetch("/project")).json();
    render();
  } catch (e) {
    document.getElementById("sub").textContent = "controller unreachable";
  }
}

load();
// Other things change the house too — a rule firing, a wall switch, someone's voice.
setInterval(() => { if (!BUSY) load(); }, 1500);
</script>
"#;
