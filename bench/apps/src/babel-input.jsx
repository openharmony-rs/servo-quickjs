const { useState, useEffect, useMemo, useCallback, useRef, useReducer, createContext, useContext } = React;

const ThemeContext = createContext({ dark: false, accent: "#6366f1" });

const CATEGORIES = ["Groceries", "Rent", "Transport", "Dining", "Utilities", "Health", "Travel", "Shopping", "Savings"];
const ACCOUNTS = [
  { id: "chk", name: "Everyday checking", balance: 4821.55, type: "checking" },
  { id: "sav", name: "Emergency fund", balance: 12050.0, type: "savings" },
  { id: "cc", name: "Rewards card", balance: -1320.4, type: "credit" },
  { id: "inv", name: "Index portfolio", balance: 38210.77, type: "investment" },
];

function seeded(seed) {
  let s = seed >>> 0;
  return () => {
    s = (s * 1664525 + 1013904223) >>> 0;
    return s / 4294967296;
  };
}

function makeTransactions(count) {
  const rnd = seeded(2026);
  const merchants = ["Fresh Market", "City Transit", "Corner Cafe", "Power & Light", "Pharmacy Plus", "Air North", "Bookshop", "Streamly", "Gym Co"];
  return Array.from({ length: count }, (_, i) => {
    const category = CATEGORIES[Math.floor(rnd() * CATEGORIES.length)];
    const amount = -Math.round(rnd() * 25000) / 100;
    return {
      id: `tx-${i}`,
      date: new Date(2026, 10, 1 + (i % 30)).toISOString().slice(0, 10),
      merchant: merchants[Math.floor(rnd() * merchants.length)],
      category,
      amount: category === "Savings" ? -amount : amount,
      account: ACCOUNTS[i % ACCOUNTS.length].id,
      pending: rnd() < 0.1,
      tags: rnd() < 0.3 ? ["recurring"] : [],
    };
  });
}

const currency = (value, { sign = false } = {}) => {
  const abs = Math.abs(value).toFixed(2).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  const prefix = value < 0 ? "-" : sign ? "+" : "";
  return `${prefix}$${abs}`;
};

function reducer(state, action) {
  switch (action.type) {
    case "filter":
      return { ...state, filter: action.value, page: 0 };
    case "sort":
      return { ...state, sort: action.key, dir: state.sort === action.key && state.dir === "asc" ? "desc" : "asc" };
    case "page":
      return { ...state, page: Math.max(0, action.page) };
    case "toggleCategory": {
      const hidden = new Set(state.hidden);
      hidden.has(action.category) ? hidden.delete(action.category) : hidden.add(action.category);
      return { ...state, hidden };
    }
    case "budget":
      return { ...state, budgets: { ...state.budgets, [action.category]: action.value } };
    default:
      throw new Error(`Unknown action ${action.type}`);
  }
}

const initialState = {
  filter: "",
  sort: "date",
  dir: "desc",
  page: 0,
  hidden: new Set(),
  budgets: Object.fromEntries(CATEGORIES.map((c, i) => [c, 200 + i * 75])),
};

function Card({ title, action, children, className = "" }) {
  const { dark } = useContext(ThemeContext);
  return (
    <section className={`rounded-xl border p-4 shadow-sm ${dark ? "bg-slate-800 border-slate-700" : "bg-white border-slate-200"} ${className}`}>
      <header className="mb-3 flex items-center justify-between">
        <h2 className="text-sm font-semibold uppercase tracking-wide text-slate-500">{title}</h2>
        {action}
      </header>
      {children}
    </section>
  );
}

function AccountTile({ account, onSelect, selected }) {
  const negative = account.balance < 0;
  return (
    <button
      type="button"
      onClick={() => onSelect(account.id)}
      className={`flex flex-col items-start rounded-lg p-3 text-left transition ${selected ? "ring-2 ring-indigo-500" : "hover:bg-slate-50"}`}
    >
      <span className="text-xs text-slate-500">{account.type}</span>
      <span className="font-medium">{account.name}</span>
      <span className={`mt-1 text-lg font-bold ${negative ? "text-rose-600" : "text-emerald-600"}`}>{currency(account.balance)}</span>
    </button>
  );
}

