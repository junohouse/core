//! The live screen: rooms, devices, and automations, updating as they change.
//!
//! One self-contained page served by core. Not the configuration UI — that is the React app
//! in `ui/`. This is the thing you put on a second monitor so a room full of people can watch
//! a rule appear the moment someone asks for it out loud.
//!
//! ponytail: polls `/snapshot` on a timer rather than holding a websocket. A demo screen
//! refreshing four times a second is indistinguishable from live, and there is no
//! reconnection logic to fail on stage.

pub const HTML: &str = r#"<!doctype html>
<meta charset="utf-8">
<title>Juno</title>
<style>
  :root {
    color-scheme: dark;
    --bg:#0c0d10; --panel:#15171c; --line:#23262e; --text:#e7e9ee;
    --dim:#878d9b; --on:#5ad18e; --off:#4a505e; --fire:#ffb02e; --new:#6ea8ff;
  }
  * { box-sizing:border-box; }
  body { margin:0; background:var(--bg); color:var(--text);
         font:15px/1.5 ui-sans-serif,-apple-system,"Segoe UI",sans-serif; }
  header { display:flex; align-items:baseline; gap:16px; padding:18px 24px;
           border-bottom:1px solid var(--line); }
  h1 { font-size:18px; margin:0; letter-spacing:.02em; }
  .muted { color:var(--dim); font-size:13px; }
  main { display:grid; grid-template-columns:1fr 420px; gap:20px; padding:20px 24px;
         align-items:start; }
  @media (max-width:900px) { main { grid-template-columns:1fr; } }
  section { background:var(--panel); border:1px solid var(--line); border-radius:12px;
            padding:16px 18px; }
  h2 { font-size:12px; text-transform:uppercase; letter-spacing:.09em; color:var(--dim);
       margin:0 0 12px; font-weight:600; }
  .room { margin-bottom:18px; }
  .room:last-child { margin-bottom:0; }
  .room-name { font-weight:600; margin-bottom:6px; }
  .dev { display:flex; align-items:center; gap:10px; padding:5px 0;
         border-top:1px solid var(--line); }
  .dot { width:8px; height:8px; border-radius:50%; background:var(--off); flex:none;
         transition:background .25s; }
  .dot.on { background:var(--on); box-shadow:0 0 10px var(--on); }
  .dev .name { flex:1; }
  .dev .state { color:var(--dim); font-variant-numeric:tabular-nums; font-size:13px; }
  .kind { color:var(--dim); font-size:12px; }
  .rule { border:1px solid var(--line); border-radius:9px; padding:11px 13px;
          margin-bottom:10px; transition:border-color .4s, background .4s; }
  .rule.fresh { border-color:var(--new); background:rgba(110,168,255,.09); }
  .rule.fired { border-color:var(--fire); background:rgba(255,176,46,.12); }
  .rule-name { font-weight:600; display:flex; justify-content:space-between; gap:8px; }
  .rule-sum { color:var(--dim); font-size:13px; margin-top:3px; }
  .rule-meta { color:var(--dim); font-size:12px; margin-top:6px; }
  .badge { font-size:11px; padding:1px 7px; border-radius:99px; border:1px solid var(--line);
           color:var(--dim); }
  .badge.live { color:var(--on); border-color:var(--on); }
  .empty { color:var(--dim); font-style:italic; }
  button { font:inherit; background:#1d2029; color:var(--text); border:1px solid var(--line);
           border-radius:8px; padding:7px 12px; cursor:pointer; }
  button:hover { border-color:var(--dim); }
  .tools { display:flex; gap:8px; flex-wrap:wrap; margin-top:10px; }
</style>

<header>
  <h1>Juno</h1>
  <span class="muted" id="summary">connecting…</span>
  <span class="muted" style="margin-left:auto" id="clock"></span>
</header>

<main>
  <section>
    <h2>Rooms</h2>
    <div id="rooms"><p class="empty">Nothing set up yet. Ask Juno to find your devices.</p></div>
  </section>

  <section>
    <h2>Automations</h2>
    <div id="rules"><p class="empty">No rules yet. Ask Juno for one.</p></div>
    <div class="tools" id="sensors"></div>
  </section>
</main>

<script>
const seen = new Map();      // rule id -> runs, so we can flash on change
let firstLoad = true;

const esc = s => String(s ?? "").replace(/[&<>]/g, c => ({"&":"&amp;","<":"&lt;",">":"&gt;"}[c]));

function renderRooms(rooms) {
  if (!rooms.length) return `<p class="empty">Nothing set up yet. Ask Juno to find your devices.</p>`;
  return rooms.map(r => `
    <div class="room">
      <div class="room-name">${esc(r.title)} <span class="kind">${r.devices.length}</span></div>
      ${r.devices.map(d => `
        <div class="dev">
          <span class="dot ${d.active ? "on" : ""}"></span>
          <span class="name">${esc(d.name)} <span class="kind">${esc(d.kind)}</span></span>
          <span class="state">${esc(d.state)}</span>
        </div>`).join("")}
    </div>`).join("");
}

function renderRules(rules) {
  if (!rules.length) return `<p class="empty">No rules yet. Ask Juno for one.</p>`;
  return rules.map(a => {
    const before = seen.get(a.id);
    // A rule that just appeared, or one that just ran, is what people are watching for.
    const fresh = !firstLoad && before === undefined;
    const fired = before !== undefined && a.runs > before;
    seen.set(a.id, a.runs);
    return `
      <div class="rule ${fired ? "fired" : fresh ? "fresh" : ""}">
        <div class="rule-name">
          ${esc(a.name)}
          <span class="badge ${a.enabled ? "live" : ""}">${a.enabled ? "on" : "off"}</span>
        </div>
        <div class="rule-sum">${esc(a.summary)}</div>
        <div class="rule-meta">ran ${a.runs}×${a.last_run ? " · " + esc(a.last_run) : ""}</div>
      </div>`;
  }).join("");
}

function renderSensors(sensors) {
  if (!sensors.length) return "";
  return sensors.map(s =>
    `<button onclick="trigger(${s.device},'${s.sensor_id}')">Trigger ${esc(s.name)}</button>`
  ).join("");
}

async function trigger(device, sensorId) {
  await fetch("/simulate", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ device, sensor_id: sensorId, detected: true }),
  });
  tick();
}

async function tick() {
  try {
    const r = await fetch("/snapshot");
    const s = await r.json();
    document.getElementById("rooms").innerHTML = renderRooms(s.rooms);
    document.getElementById("rules").innerHTML = renderRules(s.automations);
    document.getElementById("sensors").innerHTML = renderSensors(s.sensors || []);
    document.getElementById("summary").textContent =
      `${s.device_count} devices · ${s.rooms.length} rooms · ${s.automations.length} automations`;
    firstLoad = false;
  } catch (e) {
    document.getElementById("summary").textContent = "core unreachable";
  }
  document.getElementById("clock").textContent = new Date().toLocaleTimeString();
}

tick();
setInterval(tick, 250);
</script>
"#;
