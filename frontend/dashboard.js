const byId = (id) => document.getElementById(id);
const number = new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 });
const integer = new Intl.NumberFormat();
const shortDate = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", timeZone: "UTC" });
const longDate = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeZone: "UTC" });
// Categorical slots in fixed validated order (CVD-safe); never cycled past slot 8.
const colors = { blue: "#257de0", orange: "#f47230", aqua: "#00b894", yellow: "#f2a600", magenta: "#ee7fac", green: "#008a17", violet: "#6a4ce2", red: "#ec4647", ink: "#191919", ink2: "#666666", critical: "#dc3c3d" };
const palette = [colors.blue, colors.orange, colors.aqua, colors.yellow, colors.magenta, colors.green, colors.violet, colors.red];
// Ordinal single-hue blue ramp for age buckets (light -> dark, validated gaps).
const ageRamp = ["#84b9f3", "#519ced", "#257de0", "#1b64be", "#0f4a96", "#0d3874", "#0a2c5e"];
const state = { report: null, request: null };
const fmt = (value) => value == null ? "No data" : number.format(value);
const count = (value) => value == null ? "No data" : integer.format(value);
const pct = (value, total) => (total ? `${number.format(100 * value / total)}%` : "—");
const signed = (value) => `${value > 0 ? "+" : ""}${number.format(value)}`;
const dateOf = (value) => new Date(value.length === 10 ? `${value}T00:00:00Z` : value);
const currentOpen = (report) => report.records.filter((row) => row.open);
const unassigned = (report) => currentOpen(report).filter((row) => row.owners.length === 0);
const critical = (row) => row.priority === "critical";
const capitalize = (value) => value.charAt(0).toUpperCase() + value.slice(1);
// Mirrors Group::label in src/health/config.rs; keep the two in sync.
const groupLabel = (group) => ({ managed: "Managed", partner: "Partners", external: "External", bot: "Bots" }[group] || "Unknown");

function el(tag, text, className) {
  const node = document.createElement(tag);
  if (text !== undefined) node.textContent = text;
  if (className) node.className = className;
  return node;
}

function action(text, callback, className = "text-button") {
  const button = el("button", text, className);
  button.type = "button";
  button.addEventListener("click", callback);
  return button;
}

function link(label, address, className = "issue-link") {
  let url;
  try { url = new URL(address); } catch { /* Older records can lack URLs. */ }
  const node = el(url?.protocol === "https:" ? "a" : "span", label, className);
  if (node.tagName === "A") node.href = url.href;
  return node;
}

function table(headers, rows, caption) {
  const wrapper = el("div", undefined, "table-wrap");
  const grid = el("table");
  if (caption) grid.createCaption().textContent = caption;
  const head = grid.createTHead().insertRow();
  for (const header of headers) {
    const cell = el("th", header);
    cell.scope = "col";
    head.append(cell);
  }
  const body = grid.createTBody();
  for (const row of rows) {
    const tr = body.insertRow();
    row.forEach((value) => tr.insertCell().append(value));
  }
  wrapper.append(grid);
  return wrapper;
}

function issueTable(rows) {
  return table(["Issue", "Category", "Priority", "Reporter group", "Age"], rows.map((row) => [
    link(`#${row.number} ${row.title}`, row.url), row.category,
    el("span", capitalize(row.priority), `priority ${row.priority}`), groupLabel(row.reporter?.group), `${row.age_days} days`,
  ]));
}

function empty(label = "No data for this view.") { return el("p", label, "empty"); }

function openDialog(title, body) {
  byId("drill-title").textContent = title;
  byId("drill-body").replaceChildren(body);
  const dialog = byId("drilldown");
  if (!dialog.open) dialog.showModal();
}

function showSearchable(title, rows, unit, buildTable) {
  const wrapper = el("div");
  const search = el("input", undefined, "w-full mb-1.5");
  search.type = "search";
  search.placeholder = "Search title or number";
  search.setAttribute("aria-label", "Search title or number");
  const summary = el("p", undefined, "muted");
  summary.setAttribute("aria-live", "polite");
  const body = el("div");
  const update = () => {
    const query = search.value.trim().toLowerCase();
    const matches = rows.filter((row) => `${row.number} ${row.title}`.toLowerCase().includes(query));
    summary.textContent = `${count(matches.length)} ${unit}`;
    body.replaceChildren(matches.length ? buildTable(matches) : empty(`No matching ${unit}.`));
  };
  search.addEventListener("input", update);
  wrapper.append(search, summary, body);
  update();
  openDialog(title, wrapper);
}

function showIssues(title, rows) {
  showSearchable(title, rows, "issues", issueTable);
}

function showPulls(title, rows) {
  showSearchable(title, rows, "pull requests", (matches) => table(["Pull request", "Author", "Waiting", "Merge state"], matches.map((row) => [
    link(`#${row.number} ${row.title}`, row.url), row.author || "Unknown", `${row.waiting_days} days`,
    row.blocked ? el("span", "Blocked", "priority critical") : el("span", "Open", "priority"),
  ])));
}

function showDiscussions(title, rows) {
  showSearchable(title, rows, "discussions", (matches) => table(["Discussion", "Author", "Age", "Comments"], matches.map((row) => [
    link(`#${row.number} ${row.title}`, row.url), row.author || "Unknown", `${row.age_days} days`, count(row.comments),
  ])));
}

function rowsForIds(report, ids) {
  const selected = new Set(ids);
  return report.records.filter((row) => selected.has(row.id));
}

function showReporters(title, rows) {
  const reporters = new Map();
  for (const row of rows) {
    if (!row.reporter) continue;
    const { key, login } = row.reporter;
    const reportedAt = dateOf(row.created_at).getTime();
    const previous = reporters.get(key);
    if (!previous || reportedAt > previous.reportedAt) {
      reporters.set(key, { login, reportedAt, issues: (previous?.issues ?? 0) + 1 });
    } else {
      previous.issues += 1;
    }
  }
  const sorted = [...reporters.values()].sort((a, b) => a.login.localeCompare(b.login));
  openDialog(title, table(["Reporter", "Issues reported"], sorted.map(({ login, issues }) => [login, count(issues)])));
}