function BudgetBar({ category, spent, budget, onChange, hidden, onToggle }) {
  const ratio = budget > 0 ? Math.min(1, spent / budget) : 0;
  const over = spent > budget;
  return (
    <li className={`py-2 ${hidden ? "opacity-40" : ""}`}>
      <div className="flex items-center justify-between text-sm">
        <label className="flex items-center gap-2">
          <input type="checkbox" checked={!hidden} onChange={() => onToggle(category)} />
          {category}
        </label>
        <span className={over ? "font-semibold text-rose-600" : "text-slate-600"}>
          {currency(spent)} / {currency(budget)}
        </span>
      </div>
      <div className="mt-1 h-2 rounded bg-slate-100">
        <div className={`h-2 rounded ${over ? "bg-rose-500" : "bg-indigo-500"}`} style={{ width: `${Math.round(ratio * 100)}%` }} />
      </div>
      <input
        type="range"
        min={0}
        max={2000}
        step={25}
        value={budget}
        onChange={(e) => onChange(category, Number(e.target.value))}
        className="mt-1 w-full"
        aria-label={`Budget for ${category}`}
      />
    </li>
  );
}

function SortHeader({ label, column, state, dispatch }) {
  const active = state.sort === column;
  return (
    <th scope="col" className="px-2 py-1 text-left">
      <button type="button" onClick={() => dispatch({ type: "sort", key: column })} className="flex items-center gap-1">
        {label}
        {active && <span aria-hidden="true">{state.dir === "asc" ? "▲" : "▼"}</span>}
      </button>
    </th>
  );
}

function TransactionTable({ transactions, state, dispatch, pageSize = 12 }) {
  const pages = Math.max(1, Math.ceil(transactions.length / pageSize));
  const slice = transactions.slice(state.page * pageSize, (state.page + 1) * pageSize);
  return (
    <Card
      title="Transactions"
      action={
        <input
          value={state.filter}
          onChange={(e) => dispatch({ type: "filter", value: e.target.value })}
          placeholder="Search…"
          className="rounded border px-2 py-1 text-sm"
        />
      }
    >
      <table className="w-full text-sm">
        <thead>
          <tr>
            <SortHeader label="Date" column="date" state={state} dispatch={dispatch} />
            <SortHeader label="Merchant" column="merchant" state={state} dispatch={dispatch} />
            <SortHeader label="Category" column="category" state={state} dispatch={dispatch} />
            <SortHeader label="Amount" column="amount" state={state} dispatch={dispatch} />
          </tr>
        </thead>
        <tbody>
          {slice.map((tx) => (
            <tr key={tx.id} className={tx.pending ? "italic text-slate-400" : ""}>
              <td className="px-2 py-1">{tx.date}</td>
              <td className="px-2 py-1">
                {tx.merchant}
                {tx.tags.includes("recurring") && <span className="ml-1 rounded bg-indigo-50 px-1 text-xs text-indigo-600">recurring</span>}
              </td>
              <td className="px-2 py-1">{tx.category}</td>
              <td className={`px-2 py-1 text-right ${tx.amount < 0 ? "text-rose-600" : "text-emerald-600"}`}>{currency(tx.amount, { sign: true })}</td>
            </tr>
          ))}
          {slice.length === 0 && (
            <tr>
              <td colSpan={4} className="py-6 text-center text-slate-400">
                No transactions match “{state.filter}”.
              </td>
            </tr>
          )}
        </tbody>
      </table>
      <nav className="mt-3 flex items-center justify-between text-sm" aria-label="Pagination">
        <button type="button" disabled={state.page === 0} onClick={() => dispatch({ type: "page", page: state.page - 1 })}>
          Previous
        </button>
        <span>
          Page {state.page + 1} of {pages}
        </span>
        <button type="button" disabled={state.page >= pages - 1} onClick={() => dispatch({ type: "page", page: state.page + 1 })}>
          Next
        </button>
      </nav>
    </Card>
  );
}

function SpendingChart({ totals }) {
  const max = Math.max(1, ...Object.values(totals));
  const entries = Object.entries(totals).sort((a, b) => b[1] - a[1]);
  return (
    <svg viewBox={`0 0 300 ${entries.length * 24}`} className="w-full" role="img" aria-label="Spending by category">
      {entries.map(([category, value], i) => (
        <g key={category} transform={`translate(0, ${i * 24})`}>
          <text x="0" y="14" fontSize="11" fill="currentColor">
            {category}
          </text>
          <rect x="90" y="4" height="14" rx="3" width={(value / max) * 180} fill="#6366f1" />
          <text x={96 + (value / max) * 180} y="15" fontSize="10" fill="#64748b">
            {currency(value)}
          </text>
        </g>
      ))}
    </svg>
  );
}

