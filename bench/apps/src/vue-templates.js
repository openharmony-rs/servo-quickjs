// Templates of the Vue dashboard: compiled at runtime by vue-template, at build time by
// vue-precompiled.
export const templates = {
  Icon: `<svg :class="cls" :width="size" :height="size" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path :d="d" /></svg>`,

  Badge: `<span :class="'badge badge-' + tone + ' badge-' + theme.mode"><slot /></span>`,

  NavItem: `<li :class="active ? 'nav-item nav-item-active' : 'nav-item'">
  <a :href="'#' + item.id" @click="$emit('select', item.id)" :aria-current="active ? 'page' : undefined">
    <Icon :d="item.icon" cls="nav-icon" />
    <span class="nav-label">{{ item.label }}</span>
    <span v-if="count > 0" class="nav-count">{{ count }}</span>
  </a>
</li>`,

  Sidebar: `<aside :class="collapsed ? 'sidebar sidebar-collapsed' : 'sidebar'">
  <div class="brand">
    <Icon d="M12 2l9 5v10l-9 5-9-5V7z" :size="24" />
    <span v-if="!collapsed" class="brand-name">Northwind Ops</span>
  </div>
  <nav>
    <ul class="nav-list">
      <NavItem v-for="item in nav" :key="item.id" :item="item" :active="item.id === current" :count="counts[item.id]" @select="$emit('select', $event)" />
    </ul>
  </nav>
  <div class="sidebar-footer">
    <div class="plan">
      <strong>Business plan</strong>
      <p>42 of 50 seats used</p>
      <div class="progress"><div class="progress-bar" style="width: 84%"></div></div>
    </div>
  </div>
</aside>`,

  TopBar: `<header :class="'topbar topbar-' + theme.mode">
  <div class="search">
    <Icon d="M11 19a8 8 0 100-16 8 8 0 000 16zM21 21l-4.3-4.3" />
    <input type="search" placeholder="Search customers, orders…" :value="query" @input="$emit('query', $event.target.value)" aria-label="Search" />
  </div>
  <div class="topbar-actions">
    <button type="button" class="icon-button" aria-label="Notifications">
      <Icon d="M18 8a6 6 0 10-12 0c0 7-3 9-3 9h18s-3-2-3-9" />
      <span v-if="unread > 0" class="dot">{{ unread }}</span>
    </button>
    <button type="button" class="icon-button" aria-label="Help"><Icon :d="helpIcon" /></button>
    <div class="user">
      <span class="avatar" :style="{ backgroundColor: '#6366f1' }">JD</span>
      <div class="user-meta">
        <span class="user-name">Jordan Doe</span>
        <span class="user-role">Administrator</span>
      </div>
    </div>
  </div>
</header>`,

  KpiCard: `<div class="card kpi">
  <div class="kpi-head">
    <span class="kpi-label">{{ kpi.label }}</span>
    <Badge :tone="up ? 'up' : 'down'">{{ formatPercent(kpi.delta) }}</Badge>
  </div>
  <div class="kpi-value">{{ value }}</div>
  <svg class="spark" width="120" height="32" viewBox="0 0 120 32">
    <polyline :points="points" fill="none" :stroke="up ? '#16a34a' : '#dc2626'" stroke-width="1.5" />
  </svg>
  <div class="kpi-foot">
    <span>vs. last month</span>
    <span :class="up ? 'trend-up' : 'trend-down'">{{ up ? '▲' : '▼' }}</span>
  </div>
</div>`,

  OrderRow: `<tr :class="selected ? 'row row-selected' : 'row'">
  <td class="cell-check"><input type="checkbox" :checked="selected" @change="$emit('toggle', row.id)" :aria-label="'Select ' + row.name" /></td>
  <td class="cell-id">#{{ row.id }}</td>
  <td class="cell-name" :title="row.email">{{ row.name }}</td>
  <td>{{ row.region }}</td>
  <td><Badge :tone="tone">{{ statusLabel[row.status] }}</Badge></td>
  <td class="num">{{ formatMoney(row.amount) }}</td>
  <td :class="row.change >= 0 ? 'num pos' : 'num neg'">{{ formatPercent(row.change) }}</td>
  <td>{{ formatDay(row.day) }}</td>
  <td class="actions"><button v-if="row.status === 'overdue'" type="button" class="link danger">Remind</button></td>
</tr>`,

  OrdersTable: `<div class="card table-card">
  <div class="table-head">
    <h2>Orders</h2>
    <span class="muted">{{ rows.length }} orders · {{ formatMoney(total) }}</span>
  </div>
  <table class="table">
    <thead>
      <tr><th></th><th>ID</th><th>Customer</th><th>Region</th><th>Status</th><th class="num">Amount</th><th class="num">Change</th><th>Date</th><th></th></tr>
    </thead>
    <tbody>
      <OrderRow v-for="row in rows" :key="row.id" :row="row" :selected="selected.has(row.id)" @toggle="toggle" />
    </tbody>
  </table>
</div>`,

  ActivityFeed: `<div class="card activity">
  <h2><slot name="title">Recent activity</slot></h2>
  <ul>
    <li v-for="a in items" :key="a.id" :class="a.unread ? 'activity-item unread' : 'activity-item'">
      <span :class="'activity-kind kind-' + a.kind">{{ a.kind }}</span>
      <span class="activity-text"><strong>{{ a.who }}</strong> {{ describe(a.kind) }}</span>
      <span class="activity-time">{{ formatAgo(a.minutes) }}</span>
      <Badge v-if="a.priority === 'high'" tone="red">High</Badge>
      <span v-if="a.unread" class="unread-dot" aria-label="unread"></span>
    </li>
  </ul>
</div>`,

  FilterForm: `<form class="card filters" @submit.prevent>
  <h2>Filters</h2>
  <label>Status
    <select :value="view.status" @change="$emit('status', $event.target.value)">
      <option value="all">All</option>
      <option value="open">Open</option>
      <option v-for="s in statuses" :key="s" :value="s">{{ statusLabel[s] }}</option>
    </select>
  </label>
  <label>Region
    <select v-model="form.region">
      <option v-for="r in regions" :key="r" :value="r">{{ r }}</option>
    </select>
  </label>
  <label>Owner <input type="text" v-model="form.owner" /></label>
  <label>Page size <input type="number" min="5" max="100" v-model.number="form.limit" /></label>
  <label class="inline"><input type="checkbox" v-model="form.notify" /> Email me a summary</label>
  <textarea v-model="form.note" placeholder="Notes" rows="3"></textarea>
  <div class="form-actions">
    <button type="submit" class="primary">Apply</button>
    <button type="button" @click="$emit('reset')">Reset</button>
  </div>
</form>`,

  Tabs: `<div class="tabs" role="tablist">
  <button v-for="t in tabs" :key="t[0]" type="button" role="tab" :aria-selected="tab === t[0]" :class="tab === t[0] ? 'tab tab-active' : 'tab'" @click="$emit('tab', t[0])">{{ t[1] }}</button>
</div>`,

  TabPanel: `<div class="panel">
  <template v-if="tab === 'overview'">
    <h3>Revenue by region</h3>
    <ul class="bars">
      <li v-for="k in regionKeys" :key="k">
        <span class="bar-label">{{ k }}</span>
        <span class="bar" :style="{ width: Math.round(byRegion[k] / 2000) + 'px' }"></span>
        <span class="bar-value">{{ formatMoney(byRegion[k]) }}</span>
      </li>
    </ul>
  </template>
  <template v-else-if="tab === 'orders'">
    <h3>Orders by status</h3>
    <dl class="stats">
      <div v-for="s in statuses" :key="s" class="stat"><dt>{{ statusLabel[s] }}</dt><dd>{{ counts[s] || 0 }}</dd></div>
    </dl>
    <p class="muted">Largest order: {{ rows.length ? formatMoney(largest) : '–' }}</p>
  </template>
  <template v-else>
    <h3>Settings</h3>
    <p>Workspace settings are managed by your administrator.</p>
  </template>
</div>`,

  App: `<div class="app">
  <Sidebar :current="view.tab" :collapsed="collapsed" @select="setTab" />
  <main class="main">
    <TopBar :query="view.query" :unread="unread" @query="setQuery" />
    <section class="page-head">
      <h1>Dashboard</h1>
      <span class="muted">Last sync: {{ lastSync }}</span>
    </section>
    <section class="kpis">
      <KpiCard v-for="k in kpis" :key="k.id" :kpi="k" />
    </section>
    <Tabs :tab="view.tab" @tab="setTab" />
    <TabPanel :tab="view.tab" :rows="rows" />
    <div class="grid">
      <OrdersTable :rows="rows" />
      <div class="side">
        <FilterForm :view="view" @status="setStatus" @reset="reset" />
        <ActivityFeed :items="activity"><template #title>Recent activity</template></ActivityFeed>
      </div>
    </div>
  </main>
</div>`,
};