function chart(id, labels, series, options = {}) {
  const host = byId(id);
  const wasOpen = host.querySelector("details")?.open;
  host.replaceChildren();
  const isAvailable = (index) => options.available?.[index] !== false;
  const canSelect = (index) => options.select && isAvailable(index);
  if (options.available) {
    series = series.map((item) => ({
      ...item,
      values: item.values.map((value, index) => isAvailable(index) ? value : null),
    }));
  }
  if (!series.some(({ values }) => values.some((value) => value != null))) {
    host.append(empty());
    return;
  }
  const legend = el("div", undefined, "legend");
  for (const item of series) {
    const key = el("span", undefined, options.bars ? "swatch" : "line-key");
    key.style.setProperty("--series", item.color);
    if (item.dashed) key.classList.add("dashed");
    const caption = el("span", undefined, "legend-item");
    caption.append(key, item.name);
    legend.append(caption);
  }
  if (series.length > 1) host.append(legend);
  const canvas = el("canvas");
  canvas.setAttribute("aria-hidden", "true");
  const plot = el("div", undefined, "chart-plot");
  plot.append(canvas);
  host.append(plot);
  const details = el("details");
  details.open = Boolean(wasOpen);
  const visible = [...series, ...(options.extra || [])];
  const value = (item, index) => {
    const raw = isAvailable(index) ? item.values[index] : null;
    if (raw == null) return "—";
    return item.format ? item.format(raw) : fmt(raw);
  };
  details.append(el("summary", "View chart data"), table([options.axis || "Interval", ...visible.map((row) => row.name)],
    labels.map((label, index) => [
      canSelect(index) ? action(label, () => options.select(index)) : label,
      ...visible.map((row) => value(row, index)),
    ])));
  host.append(details);
  if (options.available?.includes(false)) host.append(el("p", options.unavailableNote || "History is unavailable before the earliest imported issue.", "muted chart-note"));
  if (options.note) host.append(el("p", options.note, "muted chart-note"));
  const layout = drawChart(canvas, labels, series, options);
  if (!layout) return;
  const tooltip = el("div", undefined, "chart-tooltip");
  tooltip.hidden = true;
  tooltip.setAttribute("aria-hidden", "true");
  plot.append(tooltip);
  // Vertical hover guide ties the tooltip to its interval on dense line charts.
  // Bar charts skip it: the guide would paint over the bars.
  const guide = el("div", undefined, "chart-guide");
  guide.hidden = true;
  guide.setAttribute("aria-hidden", "true");
  if (!options.bars) {
    guide.style.top = `${layout.top}px`;
    guide.style.height = `${layout.bottom - layout.top}px`;
    plot.append(guide);
  }
  const point = (event) => Math.floor((event.clientX - canvas.getBoundingClientRect().left - layout.left) / layout.step);
  canvas.addEventListener("pointermove", (event) => {
    const index = point(event);
    const inside = index >= 0 && index < labels.length;
    tooltip.hidden = !inside;
    guide.hidden = !inside || Boolean(options.bars);
    if (!inside) return;
    tooltip.replaceChildren(el("strong", labels[index]), ...visible.map((row) => el("span", `${row.name}: ${value(row, index)}`)));
    const x = layout.left + (index + .5) * layout.step;
    guide.style.left = `${x}px`;
    tooltip.style.left = `${Math.max(0, Math.min(x + 10, plot.clientWidth - tooltip.offsetWidth))}px`;
  });
  canvas.addEventListener("pointerleave", () => { tooltip.hidden = true; guide.hidden = true; });
  if (options.select) {
    canvas.classList.add("chart-clickable");
    canvas.addEventListener("click", (event) => {
      const index = point(event);
      if (index >= 0 && index < labels.length && canSelect(index)) options.select(index);
    });
  }
}

function drawChart(canvas, labels, series, { bars, partial, barValues } = {}) {
  const width = canvas.clientWidth;
  const height = canvas.clientHeight;
  const scale = window.devicePixelRatio || 1;
  canvas.width = width * scale;
  canvas.height = height * scale;
  const ctx = canvas.getContext("2d");
  if (!ctx || width < 100) return null;
  ctx.scale(scale, scale);
  ctx.font = "11px Inter, system-ui, sans-serif";
  const max = Math.max(1, ...series.flatMap(({ values }) => values.filter((value) => value != null)));
  const magnitude = 10 ** Math.floor(Math.log10(max / 4));
  const tick = [1, 2, 5, 10].find((factor) => factor * magnitude >= max / 4) * magnitude;
  const upper = Math.ceil(max / tick) * tick;
  const left = Math.max(31, ctx.measureText(fmt(upper)).width + 10);
  const top = barValues ? 24 : 10;
  const bottom = height - 31;
  const step = (width - left - 12) / labels.length;
  const y = (value) => bottom - value / upper * (bottom - top);
  const x = (index) => left + (index + .5) * step;
  ctx.fillStyle = "#f5f5f5";
  partial?.forEach((partialInterval, index) => {
    if (partialInterval) ctx.fillRect(left + index * step, top, step, bottom - top);
  });
  for (let value = 0; value <= upper + tick / 100; value += tick) {
    ctx.strokeStyle = "#e7e7e7";
    ctx.beginPath();
    ctx.moveTo(left, y(value));
    ctx.lineTo(width - 12, y(value));
    ctx.stroke();
    ctx.textAlign = "right";
    ctx.fillStyle = "#666666";
    ctx.fillText(fmt(value), left - 7, y(value) + 4);
  }
  const labelStep = Math.ceil(63 / step);
  ctx.textAlign = "center";
  labels.forEach((label, index) => {
    if (index % labelStep === 0) ctx.fillText(label.replace(/ \((partial|unavailable)\)$/, ""), x(index), height - 9, Math.max(52, step - 4));
  });
  series.forEach(({ color, values, dashed, pointColors, fill }, group) => {
    ctx.fillStyle = color;
    ctx.strokeStyle = color;
    if (bars) {
      const lane = Math.min(42, step * .72 / series.length);
      values.forEach((value, index) => {
        if (value == null) return;
        ctx.fillStyle = pointColors?.[index] || color;
        const barX = x(index) + lane * (group - series.length / 2);
        const barWidth = Math.max(1, lane - 2);
        const barTop = y(value);
        ctx.beginPath();
        // 4px rounded data-ends, square against the baseline.
        if (ctx.roundRect) ctx.roundRect(barX, barTop, barWidth, bottom - barTop, [Math.min(4, barWidth / 2), Math.min(4, barWidth / 2), 0, 0]);
        else ctx.rect(barX, barTop, barWidth, bottom - barTop);
        ctx.fill();
        if (barValues && step >= 34) {
          ctx.fillStyle = "#191919";
          ctx.fillText(count(value), barX + barWidth / 2, barTop - 6, step - 4);
        }
      });
      return;
    }
    ctx.lineWidth = 2;
    ctx.setLineDash(dashed ? [6, 4] : []);
    ctx.beginPath();
    let connected = false;
    const points = [];
    values.forEach((value, index) => {
      if (value == null) { connected = false; return; }
      if (connected) ctx.lineTo(x(index), y(value));
      else ctx.moveTo(x(index), y(value));
      connected = true;
      points.push([x(index), y(value)]);
    });
    ctx.stroke();
    ctx.setLineDash([]);
    if (fill && points.length > 1) {
      ctx.save();
      ctx.globalAlpha = 0.08;
      ctx.beginPath();
      ctx.moveTo(points[0][0], bottom);
      for (const [px, py] of points) ctx.lineTo(px, py);
      ctx.lineTo(points[points.length - 1][0], bottom);
      ctx.closePath();
      ctx.fill();
      ctx.restore();
    }
    values.forEach((value, index) => {
      if (value == null) return;
      ctx.beginPath();
      ctx.arc(x(index), y(value), 4, 0, Math.PI * 2);
      ctx.fillStyle = color;
      ctx.fill();
      // 2px surface ring keeps overlapping marks separable.
      ctx.lineWidth = 2;
      ctx.strokeStyle = "#ffffff";
      ctx.stroke();
    });
  });
  return { left, step, top, bottom };
}

