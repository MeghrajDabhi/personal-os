// NOVA console UI. Vanilla JS on purpose: the console must work from a static
// file served by nova-ai, with no build step and no third-party code.

const state = {
  token: localStorage.getItem("nova.token") || "",
  plan: null,
  lastRequest: "",
};

const $ = (id) => document.getElementById(id);

function headers() {
  const h = { "Content-Type": "application/json" };
  if (state.token) h["X-Nova-Token"] = state.token;
  return h;
}

async function api(path, options = {}) {
  const response = await fetch(path, { ...options, headers: headers() });
  const text = await response.text();
  let body;
  try {
    body = text ? JSON.parse(text) : {};
  } catch {
    body = { ok: false, error: text || `HTTP ${response.status}` };
  }
  if (!response.ok && !body.error) body.error = `HTTP ${response.status}`;
  return body;
}

function boot() {
  const url = new URL(window.location.href);
  const token = url.searchParams.get("token");
  if (token) {
    state.token = token;
    localStorage.setItem("nova.token", token);
    url.searchParams.delete("token");
    history.replaceState(null, "", url.toString());
  }
  refreshStatus();
  refreshSnapshots();
  setInterval(refreshStatus, 15000);
}

async function refreshStatus() {
  const status = await api("/api/status");
  const dot = $("status-dot");
  const text = $("status-text");
  if (!status.ok) {
    dot.className = "dot bad";
    text.textContent = state.token ? "service unavailable" : "open this console with its token";
    return;
  }
  const active = (status.providers || []).find((p) => p.id === status.active);
  if (!active) {
    dot.className = "dot";
    text.textContent = "no provider configured";
  } else if (!active.has_key) {
    dot.className = "dot";
    text.textContent = `${active.model} · key missing`;
  } else {
    dot.className = "dot ok";
    text.textContent = `${active.model} · ${status.evolve ? "engine ready" : "engine missing"}`;
  }
}

function addMessage(role, text) {
  const article = document.createElement("article");
  article.className = `msg ${role}`;
  const p = document.createElement("p");
  p.textContent = text;
  article.appendChild(p);
  $("messages").appendChild(article);
  $("messages").scrollTop = $("messages").scrollHeight;
}

async function send(event) {
  event.preventDefault();
  const input = $("input");
  const message = input.value.trim();
  if (!message) return;
  state.lastRequest = message;
  input.value = "";
  addMessage("user", message);
  addMessage("assistant", "…");
  const pending = $("messages").lastElementChild.querySelector("p");

  const reply = await api("/api/chat", {
    method: "POST",
    body: JSON.stringify({ message }),
  });
  pending.textContent = reply.ok ? reply.reply : `Error: ${reply.error}`;
}

async function propose() {
  const request = state.lastRequest || $("input").value.trim();
  if (!request) {
    addMessage("assistant", "Tell me what to change first.");
    return;
  }
  state.lastRequest = request;
  $("plan-empty").hidden = true;
  $("output").hidden = true;

  const result = await api("/api/propose", {
    method: "POST",
    body: JSON.stringify({ request }),
  });
  if (!result.ok) {
    addMessage("assistant", `I could not plan that: ${result.error}`);
    return;
  }
  state.plan = result.plan;
  renderPlan(result.plan);
}

function renderPlan(plan) {
  $("plan").hidden = false;
  $("plan-summary").textContent = plan.summary || "Proposed change";
  $("plan-intent").textContent = plan.intent || "";
  const risk = $("plan-risk");
  risk.textContent = plan.risk || "unknown";
  risk.className = `badge risk-${String(plan.risk || "").toLowerCase()}`;

  const list = $("plan-changes");
  list.innerHTML = "";
  for (const change of plan.changes || []) {
    const item = document.createElement("li");
    const kind = Object.keys(change)[0];
    const value = change[kind];
    item.textContent =
      kind === "WriteFile" ? `write ${value.path}` :
      kind === "RemoveFile" ? `remove ${value.path}` :
      kind === "CreateDirectory" ? `mkdir ${value.path}` :
      JSON.stringify(change);
    list.appendChild(item);
  }
}

function clearPlan() {
  state.plan = null;
  $("plan").hidden = true;
  $("plan-empty").hidden = false;
  $("plan-risk").textContent = "none";
}

async function approve() {
  if (!state.plan) return;
  const result = await api("/api/apply", {
    method: "POST",
    body: JSON.stringify({ plan: state.plan }),
  });
  const output = $("output");
  output.hidden = false;
  output.textContent = result.output || result.error || "no output";
  addMessage(
    "assistant",
    result.ok ? "Applied. The system was snapshotted first; you can restore it from History."
              : "The change was rejected or rolled back. See the output panel."
  );
  clearPlan();
  refreshSnapshots();
}

async function refreshSnapshots() {
  const result = await api("/api/snapshots");
  const box = $("snapshots");
  if (!result.ok || !result.output) {
    box.hidden = true;
    return;
  }
  box.hidden = false;
  box.textContent = result.output.trim();
}

async function restore() {
  const id = $("snapshot-id").value.trim();
  if (!id) return;
  const result = await api("/api/restore", {
    method: "POST",
    body: JSON.stringify({ id }),
  });
  const output = $("output");
  output.hidden = false;
  output.textContent = result.output || result.error || "no output";
  refreshSnapshots();
}

async function saveProvider(event) {
  event.preventDefault();
  if (event.submitter && event.submitter.value === "cancel") return;
  const form = $("settings-form");
  const data = Object.fromEntries(new FormData(form).entries());
  const result = await api("/api/provider", {
    method: "POST",
    body: JSON.stringify(data),
  });
  const error = $("settings-error");
  if (!result.ok) {
    error.hidden = false;
    error.textContent = result.error || "could not save the provider";
    return;
  }
  error.hidden = true;
  form.reset();
  $("settings").close();
  refreshStatus();
  addMessage("assistant", "Provider saved. Ask me for a change whenever you are ready.");
}

$("composer").addEventListener("submit", send);
$("propose").addEventListener("click", propose);
$("approve").addEventListener("click", approve);
$("reject").addEventListener("click", clearPlan);
$("refresh-snapshots").addEventListener("click", refreshSnapshots);
$("restore").addEventListener("click", restore);
$("open-settings").addEventListener("click", () => $("settings").showModal());
$("settings-form").addEventListener("submit", saveProvider);

$("input").addEventListener("keydown", (event) => {
  if (event.key === "Enter" && !event.shiftKey) {
    event.preventDefault();
    $("composer").requestSubmit();
  }
});

boot();