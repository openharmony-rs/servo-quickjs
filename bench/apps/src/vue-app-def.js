// Component options of the Vue dashboard, without templates or render functions: the entries add
// either the template (runtime compilation) or the precompiled render function.
import { computed, inject, provide, reactive, ref, watch, onMounted } from "vue";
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

const ROWS = makeRows(56, 42);
const ACTIVITY = makeActivity(12, 7);
const THEME = Symbol("theme");

const Icon = {
  name: "Icon",
  props: { d: String, size: { type: Number, default: 18 }, cls: String },
};

const Badge = {
  name: "Badge",
  props: { tone: String },
  setup() {
    return { theme: inject(THEME) };
  },
};

const NavItem = {
  name: "NavItem",
  components: { Icon },
  props: { item: Object, active: Boolean, count: Number },
  emits: ["select"],
};

const Sidebar = {
  name: "Sidebar",
  components: { Icon, NavItem },
  props: { current: String, collapsed: Boolean },
  emits: ["select"],
  setup() {
    const counts = {};
    for (const item of NAV) counts[item.id] = item.id === "orders" ? 12 : item.id === "messages" ? 3 : 0;
    return { nav: NAV, counts };
  },
};

const TopBar = {
  name: "TopBar",
  components: { Icon },
  props: { query: String, unread: Number },
  emits: ["query"],
  setup() {
    return { theme: inject(THEME), helpIcon: NAV[11].icon };
  },
};

const KpiCard = {
  name: "KpiCard",
  components: { Badge },
  props: { kpi: Object },
  setup(props) {
    const series = computed(() => makeSeries(24, props.kpi.seed));
    const points = computed(() => sparkPoints(series.value, 120, 32));
    const up = computed(() => props.kpi.delta >= 0);
    const value = computed(() => {
      const k = props.kpi;
      return k.id === "revenue" || k.id === "arpu" ? formatMoney(k.value) : k.id === "churn" ? k.value.toFixed(1) + "%" : String(k.value);
    });
    return { points, up, value, formatPercent };
  },
};

const OrderRow = {
  name: "OrderRow",
  components: { Badge },
  props: { row: Object, selected: Boolean },
  emits: ["toggle"],
  computed: {
    tone() {
      const s = this.row.status;
      return s === "active" ? "green" : s === "pending" ? "amber" : s === "overdue" ? "red" : "gray";
    },
  },
  methods: { formatMoney, formatPercent, formatDay },
  data() {
    return { statusLabel: STATUS_LABEL };
  },
};

const OrdersTable = {
  name: "OrdersTable",
  components: { OrderRow },
  props: { rows: Array },
  setup(props) {
    const selected = reactive(new Set([1003, 1010]));
    const total = computed(() => props.rows.reduce((s, r) => s + r.amount, 0));
    function toggle(id) {
      if (selected.has(id)) selected.delete(id);
      else selected.add(id);
    }
    return { selected, total, toggle, formatMoney };
  },
};

const ActivityFeed = {
  name: "ActivityFeed",
  components: { Badge },
  props: { items: Array },
  methods: {
    formatAgo,
    describe(kind) {
      return kind === "payment" ? "made a payment" : kind === "signup" ? "signed up" : kind === "alert" ? "triggered an alert" : "posted an update";
    },
  },
};

const FilterForm = {
  name: "FilterForm",
  props: { view: Object },
  emits: ["status", "reset"],
  setup() {
    const form = reactive({ owner: "Jordan Doe", region: "North", notify: true, limit: 25, note: "" });
    return { form, statuses: ALL_STATUSES, regions: ALL_REGIONS, statusLabel: STATUS_LABEL };
  },
};

const Tabs = {
  name: "Tabs",
  props: { tab: String },
  emits: ["tab"],
  setup() {
    return {
      tabs: [
        ["overview", "Overview"],
        ["orders", "Orders"],
        ["settings", "Settings"],
      ],
    };
  },
};

const TabPanel = {
  name: "TabPanel",
  props: { tab: String, rows: Array },
  setup(props) {
    const byRegion = computed(() => {
      const out = {};
      for (const r of props.rows) out[r.region] = (out[r.region] || 0) + r.amount;
      return out;
    });
    const regionKeys = computed(() => Object.keys(byRegion.value).sort());
    const counts = computed(() => {
      const out = {};
      for (const r of props.rows) out[r.status] = (out[r.status] || 0) + 1;
      return out;
    });
    const largest = computed(() => Math.max(...props.rows.map((r) => r.amount)));
    return { byRegion, regionKeys, counts, largest, statuses: ALL_STATUSES, statusLabel: STATUS_LABEL, formatMoney };
  },
};

export const state = reactive({ view: { ...INITIAL_VIEW } });

const App = {
  name: "App",
  components: { Sidebar, TopBar, KpiCard, Tabs, TabPanel, OrdersTable, FilterForm, ActivityFeed },
  setup() {
    provide(THEME, { mode: "light", accent: "indigo" });
    const collapsed = ref(false);
    const lastSync = ref("never");
    const rows = computed(() => selectRows(ROWS, state.view));
    const unread = ACTIVITY.filter((a) => a.unread).length;
    watch(
      () => rows.value.length,
      (n) => {
        lastSync.value = "synced " + n + " rows";
      },
      { immediate: false },
    );
    onMounted(() => {
      lastSync.value = "synced " + rows.value.length + " rows";
    });
    return {
      view: computed(() => state.view),
      collapsed,
      lastSync,
      rows,
      unread,
      kpis: KPIS,
      activity: ACTIVITY,
      setTab: (tab) => (state.view = { ...state.view, tab }),
      setQuery: (query) => (state.view = { ...state.view, query }),
      setStatus: (status) => (state.view = { ...state.view, status }),
      reset: () => (state.view = { ...INITIAL_VIEW }),
    };
  },
};

export const components = { Icon, Badge, NavItem, Sidebar, TopBar, KpiCard, OrderRow, OrdersTable, ActivityFeed, FilterForm, Tabs, TabPanel, App };