function trendIcon(up) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "2");
  svg.setAttribute("aria-hidden", "true");
  const path = document.createElementNS(ns, "path");
  path.setAttribute("stroke-linecap", "round");
  path.setAttribute("stroke-linejoin", "round");
  path.setAttribute("d", up
    ? "M2.25 18L9 11.25l4.306 4.307a11.95 11.95 0 015.814-5.519l2.74-1.22m0 0l-5.94-2.28m5.94 2.28l-2.28 5.941"
    : "M2.25 6L9 12.75l4.306-4.307a11.95 11.95 0 015.814 5.519l2.74 1.22m0 0l-5.94 2.28m5.94-2.28l-2.28-5.941");
  svg.append(path);
  return svg;
}

const healthIcons = {
  issues: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true"><circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="3.5"/></svg>',
  prs: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="18" cy="18" r="3"/><circle cx="6" cy="6" r="3"/><path d="M13 6h3a2 2 0 0 1 2 2v7"/><path d="M6 9v12"/></svg>',
  discussions: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M14 9a2 2 0 0 1-2 2H6l-4 4V4a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2z"/><path d="M18 9h2a2 2 0 0 1 2 2v11l-4-4h-6a2 2 0 0 1-2-2v-1"/></svg>',
};
const healthBadge = { good: ["Healthy", "good"], risk: ["At risk", "critical"], review: ["Review needed", "review"], none: ["No data", ""] };

function healthCard(title, icon, status, hero, metrics, extra = {}) {
  const card = el("article", undefined, "card health-card");
  const header = el("header");
  const mark = el("span");
  mark.innerHTML = healthIcons[icon];
  header.append(mark, el("h2", title));
  card.append(header);
  const [badgeText, badgeTone] = healthBadge[status];
  card.append(el("span", badgeText, `priority health-badge ${badgeTone}`));
  const heroBox = el("div", undefined, "health-hero");
  const [heroLabel, heroValue, heroRows] = hero;
  heroBox.append(el("span", heroLabel), heroRows
    ? action(heroValue, () => showIssues(heroLabel, heroRows), "health-value")
    : el("strong", heroValue));
  card.append(heroBox, el("div", undefined, "health-divider"));
  const list = el("div", undefined, "health-list");
  for (const [label, value, rows, tone] of metrics) {
    const cell = el("div", undefined, "health-metric");
    cell.append(el("span", label), rows
      ? action(value, () => showIssues(label, rows), `health-value ${tone || ""}`)
      : el("strong", value, `health-value ${tone || ""}`));
    list.append(cell);
  }
  card.append(list);
  if (extra.flow) card.append(extra.flow);
  if (extra.note) card.append(el("footer", extra.note, "muted"));
  return card;
}

