import { useId, useMemo, useState } from "react";
import type { ModelMetricsEntry } from "../App";
import "./RouterDashboard.css";

export interface Timeline {
  live_only?: boolean;
  history: [requests: number, successes: number, tokens: number][];
  history_by_model?: Record<string, Timeline["history"]>;
  step: number;
  start: number | null;
  end: number;
}

const providerOf = (key: string) => key.split("::", 1)[0];
const modelOf = (key: string) => key.replace(/^[^:]+::/, "");

export function useRouterFilters(rows: Record<string, ModelMetricsEntry> | null, timeline: Timeline | null) {
  const [provider, setProvider] = useState("");
  const [model, setModel] = useState("");
  const { providers, models, metrics, filteredTimeline } = useMemo(() => {
    const keys = Object.keys(rows ?? {}).sort();
    const providers = [...new Set(keys.map(providerOf))];
    const models = keys.filter(key => !provider || providerOf(key) === provider);
    const selected = models.filter(key => !model || model === key);
    const metrics = rows && Object.fromEntries(selected.map(key => [key, rows[key]]));
    let filteredTimeline = timeline;
    if (provider || model) {
      // Never show aggregate curves beside filtered totals on an older daemon.
      const series = timeline?.history_by_model;
      filteredTimeline = null;
      if (timeline && series && selected.every(key => series[key]?.length === timeline.history.length)) {
        const history: Timeline["history"] = timeline.history.map(() => [0, 0, 0]);
        for (const key of selected) {
          series[key].forEach(([requests, successes, tokens], i) => {
            history[i][0] += requests;
            history[i][1] += successes;
            history[i][2] += tokens;
          });
        }
        filteredTimeline = { ...timeline, history };
      }
    }
    return { providers, models, metrics, filteredTimeline };
  }, [rows, timeline, provider, model]);

  const filters = (
    <>
      <label className="router-filter">Fournisseur
        <select className="router-metrics-period-select" value={provider} onChange={event => {
          const value = event.target.value;
          setProvider(value);
          if (value && providerOf(model) !== value) setModel("");
        }}>
          <option value="">Tous les fournisseurs</option>
          {provider && !providers.includes(provider) && <option value={provider}>{provider}</option>}
          {providers.map(name => <option key={name} value={name}>{name}</option>)}
        </select>
      </label>
      <label className="router-filter">Modèle
        <select className="router-metrics-period-select" value={model} onChange={event => setModel(event.target.value)}>
          <option value="">Tous les modèles</option>
          {model && !models.includes(model) && <option value={model}>{modelOf(model)}</option>}
          {models.map(key => <option key={key} value={key}>
            {provider ? modelOf(key) : modelOf(key) + " · " + providerOf(key)}
          </option>)}
        </select>
      </label>
      {(provider || model) && <button type="button" className="btn-secondary" onClick={() => {
        setProvider("");
        setModel("");
      }}>Effacer les filtres</button>}
    </>
  );
  return { metrics, filteredTimeline, filters };
}

const number = new Intl.NumberFormat("fr-FR", { maximumFractionDigits: 1 });
const fmt = number.format;

function Curves({ lines, colors, active }: { lines: number[][]; colors: string[]; active?: number }) {
  const id = useId();
  const max = lines.reduce((peak, line) => line.reduce((a, b) => Math.max(a, b), peak), 1);
  const x = (i: number) => lines[0].length === 1 ? 50 : 100 * i / (lines[0].length - 1);
  const y = (v: number) => 98 - 94 * v / max;
  return (
    <svg aria-hidden="true" viewBox="0 0 100 100" preserveAspectRatio="none">
      {lines.map((values, i) => {
        const points = values.length === 1 ? `0,${y(values[0])} 100,${y(values[0])}`
          : values.map((v, j) => `${x(j)},${y(v)}`).join(" ");
        return (
          <g key={i}>
            <linearGradient id={id + i} x2="0" y2="1">
              <stop stopColor={colors[i]} stopOpacity=".32" />
              <stop offset="1" stopColor={colors[i]} stopOpacity=".03" />
            </linearGradient>
            <polygon points={`0,100 ${points} 100,100`} fill={`url(#${id + i})`} />
            <polyline points={points} fill="none" stroke={colors[i]} strokeWidth="2" vectorEffect="non-scaling-stroke" />
          </g>
        );
      })}
      {active !== undefined && <line x1={x(active)} x2={x(active)} y2="100" stroke="currentColor" opacity=".5" vectorEffect="non-scaling-stroke" />}
    </svg>
  );
}

