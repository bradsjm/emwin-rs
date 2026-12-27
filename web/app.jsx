import { render } from 'preact'
import { useEffect, useMemo, useRef, useState } from 'preact/hooks'
import L from 'leaflet'
import { Radar, Map, Files, Siren, Pause, Play, RefreshCw, X, Clock3, ChevronDown } from 'lucide'
import { connect } from './live.js'
import { demo, demoTime, snapshot } from './api.js'
import { layers, matches, boundsOf } from './weather.js'
import { Icon, Tool } from './ui.jsx'
import { Activity, Ribbon, Tray } from './overview.jsx'
import { WeatherMap, fit } from './map.jsx'
import { Archive, Incident, Inspector } from './workspace.jsx'
import 'leaflet/dist/leaflet.css'
import './style.css'

// Never mix an exercise timestamp with a live snapshot.
const now = () => (demo ? demoTime : Date.now())
// Keep the workspace identity and all filters in shareable URLs.
const readQuery = () => Object.fromEntries(new URLSearchParams(location.search))
// Store only valid menu choices and numeric bounds.
const windows = [15, 60, 180, 720, 1440]
// Clear drill-down parameters together, while retaining filters and map position.
const clear = {
  returnTab: null,
  cellBox: null,
  incident: null,
  product: null,
  tab: null,
  step: null,
  cell: null,
  collapsed: null,
  tray: null,
  feature: null,
}
// Keep an empty map visible while the reference layer loads.
const empty = { features: [], hotspots: [], caps: [], errors: [] }
// Make mode, navigation and the clock available above every drill-down.
function Header({ q, navigate, state, end, toggle, reload }) {
  // Show the time of the displayed data, not a separate wall clock.
  const display = new Date(end).toUTCString()
  return (
    <header>
      <h1>
        <span>
          <Icon icon={Radar} size={25} />
        </span>
        Stormscope
      </h1>
      <nav>
        {[
          ['map', 'Map', Map],
          ['incidents', 'Incidents', Siren],
          ['products', 'Products', Files],
        ].map(([key, text, icon]) => (
          <button
            aria-current={(q.screen || 'map') === key ? 'page' : undefined}
            onClick={() => navigate(key)}
          >
            <Icon icon={icon} size={17} />
            {text}
          </button>
        ))}
      </nav>
      <div class="connection">
        <button
          class={'status ' + (state === 'Live' ? 'ok' : '')}
          title={demo ? 'Switch to API data' : 'Switch to an illustrative exercise'}
          onClick={() => (location.search = demo ? '?mode=live' : '?mode=demo')}
        >
          <i />
          {state}
        </button>
        <time dateTime={new Date(end).toISOString()}>
          <span>{display.slice(5, 16)} · </span>
          {display.slice(17, 22)} UTC
        </time>
        {!demo && (
          <Tool icon={q.at ? Play : Pause} label={q.at ? 'Resume live' : 'Pause live'} onClick={toggle} />
        )}
        <Tool icon={RefreshCw} label="Refresh" onClick={reload} />
      </div>
    </header>
  )
}
// Provide exact UTC scrubbing in addition to the rolling report window.
function TimeBar({ q, minutes, change, end }) {
  // Paused snapshots stay fixed when the lookback changes.
  const [detail, set] = useState(false)
  return (
    <div class="timebar">
      {detail && (
        <div class="clockmenu fields">
          <div class="row">
            <h3>Data as of · UTC</h3>
            <Tool label="Close time controls" icon={X} onClick={() => set(false)} />
          </div>
          <input
            type="datetime-local"
            aria-label="Data cutoff in UTC"
            value={new Date(end).toISOString().slice(0, 16)}
            max={new Date(now()).toISOString().slice(0, 16)}
            onChange={(e) => {
              if (e.target.value && e.target.validity.valid)
                change({ at: String(Date.parse(e.target.value + 'Z')) })
            }}
          />
          <input
            type="range"
            aria-label="Minutes before now"
            min="-1440"
            max="0"
            step="5"
            value={Math.round((end - now()) / 60000)}
            onInput={(e) =>
              change(
                { at: e.target.value === '0' ? null : String(now() + Number(e.target.value) * 60000) },
                true,
              )
            }
          />
          <div class="row">
            <label>Forecast valid</label>
            <select
              aria-label="Forecast lead time"
              value={q.lead || '0'}
              onChange={(e) => change({ lead: e.target.value })}
            >
              {[0, 1, 3, 6, 12, 24, 48, 72].map((h) => (
                <option value={h}>{h ? '+' + h + 'h' : 'At cutoff'}</option>
              ))}
            </select>
          </div>
          <button
            class="primary"
            onClick={() => {
              change({ at: null, lead: null })
              set(false)
            }}
          >
            {demo ? 'Reset exercise' : 'Return to live'}
          </button>
        </div>
      )}
      <button class="clock" aria-expanded={detail} onClick={() => set(!detail)}>
        <Icon icon={Clock3} />
        {+q.lead ? '+' + q.lead + 'h' : 'Window'}
        <Icon icon={ChevronDown} size={13} />
      </button>
      {windows.map((v) => (
        <button aria-pressed={minutes === v} onClick={() => change({ minutes: String(v) })}>
          {v < 60 ? v + 'm' : v / 60 + 'h'}
        </button>
      ))}
    </div>
  )
}
// Keep observations in observation-time order, even with delayed bulletins.
function featureTime(f) {
  return Date.parse(f.properties.weather?.observed_at) || f.properties.source_timestamp_utc * 1000
}
// Own the map, URL and data snapshot independently of the sidebar's current depth.
function App() {
  // Browser back restores the entire filter and selection context.
  const [q, setQuery] = useState(readQuery)
  // The Leaflet instance is never re-created on receipt of a weather event.
  const mapRef = useRef(),
    dock = useRef()
  // The viewport is the authoritative spatial extent for summary and layer requests.
  const [box, setBox] = useState(null)
  // The base layer has no dependency on the archive.
  const [atlas, setAtlas] = useState(null)
  // Fixed request clock and immutable response prevent cross-window mixing.
  const [data, setData] = useState(empty)
  // Invalidate snapshots only on batched changes, never per stream message.
  const [rev, bump] = useState(0)
  // Preserve page cursors while an inspector temporarily replaces its parent panel.
  const pages = useRef({})
  // Queue one follow-up snapshot if notifications outpace the server.
  const refreshing = useRef(false),
    queued = useRef(false)
  // Communicate delays and failures without replacing the last good snapshot.
  const [busy, setBusy] = useState(true),
    [state, setState] = useState('connecting'),
    [loss, setLoss] = useState('')
  // Preserve the selected shape when panning away from it.
  const [pinned, pin] = useState(null),
    [cluster, setCluster] = useState(null)
  // Validate URL-controlled clocks before constructing any dates.
  const at = +q.at > 0 && +q.at <= now() ? +q.at : null
  // Limit the rolling and projected intervals to the offered options.
  const minutes = windows.includes(+q.minutes) ? +q.minutes : 60,
    lead = [1, 3, 6, 12, 24, 48, 72].includes(+q.lead) ? +q.lead : 0
  // Align relative ages and timelines with the last completed request.
  const end = at || data.end || now()
  // An explicit empty layer selection is distinct from the default view.
  const enabled = useMemo(
    () => (q.layers ? q.layers.split(',').filter((x) => Object.hasOwn(layers, x)) : Object.keys(layers)),
    [q.layers],
  )
  // Update only named fields so a map pan cannot destroy active filters.
  function change(fields, replace = false) {
    // Preserve the current mode when replacing a selection.
    const url = new URL(location.href)
    // Remove inactive controls rather than retaining stale values.
    for (const [k, v] of Object.entries(fields))
      if (v == null || v === '') url.searchParams.delete(k)
      else url.searchParams.set(k, v)
    if (url.href === location.href) return
    history[replace ? 'replaceState' : 'pushState'](null, '', url)
    setQuery(readQuery())
  }
  // Keep keyboard users in context when the drill-down depth changes.
  useEffect(() => {
    // Restore links without reusing a screen-space report cluster.
    function restore() {
      setQuery(readQuery())
      setCluster(null)
    }
    window.addEventListener('popstate', restore)
    fetch('./atlas.json')
      .then((r) => r.json())
      .then(setAtlas)
      .catch(() => setLoss('Base map unavailable. Reload the page.'))
    return () => window.removeEventListener('popstate', restore)
  }, [])
  // Subscribe before taking the live snapshot, then reconcile changes in batches.
  useEffect(() => {
    if (demo || at) return
    // Even a quiet stream needs to age out expired hazards.
    const stop = connect({ onState: setState, onLoss: setLoss, onRefresh: reload })
    // Refresh for forecast validity changes, timeouts and delayed archive writes.
    const timer = setInterval(reload, 60000)
    return () => {
      stop()
      clearInterval(timer)
    }
  }, [at])
  // Do not continually cancel an expensive archive query under sustained load.
  function reload() {
    if (refreshing.current) {
      queued.current = true
      return
    }
    bump((n) => n + 1)
  }
  useEffect(() => {
    if (!box) return
    // Abort outdated viewport and clock requests before publishing any results.
    const c = new AbortController()
    refreshing.current = true
    setBusy(true)
    // Batch the repeated view events from interactive zooming and time scrubbing.
    const timer = setTimeout(async () => {
      // Resolve each request on one clock.
      const result = await snapshot(
        box,
        at || now(),
        minutes,
        lead,
        box.max_lon - box.min_lon > 25 ? 2 : box.max_lon - box.min_lon > 4 ? 3 : 4,
        c.signal,
      )
      if (!c.signal.aborted) {
        refreshing.current = false
        setData(result)
        setBusy(false)
        if (queued.current) {
          queued.current = false
          reload()
        }
      }
    }, 130)
    return () => {
      clearTimeout(timer)
      c.abort()
    }
  }, [box, at, minutes, lead, rev])
  // Limit the activity list to enabled and explicitly matching features.
  const rows = useMemo(
    () =>
      data.features
        .filter((f) => enabled.includes(f.layer) && matches(f, q))
        .sort((a, b) => featureTime(b) - featureTime(a)),
    [data, enabled, q.office, q.state, q.watch, q.hazard, q.issues],
  )
  // Avoid displaying a different incident when the URL changes.
  const selected = data.features.find((f) =>
    q.product
      ? String(f.properties.product_id) === q.product && (!q.feature || q.feature === f.id)
      : q.incident === f.id,
  )
  // Off-screen geometry is used only in the inset for the same displayed snapshot.
  const focus =
    selected ||
    (pinned &&
    pinned.end === data.end &&
    (q.product ? String(pinned.f.properties.product_id) === q.product : pinned.f.id === q.incident)
      ? pinned.f
      : null)
  // Update history in place for continuous map gestures.
  function move(map, bounds) {
    // Serialize center and zoom to precision below one screen pixel.
    const point = map.getCenter()
    change({ view: [point.lat.toFixed(6), point.lng.toFixed(6), map.getZoom()].join(',') }, true)
    setBox((prev) => (JSON.stringify(bounds) === JSON.stringify(prev) ? prev : bounds))
  }
  // Leave drill-down views and retain the current extent.
  function reset() {
    change({ ...clear, feed: null })
    setCluster(null)
  }
  // Open an independent search or the activity feed.
  function navigate(screen) {
    setCluster(null)
    change({ ...clear, screen, feed: null })
  }
  // Return one level while retaining filters and selection.
  function back() {
    if (q.product) change({ product: null, feature: null, tab: q.returnTab, returnTab: null })
    else if (q.incident) change({ incident: null, step: null, tab: null })
    else if (q.cell) change({ cell: null })
    else reset()
  }
  // Restore the incident evidence tab on return from the product inspector.
  function openProduct(id) {
    change({
      product: String(id),
      returnTab: q.incident && !q.product ? q.tab : q.returnTab,
      tab: null,
      feature: null,
      collapsed: null,
    })
  }
  // Route cells, incidents and products to the matching panels.
  function open(f) {
    setCluster(null)
    if (!f.layer) {
      // Keep cell bounds in the URL as ranked cells can change during zoom.
      const extent = boundsOf(L.geoJSON(f).getBounds())
      change({ ...clear, cell: f.id, cellBox: Object.values(extent).join(',') })
      fit(mapRef.current, [f])
    } else {
      pin({ f, end: data.end })
      change({
        incident: f.properties.incident ? f.id : null,
        product: f.properties.incident ? null : String(f.properties.product_id),
        feature: f.id,
        tab: null,
        collapsed: null,
        step: null,
        tray: null,
      })
    }
  }
  // Requery the exact selected cell independently from the main map zoom.
  const [region, setRegion] = useState(null)
  useEffect(() => {
    setRegion(null)
    if (!q.cell || !q.cellBox) return
    // Parse the selected box in the same order used when serializing.
    const [min_lon, max_lon, min_lat, max_lat] = q.cellBox.split(',').map(Number)
    // Discard superseded cell results when returning to the national view.
    const c = new AbortController()
    snapshot({ min_lon, max_lon, min_lat, max_lat }, data.end || now(), minutes, lead, 4, c.signal).then(
      (r) => {
        if (!c.signal.aborted) setRegion(r)
      },
    )
    return () => c.abort()
  }, [q.cell, q.cellBox, data.end, minutes, lead])
  useEffect(() => {
    // Dismiss filters before any deeper selection.
    function escape(e) {
      if (e.key === 'Escape') {
        if (q.tray) change({ tray: null })
        else back()
      }
    }
    window.addEventListener('keydown', escape)
    return () => window.removeEventListener('keydown', escape)
  })
  useEffect(() => {
    if (dock.current) {
      dock.current.scrollTop = 0
      if (q.product || q.incident || q.cell) dock.current.focus({ preventScroll: true })
    }
  }, [q.screen, q.product, q.incident, q.cell])
  // Only freshly matched result IDs determine the active map selection.
  const shared = {
    pages: pages.current,
    q,
    change,
    atlas,
    areas: atlas?.areas || {},
    end,
    rev,
    at,
    focus,
    rows,
    open,
    back,
    close: reset,
    openProduct,
    locate: (fs) => fit(mapRef.current, fs),
  }
  // Keep the trend ribbon linked to a textual breakdown.
  function activity(feed) {
    change({ ...clear, screen: 'map', feed })
    setCluster(null)
  }
  // De-duplicate upstream errors without removing the affected layer names.
  const errors = [...data.errors, ...(q.cell ? region?.errors || [] : [])]
  return (
    <>
      <a href="#workspace" class="skip">
        Skip to activity
      </a>
      <Header
        {...{ q, navigate, end, reload }}
        state={demo ? 'Demo' : at ? 'Paused' : state[0].toUpperCase() + state.slice(1)}
        toggle={() => change({ at: at ? null : String(end) })}
      />
      <Ribbon summary={data.summary} minutes={minutes} open={activity} />
      <main class={q.collapsed ? 'collapsed' : q.product || q.incident ? 'deep' : ''}>
        <WeatherMap
          {...{ atlas, mapRef, q, change, move, rows, open, reset }}
          pin={selected}
          hotspots={q.feed === 'hotspots' && !q.cell ? data.hotspots : empty.hotspots}
          onCluster={(r) => {
            setCluster(r)
            change({ ...clear, screen: 'map' })
          }}
        >
          {busy && <progress aria-label="Loading weather" />}
          {(loss || errors.length > 0 || data.caps.length > 0) && (
            <div class="warning" role="alert">
              {loss && (
                <div>
                  {loss} <Tool icon={X} label="Dismiss warning" onClick={() => setLoss('')} />
                </div>
              )}
              {errors.length > 0 && (
                <div>
                  {errors.length < 8 && errors.map(([p]) => p.replace('layers/', '')).join(', ') + ': '}
                  {errors[0][1]} <button onClick={reload}>Retry</button>
                </div>
              )}
              {!!data.caps.length && <div>Limit reached: {data.caps.join(', ')}. Zoom in.</div>}
            </div>
          )}
          <Tray
            {...{ q, enabled, change }}
            toggle={(id) =>
              change({
                layers:
                  (enabled.includes(id) ? enabled.filter((v) => v !== id) : [...enabled, id]).join(',') ||
                  'none',
              })
            }
          />
          <div class="legend">
            {[
              ['warnings', 'Warning'],
              ['watches', 'Watch'],
              ['lsr', 'Report'],
              ['mcd', 'Discussion'],
              ['spc_outlook', 'Outlook'],
              ['ero', 'Rainfall'],
            ]
              .filter(([id]) => enabled.includes(id))
              .map(([id, text]) => (
                <span>
                  <i class={'key ' + id} />
                  {text}
                </span>
              ))}
          </div>
          <TimeBar {...{ q, minutes, change, end }} />
        </WeatherMap>
        {!q.collapsed && (
          <aside id="workspace" ref={dock} tabIndex="-1" aria-label="Weather workspace">
            {q.product ? (
              <Inspector key={q.product} {...shared} />
            ) : q.incident ? (
              <Incident key={q.incident} {...shared} />
            ) : ['products', 'incidents'].includes(q.screen) ? (
              <Archive key={q.screen} {...shared} box={box} />
            ) : (
              <Activity
                {...shared}
                rows={q.cell ? region?.features || [] : rows}
                data={data}
                cluster={cluster && rows.filter((r) => cluster.some((f) => f.id === r.id))}
              />
            )}
          </aside>
        )}
      </main>
    </>
  )
}
render(<App />, document.getElementById('app'))
