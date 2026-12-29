const $ = selector => document.querySelector(selector);
const $$ = selector => document.querySelectorAll(selector);
const dialog = $("dialog");
const form = $("form");
const fields = form.elements;
const filter = $("input[type=search]");
const display = { wayland: "Wayland", x11: "X11", headless: "Headless" };
const tabs = ["apps", "settings", "logs"];
let catalog;
let box;
let revision = 0;
let busy = false;
let polling = false;
let timer;

function session() {
  const key = location.hash.slice(1);
  if (/^[0-9a-f-]{36}$/.test(key)) {
    sessionStorage.setItem("key", key);
    history.replaceState(null, "", location.pathname);
    return key;
  }
  return sessionStorage.getItem("key");
}

const key = session();

async function api(action, params = {}) {
  if (!key) throw new Error("Open the full private link printed by boxers web.");
  const response = await fetch("/api", {
    method: "POST",
    headers: { "Content-Type": "application/json", Authorization: "Bearer " + key },
    body: JSON.stringify({ action, ...params }),
  }).catch(() => {
    throw new Error("Connection lost. Start boxers web and open the new private link.");
  });
  const data = await response.json();
  if (!response.ok) throw new Error(data.error);
  return data;
}

function element(tag, text, style) {
  const node = document.createElement(tag);
  if (text) node.textContent = text;
  if (style) node.className = style;
  return node;
}

function icon(id) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("viewBox", "0 0 24 24");
  const use = document.createElementNS(ns, "use");
  use.setAttribute("href", "#" + id);
  svg.append(use);
  return svg;
}

for (const item of $$("[data-icon]")) item.prepend(icon(item.dataset.icon));

function notify(message) {
  clearTimeout(timer);
  $("#notice").textContent = message;
  $("#notice").hidden = false;
  timer = setTimeout(() => $("#notice").hidden = true, 3500);
}

function current(link, selected) {
  if (selected) link.setAttribute("aria-current", "page");
  else link.removeAttribute("aria-current");
}

function route() {
  const [page, id, tab] = location.hash.slice(1).split("/");
  return {
    page: ["runtimes", "diagnostics"].includes(page) ? page : "boxes",
    id,
    tab: tabs.includes(tab) ? tab : "apps",
  };
}

function runner(item) {
  return item.runner === "wine" ? "Wine" : item.version;
}

function search() {
  const term = filter.value.toLowerCase().trim();
  let matches = 0;
  for (const link of $("#boxList").children) {
    link.hidden = !link.textContent.toLowerCase().includes(term);
    if (!link.hidden) matches++;
  }
  $("#noMatch").hidden = matches > 0;
  $("#count").textContent = term ? matches + " of " + catalog.boxes.length : catalog.boxes.length;
}

function directory(tab) {
  const focused = document.activeElement;
  const links = catalog.boxes.map(item => {
    const link = element("a");
    link.href = "#boxes/" + item.id + "/" + tab;
    current(link, item === box);
    const mark = element("span", "", "mark " + item.runner);
    mark.append(icon("cube"));
    const name = element("span", item.name);
    name.translate = false;
    name.append(element("small", runner(item)));
    link.append(mark, name);
    if (item.pids.length) {
      const dot = element("span", "", "status online");
      dot.setAttribute("aria-label", "Running");
      dot.title = "Running";
      link.append(dot);
    }
    return link;
  });
  $("#boxList").replaceChildren(...links);
  search();
  links.find(link => link.href === focused?.href)?.focus({ preventScroll: true });
}

function row(title, detail, status, style = "") {
  const item = element("li");
  const text = element("div", title);
  if (detail) text.append(element("small", detail));
  item.append(text);
  if (status) item.append(element("span", status, "result " + style));
  return item;
}