function useInterval(callback, delay) {
  const saved = useRef(callback);
  useEffect(() => {
    saved.current = callback;
  }, [callback]);
  useEffect(() => {
    if (delay == null) return undefined;
    const id = setInterval(() => saved.current(), delay);
    return () => clearInterval(id);
  }, [delay]);
}

function FinanceDashboard() {
  const [dark, setDark] = useState(false);
  const [account, setAccount] = useState("chk");
  const [now, setNow] = useState(() => new Date(2026, 11, 20, 9, 30));
  const [state, dispatch] = useReducer(reducer, initialState);
  const transactions = useMemo(() => makeTransactions(180), []);

  useInterval(() => setNow((d) => new Date(d.getTime() + 60000)), 60000);

  const visible = useMemo(() => {
    const q = state.filter.trim().toLowerCase();
    const rows = transactions.filter(
      (tx) => tx.account === account && !state.hidden.has(tx.category) && (!q || tx.merchant.toLowerCase().includes(q) || tx.category.toLowerCase().includes(q)),
    );
    const dir = state.dir === "asc" ? 1 : -1;
    return rows.sort((a, b) => {
      const x = a[state.sort];
      const y = b[state.sort];
      return (x < y ? -1 : x > y ? 1 : 0) * dir;
    });
  }, [transactions, account, state.filter, state.hidden, state.sort, state.dir]);

  const totals = useMemo(() => {
    const out = Object.fromEntries(CATEGORIES.map((c) => [c, 0]));
    for (const tx of transactions) if (tx.account === account && tx.amount < 0) out[tx.category] += -tx.amount;
    return out;
  }, [transactions, account]);

  const onBudget = useCallback((category, value) => dispatch({ type: "budget", category, value }), []);
  const onToggle = useCallback((category) => dispatch({ type: "toggleCategory", category }), []);
  const net = ACCOUNTS.reduce((sum, a) => sum + a.balance, 0);

  return (
    <ThemeContext.Provider value={{ dark, accent: "#6366f1" }}>
      <div className={`min-h-screen p-6 ${dark ? "bg-slate-900 text-slate-100" : "bg-slate-50 text-slate-900"}`}>
        <header className="mb-6 flex flex-wrap items-center justify-between gap-4">
          <div>
            <h1 className="text-2xl font-bold">Household finances</h1>
            <p className="text-sm text-slate-500">
              Net worth {currency(net)} · updated {now.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}
            </p>
          </div>
          <label className="flex items-center gap-2 text-sm">
            <input type="checkbox" checked={dark} onChange={(e) => setDark(e.target.checked)} />
            Dark mode
          </label>
        </header>
        <div className="grid gap-4 md:grid-cols-4">
          {ACCOUNTS.map((a) => (
            <AccountTile key={a.id} account={a} selected={a.id === account} onSelect={setAccount} />
          ))}
        </div>
        <div className="mt-6 grid gap-4 lg:grid-cols-3">
          <div className="lg:col-span-2">
            <TransactionTable transactions={visible} state={state} dispatch={dispatch} />
          </div>
          <div className="space-y-4">
            <Card title="Spending by category">
              <SpendingChart totals={totals} />
            </Card>
            <Card title="Budgets" action={<span className="text-xs text-slate-400">{CATEGORIES.length} categories</span>}>
              <ul className="divide-y">
                {CATEGORIES.map((c) => (
                  <BudgetBar
                    key={c}
                    category={c}
                    spent={totals[c]}
                    budget={state.budgets[c]}
                    hidden={state.hidden.has(c)}
                    onChange={onBudget}
                    onToggle={onToggle}
                  />
                ))}
              </ul>
            </Card>
          </div>
        </div>
        <footer className="mt-8 text-center text-xs text-slate-400">Figures are illustrative. Nothing here is financial advice.</footer>
      </div>
    </ThemeContext.Provider>
  );
}

const root = ReactDOM.createRoot(document.getElementById("root"));
root.render(<FinanceDashboard />);