function renderHealth(report) {
  const k = report.kpis;
  const open = currentOpen(report);
  const covered = report.intervals.filter((row) => row.has_history);
  const totals = covered.reduce((sum, row) => ({ opened: sum.opened + row.opened, closed: sum.closed + row.closed }), { opened: 0, closed: 0 });
  const balance = totals.opened - totals.closed;
  const flow = el("div", undefined, `flow-note ${balance > 0 ? "grow" : balance < 0 ? "shrink" : "flat"}`);
  if (balance !== 0) flow.append(trendIcon(balance > 0));
  let flowSummary = "No imported issue history for this period.";
  if (covered.length) {
    flowSummary = balance > 0
      ? `Issues are growing faster than they close: ${signed(balance)} net opened this period.`
      : balance < 0
        ? `Closing faster than opening: ${signed(balance)} net this period. Backlog is shrinking.`
        : "Openings and closures are balanced this period.";
  }
  flow.append(el("span", flowSummary));
  const atRisk = balance > 0 || k.critical_unassigned > 0 || report.alarms.some((alarm) => alarm.severity === "critical");
  const issueMetrics = [
    ["Critical issues", count(k.critical), open.filter(critical)],
    ["Resolution time", k.resolution.p50 == null ? "—" : `${fmt(k.resolution.p50)} days`, report.records.filter((row) => row.in_period_closed && row.resolution_days != null)],
    ["Closure ratio", pct(totals.closed, totals.opened)],
    // Red once unassigned ownership crosses the alarm threshold share of backlog.
    ["Unassigned", count(k.unassigned), unassigned(report), k.backlog && 100 * k.unassigned / k.backlog > report.thresholds.unassigned_percent ? "critical" : ""],
  ];
  const pr = report.pr_health;
  const posts = report.discussion_health;
  const percent = (value) => value == null ? "—" : `${number.format(value)}%`;
  const prValue = (value) => pr.imported ? value : "—";
  const postValue = (value) => posts.imported ? value : "—";
  const prMetrics = [
    ["Merged", prValue(count(pr.merged))],
    ["Merge time", prValue(pr.merge_time == null ? "—" : `${fmt(pr.merge_time)} days`)],
    ["Acceptance rate", prValue(percent(pr.acceptance))],
    ["Open non-draft PRs", prValue(count(pr.awaiting_review)), null, pr.review_pressure ? "critical" : ""],
  ];
  const postMetrics = [
    ["Unanswered", postValue(count(posts.unanswered))],
    ["First response", postValue(posts.first_response == null ? "—" : `${fmt(posts.first_response)}h`)],
    ["Answer rate", postValue(percent(posts.answer_rate)), null, posts.answer_rate != null && posts.answer_rate < report.thresholds.answer_rate_percent ? "critical" : ""],
    ["Participants", postValue(count(posts.participants))],
  ];
  const prStatus = pr.imported === 0 ? "none" : pr.at_risk ? "risk" : pr.review_pressure ? "review" : "good";
  const postStatus = posts.imported === 0 ? "none" : posts.at_risk ? "risk" : "good";
  const issueStatus = atRisk ? "risk" : covered.length ? "good" : "none";
  byId("health").replaceChildren(
    healthCard("Issues", "issues", issueStatus, ["Current open backlog", count(k.backlog), open], issueMetrics, { flow }),
    healthCard("Pull requests", "prs", prStatus, ["Open PRs", prValue(count(pr.open))], prMetrics, {
      note: pr.imported
        ? "Merged, merge time and acceptance use the selected period."
        : "No pull requests imported yet. Run the scraper with GITHUB_TOKEN to fill this card.",
    }),
    healthCard("Discussions", "discussions", postStatus, ["Discussions", postValue(count(posts.discussions))], postMetrics, {
      note: posts.imported
        ? "All imported discussions for the repository."
        : "No discussions imported yet. Run the scraper with GITHUB_TOKEN to fill this card.",
    }),
  );
}

function renderAttention(report) {
  const overdueDays = report.thresholds.review_overdue_days;
  const groups = [
    {
      title: "Critical unassigned issues",
      tone: "critical",
      note: "Open critical issues have no assignee.",
      rows: currentOpen(report).filter((row) => critical(row) && row.owners.length === 0),
      unit: "issues",
      show: (rows) => showIssues("Critical unassigned issues", rows),
      meta: (row) => `${row.age_days} days old`,
    },
    {
      title: "Overdue PR reviews",
      tone: "review",
      note: `Open non-draft PRs waiting more than ${overdueDays} days for a review.`,
      rows: (report.pr_health.review_queue || []).filter((row) => row.waiting_days > overdueDays),
      unit: "PRs",
      show: (rows) => showPulls("Overdue PR reviews", rows),
      meta: (row) => `${row.waiting_days} days waiting${row.blocked ? " · blocked" : ""}`,
    },
    {
      title: "Unanswered discussions",
      tone: "high",
      note: "Open discussions without a chosen answer, oldest first.",
      rows: report.discussion_health.unanswered_posts || [],
      unit: "discussions",
      show: (rows) => showDiscussions("Unanswered discussions", rows),
      meta: (row) => `${row.age_days} days old · ${count(row.comments)} comments`,
    },
  ];
  const total = groups.reduce((sum, group) => sum + group.rows.length, 0);
  byId("attention-count").textContent = total ? `${count(total)} items need attention` : "Nothing needs attention";
  const list = el("ul", undefined, "attention-list");
  for (const group of groups) {
    const entry = el("li", undefined, "attention-row");
    const title = el("div", undefined, "attention-title");
    title.append(
      el("span", count(group.rows.length), `priority ${group.rows.length ? group.tone : "good"}`),
      el("strong", group.title),
    );
    const details = el("div", undefined, "attention-details");
    details.append(el("p", group.note));
    // Direct GitHub links for the oldest few items; the popup lists the rest.
    const inline = el("div", undefined, "mt-1 space-y-1");
    for (const row of group.rows.slice(0, 3)) {
      const line = el("div");
      line.append(link(`#${row.number} ${row.title}`, row.url), el("span", ` · ${group.meta(row)}`, "muted"));
      inline.append(line);
    }
    if (inline.childElementCount) details.append(inline);
    const controls = el("div", undefined, "attention-controls");
    if (group.rows.length) controls.append(action(`${count(group.rows.length)} ${group.unit}`, () => group.show(group.rows)));
    else controls.append(el("span", "Clear"));
    entry.append(title, details, controls);
    list.append(entry);
  }
  byId("attention").replaceChildren(list);
}

function intervalLabels(report, intervals = report.intervals) {
  const label = report.unit === "month" ? new Intl.DateTimeFormat(undefined, { month: "short", year: "2-digit", timeZone: "UTC" }) : shortDate;
  return intervals.map(({ date, partial, has_history }) => label.format(dateOf(date))
    + (!has_history ? " (unavailable)" : partial ? " (partial)" : ""));
}

function within(value, interval) {
  return value && dateOf(interval.from) <= dateOf(value) && dateOf(value) < dateOf(interval.until);
}

function renderDelivery(report) {
  const covered = report.intervals.filter((row) => row.has_history);
  const totals = covered.reduce((sum, row) => ({ opened: sum.opened + row.opened, closed: sum.closed + row.closed }), { opened: 0, closed: 0 });
  const balance = totals.opened - totals.closed;
  byId("delivery-summary").textContent = covered.length
    ? `${count(totals.opened)} opened · ${count(totals.closed)} closed · ${signed(balance)} opening-to-closure balance · ${pct(totals.closed, totals.opened)} closure ratio`
    : "No imported issue history for this period.";
  const labels = intervalLabels(report);
  const partial = report.intervals.map((row) => row.partial);
  const available = report.intervals.map((row) => row.has_history);
  const series = (name, field, color, dashed = false) => ({ name, color, dashed, values: report.intervals.map((row) => row[field]) });
  // Two lines: demand vs delivery. The closure mix stays in the data table.
  chart("activity", labels, [series("Opened", "opened", colors.blue), series("Total closed", "closed", colors.aqua)], {
    partial, available, extra: [series("Completed", "completed", colors.aqua), series("Not planned", "not_planned", colors.yellow), series("Other closures", "other_closed"), series("Balance", "balance"), { ...series("Closure ratio", "closure_ratio"), format: (value) => pct(value, 1) }],
    select: (index) => showIssues(`Activity · ${labels[index]}`, report.records.filter((row) => within(row.created_at, report.intervals[index]) || within(row.closed_at, report.intervals[index]))),
  });
}