function shortcuts() {
  $('[data-action="add"]').disabled = !box.apps;
  $("#noApps").hidden = box.apps?.length > 0;
  $("#noApps").textContent = box.apps
    ? "Save a shortcut to launch an app from this box."
    : "Cannot load shortcuts. Check apps.toml in the box directory.";
  if (!box.apps) return $("#shortcuts").replaceChildren();
  const items = box.apps.map(app => {
    const item = row(app.name, app.path);
    const warnings = [];
    if (app.network) warnings.push("Host network");
    if (app.backend === "x11") warnings.push("X11");
    if (app.adjacent) warnings.push("Shares the entire installer folder");
    if (warnings.length) item.firstChild.append(element("small", warnings.join(" · "), "warn"));
    const mark = element("span", "", "mark");
    mark.append(icon("window"));
    item.prepend(mark);
    const play = element("button", "Launch");
    play.prepend(icon("play"));
    play.setAttribute("aria-label", "Launch " + app.name);
    play.onclick = () => launch(play, { app: app.name });
    const remove = element("button", "", "icon danger");
    remove.append(icon("trash"));
    remove.setAttribute("aria-label", "Remove " + app.name);
    remove.onclick = () => edit("remove", app.name);
    item.append(play, remove);
    return item;
  });
  $("#shortcuts").replaceChildren(...items);
}

function settings() {
  const rows = [
    ["Runner", runner(box)], ["Display", display[box.backend]],
    ["Network", box.network ? "Host network" : "Offline"],
    ["Audio", box.audio ? "Enabled" : "Disabled"],
    ["GPU acceleration", box.gpu ? "Enabled" : "Disabled"],
    ["Box directory", box.root],
  ];
  $("#values").replaceChildren(...rows.flatMap(([label, value]) => [element("dt", label), element("dd", value)]));
  const mounts = box.mounts.map(m => row(m.destination, m.source, m.access === "read-only" ? "Read only" : "Writable"));
  $("#mounts").replaceChildren(...(mounts.length ? mounts : [row("No shared paths")]));
}

async function logs(rev, quiet) {
  const events = $("#events");
  if (!quiet) events.textContent = "Loading events…";
  const lines = await api("logs", { id: box.id });
  if (rev !== revision) return;
  const text = lines.map(line => line.replace(/^(\d+) /, (_, t) =>
    new Date(Number(t) * 1000).toLocaleString() + "  ")).join("\n") || "No launches recorded yet.";
  if (events.textContent !== text) events.textContent = text;
}

async function library(tab, rev) {
  directory(tab);
  const running = box.pids.length > 0;
  $("#boxName").textContent = box.name;
  $("#meta").textContent = [runner(box), display[box.backend], box.network ? "Host network" : "Offline"].join("  ·  ");
  $("#state").textContent = running ? "Running" : "Stopped";
  $("#state").classList.toggle("online", running);
  $('[data-action="stop"]').hidden = !running;
  for (const action of ["clone", "destroy"]) {
    const button = $('[data-action="' + action + '"]');
    button.disabled = running;
    button.title = running ? "Stop the box first" : "";
  }
  $("#testBox").href = "#diagnostics/" + box.id;
  for (const name of tabs) {
    $("#" + name).hidden = name !== tab;
    const link = $("#" + name + "Link");
    link.href = "#boxes/" + box.id + "/" + name;
    current(link, name === tab);
  }
  if (tab === "apps") shortcuts();
  if (tab === "settings") settings();
  if (tab === "logs") await logs(rev, false);
}

async function runtimes(rev) {
  $("#programs").replaceChildren(row("Looking for runners…"));
  $("#versions").replaceChildren();
  const data = await api("runtimes");
  if (rev !== revision) return;
  $("#programs").replaceChildren(...[["Wine", data.wine], ["UMU", data.umu]].map(([name, path]) =>
    row(name, path, path ? "Installed" : "Missing", path ? "ok" : "warn")));
  const versions = data.proton.map(rt => row(rt.version, rt.path, rt.managed ? "Managed" : "External"));
  $("#versions").replaceChildren(...(versions.length ? versions : [row("No Proton installations found")]));
}

async function diagnostics(id, rev) {
  const scope = $("#scope");
  scope.replaceChildren(new Option("System", ""), ...catalog.boxes.map(b => new Option(b.name, b.id)));
  scope.value = id || "";
  $("#checks").replaceChildren();
  $("#checkSummary").textContent = "Checking your system…";
  const checks = await api("doctor", { id: scope.value || null });
  if (rev !== revision) return;
  const errors = checks.filter(c => !c.ok && c.required).length;
  $("#checkSummary").textContent = errors
    ? errors + (errors === 1 ? " required check failed" : " required checks failed")
    : "All required checks passed";
  $("#checks").replaceChildren(...checks.map(c =>
    row(c.name, c.detail, c.ok ? "Passed" : c.required ? "Failed" : "Optional", c.ok ? "ok" : c.required ? "danger" : "warn")));
}

