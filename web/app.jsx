import { render } from 'preact'
import { useLayoutEffect, useEffect, useMemo, useRef, useState } from 'preact/hooks'
import L from 'leaflet'
import { Radar, Map, Files, Siren, Pause, Play, RefreshCw, X, Clock3, ChevronDown, ChevronRight } from 'lucide'
import { connect } from './live.js'
import { demo, demoTime, snapshot } from './api.js'
import { layers, matches, boundsOf, utc } from './weather.js'
import { Icon, Tool, useMonitor } from './ui.jsx'
import { PointCoverage, Activity, Operations, Ribbon, Tray, switchSource } from './overview.jsx'
import { WeatherMap, fit } from './map.jsx'
import { Archive, Incident, Inspector } from './workspace.jsx'
import 'leaflet/dist/leaflet.css'
import './style.css'

// Never mix an exercise timestamp with a live snapshot.
const now = () => (demo ? demoTime : Date.now())
// Keep the workspace identity and all filters in shareable URLs.
function readQuery() {
  // A partial hotspot link opens the rankings instead of an unresolvable detail.
  const query = Object.fromEntries(new URLSearchParams(location.search))
  if (query.cell) {
    // Accept only the four ordered coordinates written by the map.
    const values = (query.cellBox || '').split(',').map((x) => (x.trim() ? Number(x) : NaN))
    // Reject reversed or empty ranges before sending viewport queries.
    const [west, east, south, north] = values
    if (!(
      values.length === 4 &&
      -180 <= west &&
      west < east &&
      east <= 180 &&
      -90 <= south &&
      south < north &&
      north <= 90
    )) {
      delete query.cell
      delete query.cellBox
      query.feed = 'hotspots'
    }
  }
  return query
}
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
// Open streams alone do not prove that weather data is current.
function liveLabel(state, health, current, errors) {
  if (state !== 'connected') return state[0].toUpperCase() + state.slice(1)
  if (health.error) return 'Health unavailable'
  if (!health.data) return 'Connected'
  // Both archive readiness and upstream progress are required.
  const { freshness, status, archive } = health.data
  if (!freshness || !archive) return 'Health unavailable'
  if (freshness.state !== 'receiving') return {
    waiting: 'Waiting', delayed: 'Delayed', stale: 'Stale', disconnected: 'Disconnected',
  }[freshness.state] || 'Health unavailable'
  if (!archive.healthy || status !== 'ok') return 'Archive error'
  if (errors) return 'Layer error'
  return current ? 'Live' : 'Connected'
}
// Make mode, navigation and the clock available above every drill-down.
function Header({ q, at, navigate, state, end, toggle, reload }) {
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
        <span role="status">
          <button type="button" class={'status ' + (state === 'Live' ? 'ok' : '')}
            title="Open operations" aria-current={q.screen === 'operations' ? 'page' : undefined}
            onClick={() => navigate('operations')}>
            <i aria-hidden="true" />{state}<Icon icon={ChevronRight} size={13} />
          </button>
        </span>
        <time class={at ? 'frozen' : ''} dateTime={new Date(end).toISOString()}>
          <span>{display.slice(5, 16)} · </span>
          {display.slice(17, 22)} UTC
        </time>
        {!demo && (
          <Tool icon={at ? Play : Pause} label={at ? 'Resume live' : 'Pause live'} onClick={toggle} />
        )}
        <Tool icon={RefreshCw} label="Refresh" onClick={reload} />
      </div>
    </header>
  )
}
// Provide exact UTC scrubbing in addition to the rolling report window.
function TimeBar({ lead, minutes, change, end, q }) {
  // Paused snapshots stay fixed when the lookback changes.
  const detail = q.tray === 'clock',
    set = (visible) => change({ tray: visible ? 'clock' : null })
  return (
    <div class="timebar">
      {detail && (
        <div class="clockmenu fields">
          <div class="row">
            <h3>Cutoff (UTC)</h3>
            <Tool label="Close time controls" icon={X} onClick={() => set(false)} />
          </div>
          <input
            type="datetime-local"
            required
            aria-label="Data cutoff in UTC"
            key={q.at || 'live'}
            defaultValue={new Date(end).toISOString().slice(0, 16)}
            max={new Date(now()).toISOString().slice(0, 16)}
            onFocus={(e) => {
              e.currentTarget.dataset.initial = e.currentTarget.value
            }}
            onKeyDown={(e) => {
              // Escape discards the draft before removing the focused field.
              if (e.key === 'Escape') e.currentTarget.value = e.currentTarget.dataset.initial
              if (e.key === 'Enter') {
                e.preventDefault()
                if (!e.currentTarget.reportValidity()) return
                e.currentTarget.blur()
                set(false)
              }
            }}
            onBlur={(e) => {
              // An untouched field can retain the old value or follow a live refresh.
              const field = e.currentTarget
              if (
                field.validity.valid &&
                field.value !== field.dataset.initial &&
                field.value !== field.defaultValue
              )
                change({ at: String(Date.parse(field.value + 'Z')) })
              else if (field.value !== field.defaultValue) field.value = field.defaultValue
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
            <label for="lead-time">Forecast lead time</label>
            <select id="lead-time" value={String(lead)} onChange={(e) => change({ lead: e.target.value })}>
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
            {demo ? 'Reset demo' : 'Return to live'}
          </button>
        </div>
      )}
      <button class="clock" aria-expanded={detail} onClick={() => set(!detail)}>
        <Icon icon={Clock3} />
        {lead ? '+' + lead + 'h' : 'Window'}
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
  // The selection and its centered view must not enter browser history.
  const [point,setPoint]=useState(null)
  // The viewport is the authoritative spatial extent for summary and layer requests.
  const [box, setBox] = useState(null)
  // The base layer has no dependency on the archive.
  const [atlas, setAtlas] = useState(null)
  // Fixed request clock and immutable response prevent cross-window mixing.
  const [response, setData] = useState(empty)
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
    [loss, setLoss] = useState(''),
    [atlasError, failAtlas] = useState(false)
  // Preserve the selected shape when panning away from it.
  const [pinned, pin] = useState(null),
    [cluster, setCluster] = useState(null)
  // Validate URL-controlled clocks before constructing any dates.
  const at = +q.at > 0 && +q.at <= now() ? +q.at : null
  // Limit the rolling and projected intervals to the offered options.
  const minutes = windows.includes(+q.minutes) ? +q.minutes : 60,
    lead = [1, 3, 6, 12, 24, 48, 72].includes(+q.lead) ? +q.lead : 0
  // Suppress the old snapshot while the requested clock or forecast period changes.
  const data =
    (response.at === at || response.end === at) && response.minutes === minutes && response.lead === lead
      ? response
      : empty
  // Align relative ages and timelines with the last completed request.
  const end = at || data.end || now()
  // An explicit empty layer selection is distinct from the default view.
  const filtered = ['office', 'state', 'watch', 'hazard', 'issues'].some((k) => q[k])
  // Keep layer order independent of the order in which operators select checkboxes.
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
      .catch(() => failAtlas(true))
    return () => window.removeEventListener('popstate', restore)
  }, [])
  // Reset the check and map baseline when returning from pause or reconnecting.
  const [session, setSession] = useState(0)
  // Monitor independently of the notification-driven map revision.
  const [tick, check] = useState(0)
  // Paused and demo sessions never contact monitoring endpoints.
  const health = useMonitor(at || demo ? null : 'health', tick, session)
  // Subscribe before taking the live snapshot, then reconcile changes in batches.
  useEffect(() => {
    if (demo || at) {
      setState('connecting')
      setSession(0)
      return
    }
    // Even a quiet stream needs to age out expired hazards.
    const stop = connect({ onState: (next) => {
      setState(next)
      if (next === 'connected') setSession(Date.now())
    }, onLoss: setLoss, onRefresh: reload })
    // Health checks continue even while a snapshot is pending.
    const monitor = setInterval(() => check((n) => n + 1), 30000)
    // Refresh for forecast validity changes, timeouts and delayed archive writes.
    const timer = setInterval(reload, 60000)
    return () => {
      stop()
      clearInterval(monitor)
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
      try {
        // A failed refresh can retain only the same logical snapshot.
        const result = await snapshot(
          box,
          at || now(),
          minutes,
          lead,
          box.max_lon - box.min_lon > 25 ? 2 : box.max_lon - box.min_lon > 4 ? 3 : 4,
          c.signal,
          data === empty ? null : data,
        )
        if (!c.signal.aborted) {
          setData({ ...result, at, minutes, lead, box })
          if (loss && !result.errors.length) setLoss((old) => (old === loss ? '' : old))
        }
      } finally {
        if (!c.signal.aborted) {
          refreshing.current = false
          setBusy(false)
          if (queued.current) {
            queued.current = false
            reload()
          }
        }
      }
    }, 130)
    return () => {
      clearTimeout(timer)
      c.abort()
    }
  }, [box, at, minutes, lead, rev])
  // Limit the activity list to enabled and explicitly matching features.
  function visible(features) {
    return features
      .filter((f) => enabled.includes(f.layer) && matches(f, q))
      .sort((a, b) => featureTime(b) - featureTime(a))
  }
  // A search or cell snapshot uses the same enabled layers as the map.
  const rows = useMemo(
    () => visible(data.features),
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
    if (!map.privateView && q.view === readQuery().view) {
      change({ view: [point.lat.toFixed(6), point.lng.toFixed(6), map.getZoom()].join(',') }, true)
    }
    setBox((prev) => (JSON.stringify(bounds) === JSON.stringify(prev) ? prev : bounds))
  }
  // Leave drill-down views and retain the current extent.
  function reset() {
    setPoint(null)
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
  function openProduct(id, feature = null) {
    change({
      product: String(id),
      returnTab: q.incident && !q.product ? q.tab : q.returnTab,
      tab: null,
      feature,
      collapsed: null,
    })
  }
  // Route cells, incidents and products to the matching panels.
  function open(f) {
    if (!f.layer || f.properties.incident) setCluster(null)
    if (!f.layer) {
      // Keep cell bounds in the URL as ranked cells can change during zoom.
      const extent = boundsOf(L.geoJSON(f).getBounds())
      change({ ...clear, cell: f.id, cellBox: Object.values(extent).join(',') })
      fit(mapRef.current, [f])
    } else {
      pin({ f, end: data.end })
      change({
        returnTab: null,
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
  const [cellData, setRegion] = useState(null)
  // Suppress a previous window while the cell refreshes.
  const region =
    q.cell &&
    cellData?.box === q.cellBox &&
    cellData?.at === at &&
    cellData.minutes === minutes &&
    cellData.lead === lead
      ? cellData
      : null
  useEffect(() => {
    if (!q.cell || !q.cellBox || !data.end) return
    // Parse the selected box in the same order used when serializing.
    const [min_lon, max_lon, min_lat, max_lat] = q.cellBox.split(',').map(Number)
    // Discard superseded cell results when returning to the national view.
    const c = new AbortController()
    snapshot({ min_lon, max_lon, min_lat, max_lat }, data.end, minutes, lead, 4, c.signal, region).then(
      (r) => {
        if (!c.signal.aborted) setRegion({ ...r, box: q.cellBox, at, minutes, lead })
      },
    )
    return () => c.abort()
  }, [q.cell, q.cellBox, data, minutes, lead, at])
  useEffect(() => {
    // Dismiss filters before any deeper selection.
    function escape(e) {
      if (e.key === 'Escape') {
        if (readQuery().tray) change({ tray: null })
        else back()
      }
    }
    window.addEventListener('keydown', escape)
    return () => window.removeEventListener('keydown', escape)
  })
  // A removed detail button must not strand focus in the page body.
  const returnFocus = useRef(false)
  useEffect(() => {
    if (q.collapsed) document.querySelector('[aria-label="Open workspace"]')?.focus()
    if (dock.current) {
      dock.current.scrollTop = 0
      if (
        point ||
        q.product ||
        q.incident ||
        q.cell ||
        q.screen === 'operations' ||
        (document.activeElement === document.body && (q.screen || returnFocus.current))
      )
        dock.current.focus({ preventScroll: true })
    }
    returnFocus.current = !!(q.product || q.incident || q.cell || q.collapsed || q.screen === 'operations')
  }, [q.screen, q.product, q.incident, q.cell, q.collapsed, point])
  // Return the keyboard to the map control when a tray closes.
  const previousTray = useRef(null)
  useLayoutEffect(() => {
    if (q.tray === 'key') document.getElementById('map-key')?.focus()
    if (q.tray === 'clock') document.querySelector('.clockmenu button')?.focus({ preventScroll: true })
    if (['filters', 'layers'].includes(q.tray))
      document.querySelector('.tray button')?.focus({ preventScroll: true })
    if (!q.tray && previousTray.current === 'key') document.querySelector('.legend')?.focus()
    if (!q.tray && ['filters', 'layers', 'clock'].includes(previousTray.current)) {
      document
        .querySelector(previousTray.current === 'clock' ? '.clock' : '#' + previousTray.current)
        ?.focus({ preventScroll: true })
    }
    previousTray.current = q.tray
  }, [q.tray])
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
    minutes,
    filtered,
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
  // Keep the affected layer names visible on partial outages.
  const errors = [...data.errors, ...(q.cell ? region?.errors || [] : [])]
  return (
    <>
      <a
        href="#workspace"
        class="skip"
        onClick={(e) => {
          e.preventDefault()
          if (q.collapsed) change({ collapsed: null })
          if (q.collapsed) requestAnimationFrame(() => dock.current?.focus())
          else dock.current?.focus()
        }}
      >
        Skip to workspace
      </a>
      <Header
        {...{ q, at, navigate, end, reload }}
        state={demo ? 'Demo' : at ? 'Paused' : liveLabel(state, health,
          data.box === box && data.end >= session && !loss, errors.length || atlasError)}
        toggle={() => change({ at: at ? null : String(end) })}
      />
      <Ribbon summary={data.summary} minutes={minutes} open={activity} />
      <main
        class={
          q.collapsed
            ? 'collapsed'
            : q.product || q.incident
              ? 'deep'
              : q.screen && q.screen !== 'map'
                ? 'archive'
                : ''
        }
      >
        <WeatherMap
          point={point}
          selectPoint={p=>{
            if (demo) return
            setPoint(p)
            setCluster(null)
            change({...clear, screen:'map', feed:null, view:null})
          }}
          {...{ atlas, mapRef, q, change, move, rows, open, reset, filtered }}
          pin={selected}
          hotspots={q.feed === 'hotspots' && !q.cell ? data.hotspots : empty.hotspots}
          onCluster={(r) => {
            setCluster(r)
            change({ ...clear, screen: 'map' })
          }}
        >
          {busy && <progress aria-label="Loading weather" />}
          {(atlasError || loss || errors.length > 0 || data.caps.length > 0 || region?.caps.length > 0) && (
            <div class="warning" role="alert">
              {atlasError && <div>Base map unavailable. Reload the page.</div>}
              {loss && (
                <div>
                  {loss} <Tool icon={X} label="Dismiss warning" onClick={() => setLoss('')} />
                </div>
              )}
              {errors.length > 0 && (
                <div>
                  {errors.some((e) => e[2]) && (
                    <b>
                      Stale data from {utc(Math.min(...errors.filter((e) => e[2]).map((e) => e[2])) / 1000)}
                      .{' '}
                    </b>
                  )}
                  {errors.length < 8 &&
                    errors
                      .map(
                        ([p]) =>
                          layers[p.replace('layers/', '')] || (p === 'summary' ? 'Summary' : 'Hotspots'),
                      )
                      .join(', ') + ': '}
                  {errors[0][1]} <button onClick={reload}>Retry</button>
                  {!demo && data.stamps && !Object.keys(data.stamps).length && (
                    <button onClick={switchSource}>Switch to demo</button>
                  )}
                </div>
              )}
              {!!region?.caps.length && <div>Cell limit reached: {region.caps.join(', ')}.</div>}
              {!!data.caps.length && <div>Limit reached: {data.caps.join(', ')}. Zoom in.</div>}
            </div>
          )}
          <Tray
            key={JSON.stringify([q.tray, q.hazard, q.office, q.watch, q.state, q.issues])}
            {...{ q, enabled, change, rows }}
            toggle={(id) =>
              change({
                layers:
                  (enabled.includes(id) ? enabled.filter((v) => v !== id) : [...enabled, id]).join(',') ||
                  'none',
              })
            }
          />
          <button class="legend" aria-label="Key: map legend" onClick={() => change({ tray: 'key' })}>
            {[
              ['warnings', 'Warning'],
              ['watches', 'Watch'],
              ['lsr', 'Report'],
              ['mcd', 'Discussion'],
              ['spc_outlook', 'SPC outlook'],
              ['ero', 'Rainfall'],
            ]
              .filter(([id]) => enabled.includes(id))
              .map(([id, text]) => (
                <span>
                  <i class={'key ' + id} />
                  {text}
                </span>
              ))}
          </button>
          <TimeBar {...{ q, lead, minutes, change, end }} />
        </WeatherMap>
        {!q.collapsed && (
          <aside id="workspace" ref={dock} tabIndex="-1" aria-label="Weather workspace">
            {q.product ? (
              <Inspector key={q.product} {...shared} />
            ) : q.incident ? (
              <Incident
                key={q.incident}
                {...shared}
                open={(f) => openProduct(f.properties.product_id, f.id)}
              />
            ) : ['products', 'incidents'].includes(q.screen) ? (
              <Archive key={q.screen} {...shared} box={box} />
            ) : q.screen === 'operations' ? (
              <Operations {...{ health, state, tick, change }} paused={at || demo} />
            ) : point && !q.cell && !cluster ? (
              <PointCoverage point={point} clear={()=>setPoint(null)} end={at||data.end} {...{minutes, change}} />
            ) : (
              <Activity
                {...shared}
                rows={q.cell ? visible(region?.features || []) : rows}
                snapshot={q.cell ? region : data}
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
