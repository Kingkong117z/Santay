const BRIDGE = "http://127.0.0.1:47831";
const HEADERS = { "X-Santay-Bridge": "1" };

const connEl = document.getElementById("conn");
const statusEl = document.getElementById("status");
const btns = ["sendAll", "sendR34", "sendPixiv"].map((id) => document.getElementById(id));

function setStatus(text) {
  statusEl.textContent = text;
}

function setBusy(busy) {
  btns.forEach((b) => { b.disabled = busy; });
}

async function checkSantay() {
  try {
    const res = await fetch(`${BRIDGE}/ping`, { headers: HEADERS });
    const data = await res.json();
    if (res.ok && data.ok) {
      connEl.textContent = `Terhubung v${data.version}`;
      connEl.className = "badge ok";
      return true;
    }
  } catch {}
  connEl.textContent = "Offline";
  connEl.className = "badge off";
  return false;
}

async function postSync(payload) {
  const res = await fetch(`${BRIDGE}/sync`, {
    method: "POST",
    headers: { ...HEADERS, "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  const data = await res.json();
  if (!res.ok || !data.ok) {
    throw new Error(data.error || `HTTP ${res.status}`);
  }
  return data.message || "Berhasil dikirim.";
}

async function sendRule34() {
  const cookies = await chrome.cookies.getAll({ url: "https://rule34.xxx/" });
  const keep = ["cf_clearance", "user_id", "pass_hash"];
  const cookieHeader = cookies
    .filter((c) => keep.includes(c.name) && c.value)
    .map((c) => `${c.name}=${c.value}`)
    .join("; ");

  const resp = await fetch("https://rule34.xxx/index.php?page=account&s=options", {
    credentials: "include",
  });
  if (!resp.ok) {
    throw new Error(`Rule34 HTTP ${resp.status}. Klik 'Buka Key' lalu coba lagi.`);
  }
  const html = (await resp.text()).replace(/&amp;/g, "&");
  const akMatch = html.match(/api_key=([a-zA-Z0-9_-]{16,})/);
  const uidMatch = html.match(/user_id=(\d+)/);
  const uidCookie = (cookies.find((c) => c.name === "user_id") || {}).value || "";
  const userId = uidMatch ? uidMatch[1] : (/^\d+$/.test(uidCookie) ? uidCookie : "");

  if (!akMatch || !userId) {
    throw new Error("API Key belum ketemu. Klik 'Buka Key', login / klik Generate, lalu Kirim lagi.");
  }

  return postSync({
    site: "rule34",
    rule34_user_id: userId,
    rule34_api_key: akMatch[1],
    cookie_header: cookieHeader,
    user_agent: navigator.userAgent,
  });
}

async function sendPixiv() {
  const cookies = await chrome.cookies.getAll({ url: "https://www.pixiv.net/" });
  const sess = cookies.find((c) => c.name === "PHPSESSID" && c.value);
  if (!sess) {
    throw new Error("PHPSESSID belum ada. Buka & login Pixiv di Edge dulu.");
  }
  if (!/^\d+_/.test(sess.value)) {
    throw new Error("Sesi Pixiv tampak belum login (masih guest). Login dulu di Edge.");
  }
  const pairs = [`PHPSESSID=${sess.value}`];
  const cf = cookies.find((c) => c.name === "cf_clearance" && c.value);
  if (cf) pairs.push(`cf_clearance=${cf.value}`);

  return postSync({
    site: "pixiv",
    cookie_header: pairs.join("; "),
    user_agent: navigator.userAgent,
  });
}

async function run(tasks) {
  setBusy(true);
  try {
    const alive = await checkSantay();
    if (!alive) {
      setStatus("Santay belum berjalan. Buka Santay.exe (v0.4.1+) dulu lalu klik lagi.");
      return;
    }
    const notes = [];
    for (const [label, fn] of tasks) {
      try {
        notes.push(`${label}: ${await fn()}`);
      } catch (err) {
        notes.push(`${label}: Gagal — ${err.message}`);
      }
    }
    setStatus(notes.join("\n"));
  } finally {
    setBusy(false);
  }
}

document.getElementById("sendAll").addEventListener("click", () => run([
  ["Rule34", sendRule34],
  ["Pixiv", sendPixiv],
]));
document.getElementById("sendR34").addEventListener("click", () => run([["Rule34", sendRule34]]));
document.getElementById("sendPixiv").addEventListener("click", () => run([["Pixiv", sendPixiv]]));
document.getElementById("openR34").addEventListener("click", () => {
  chrome.tabs.create({ url: "https://rule34.xxx/index.php?page=account&s=options" });
});
document.getElementById("openPixiv").addEventListener("click", () => {
  chrome.tabs.create({ url: "https://www.pixiv.net/" });
});

checkSantay();