async function refresh(quiet = false) {
  const rev = ++revision;
  const { page, id, tab } = route();
  const refresh = $("#refresh");
  const connection = $("#connection");
  if (!quiet) refresh.setAttribute("aria-busy", "true");
  try {
    const next = await api("list");
    if (rev !== revision) return;
    if (quiet && connection.classList.contains("online") && JSON.stringify(next) === JSON.stringify(catalog)) {
      if (page === "boxes" && box && tab === "logs") await logs(rev, true);
      return;
    }
    catalog = next;
    const selected = page === "boxes" ? id : box?.id;
    box = catalog.boxes.find(item => item.id === selected) || catalog.boxes[0];
    const link = $("header nav a");
    if (page === "boxes" || !box) {
      link.hash = box ? "boxes/" + box.id + "/" + tab : "boxes";
      if (page === "boxes" && location.hash !== link.hash) history.replaceState(null, "", link.hash);
    }
    $("#version").textContent = "Boxers v" + catalog.version;
    $("#host").textContent = location.host;
    connection.textContent = "Local session";
    connection.classList.add("online");
    $("#failure").hidden = true;
    const view = page === "boxes" ? box ? "library" : "empty" : page;
    for (const item of ["library", "empty", "runtimes", "diagnostics"]) {
      $("#" + item).hidden = item !== view;
    }
    for (const item of $$("header nav a")) current(item, item.hash.split("/")[0] === "#" + page);
    document.title = (view === "library" ? box.name : $("header nav [aria-current]").textContent) + " · Boxers";
    if (view === "library") await library(tab, rev);
    if (view === "runtimes") await runtimes(rev);
    if (view === "diagnostics") await diagnostics(id, rev);
  } catch (error) {
    if (rev !== revision) return;
    connection.textContent = "Unavailable";
    connection.classList.remove("online");
    $("#failure").textContent = error.message;
    $("#failure").hidden = false;
  } finally {
    if (rev === revision) {
      $("#waiting").hidden = true;
      refresh.removeAttribute("aria-busy");
    }
  }
}

async function submit(button, action, params, message) {
  if (busy) return;
  busy = true;
  revision++;
  $("#refresh").removeAttribute("aria-busy");
  $("#formError").hidden = true;
  $("#failure").hidden = true;
  button.disabled = true;
  button.setAttribute("aria-busy", "true");
  try {
    const result = await api(action, params);
    if (dialog.open) dialog.close();
    if (result?.id || action === "destroy") {
      filter.value = "";
      history.replaceState(null, "", result?.id ? "#boxes/" + result.id : "#boxes");
    }
    notify(message);
    await refresh();
    if (document.activeElement === document.body || document.activeElement.closest("[hidden]")) {
      $("#main").focus({ preventScroll: true });
    }
  } catch (error) {
    const warning = dialog.open ? $("#formError") : $("#failure");
    warning.textContent = error.message;
    warning.hidden = false;
    warning.scrollIntoView({ block: "nearest" });
  } finally {
    button.disabled = false;
    button.removeAttribute("aria-busy");
    busy = false;
  }
}

function launch(button, target) {
  submit(button, "launch", { id: box.id, target }, "Sandbox started");
}

function updateForm() {
  $("#protonField").hidden = fields.runner.value !== "proton";
  $("#x11Help").hidden = fields.backend.value !== "x11";
}