function renderPullFlow(report) {
  const pr = report.pr_health;
  const flow = pr.flow || [];
  const labels = intervalLabels(report, flow);
  const series = (name, field, color, dashed = false) => ({ name, color, dashed, values: flow.map((row) => row[field]) });
  chart("pr-flow", labels, [
    series("Opened", "opened", colors.blue),
    series("Merged", "merged", colors.aqua),
    series("Closed without merging", "closed_unmerged", colors.orange, true),
  ], {
    partial: flow.map((row) => row.partial),
    available: flow.map((row) => row.has_history),
    unavailableNote: "History is unavailable before the earliest imported pull request.",
    extra: [{ name: "Net flow", values: flow.map((row) => row.opened - row.merged - row.closed_unmerged) }],
  });
}

function renderPrContributorOutcomes(metrics) {
  byId("pr-contributor-empty").hidden = metrics.first_time !== 0;
  byId("pr-contributor-metrics").hidden = metrics.first_time === 0;
  const { returned, one_pr: onePr, first_time: firstTime } = metrics;
  byId("pr-retention").replaceChildren(
    el("p", `${pct(returned, firstTime)} returned in the selected period`, "text-lg font-semibold"),
    el("p", `${count(returned)} of ${count(firstTime)} opened another PR. ${count(onePr)} opened just one.`, "statement"),
  );

  const response = byId("pr-response");
  const { feedback_checked: checked, reviewed, responded, first_response_hours: timing, awaiting_response: waiting } = metrics;
  response.replaceChildren(el("p", `Up-to-date feedback for ${count(checked)} of ${count(metrics.first_time)} first PRs.`, "statement"));
  if (!checked) return;

  const outcomes = el("dl", undefined, "grid grid-cols-2 sm:grid-cols-3 gap-3");
  for (const [label, value, detail] of [
    ["Received a human reply", pct(responded, checked), `${count(responded)} of ${count(checked)} checked`],
    ["Formally reviewed", pct(reviewed, checked), `${count(reviewed)} of ${count(checked)} checked`],
    ["Still open without a reply", count(waiting)],
  ]) {
    const item = el("div", undefined, "grid content-start");
    item.append(el("dt", label, "muted order-2"), el("dd", value, "text-xl font-semibold order-1"));
    if (detail) item.append(el("dd", detail, "muted order-3"));
    outcomes.append(item);
  }
  response.append(outcomes);
  if (timing.sample) {
    const duration = (hours) => new Intl.NumberFormat(undefined, {
      style: "unit", unit: hours >= 24 ? "day" : "hour", unitDisplay: "long", maximumFractionDigits: 1,
    }).format(hours >= 24 ? hours / 24 : hours);
    response.append(el("p", `Among PRs that got a reply, the median wait from opening was ${duration(timing.p50)}. 90% got a reply within ${duration(timing.p90)}.`, "statement"));
  }
}

function renderPrContributors(report, preserveSelection = false) {
  const { total, months, history_backfilled: historyBackfilled } = report.pr_health.contributors;
  const monthly = new Intl.DateTimeFormat(undefined, { month: "short", year: "numeric", timeZone: "UTC" });
  const labels = months.map(({ date, partial }) => monthly.format(dateOf(date)) + (partial ? " (partial)" : ""));
  const chooser = byId("pr-contributor-month");
  const availableMonths = months.filter((month) => month.has_history);
  if (!preserveSelection) {
    const selectedPeriod = el("option", "Selected period");
    selectedPeriod.value = "";
    chooser.replaceChildren(selectedPeriod, ...availableMonths.map((month) => {
      const option = el("option", monthly.format(dateOf(month.date)) + (month.partial ? " (partial)" : ""));
      option.value = month.date;
      return option;
    }));
    chooser.onchange = () => renderPrContributorOutcomes(availableMonths.find((row) => row.date === chooser.value) || total);
    chooser.value = "";
    chooser.onchange();
    byId("pr-newcomer-total").textContent = availableMonths.length ? `${count(total.first_time)} in selected period` : "";
    byId("pr-newcomer-chart-hint").hidden = !total.first_time;
    byId("pr-history-note").hidden = historyBackfilled || !months.length;
    byId("pr-contributor-outcomes").hidden = !total.first_time;
  }
  chart("pr-contributors", labels, [{ name: "New contributors", color: colors.blue, values: months.map((row) => row.first_time) }], {
    axis: "Month",
    bars: true,
    barValues: true,
    partial: months.map((row) => row.partial),
    available: months.map((row) => row.has_history),
    unavailableNote: "History is unavailable before the earliest imported pull request.",
    note: months.some((month) => month.partial) ? "Shaded months include only part of the month." : undefined,
    select: total.first_time ? (index) => {
      chooser.value = months[index].date;
      chooser.onchange();
    } : undefined,
  });
}

function renderDiscussionAge(report) {
  const buckets = report.discussion_health.unanswered_age || [0, 0, 0];
  const total = buckets.reduce((sum, value) => sum + value, 0);
  chart("discussion-age", ["0–7 days", "8–30 days", "31+ days"], [{
    name: "Unanswered", color: colors.blue, pointColors: ["#84b9f3", "#257de0", "#0f4a96"],
    values: buckets.map((value) => total ? value : null),
  }], {
    axis: "Age", bars: true,
    extra: [{ name: "Share of unanswered", values: buckets, format: (value) => pct(value, total) }],
  });
}

