import { h } from 'preact'
import { useEffect, useState } from 'preact/hooks'
import {
  AlertTriangle,
  ArrowLeft,
  ArrowRight,
  ChevronRight,
  X,
  LoaderCircle,
  Tornado,
  Waves,
  CloudLightning,
  MapPin,
  CloudRain,
  Radio,
  Target,
} from 'lucide'
import { countOf } from './weather.js'
import { request, timeline } from './api.js'

// Show only affirmative evidence from the requested incident or segment.
export function Threat({ evidence, phenomena }) {
  // Multiple counties often repeat the same threat.
  const tags = new Set()
  for (const item of [evidence].flat()) {
    if (item?.emergency) tags.add(phenomena === 'TO' ? 'Tornado emergency' : 'Flash flood emergency')
    if (item?.damage_threat) tags.add(item.damage_threat[0] + item.damage_threat.slice(1).toLowerCase() + ' damage threat')
  }
  return tags.size ? <span class="threats">{[...tags].map(t => <span class={t.endsWith('emergency') ? 'urgent' : ''}>{t}</span>)}</span> : null
}

// Render the library's SVG nodes without interpreting untrusted markup.
export function Icon({ icon, size = 17 }) {
  return (
    <svg
      aria-hidden="true"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="1.9"
      stroke-linecap="round"
      stroke-linejoin="round"
    >
      {icon.map(([tag, props]) => h(tag, props))}
    </svg>
  )
}
// Every symbol-only control exposes the same text to keyboard and pointer users.
export function Tool({ icon, label, onClick, active, ...props }) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={onClick}
      class={'tool' + (active ? ' on' : '')}
      {...props}
    >
      <Icon icon={icon} size={18} />
    </button>
  )
}
// Use consistent language and symbols across navigation levels.
export function badgeIcon(f) {
  if (f.layer === 'lsr') return MapPin
  if (f.layer === 'mcd') return Radio
  if (f.layer === 'ero') return CloudRain
  if (f.layer === 'spc_outlook') return Target
  if (f.layer === 'watches') return AlertTriangle
  return (
    { TO: Tornado, SV: CloudLightning, FF: Waves, FL: Waves }[f.properties.incident?.phenomena] ||
    AlertTriangle
  )
}
// Keep an unsubmitted selection stable while live snapshots refresh the parent.
export function DraftSelect({ initial, children, ...props }) {
  // Only a remounted form can replace the draft with applied filters.
  const [value, set] = useState(initial)
  return (
    <select {...props} value={value} onChange={(e) => set(e.currentTarget.value)}>
      {children}
    </select>
  )
}
// Keep drill-down tabs linkable without a complex focus model.
export function Tabs({ items, value, change }) {
  return (
    <nav class="tabs">
      {Object.entries(items).map(([key, label]) => (
        <button key={key} aria-current={key === value ? 'page' : undefined} onClick={() => change(key)}>
          {label}
        </button>
      ))}
    </nav>
  )
}
// Stop obsolete requests and never display results from a different key.
export function useRequest(path, params = {}, revision = 0, session = 0) {
  // Recreate the effect only when the requested resource or parameters change.
  const key = session + ':' + path + JSON.stringify(params)
  // A manual retry must also work while paused.
  const [version, retry] = useState(0)
  // Loading, empty and error are mutually exclusive states.
  const [state, set] = useState({})
  useEffect(() => {
    if (!path) return
    // Abort both in-flight fetches and stale sample promises.
    const c = new AbortController()
    ;(path.endsWith('/products') ? timeline : request)(path, params, c.signal)
      .then((data) => {
        if (!c.signal.aborted) set({ key, data, received: Date.now() })
      })
      .catch((e) => {
        if (!c.signal.aborted)
          set((old) => ({
            key,
            data: old.key === key ? old.data : null,
            error: e.name === 'TimeoutError' ? 'Request timed out.' : e.message,
          }))
      })
    return () => c.abort()
  }, [key, revision, version])
  return {
    ...(state.key === key ? state : {}),
    retry: () => {
      set((old) => (old.data ? old : {}))
      retry((v) => v + 1)
    },
  }
}
// Never display old monitoring data after failure or two missed updates.
export function useMonitor(path, tick, session) {
  // Scope successful reads to the current live session.
  const result = useRequest(path, {}, tick, session)
  // Expire even when a slow request is superseded by the next tick.
  const [, refresh] = useState(0)
  useEffect(() => {
    if (!result.received) return
    // Keep the deadline independent of event-stream activity.
    const timer = setTimeout(() => refresh(Date.now()), result.received + 60000 - Date.now())
    return () => clearTimeout(timer)
  }, [result.received])
  if (result.error || (result.received && Date.now() - result.received >= 60000))
    return { retry: result.retry, error: {
      health: 'Health status unavailable.',
      metrics: 'Metrics unavailable.',
      'alerting/status': 'Alert status unavailable.',
    }[path] }
  return result
}
// Keep retry controls adjacent to the affected view.
export function Pending({ state }) {
  if (state.error)
    return (
      <div class="notice" role="alert">
        {state.error} <button onClick={state.retry}>Retry</button>
      </div>
    )
  return (
    <div class="empty" role="status">
      <Icon icon={LoaderCircle} /> Loading...
    </div>
  )
}
// Enumerate facts including legitimate zero values.
export function Facts({ rows }) {
  return (
    <dl>
      {Object.entries(rows)
        .filter(([, v]) => v != null && v !== '')
        .map(([k, v]) => (
          <div key={k}>
            <dt>{k}</dt>
            <dd>{v}</dd>
          </div>
        ))}
    </dl>
  )
}
// Match the two source contradiction codes counted in emwin-parser/src/quality.rs.
export function Issues({ issues = [] }) {
  return issues.length ? (
    issues.map((i, n) => (
      <section class="notice" key={n}>
        <div>
          {i.code === 'aag_temporal_conflict' || i.code === 'shef_creation_date_mismatch'
            ? 'Source date/time contradiction'
            : 'Parser diagnostic'}
        </div>
        <b>{i.code}</b>
        <p>{i.message}</p>
        {i.line && <pre>{i.line}</pre>}
      </section>
    ))
  ) : (
    <p class="empty">No issues reported.</p>
  )
}
// Keep long lists bounded to one page without discarding access to older results.
export function Pager({ page, previous, next }) {
  if (!previous && !next) return null
  return (
    <div class="pager">
      <Tool icon={ArrowLeft} label="Previous page" disabled={!previous} onClick={previous} />
      Page {page}
      <Tool icon={ArrowRight} label="Next page" disabled={!next} onClick={next} />
    </div>
  )
}
// Preserve the map and expose a return path at every depth.
export function Subhead({ heading, back, close }) {
  return (
    <div class="row subhead">
      <button onClick={back}>
        <Icon icon={ArrowLeft} />
        {heading}
      </button>
      <Tool label="Close details" icon={X} onClick={close} />
    </div>
  )
}
// Make the original bulletin reachable from each summary.
export function ProductRow({ product: p, open }) {
  return (
    <button class="item" onClick={() => open(p.product_id)}>
      <span>
        <strong>{p.title || p.filename}</strong>
        <small>
          {p.filename} ·{' '}
          {new Date(p.source_timestamp_utc * 1000).toISOString().slice(0, 16).replace('T', ' ')} UTC
        </small>
        {p.issue_count > 0 && <small class="warn">{countOf(p.issue_count, 'issue')}</small>}
      </span>
      <Icon icon={ChevronRight} />
    </button>
  )
}
