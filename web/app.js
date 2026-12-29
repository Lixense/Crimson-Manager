(() => {
  "use strict";
  const $ = id => document.getElementById(id);
  let access = location.hash.slice(1);
  history.replaceState(null, "", "/");
  const node = (tag, text) => {
    const el = document.createElement(tag);
    if (text !== undefined) el.textContent = text;
    return el;
  };
  let profiles = [], avatars = [], selected, editing, offset = 0, query = "";
  let expiry, timer, busy = false;
  const errors = {
    invalid_profile_name: "Enter a profile name of up to 100 characters.",
    invalid_locale: "Use a locale such as en-US or leave it empty.",
    profile_changed: "This profile changed. Cancel and refresh before editing again.",
    close_sessions_first: "Stop active browsers in Manager and your assistant before editing.",
    permission_denied: "This action needs additional Manager permissions.",
    rate_limited: "Too many requests. Wait one minute, then try again.",
    network_unavailable: "Crimson is unreachable. Check your connection and try again.",
    sdk_busy: "Wait for SDK setup to finish."
  };
  function closeView() {
    access = "";
    clearInterval(timer);
    profiles = [];
    editing = selected = undefined;
    $("editor").close();
    $("editor").replaceChildren();
    $("content").replaceChildren();
    $("end").hidden = true;
    $("time").textContent = "";
    $("start").hidden = false;
    $("start").textContent = "This web view is closed. In Crimson Manager, choose Access & apps → Open web view.";
  }
  async function request(action, args = {}) {
    if (!access) return;
    const r = await fetch("/view", {
      method: "POST", mode: "same-origin", credentials: "omit", redirect: "error", cache: "no-store",
      headers: { "Content-Type": "application/json", "X-Crimson-View": access },
      body: JSON.stringify({ action, ...args }), signal: AbortSignal.timeout(24000)
    });
    const data = await r.json();
    if (!r.ok) throw new Error(data.error);
    return data;
  }
  async function run(task) {
    if (busy || !access) return;
    busy = true;
    $("notice").hidden = $("form-error").hidden = true;
    $("content").setAttribute("aria-busy", "true");
    try {
      await task();
    } catch (e) {
      if (!access) return;
      const error = errors[e.message];
      if (!error || $("content").hidden) return closeView();
      const message = $($("editor").open ? "form-error" : "notice");
      message.textContent = error;
      message.hidden = false;
    } finally {
      busy = false;
      $("content").removeAttribute("aria-busy");
    }
  }
  function avatar(name) {
    const img = node("img");
    img.src = avatars.includes(name) ? "/avatars/" + name + ".svg" : "/camellia.svg";
    img.alt = "";
    return img;
  }
  const launch = p => p.headless ? "Headless" : "Windowed";
  function select(p) {
    selected = p;
    const detail = $("details");
    for (const row of $("list").querySelectorAll("button")) {
      row.setAttribute("aria-pressed", String(row.dataset.id === p?.id));
    }
    $("edit").hidden = !p || $("create").hidden;
    if (!p) return detail.replaceChildren();
    const heading = node("h3"), fields = node("dl");
    heading.append(avatar(p.avatar), p.name);
    for (const [label, value] of [
      ["Launch mode", launch(p)], ["Locale", p.locale || "Automatic"],
      ["Last edit", new Date(p.updated_at).toLocaleDateString()], ["Storage", "This device"]
    ]) fields.append(node("dt", label), node("dd", value));
    detail.replaceChildren(heading, fields);
  }
  function render(data) {
    $("start").hidden = true;
    $("content").hidden = $("end").hidden = false;
    $("create").hidden = !data.write;
    $("total").textContent = data.count;
    const usage = $("usage"), summary = node("div");
    summary.append(node("span", data.plan || "Connected device"));
    if (typeof data.configured === "boolean") summary.append(node("small", data.configured ? "SDK configured" : "SDK setup needed"));
    usage.replaceChildren(summary);
    if (data.usage) {
      for (const [key, label] of [["browsers","Browsers"], ["contexts","Contexts"], ["starts","Starts · 15 min"]]) {
        const count = data.usage[key], max = data.usage["max_" + key];
        if (!max) continue;
        const group = node("div"), text = node("p", label), bar = node("progress");
        text.append(node("span", count + " / " + max));
        bar.max = max;
        bar.value = count;
        bar.setAttribute("aria-label", label);
        group.append(text, bar);
        usage.append(group);
      }
    }
    profiles = data.profiles;
    const list = $("list");
    list.replaceChildren();
    for (const p of profiles) {
      const row = node("button"), name = node("span");
      row.className = "row";
      row.dataset.id = p.id;
      name.append(avatar(p.avatar), node("b", p.name));
      row.append(name, node("span", launch(p)), node("span", p.locale || "Automatic"));
      row.onclick = () => select(p);
      list.append(row);
    }
    if (!profiles.length) list.append(node("p", query ? "No matching profiles." : "No saved profiles on this device."));
    select(profiles.find(p => p.id === selected?.id) || profiles[0]);
    $("range").textContent = data.count ? (offset + 1) + "–" + (offset + profiles.length) + " of " + data.count : "0 profiles";
    $("prev").disabled = offset === 0;
    $("next").disabled = offset + profiles.length >= data.count;
    $("synced").textContent = "Updated " + new Date().toLocaleTimeString([], {hour:"2-digit",minute:"2-digit"});
  }
  async function load(search = query, page = offset) {
    const data = await request("list", {search, offset: page});
    if (!access) return;
    query = search;
    offset = page;
    $("query").value = query;
    render(data);
  }
  function edit(profile) {
    if (busy) return;
    editing = profile;
    $("editor-title").textContent = profile ? "Edit profile" : "New profile";
    $("name").value = profile?.name || "";
    $("locale").value = profile?.locale || "";
    $("headless").checked = profile?.headless ?? true;
    $("avatars").replaceChildren();
    const pick = profile?.avatar || avatars[Math.floor(Math.random() * avatars.length)];
    for (const name of avatars) {
      const label = node("label"), choice = node("input");
      choice.type = "radio";
      choice.name = "avatar";
      choice.value = label.title = name;
      choice.checked = name === pick;
      choice.setAttribute("aria-label", name);
      label.append(choice, avatar(name));
      $("avatars").append(label);
    }
    $("form-error").hidden = true;
    $("editor").showModal();
  }
  $("create").onclick = () => edit();
  $("edit").onclick = () => edit(selected);
  $("cancel").onclick = () => $("editor").close();
  $("save").onsubmit = e => {
    e.preventDefault();
    const fields = {name: $("name").value.trim(), locale: $("locale").value.trim(),
      headless: $("headless").checked, avatar: new FormData(e.target).get("avatar")};
    run(async () => {
      if (editing) await request("edit", {...fields, id: editing.id, updated_at: editing.updated_at});
      else await request("create", fields);
      if (!access) return;
      $("editor").close();
      selected = editing;
      await load("", 0);
    });
  };
  $("search").onsubmit = e => { e.preventDefault(); run(() => load($("query").value, 0)); };
  $("query").onsearch = e => { if (!e.target.value) run(() => load("", 0)); };
  $("refresh").onclick = () => run(() => load());
  $("prev").onclick = () => run(() => load(query, offset - 100));
  $("next").onclick = () => run(() => load(query, offset + 100));
  $("end").onclick = () => {
    request("end").catch(() => {});
    closeView();
  };
  addEventListener("pagehide", closeView);
  if (!/^[a-f0-9]{64}$/.test(access)) return closeView();
  run(async () => {
    const data = await request("open");
    if (!access) return;
    access = data.session;
    avatars = data.avatars;
    expiry = Date.now() + 1000 * data.remaining;
    function tick() {
      const minutes = Math.ceil((expiry - Date.now()) / 60000);
      if (minutes <= 0) return closeView();
      $("time").textContent = minutes + " min left";
    }
    render(data);
    tick();
    timer = setInterval(tick, 1000);
  });
})();