function renderResolution(report) {
  const dimension = byId("resolution-dimension").value;
  const names = { category: "by_category", priority: "by_priority", reporter: "by_reporter" };
  const field = names[dimension];
  const chooser = byId("resolution-value");
  const previous = chooser.value;
  const options = field ? [...new Set(report.intervals.flatMap((interval) => Object.keys(interval[field])))].sort() : [];
  byId("resolution-value-field").hidden = !field;
  chooser.replaceChildren(...options.map((name) => el("option", name)));
  if (options.includes(previous)) chooser.value = previous;
  const selected = chooser.value;
  const source = report.intervals.map((interval) => field ? interval[field][selected] : interval.resolution);
  const labels = intervalLabels(report);
  const sample = source.map((row) => row?.sample ?? 0);
  const minSample = report.kpis.min_resolution_sample;
  // The P90 tail (100+ day weeks) squashes the median line to the baseline,
  // so the chart draws the median only; P90 stays in the data table.
  chart("resolution", labels, [
    { name: "Median days to completion", color: colors.blue, fill: true, values: source.map((row) => row?.p50 ?? null) },
  ], { partial: report.intervals.map((row) => row.partial), available: report.intervals.map((row) => row.has_history), note: "P90 and sample sizes are in the chart data table.", extra: [{ name: "P90 · days", values: source.map((row) => row?.p90 ?? null) }, { name: "Completed sample", values: sample, format: (value) => `${count(value)}${value > 0 && value < minSample ? " (small sample)" : ""}` }],
    select: (index) => showIssues(`Completed issues · ${labels[index]}`, report.records.filter((row) => {
      if (row.resolution_days == null || !within(row.closed_at, report.intervals[index])) return false;
      if (dimension === "category") return row.category === selected;
      if (dimension === "priority") return capitalize(row.priority) === selected;
      if (dimension === "reporter") return groupLabel(row.reporter?.group) === selected;
      return true;
    })),
  });
}

function renderAge(report) {
  const scope = byId("age-scope").value;
  const rows = currentOpen(report).filter((row) => scope === "all" || (scope === "bugs" && row.category === "Bugs")
    || (scope === "critical" && critical(row)) || (scope === "unassigned" && row.owners.length === 0));
  const ages = rows.map((row) => row.age_days).sort((a, b) => a - b);
  const median = ages.length ? (ages[Math.floor((ages.length - 1) / 2)] + ages[Math.floor(ages.length / 2)]) / 2 : null;
  const ancient = rows.filter((row) => row.ancient).length;
  byId("age-summary").textContent = median == null ? "No open issues in this selection." : `${fmt(median)} days median age · ${count(ancient)} over ${report.kpis.ancient_days} days (${pct(ancient, rows.length)})`;
  const limits = report.kpis.age_bucket_limits;
  const ageLabels = limits.map((end, index) => `${index ? limits[index - 1] + 1 : 0}–${end} days`);
  ageLabels.push(`Over ${limits.at(-1)} days`);
  const buckets = ageLabels.map((_, index) => rows.filter((row) => row.age_bucket === index));
  chart("age", ageLabels, [{ name: "Open issues", color: colors.blue, values: buckets.map((bucket) => rows.length ? bucket.length : null),
    pointColors: ageRamp }], {
    axis: "Age", bars: true, extra: [{ name: "Share of selection", values: buckets.map((bucket) => bucket.length), format: (value) => pct(value, rows.length) }],
    select: (index) => showIssues(`Open issues · ${ageLabels[index]}`, buckets[index]),
  });
}

function renderCategories(report) {
  const completed = byId("category-scope").value === "completed";
  const records = completed ? report.records.filter((row) => row.completed && row.in_period_closed) : currentOpen(report);
  const host = byId("categories");
  if (!records.length) { host.replaceChildren(empty()); return; }
  const grouped = new Map();
  for (const row of records) {
    if (!grouped.has(row.category)) grouped.set(row.category, []);
    grouped.get(row.category).push(row);
  }
  let stop = 0;
  const legend = el("ul", undefined, "category-legend");
  let entries = [...grouped].sort((a, b) => b[1].length - a[1].length || a[0].localeCompare(b[0]));
  // Never cycle hues: past slot 8 the tail folds into a neutral "Other".
  if (entries.length > palette.length) entries = [...entries.slice(0, palette.length - 1), ["Other", entries.slice(palette.length - 1).flatMap(([, rows]) => rows)]];
  const gap = 0.5; // ~2px surface gap between adjacent fills at rendered ring size
  const stops = [];
  let slot = 0;
  entries.forEach(([label, rows], index) => {
    const color = label === "Other" ? "#9c9c9c" : palette[slot++];
    const item = el("li");
    const swatch = el("span", undefined, "swatch");
    swatch.style.setProperty("--series", color);
    item.append(swatch, action(label, () => showIssues(`${completed ? "Completed" : "Open"} · ${label}`, rows)), el("strong", `${count(rows.length)} · ${pct(rows.length, records.length)}`));
    legend.append(item);
    const start = stop;
    stop += rows.length / records.length * 100;
    if (entries.length === 1) { stops.push(`${color} 0% 100%`); return; }
    if (index > 0) stops.push(`#ffffff ${start - gap / 2}% ${start + gap / 2}%`);
    const from = index === 0 ? 0 : start + gap / 2;
    const to = Math.max(from, index === entries.length - 1 ? 100 - gap / 2 : stop - gap / 2);
    stops.push(`${color} ${from}% ${to}%`);
  });
  if (entries.length > 1) stops.push(`#ffffff ${100 - gap / 2}% 100%`);
  const ring = el("div", undefined, "donut");
  ring.setAttribute("aria-hidden", "true");
  ring.style.setProperty("--segments", stops.join(", "));
  ring.append(el("span", count(records.length)));
  host.replaceChildren(ring, legend);
}

