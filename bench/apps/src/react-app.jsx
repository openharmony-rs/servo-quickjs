import { createContext, memo, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useReducer, useRef, useState } from "react";
import {
  ALL_REGIONS,
  ALL_STATUSES,
  INITIAL_VIEW,
  KPIS,
  NAV,
  STATUS_LABEL,
  formatAgo,
  formatDay,
  formatMoney,
  formatPercent,
  makeActivity,
  makeRows,
  makeSeries,
  selectRows,
  sparkPoints,
} from "./data.js";

const ThemeContext = createContext({ mode: "light", accent: "indigo" });
const StoreContext = createContext(null);

const ROWS = makeRows(56, 42);
const ACTIVITY = makeActivity(12, 7);

function viewReducer(state, action) {
  switch (action.type) {
    case "set":
      return { ...state, ...action.view };
    case "tab":
      return { ...state, tab: action.tab };
    case "query":
      return { ...state, query: action.query };
    case "status":
      return { ...state, status: action.status };
    default:
      return state;
  }
}

function Icon({ d, size = 18, className }) {
  return (
    <svg className={className} width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d={d} />
    </svg>
  );
}

function Badge({ tone, children }) {
  const theme = useContext(ThemeContext);
  return <span className={"badge badge-" + tone + " badge-" + theme.mode}>{children}</span>;
}

const NavItem = memo(function NavItem({ item, active, count, onSelect }) {
  return (
    <li className={active ? "nav-item nav-item-active" : "nav-item"}>
      <a href={"#" + item.id} onClick={() => onSelect(item.id)} aria-current={active ? "page" : undefined}>
        <Icon d={item.icon} className="nav-icon" />
        <span className="nav-label">{item.label}</span>
        {count > 0 && <span className="nav-count">{count}</span>}
      </a>
    </li>
  );
});

function Sidebar({ current, onSelect, collapsed }) {
  const counts = useMemo(() => {
    const c = {};
    for (const item of NAV) c[item.id] = item.id === "orders" ? 12 : item.id === "messages" ? 3 : 0;
    return c;
  }, []);
  return (
    <aside className={collapsed ? "sidebar sidebar-collapsed" : "sidebar"}>
      <div className="brand">
        <Icon d="M12 2l9 5v10l-9 5-9-5V7z" size={24} />
        {!collapsed && <span className="brand-name">Northwind Ops</span>}
      </div>
      <nav>
        <ul className="nav-list">
          {NAV.map((item) => (
            <NavItem key={item.id} item={item} active={item.id === current} count={counts[item.id]} onSelect={onSelect} />
          ))}
        </ul>
      </nav>
      <div className="sidebar-footer">
        <div className="plan">
          <strong>Business plan</strong>
          <p>42 of 50 seats used</p>
          <div className="progress">
            <div className="progress-bar" style={{ width: "84%" }} />
          </div>
        </div>
      </div>
    </aside>
  );
}

function Header({ query, onQuery, unread }) {
  const theme = useContext(ThemeContext);
  return (
    <header className={"topbar topbar-" + theme.mode}>
      <div className="search">
        <Icon d="M11 19a8 8 0 100-16 8 8 0 000 16zM21 21l-4.3-4.3" />
        <input type="search" placeholder="Search customers, orders…" value={query} onChange={(e) => onQuery(e.target.value)} aria-label="Search" />
      </div>
      <div className="topbar-actions">
        <button type="button" className="icon-button" aria-label="Notifications">
          <Icon d="M18 8a6 6 0 10-12 0c0 7-3 9-3 9h18s-3-2-3-9" />
          {unread > 0 && <span className="dot">{unread}</span>}
        </button>
        <button type="button" className="icon-button" aria-label="Help">
          <Icon d={NAV[11].icon} />
        </button>
        <div className="user">
          <span className="avatar" style={{ backgroundColor: "#6366f1" }}>
            JD
          </span>
          <div className="user-meta">
            <span className="user-name">Jordan Doe</span>
            <span className="user-role">Administrator</span>
          </div>
        </div>
      </div>
    </header>
  );
}

