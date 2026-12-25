// Deterministic data for the dashboard apps (React and Vue use the same).
function lcg(seed) {
  let s = seed >>> 0;
  return () => {
    s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
    return s / 4294967296;
  };
}

const FIRST = ["Ada", "Ben", "Chloe", "Dmitri", "Elif", "Farah", "Goran", "Hana", "Ivo", "Jun", "Kira", "Lena", "Mateo", "Nia", "Omar", "Priya", "Quinn", "Rosa", "Sven", "Tariq", "Uma", "Vera", "Wei", "Yara", "Zoe"];
const LAST = ["Andersen", "Brooks", "Chen", "Duarte", "Eriksen", "Fischer", "Garcia", "Haddad", "Ito", "Jansen", "Kowalski", "Lopez", "Moreau", "Nakamura", "Okafor", "Petrov", "Rossi", "Silva", "Tanaka", "Ueda", "Vogel", "Weber"];
const REGIONS = ["North", "South", "East", "West", "Central", "Overseas"];
const STATUSES = ["active", "pending", "closed", "overdue"];
const PRODUCTS = ["Starter", "Team", "Business", "Enterprise", "Add-on"];
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

export function makeRows(n, seed) {
  const r = lcg(seed);
  const rows = [];
  for (let i = 0; i < n; i++) {
    const first = FIRST[Math.floor(r() * FIRST.length)];
    const last = LAST[Math.floor(r() * LAST.length)];
    rows.push({
      id: 1000 + i,
      name: first + " " + last,
      email: (first + "." + last).toLowerCase() + "@example.com",
      region: REGIONS[Math.floor(r() * REGIONS.length)],
      status: STATUSES[Math.floor(r() * STATUSES.length)],
      product: PRODUCTS[Math.floor(r() * PRODUCTS.length)],
      amount: Math.round(r() * 250000) / 100,
      change: Math.round((r() - 0.45) * 4000) / 100,
      day: 1 + Math.floor(r() * 365),
      seats: 1 + Math.floor(r() * 120),
    });
  }
  return rows;
}

export function makeSeries(n, seed) {
  const r = lcg(seed);
  const out = [];
  let v = 50;
  for (let i = 0; i < n; i++) {
    v = Math.max(5, Math.min(95, v + (r() - 0.5) * 18));
    out.push(Math.round(v * 10) / 10);
  }
  return out;
}

export function makeActivity(n, seed) {
  const r = lcg(seed);
  const kinds = ["comment", "upload", "payment", "signup", "alert", "deploy"];
  const out = [];
  for (let i = 0; i < n; i++) {
    out.push({
      id: "a" + i,
      kind: kinds[Math.floor(r() * kinds.length)],
      who: FIRST[Math.floor(r() * FIRST.length)],
      minutes: Math.floor(r() * 600),
      unread: r() < 0.35,
      priority: r() < 0.2 ? "high" : r() < 0.5 ? "normal" : "low",
    });
  }
  return out;
}

export function formatMoney(v) {
  const neg = v < 0;
  const fixed = Math.abs(v).toFixed(2);
  const dot = fixed.indexOf(".");
  let int = fixed.slice(0, dot);
  let out = "";
  while (int.length > 3) {
    out = "," + int.slice(-3) + out;
    int = int.slice(0, -3);
  }
  return (neg ? "-$" : "$") + int + out + fixed.slice(dot);
}

export function formatPercent(v) {
  return (v > 0 ? "+" : "") + v.toFixed(1) + "%";
}

export function formatDay(day) {
  let m = 0;
  const lens = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
  let d = day;
  while (d > lens[m]) {
    d -= lens[m];
    m++;
  }
  return MONTHS[m] + " " + d + ", 2026";
}

export function formatAgo(min) {
  if (min < 1) return "just now";
  if (min < 60) return min + " min ago";
  const h = Math.floor(min / 60);
  return h + (h === 1 ? " hour ago" : " hours ago");
}

export function sparkPoints(series, w, h) {
  const step = w / (series.length - 1);
  return series.map((v, i) => (i * step).toFixed(1) + "," + (h - (v / 100) * h).toFixed(1)).join(" ");
}

export const NAV = [
  { id: "overview", label: "Overview", icon: "M3 12l9-9 9 9M5 10v10h14V10" },
  { id: "orders", label: "Orders", icon: "M6 6h15l-1.5 9h-12zM6 6L5 3H2" },
  { id: "customers", label: "Customers", icon: "M16 7a4 4 0 11-8 0 4 4 0 018 0zM4 21v-2a6 6 0 0116 0v2" },
  { id: "products", label: "Products", icon: "M20 7l-8-4-8 4 8 4 8-4zM4 7v10l8 4 8-4V7" },
  { id: "invoices", label: "Invoices", icon: "M7 3h10v18l-5-3-5 3z" },
  { id: "reports", label: "Reports", icon: "M4 20V10M10 20V4M16 20v-7M22 20H2" },
  { id: "messages", label: "Messages", icon: "M4 4h16v12H5.2L4 17.2z" },
  { id: "calendar", label: "Calendar", icon: "M4 5h16v16H4zM4 9h16M8 3v4M16 3v4" },
  { id: "team", label: "Team", icon: "M9 7a3 3 0 11-6 0 3 3 0 016 0zM21 7a3 3 0 11-6 0" },
  { id: "integrations", label: "Integrations", icon: "M8 3v6M16 3v6M5 9h14v4a7 7 0 01-14 0z" },
  { id: "settings", label: "Settings", icon: "M12 15a3 3 0 100-6 3 3 0 000 6z" },
  { id: "help", label: "Help", icon: "M12 22a10 10 0 110-20 10 10 0 010 20zM12 17h.01" },
];

export const KPIS = [
  { id: "revenue", label: "Revenue", value: 1284530.25, delta: 12.4, seed: 11 },
  { id: "orders", label: "Orders", value: 8421, delta: -3.1, seed: 12 },
  { id: "customers", label: "Active customers", value: 3127, delta: 5.7, seed: 13 },
  { id: "churn", label: "Churn", value: 2.3, delta: -0.4, seed: 14 },
  { id: "arpu", label: "ARPU", value: 152.75, delta: 1.9, seed: 15 },
  { id: "nps", label: "NPS", value: 61, delta: 4.0, seed: 16 },
];

export const STATUS_LABEL = { active: "Active", pending: "Pending", closed: "Closed", overdue: "Overdue" };
export const ALL_STATUSES = STATUSES;
export const ALL_REGIONS = REGIONS;

// The view states of the two phases: mount shows all rows sorted by id; update hides closed rows,
// sorts by amount and switches the tab.
export const INITIAL_VIEW = { tab: "overview", status: "all", sort: "id", query: "" };
export const UPDATED_VIEW = { tab: "orders", status: "open", sort: "amount", query: "" };

export function selectRows(rows, view) {
  let out = rows;
  if (view.status === "open") out = out.filter((r) => r.status !== "closed");
  else if (view.status !== "all") out = out.filter((r) => r.status === view.status);
  if (view.query) {
    const q = view.query.toLowerCase();
    out = out.filter((r) => r.name.toLowerCase().includes(q) || r.email.includes(q));
  }
  if (view.sort === "amount") out = out.slice().sort((a, b) => b.amount - a.amount || a.id - b.id);
  else if (view.sort === "name") out = out.slice().sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : a.id - b.id));
  return out;
}