function Activity({ timeline }: { timeline: Timeline }) {
  const { history, step, start, end } = timeline;
  const [position, select] = useState(history.length - 1);
  const selected = Math.min(position, history.length - 1);
  const date = new Intl.DateTimeFormat("fr-FR", {
    day: "numeric", month: "short", ...(step < 86400 ? { hour: "2-digit", minute: "2-digit" } : { year: "2-digit" }),
  });
  const label = (i: number) => date.format(1000 * Math.max(start ?? 0, end - (history.length - i) * step));
  const [requests, successes] = history[selected];
  const range = label(selected) + " – " + label(selected + 1);
  const ticks = history.length === 7 ? 4 : Math.min(history.length, 5);
  return (
    <section className="router-activity">
      <h3>Activité du routeur · par {step === 3600 ? "heure" : step === 86400 ? "jour" : "tranche de 30 jours"}</h3>
      <div className="router-legend">
        <span>{range}</span>
        <span>Requêtes <b>{fmt(requests)}</b></span>
        <span>Réussies <b>{fmt(successes)}</b></span>
        <span>Échecs <b>{fmt(requests - successes)}</b></span>
      </div>
      <div className="router-plot" onPointerMove={e => {
        const rect = e.currentTarget.getBoundingClientRect();
        select(Math.round(Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width)) * (history.length - 1)));
      }}>
        <Curves lines={[history.map(v => v[0]), history.map(v => v[1])]} colors={["#429aff", "#20c997"]} active={selected} />
        <input type="range" min={0} max={history.length - 1} value={selected}
          aria-label="Explorer les intervalles du graphique"
          aria-valuetext={`${range}, ${requests} requêtes, ${successes} réussies, ${requests - successes} échecs`}
          onChange={e => select(e.target.valueAsNumber)} />
      </div>
      <div className="router-ticks">{Array.from({ length: ticks }, (_, i) =>
        <span key={i}>{label(Math.round(i * (history.length - 1) / Math.max(1, ticks - 1)))}</span>)}</div>
    </section>
  );
}

export function RouterDashboard({ metrics, timeline }: { metrics: Record<string, ModelMetricsEntry>; timeline: Timeline | null }) {
  const rows = Object.values(metrics);
  const sum = (get: (row: ModelMetricsEntry) => number) => rows.reduce((n, row) => n + get(row), 0);
  const total = sum(m => m.total_requests);
  const ok = sum(m => m.successful_requests);
  const rate = total ? 100 * ok / total : 0;
  const history = timeline?.history ?? [];
  return (
    <div className="router-dashboard">
      <div className="router-cards">
        <article>Requêtes<strong>{fmt(total)}</strong>
          {history.length > 1 && <Curves lines={[history.map(v => v[0])]} colors={["#429aff"]} />}
          <footer>{rows.length} modèle{rows.length > 1 ? "s" : ""}</footer>
        </article>
        <article>Taux de réussite<strong>{total ? (rate < 100 && rate >= 99.95 ? "< 100" : fmt(rate)) + " %" : "—"}</strong>
          <progress aria-label="Taux de réussite" max={100} value={rate} />
          <footer>{fmt(ok)} réussies · {fmt(sum(m => m.failed_requests))} échecs</footer>
        </article>
        <article>Tokens<strong>{fmt(sum(m => m.total_tokens))}</strong>
          {history.length > 1 && <Curves lines={[history.map(v => v[2])]} colors={["#20c997"]} />}
          <footer>{ok ? fmt(sum(m => m.total_tokens) / ok) + " par succès" : "Aucun succès"}</footer>
        </article>
        <article>Latence moyenne<strong>{ok ? fmt(sum(m => m.total_latency_ms) / ok) + " ms" : "—"}</strong>
          <footer>Requêtes réussies uniquement</footer>
        </article>
      </div>
      {timeline && history.length > 1 && <Activity timeline={timeline} />}
      {timeline && history.length === 1 && <p>Les données couvrent un seul intervalle de 30 jours. Choisissez une période plus courte pour voir le détail.</p>}
    </div>
  );
}