function edit(action, app) {
  if (busy || dialog.open) return;
  revision++;
  $("#refresh").removeAttribute("aria-busy");
  const selected = box;
  const name = selected?.name;
  const actions = {
    create: ["New box", "Create box", "Box created", "", "name", "runner"],
    rename: ["Rename box", "Rename", "Box renamed", "", "name"],
    clone: ["Clone box", "Clone box", "Box cloned", "Copy the files, settings, and shortcuts from “" + name + "”.", "name"],
    destroy: ["Delete “" + name + "”?", "Delete box", "Box deleted", "This permanently deletes the box, its files, and its shortcuts.", "confirm"],
    settings: ["Edit settings", "Save changes", "Settings saved", "Changes apply to future launches of “" + name + "”.", "settings"],
    run: ["Run a file", "Run file", "Sandbox started", "Launch an executable or MSI in “" + name + "”.", "path"],
    add: ["Add shortcut", "Add shortcut", "Shortcut saved", "Save a launcher in “" + name + "”.", "name", "path"],
    remove: ["Remove “" + app + "”?", "Remove shortcut", "Shortcut removed", "The application files will stay in “" + name + "”."],
    stop: ["Stop “" + name + "”?", "Stop box", "Box stopped", "This closes all running apps in the box. Save your work first."],
  };
  const [title, label, success, message, ...groups] = actions[action];
  form.reset();
  $("#title").textContent = title;
  $("#message").textContent = message;
  $("#message").hidden = !message;
  $("#submit").textContent = label;
  $("#submit").classList.toggle("delete", ["destroy", "remove", "stop"].includes(action));
  $("#nameLabel").textContent = action === "add" ? "Shortcut name" : "Box name";
  $("#formError").hidden = true;
  for (const group of $$("fieldset")) {
    group.hidden = group.disabled = !groups.includes(group.id.replace("Field", ""));
  }
  if (action === "rename") fields.name.value = name;
  if (action === "create") {
    fields.runner.value = catalog.runner;
    fields.proton.placeholder = catalog.proton;
    api("runtimes").then(data => {
      $("#installed").replaceChildren(...data.proton.map(rt => new Option(rt.version, rt.version)));
    }).catch(() => $("#installed").replaceChildren());
  }
  if (action === "settings") {
    fields.backend.value = selected.backend;
    for (const key of ["network", "audio", "gpu"]) fields[key].checked = selected[key];
  }
  updateForm();
  form.onsubmit = event => {
    event.preventDefault();
    const params = action === "create" ? {} : { id: selected.id };
    if (groups.includes("name")) params.name = fields.name.value;
    if (action === "create") {
      params.runner = fields.runner.value;
      if (params.runner === "proton" && fields.proton.value) params.proton = fields.proton.value;
    }
    if (action === "destroy") params.confirm = fields.confirm.value;
    if (action === "remove") Object.assign(params, { app, confirm: true });
    if (action === "settings") {
      for (const key of ["network", "audio", "gpu", "backend"]) {
        const value = key === "backend" ? fields[key].value : fields[key].checked;
        if (value !== selected[key]) params[key] = value;
      }
    }
    if (action === "run") params.target = { program: fields.path.value };
    if (action === "add") params.path = fields.path.value;
    submit($("#submit"), action === "run" ? "launch" : action, params, success);
  };
  dialog.showModal();
  (form.querySelector("fieldset:not([hidden]) :is(input,select)") || $("#cancel")).focus();
}

function toggleMenu(open) {
  $("#choices").hidden = !open;
  $("#options").setAttribute("aria-expanded", String(open));
}

$("#options").onclick = () => toggleMenu($("#choices").hidden);
document.addEventListener("click", event => {
  if (!event.target.closest("#options")) toggleMenu(false);
});
document.addEventListener("keydown", event => {
  if (event.key === "Escape" && !$("#choices").hidden) {
    toggleMenu(false);
    $("#options").focus();
  }
});
$(".menu").onfocusout = event => {
  if (!event.currentTarget.contains(event.relatedTarget)) toggleMenu(false);
};
for (const button of $$("[data-action]")) {
  button.onclick = () => {
    if (button.closest("#choices")) $("#options").focus();
    edit(button.dataset.action);
  };
}
for (const button of $$("[data-tool]")) button.onclick = () => launch(button, button.dataset.tool);
$("#cancel").onclick = $("#closeDialog").onclick = () => {
  if (!busy) dialog.close();
};
dialog.oncancel = event => {
  if (busy) event.preventDefault();
};
form.onchange = updateForm;
filter.oninput = search;
$("#scope").onchange = event => location.hash = "diagnostics/" + event.target.value;
$("#refresh").onclick = () => refresh();
$(".skip").onclick = event => {
  event.preventDefault();
  $("#main").focus();
};
window.onhashchange = () => {
  if (dialog.open && !busy) dialog.close();
  refresh();
};
refresh();
setInterval(async () => {
  if (!key || document.hidden || dialog.open || busy || polling || $("#refresh").hasAttribute("aria-busy")) return;
  polling = true;
  await refresh(true);
  polling = false;
}, 5000);