const KpiCard = memo(function KpiCard({ kpi }) {
  const series = useMemo(() => makeSeries(24, kpi.seed), [kpi.seed]);
  const value = kpi.id === "revenue" || kpi.id === "arpu" ? formatMoney(kpi.value) : kpi.id === "churn" ? kpi.value.toFixed(1) + "%" : String(kpi.value);
  const up = kpi.delta >= 0;
  return (
    <div className="card kpi">
      <div className="kpi-head">
        <span className="kpi-label">{kpi.label}</span>
        <Badge tone={up ? "up" : "down"}>{formatPercent(kpi.delta)}</Badge>
      </div>
      <div className="kpi-value">{value}</div>
      <svg className="spark" width="120" height="32" viewBox="0 0 120 32">
        <polyline points={sparkPoints(series, 120, 32)} fill="none" stroke={up ? "#16a34a" : "#dc2626"} strokeWidth="1.5" />
      </svg>
      <div className="kpi-foot">
        <span>vs. last month</span>
        <span className={up ? "trend-up" : "trend-down"}>{up ? "▲" : "▼"}</span>
      </div>
    </div>
  );
});

const Row = memo(function Row({ row, selected, onToggle }) {
  const tone = row.status === "active" ? "green" : row.status === "pending" ? "amber" : row.status === "overdue" ? "red" : "gray";
  return (
    <tr className={selected ? "row row-selected" : "row"}>
      <td className="cell-check">
        <input type="checkbox" checked={selected} onChange={() => onToggle(row.id)} aria-label={"Select " + row.name} />
      </td>
      <td className="cell-id">#{row.id}</td>
      <td className="cell-name" title={row.email}>
        {row.name}
      </td>
      <td>{row.region}</td>
      <td>
        <Badge tone={tone}>{STATUS_LABEL[row.status]}</Badge>
      </td>
      <td className="num">{formatMoney(row.amount)}</td>
      <td className={row.change >= 0 ? "num pos" : "num neg"}>{formatPercent(row.change)}</td>
      <td>{formatDay(row.day)}</td>
      <td className="actions">
        {row.status === "overdue" && (
          <button type="button" className="link danger">
            Remind
          </button>
        )}
      </td>
    </tr>
  );
});

function OrdersTable({ rows }) {
  const [selected, setSelected] = useState(() => new Set([1003, 1010]));
  const onToggle = useCallback((id) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);
  const total = useMemo(() => rows.reduce((s, r) => s + r.amount, 0), [rows]);
  return (
    <div className="card table-card">
      <div className="table-head">
        <h2>Orders</h2>
        <span className="muted">
          {rows.length} orders · {formatMoney(total)}
        </span>
      </div>
      <table className="table">
        <thead>
          <tr>
            <th />
            <th>ID</th>
            <th>Customer</th>
            <th>Region</th>
            <th>Status</th>
            <th className="num">Amount</th>
            <th className="num">Change</th>
            <th>Date</th>
            <th />
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <Row key={row.id} row={row} selected={selected.has(row.id)} onToggle={onToggle} />
          ))}
        </tbody>
      </table>
    </div>
  );
}

function ActivityFeed({ items }) {
  return (
    <div className="card activity">
      <h2>Recent activity</h2>
      <ul>
        {items.map((a) => (
          <li key={a.id} className={a.unread ? "activity-item unread" : "activity-item"}>
            <span className={"activity-kind kind-" + a.kind}>{a.kind}</span>
            <span className="activity-text">
              <strong>{a.who}</strong> {a.kind === "payment" ? "made a payment" : a.kind === "signup" ? "signed up" : a.kind === "alert" ? "triggered an alert" : "posted an update"}
            </span>
            <span className="activity-time">{formatAgo(a.minutes)}</span>
            {a.priority === "high" && <Badge tone="red">High</Badge>}
            {a.unread && <span className="unread-dot" aria-label="unread" />}
          </li>
        ))}
      </ul>
    </div>
  );
}

function FilterForm({ view, dispatch }) {
  const [form, setForm] = useState({ owner: "Jordan Doe", region: "North", notify: true, limit: 25, note: "" });
  const update = (key) => (e) => {
    const v = e.target.type === "checkbox" ? e.target.checked : e.target.value;
    setForm((f) => ({ ...f, [key]: v }));
  };
  return (
    <form className="card filters" onSubmit={(e) => e.preventDefault()}>
      <h2>Filters</h2>
      <label>
        Status
        <select value={view.status} onChange={(e) => dispatch({ type: "status", status: e.target.value })}>
          <option value="all">All</option>
          <option value="open">Open</option>
          {ALL_STATUSES.map((s) => (
            <option key={s} value={s}>
              {STATUS_LABEL[s]}
            </option>
          ))}
        </select>
      </label>
      <label>
        Region
        <select value={form.region} onChange={update("region")}>
          {ALL_REGIONS.map((r) => (
            <option key={r} value={r}>
              {r}
            </option>
          ))}
        </select>
      </label>
      <label>
        Owner
        <input type="text" value={form.owner} onChange={update("owner")} />
      </label>
      <label>
        Page size
        <input type="number" min="5" max="100" value={form.limit} onChange={update("limit")} />
      </label>
      <label className="inline">
        <input type="checkbox" checked={form.notify} onChange={update("notify")} />
        Email me a summary
      </label>
      <textarea value={form.note} onChange={update("note")} placeholder="Notes" rows={3} />
      <div className="form-actions">
        <button type="submit" className="primary">
          Apply
        </button>
        <button type="button" onClick={() => dispatch({ type: "set", view: INITIAL_VIEW })}>
          Reset
        </button>
      </div>
    </form>
  );
}