function renderContributors(report) {
  const first = new Map();
  for (const row of report.records.filter((row) => row.reporter).sort((a, b) => a.created_at.localeCompare(b.created_at) || a.id - b.id)) {
    if (!first.has(row.reporter.key)) first.set(row.reporter.key, row.id);
  }
  const reporter = (row, group) => (row.reporter?.group || "unknown") === group;
  const assigned = (row, group) => row.open && row.owners.some((owner) => owner.group === group);
  const reportMetrics = [
    ["Issues reported", "reported", (row, group) => row.in_period_opened && reporter(row, group)],
    ["Unique reporters", "unique_reporters", (row, group) => row.in_period_opened && reporter(row, group)],
    ["First observed reporters", "first_observed_reporters", (row, group) => row.in_period_opened && reporter(row, group) && first.get(row.reporter?.key) === row.id],
    ["Open issues reported", "open_reported", (row, group) => row.open && reporter(row, group)],
    ["Open issues assigned", "open_assigned", assigned],
    ["Critical issues assigned", "critical_assigned", (row, group) => critical(row) && assigned(row, group)],
    ["Formal closures recorded", "formally_closed", (row, group) => row.in_period_closed && row.closer?.group === group],
    ["Median resolution of reported issues", "resolution", (row, group) => row.in_period_closed && row.resolution_days != null && reporter(row, group)],
  ];
  const comparison = (groups) => table(["Metric", ...groups.map((group) => group.label)], reportMetrics.map(([name, key, predicate]) => [
    name, ...groups.map((group) => {
      const metric = group[key];
      const text = key === "resolution" ? metric.p50 == null ? "No data" : `${fmt(metric.p50)}d (${count(metric.sample)})` : count(metric);
      if (metric == null || metric === 0 || (key === "resolution" && !metric.sample)) return text;
      return action(text, () => {
        const title = `${name} · ${group.label}`;
        const rows = report.records.filter((row) => predicate(row, group.group));
        if (key === "unique_reporters") showReporters(title, rows);
        else showIssues(title, rows);
      });
    }),
  ]));
  const main = report.contributors.filter((group) => !["unknown", "bot"].includes(group.group));
  const other = el("details");
  other.append(el("summary", "Bots and unknown contributors"), comparison(report.contributors.filter((group) => !main.includes(group))));
  byId("contributors").replaceChildren(comparison(main), other);
}

function renderOwnership(report) {
  const rows = report.ownership[byId("ownership-scope").value];
  const host = byId("ownership");
  const summary = action(`${count(report.kpis.unassigned)} unassigned issues`, () => showIssues("Unassigned issues", unassigned(report)));
  if (!rows.length) { host.replaceChildren(empty("No classified assignments for this view."), summary); return; }
  const list = el("ul", undefined, "ownership-bars");
  const max = rows[0].open;
  for (const row of rows.slice(0, 5)) {
    const item = el("li");
    const label = el("div", undefined, "bar-label");
    const drill = () => showIssues(`Assigned issues · ${row.label}`, rowsForIds(report, row.issue_ids));
    label.append(action(row.label, drill), el("span", `${count(row.open)} open assignments · ${count(row.critical)} critical · ${count(row.ancient)} ancient`));
    const track = el("div", undefined, "bar-track");
    track.setAttribute("aria-hidden", "true");
    const bar = el("div", undefined, "bar-total");
    bar.style.width = pct(row.open, max);
    const criticalBar = el("span", undefined, "bar-critical");
    criticalBar.style.width = pct(row.critical, row.open);
    bar.append(criticalBar);
    track.append(bar);
    item.append(label, track);
    list.append(item);
  }
  const all = action("View all assignments", () => openDialog("Open assignments", table(["Owner", "Open assignments", "Critical", "Ancient"], rows.map((row) => [
    action(row.label, () => showIssues(`Assigned issues · ${row.label}`, rowsForIds(report, row.issue_ids))), count(row.open), count(row.critical), count(row.ancient),
  ]))));
  const controls = el("div", undefined, "inline-actions");
  controls.append(summary, all);
  host.replaceChildren(list, controls);
}

function renderMilestones(report) {
  const host = byId("milestones");
  if (!report.milestones.length) { host.replaceChildren(empty("No active milestones in the import.")); return; }
  function list(milestones) {
    const result = el("ul", undefined, "milestone-list");
    for (const milestone of milestones) {
      const item = el("li");
      const heading = el("div", undefined, "milestone-title");
      heading.append(link(milestone.title, milestone.url));
      if (milestone.overdue) heading.append(el("span", "▲ Overdue", "priority high"));
      if (milestone.critical) heading.append(el("span", "! Critical open", "priority critical"));
      const progress = el("progress");
      progress.max = 100;
      progress.value = milestone.closed_percent ?? 0;
      progress.setAttribute("aria-label", `${milestone.title} issue closure share`);
      const date = milestone.due ? `Due ${longDate.format(dateOf(milestone.due))}` : "No due date";
      item.append(heading, el("p", `${date} · ${milestone.closed_percent == null ? "No imported issues" : `${fmt(milestone.closed_percent)}% closed`}`, "muted"));
      if (milestone.closed_percent != null) item.append(progress);
      const drill = el("div", undefined, "inline-actions");
      drill.append(action(`${count(milestone.open)} outstanding`, () => showIssues(milestone.title, rowsForIds(report, milestone.issue_ids))),
        el("span", `${count(milestone.critical)} critical · ${count(milestone.unassigned)} unassigned`, "muted"));
      item.append(drill);
      result.append(item);
    }
    return result;
  }
  host.replaceChildren(list(report.milestones.slice(0, 4)));
  if (report.milestones.length > 4) host.append(action("View all milestones", () => openDialog("Active milestones", list(report.milestones))));
}

const repoIcon = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true"><path stroke-linecap="round" stroke-linejoin="round" d="M6.5 2H20v20H6.5A2.5 2.5 0 014 19.5v-15A2.5 2.5 0 016.5 2zM4 19.5A2.5 2.5 0 016.5 17H20"/></svg>';

function renderRepositoryChooser(report) {
  const repositories = report.repositories || [];
  const chooser = byId("repository-select");
  byId("repository-field").hidden = repositories.length < 2;
  byId("repo-block").hidden = repositories.length === 0;
  const names = repositories.map((repo) => repo.name);
  // Rebuild only when the imported repository list changes, keeping selection.
  if ([...chooser.options].map((option) => option.value).join("\n") !== names.join("\n")) {
    chooser.replaceChildren(...repositories.map((repo) => {
      const option = el("option", repo.name);
      option.value = repo.name;
      return option;
    }));
  }
  const selected = names.find((name) => name.toLowerCase() === (report.repository?.name || "").toLowerCase());
  chooser.value = selected || "";
  // Sidebar lists every imported repository so the current one is visible without opening a menu.
  byId("repo-list").replaceChildren(...repositories.map((repo) => {
    const active = repo.name === selected;
    const button = el("button", undefined, `repo-link${active ? " active" : ""}`);
    button.type = "button";
    button.title = repo.name;
    button.innerHTML = repoIcon;
    button.append(el("span", repo.name, "truncate"));
    if (active) button.setAttribute("aria-current", "true");
    button.addEventListener("click", () => {
      if (chooser.value === repo.name) return;
      chooser.value = repo.name;
      refresh();
    });
    return button;
  }));
}