function Tabs({ tab, onTab }) {
  const tabs = [
    ["overview", "Overview"],
    ["orders", "Orders"],
    ["settings", "Settings"],
  ];
  return (
    <div className="tabs" role="tablist">
      {tabs.map(([id, label]) => (
        <button key={id} type="button" role="tab" aria-selected={tab === id} className={tab === id ? "tab tab-active" : "tab"} onClick={() => onTab(id)}>
          {label}
        </button>
      ))}
    </div>
  );
}

function TabPanel({ tab, rows }) {
  if (tab === "overview") {
    const byRegion = {};
    for (const r of rows) byRegion[r.region] = (byRegion[r.region] || 0) + r.amount;
    return (
      <div className="panel">
        <h3>Revenue by region</h3>
        <ul className="bars">
          {Object.keys(byRegion)
            .sort()
            .map((k) => (
              <li key={k}>
                <span className="bar-label">{k}</span>
                <span className="bar" style={{ width: Math.round(byRegion[k] / 2000) + "px" }} />
                <span className="bar-value">{formatMoney(byRegion[k])}</span>
              </li>
            ))}
        </ul>
      </div>
    );
  }
  if (tab === "orders") {
    const counts = {};
    for (const r of rows) counts[r.status] = (counts[r.status] || 0) + 1;
    return (
      <div className="panel">
        <h3>Orders by status</h3>
        <dl className="stats">
          {ALL_STATUSES.map((s) => (
            <div key={s} className="stat">
              <dt>{STATUS_LABEL[s]}</dt>
              <dd>{counts[s] || 0}</dd>
            </div>
          ))}
        </dl>
        <p className="muted">Largest order: {rows.length ? formatMoney(Math.max(...rows.map((r) => r.amount))) : "–"}</p>
      </div>
    );
  }
  return (
    <div className="panel">
      <h3>Settings</h3>
      <p>Workspace settings are managed by your administrator.</p>
    </div>
  );
}

let externalDispatch = null;
export function dispatchView(action) {
  externalDispatch(action);
}

export function App({ initialView = INITIAL_VIEW }) {
  const [view, dispatch] = useReducer(viewReducer, initialView);
  const [collapsed] = useState(false);
  const [lastSync, setLastSync] = useState("never");
  const mounted = useRef(false);
  externalDispatch = dispatch;
  const rows = useMemo(() => selectRows(ROWS, view), [view]);
  const unread = useMemo(() => ACTIVITY.filter((a) => a.unread).length, []);
  const onSelect = useCallback((id) => dispatch({ type: "tab", tab: id }), []);
  const onQuery = useCallback((q) => dispatch({ type: "query", query: q }), []);
  useLayoutEffect(() => {
    mounted.current = true;
  }, []);
  useEffect(() => {
    setLastSync("synced " + rows.length + " rows");
  }, [rows.length]);
  const theme = useMemo(() => ({ mode: "light", accent: "indigo" }), []);
  return (
    <ThemeContext.Provider value={theme}>
      <StoreContext.Provider value={{ view, dispatch }}>
        <div className="app">
          <Sidebar current={view.tab} onSelect={onSelect} collapsed={collapsed} />
          <main className="main">
            <Header query={view.query} onQuery={onQuery} unread={unread} />
            <section className="page-head">
              <h1>Dashboard</h1>
              <span className="muted">Last sync: {lastSync}</span>
            </section>
            <section className="kpis">
              {KPIS.map((k) => (
                <KpiCard key={k.id} kpi={k} />
              ))}
            </section>
            <Tabs tab={view.tab} onTab={onSelect} />
            <TabPanel tab={view.tab} rows={rows} />
            <div className="grid">
              <OrdersTable rows={rows} />
              <div className="side">
                <FilterForm view={view} dispatch={dispatch} />
                <ActivityFeed items={ACTIVITY} />
              </div>
            </div>
          </main>
        </div>
      </StoreContext.Provider>
    </ThemeContext.Provider>
  );
}