function renderHeader(report) {
  const repository = report.repository;
  renderRepositoryChooser(report);
  const heading = byId("repository");
  const name = repository?.name || "";
  const slash = name.indexOf("/");
  if (slash > 0) {
    heading.replaceChildren(el("span", `${name.slice(0, slash)}/`, "font-medium text-ink2"), el("span", name.slice(slash + 1)));
  } else {
    heading.textContent = name || "No repository metadata in the import";
  }
  const github = byId("github-repo");
  const safe = link("", repository?.url);
  github.hidden = safe.tagName !== "A";
  if (!github.hidden) github.href = safe.href;
  const utc = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short", timeZone: "UTC" });
  byId("sync").textContent = report.last_sync ? `Last successful sync ${utc.format(dateOf(report.last_sync))} UTC` : "Last successful sync unavailable";
  const end = new Date(dateOf(report.range.end).getTime() - 1);
  byId("status").textContent = `${longDate.format(dateOf(report.range.start))} – ${longDate.format(end)} UTC · ${count(report.records.length)} imported issues`;
}

function render(report) {
  byId("skeleton").hidden = true;
  byId("dashboard").hidden = false;
  renderHeader(report);
  renderHealth(report);
  renderAttention(report);
  renderDelivery(report);
  renderPullFlow(report);
  renderPrContributors(report);
  renderDiscussionAge(report);
  renderResolution(report);
  renderAge(report);
  renderCategories(report);
  renderContributors(report);
  renderOwnership(report);
  renderMilestones(report);
  const k = report.kpis;
  byId("unassigned-summary").textContent = `${count(k.unassigned)} unassigned · ${pct(k.unassigned, k.backlog)} of backlog · ${count(k.critical_unassigned)} critical`;
  const rows = unassigned(report).slice(0, 6);
  byId("unassigned").replaceChildren(rows.length ? issueTable(rows) : empty("No unassigned open issues."));
}

function promptForCustomRange() {
  state.request?.abort();
  state.request = null;
  state.report = null;
  byId("skeleton").hidden = true;
  byId("dashboard").hidden = true;
  byId("dashboard").removeAttribute("aria-busy");
  byId("refresh").disabled = false;
  byId("status").textContent = "Choose a start and end date, then refresh data.";
}

async function refresh() {
  const period = byId("period").value;
  const query = new URLSearchParams({ period });
  const repository = byId("repository-select").value;
  if (repository) query.set("repo", repository);
  if (period === "custom") {
    if (!byId("from").value || !byId("to").value) {
      promptForCustomRange();
      return;
    }
    query.set("from", byId("from").value);
    query.set("to", byId("to").value);
  }
  state.request?.abort();
  const request = new AbortController();
  state.request = request;
  byId("refresh").disabled = true;
  byId("dashboard").setAttribute("aria-busy", "true");
  byId("status").textContent = "Loading issue data…";
  try {
    const response = await fetch(`/api/issues/health?${query}`, { cache: "no-store", signal: request.signal });
    if (!response.ok) {
      const message = [400, 404].includes(response.status) ? await response.text() : "Could not load issue data.";
      throw new Error(message);
    }
    const report = await response.json();
    if (request.signal.aborted) return;
    state.report = report;
    render(report);
  } catch (error) {
    if (request.signal.aborted) return;
    if (state.report) renderRepositoryChooser(state.report);
    const previous = state.report?.repository?.name;
    byId("status").textContent = `${error.message}${previous ? ` Still showing ${previous}.` : ""}`;
  } finally {
    if (state.request === request) {
      byId("skeleton").hidden = true;
      byId("refresh").disabled = false;
      byId("dashboard").removeAttribute("aria-busy");
    }
  }
}

byId("filters").addEventListener("submit", (event) => { event.preventDefault(); refresh(); });
byId("repository-select").addEventListener("change", refresh);
byId("period").addEventListener("change", () => {
  const custom = byId("period").value === "custom";
  byId("custom-dates").hidden = !custom;
  if (custom) {
    promptForCustomRange();
    byId("from").focus();
  } else {
    refresh();
  }
});
for (const id of ["from", "to"]) byId(id).addEventListener("change", promptForCustomRange);
for (const [ids, renderer] of [
  [["resolution-dimension", "resolution-value"], renderResolution], [["age-scope"], renderAge],
  [["category-scope"], renderCategories], [["ownership-scope"], renderOwnership],
]) {
  for (const id of ids) byId(id).addEventListener("change", () => { if (state.report) renderer(state.report); });
}
byId("all-unassigned").addEventListener("click", () => showIssues("Unassigned issues", unassigned(state.report)));

// Sidebar: off-canvas below lg, scrollspy highlights the section in view.
const sidebar = byId("sidebar");
const navBackdrop = byId("nav-backdrop");
const navToggle = byId("nav-toggle");
const navLinks = [...document.querySelectorAll("[data-nav]")];
function setNav(open) {
  sidebar.classList.toggle("-translate-x-full", !open);
  navBackdrop.classList.toggle("hidden", !open);
  navToggle.setAttribute("aria-expanded", String(open));
}
navToggle.addEventListener("click", () => setNav(sidebar.classList.contains("-translate-x-full")));
navBackdrop.addEventListener("click", () => setNav(false));
for (const link of navLinks) link.addEventListener("click", () => { if (window.innerWidth < 1024) setNav(false); });
// Any in-page anchor (nav or attention jump) reveals a collapsed detail section first.
document.addEventListener("click", (event) => {
  const anchor = event.target.closest?.("a[href^='#']");
  if (!anchor) return;
  document.getElementById(anchor.hash.slice(1))?.closest("details")?.setAttribute("open", "");
});
const spy = new IntersectionObserver((entries) => {
  for (const entry of entries) {
    if (!entry.isIntersecting) continue;
    for (const link of navLinks) link.classList.toggle("active", link.hash === entry.target.dataset.spy);
  }
}, { rootMargin: "-20% 0px -70% 0px" });
for (const section of document.querySelectorAll("[data-spy]")) spy.observe(section);
let resize;
window.addEventListener("resize", () => {
  clearTimeout(resize);
  if (state.report) resize = setTimeout(() => {
    if (!state.report) return;
    renderDelivery(state.report);
    renderPullFlow(state.report);
    renderPrContributors(state.report, true);
    renderDiscussionAge(state.report);
    renderResolution(state.report);
    renderAge(state.report);
  }, 100);
});
refresh();
