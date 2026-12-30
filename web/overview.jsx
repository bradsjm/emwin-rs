import { Fragment } from 'preact'
import { useState } from 'preact/hooks'
import {
  CircleAlert,
  TriangleAlert,
  MapPin,
  CloudHail,
  X,
  ChevronRight,
  PanelRightClose,
  ListFilter,
  RadioTower,
} from 'lucide'
import { useRequest, Threat, Facts, Pending, useMonitor, DraftSelect, Tool, Icon, Tabs, badgeIcon, Subhead } from './ui.jsx'
import L from 'leaflet'
import { demo } from './api.js'
import { boundsOf, countOf, hazard, identity, title, layers, utc, color, locationName } from './weather.js'

// Compare only the two displayed instants, independently of visible map features.
export function PointCoverage({point, clear, minutes, end, change}) {
  // A new request key hides stale coverage immediately.
  const state=useRequest(end?'situation/point':null,end?{lat:point.lat,lon:point.lon,at:new Date(end).toISOString(),since:new Date(end-minutes*60000).toISOString()}:{})
  // Never translate a failed lookup to empty lists.
  const data=!state.error && state.data
  // Keep absent coverage separate from unknown geometry.
  const sections={entered:'Entered',remaining:'Remaining',unknown:'Unknown coverage',left:'Left'}
  return <div class="pad">
    <div class="row"><h2>Point coverage</h2><button onClick={clear}>Clear point</button></div>
    <b>{point.label}</b>
    <p>Compares two instants only. Missing coverage or a warning ending does not confirm safety.</p>
    {!data ? <Pending state={state}/> : <>
      <small>{utc(data.since)} to {utc(data.at)}</small>
      {data.truncated ? <p class="notice">Limited to 200 warnings total. Other warnings are omitted.</p> :
        !Object.keys(sections).some(k=>data[k].length) && <p>No active warnings at either time.</p>}
      {Object.entries(sections).map(([key,title])=>data[key].length>0 && <section>
        <h3>{title}</h3>
        {key==='unknown' && <p>Incomplete warning geometry at one or both times.</p>}
        {data[key].map(i=><button class="item" onClick={()=>change({incident:identity(i),tab:null,step:null})}>
          <span>{hazard(i)}<small>{identity(i)}</small></span>
        </button>)}
      </section>)}
    </>}
  </div>
}
// Keep each denominator visible without implying coverage of unmapped areas.
function ratio(n, d) {
  return d === 0 ? 'N/A' : n + ' / ' + d
}
// Separate product outcomes, individual diagnostics and data gaps for each scope.
function Coverage({ counts: c }) {
  return <>
    <Facts rows={{
      Parsed: c.parsed, Partial: c.partial, Unstructured: c.unstructured,
      Unsupported: c.unsupported, Malformed: c.malformed, Unknown: c.unknown,
    }} />
    <Facts rows={{
      'Products with diagnostics': c.products_with_issues_total ?? 'Unavailable',
      'Source date/time contradictions': c.source_contradictions_total ?? 'Unavailable',
      'Other parser diagnostics': c.parse_issues_total ?? 'Unavailable',
    }} />
    <Facts rows={{
      'Missing required geometry': ratio(c.missing_required_geometry_total, c.required_geometry_total),
      'Unknown UGC codes': ratio(c.unknown_ugc_identifiers_total, c.ugc_identifiers_total),
      'Missing METAR reports': ratio(c.metar_missing_reports_total, c.metar_source_reports_total),
      'Unresolved stations': c.unresolved_stations_total,
    }} />
  </>
}
// Distinguish a missing stage from a receipt less than a second ago.
function stage(seconds) {
  return seconds == null ? 'None since connect' : seconds + 's ago'
}
// Use the server timestamp as well as the age so a stopped worker stays visible.
function since(time) {
  return time && utc(time) + ' (' + Math.max(0, Math.floor((Date.now() - Date.parse(time)) / 1000)) + 's ago)'
}
// Only an open live panel requests metrics or aggregate alert status.
function Monitoring({ health, state, tick }) {
  // Independent requests prevent a database outage from hiding feed state.
  const metrics = useMonitor('metrics', tick)
  const alerts = useMonitor('alerting/status', tick)
  // Never substitute zeros for an unavailable service.
  const m = metrics.data, a = alerts.data, f = health.data?.freshness, archive = health.data?.archive
  return <div class="pad">
    <h3>Feed and archive</h3>
    <Facts rows={{'Event streams': state[0].toUpperCase() + state.slice(1)}} />
    {f && archive ? <Facts rows={{
      'Feed state': f.state[0].toUpperCase() + f.state.slice(1),
      'Last received': stage(f.received_ago_secs),
      'Last processed': stage(f.processed_ago_secs),
      'Last persisted': f.persistence_enabled ? stage(f.persisted_ago_secs) : 'Disabled',
      Archive: !archive.configured ? 'Not configured' : archive.healthy ? 'Healthy' : 'Degraded',
      'Archive error': archive.last_error,
    }} /> : <Pending state={health} />}
    <h3>Alert worker</h3>
    {a ? <Facts rows={{
      'Last poll': since(a.last_poll_at) || 'Never observed',
      'Pending sources': a.pending_sources,
      'Oldest pending source': since(a.oldest_pending_source_at),
      'Pending deliveries': a.pending, 'In progress': a.in_progress,
      'Retry pending': a.retry_pending, 'Oldest pending delivery': since(a.oldest_pending_delivery_at),
      'Delivered (24h)': a.delivered_24h, 'Failed (24h)': a.failed_24h, 'Suppressed (24h)': a.suppressed_24h,
    }} /> : <Pending state={alerts} />}
    <h3>Queues and losses</h3>
    {m ? <>
      <small>Counts since server startup.</small>
      <Facts rows={{
        'Receiver queue drops': m.event_queue_drop_total,
        'Processing queue': ratio(m.processing_queue_len, m.processing_queue_capacity),
        'Processing evicted': m.processing_evicted_total, 'Processing rejected': m.processing_rejected_total,
        'Processing failed': m.processing_failed_total,
      }} />
      {m.persistence_queue_capacity == null ? <Facts rows={{ Persistence: 'Disabled' }} /> : <Facts rows={{
        'Persistence queue': ratio(m.persistence_queue_len, m.persistence_queue_capacity),
        'Persistence evicted': m.persistence_evicted_total, 'Persistence rejected': m.persistence_rejected_total,
        'Retries exhausted': m.persistence_retry_exhausted_total, 'Unconfirmed commits': m.persistence_unconfirmed_commit_total,
        'Other persistence failures': m.persistence_failed_total - m.persistence_unconfirmed_commit_total,
      }} />}
      <h3>Extraction coverage</h3>
      <small>Partial products kept extracted output; malformed products failed extraction. One product can have multiple diagnostics.</small>
      <h4>All families</h4>
      <Coverage counts={m.extraction_totals} />
      {Object.entries(m.extraction_families).map(([family, counts]) =>
        <details key={family}><summary>{family}</summary><Coverage counts={counts} /></details>)}
    </> : <Pending state={metrics} />}
  </div>
}
// Keep the panel reachable in paused views without showing current data.
export function Operations({ paused, change, ...props }) {
  return <>
    <div class="row docktitle">
      <h2><Icon icon={RadioTower} size={19} />Operations</h2>
      <Tool icon={PanelRightClose} label="Collapse operations" onClick={() => change({collapsed: '1'})} />
    </div>
    {paused ? <p class="empty">Available in live mode only.</p> : <Monitoring {...props} />}
  </>
}
// Pair operational totals with a named reporting interval.
export function Ribbon({ summary: s, minutes, open }) {
  // Rank overlapping events individually; never sum the counts.
  const metrics = [
    ['Active incidents', s?.active_incident_count, CircleAlert, '#c03444', 'incidents'],
    ['Watches', s?.active_watch_count, TriangleAlert, '#9a6205', 'watches'],
    ['Storm reports', s?.lsr_count, MapPin, '#176db1', 'lsr'],
    ['Severe wind / hail', s?.severe_threshold_count, CloudHail, '#7c51ae', 'severe'],
  ]
  return (
    <div class="ribbon">
      {metrics.map(([text, count, icon, c, tab]) => (
        <button
          style={{ '--tone': c }}
          onClick={() => open(tab)}
          title={tab === 'severe' ? 'Products with wind >=70 mph or hail >=2 in' : undefined}
        >
          <Icon icon={icon} size={20} />
          <strong>{count ?? '-'}</strong>
          {text}
        </button>
      ))}
      <div class="totals">
        {s ? (
          <>
            <b>{s.new_incident_count}</b> new <span>·</span> <b>{s.updated_incident_count}</b> updated
          </>
        ) : (
          '-'
        )}
        <small>{minutes < 60 ? minutes + 'm' : minutes / 60 + 'h'}</small>
      </div>
    </div>
  )
}
// Active visibility is shared by the map and its list alternative.
export function Layers({ enabled, toggle }) {
  return (
    <div class="layercheck">
      {Object.entries(layers)
        .reverse()
        .map(([id, text]) => (
          <label>
            <input type="checkbox" checked={enabled.includes(id)} onChange={() => toggle(id)} />
            <i class={'key ' + id} />
            {text}
          </label>
        ))}
    </div>
  )
}
// Preserve the viewport but do not carry product IDs into a different archive.
export function switchSource() {
  // Keep the current office, year and geographic filters.
  const next = new URL(location.href)
  for (const field of [
    'product',
    'incident',
    'feature',
    'step',
    'tab',
    'returnTab',
    'cell',
    'cellBox',
    'tray',
    'p_anchor',
  ])
    next.searchParams.delete(field)
  next.searchParams.set('mode', demo ? 'live' : 'demo')
  location.assign(next)
}
// Apply only properties explicitly provided by situation features.
export function Tray({ q, change, enabled, toggle, rows }) {
  if (!['filters', 'layers', 'key'].includes(q.tray)) return null
  // Dismiss the tray without altering the active map selection.
  const close = () => change({ tray: null })
  return (
    <aside class="tray">
      <div class="row">
        <h2>{q.tray === 'filters' ? 'Map filters' : 'Map layers'}</h2>
        <Tool label="Close controls" icon={X} onClick={close} />
      </div>
      {q.tray !== 'filters' ? (
        <>
          <Layers enabled={enabled} toggle={toggle} />
          <h3 id="map-key" tabIndex="-1">
            Map legend
          </h3>
          {[
            ...new Map(
              rows.filter((f) => f.layer !== 'lsr' && f.layer !== 'mcd').map((f) => [title(f), color(f)]),
            ),
          ].map(([name, tone]) => (
            <div class="swatch">
              <i style={{ background: tone }} />
              {name}
            </div>
          ))}
          <button class="link" onClick={switchSource}>
            {demo ? 'Switch to live API' : 'Switch to demo'}
          </button>
        </>
      ) : (
        <form
          class="fields"
          onSubmit={(e) => {
            e.preventDefault()
            change({ ...Object.fromEntries(new FormData(e.target)), tray: null })
          }}
        >
          <label>
            Hazard
            <DraftSelect name="hazard" initial={q.hazard || ''}>
              <option value="">All hazards</option>
              {['TO', 'SV', 'FF', 'FL', 'FA', 'FW', 'WS', 'HU', 'HW', 'MA'].map((x) => (
                <option value={x}>{hazard({ phenomena: x, significance: '' })}</option>
              ))}
            </DraftSelect>
          </label>
          <label>
            Watch type
            <DraftSelect name="watch" initial={q.watch || ''}>
              <option value="">All features</option>
              <option value="TO">Tornado watches</option>
              <option value="SV">Severe thunderstorm watches</option>
            </DraftSelect>
          </label>
          <div class="duo">
            <label>
              Office
              <input
                name="office"
                defaultValue={q.office}
                placeholder="KOUN"
                pattern="[A-Za-z0-9]{3,4}"
                onInput={caps}
              />
            </label>
            <label>
              State
              <input
                name="state"
                defaultValue={q.state}
                placeholder="OK"
                pattern="[A-Za-z]{2}"
                onInput={caps}
              />
            </label>
          </div>
          <label>
            Issues
            <DraftSelect name="issues" initial={q.issues || ''}>
              <option value="">Any</option>
              <option value="yes">With issues</option>
              <option value="no">No issues</option>
            </DraftSelect>
          </label>
          <small>Ribbon totals cover the full viewport.</small>
          <div class="row">
            <button
              type="button"
              onClick={() =>
                change({ office: null, state: null, issues: null, watch: null, hazard: null, tray: null })
              }
            >
              Reset
            </button>
            <button class="primary">Apply filters</button>
          </div>
        </form>
      )}
    </aside>
  )
}
// Normalize user-entered weather codes only.
export function caps(e) {
  e.target.value = e.target.value.toUpperCase()
}
// Show the newest material changes before earlier revisions.
export function FeatureRow({ f, areas, open, end }) {
  // Reports sort by observation time, not the enclosing bulletin.
  const p = f.properties,
    w = p.weather
  // Avoid negative ages for future guidance.
  const age = Math.max(
    0,
    Math.floor((end - (w?.observed_at ? Date.parse(w.observed_at) : p.source_timestamp_utc * 1000)) / 60000),
  )
  return (
    <button class="item" style={{ '--tone': color(f) }} onClick={() => open(f)}>
      <span class="token">
        <Icon icon={badgeIcon(f)} size={18} />
      </span>
      <span class="grow">
        <strong>{title(f)}</strong>
        <Threat evidence={w} phenomena={p.incident?.phenomena} />
        <small>{locationName(f, areas)}</small>
        <small class="byline">
          {p.incident?.office || p.office}{' '}
          {p.incident && ' · ' + p.incident.phenomena + '.' + p.incident.significance + ' ' + p.incident.etn}
          {p.incident && w?.areas?.length > 0 && ' · ' + [...new Set(w.areas.map((a) => a.action))].join('/')}
          {w?.magnitude_value != null && ' · ' + w.magnitude_value + ' ' + w.magnitude_units}
          {w?.watch_probability_percent != null && ' · ' + w.watch_probability_percent + '%'}
          {p.issue_count > 0 && <b class="warn"> · {countOf(p.issue_count, 'issue')}</b>}
        </small>
      </span>
      <span class="age" title={utc(w?.observed_at || p.source_timestamp_utc)}>
        {age < 60 ? age + 'm' : Math.floor(age / 60) + 'h'} ago
      </span>
    </button>
  )
}
// Incrementally mount short pages rather than thousands of offscreen items.
export function Rows({ rows, open, areas, end, unavailable }) {
  // Keep keyboard focus on the paging controls across updates.
  const [index, set] = useState(0)
  // Keep first-seen order and put verified siblings together before paging.
  const groups = new Map()
  for (const row of rows) {
    // Independent warnings without official IDs must stay independent.
    const key = row.properties.weather?.cyclone?.id || row
    if (!groups.has(key)) groups.set(key, [])
    groups.get(key).push(row)
  }
  // Count children, not groups, against the display limit.
  const sorted = [...groups.values()].flat()
  // Clamp when the visible viewport loses features.
  const offset = Math.max(0, Math.min(index, Math.floor((rows.length - 1) / 30) * 30))
  if (!rows.length)
    return (
      <p class="empty">
        {unavailable ? 'Weather layers unavailable.' : 'No matching features in this view.'}
      </p>
    )
  return (
    <>
      {sorted.slice(offset, offset + 30).map((f, i, page) => {
        // Repeat the name on a page break.
        const storm = f.properties.weather?.cyclone
        return <Fragment key={f.layer + f.id}>
          {storm && page[i-1]?.properties.weather?.cyclone?.id !== storm.id &&
            <h3 class="pad">{storm.name} ({storm.id})</h3>}
          <FeatureRow {...{ f, areas, open, end }} />
        </Fragment>
      })}
      {rows.length > 30 && (
        <div class="pager">
          <button disabled={!offset} onClick={() => set(offset - 30)}>
            Previous
          </button>
          {offset + 1}-{Math.min(rows.length, offset + 30)} of {rows.length}
          <button disabled={offset + 30 >= rows.length} onClick={() => set(offset + 30)}>
            Next
          </button>
        </div>
      )}
    </>
  )
}
// Expose regional rankings without treating activity counts as exclusive categories.
function Rankings({ summary: s }) {
  if (!s) return null
  return (
    <div class="pad">
      {[
        ['Active hazards', s.active_incidents_by_phenomena],
        ['Top offices', s.top_offices],
        ['Top states', s.top_states],
      ].map(([heading, list]) => (
        <section>
          <h3>{heading}</h3>
          {list.map((x) => (
            <div class="stat row">
              <span>
                {heading === 'Active hazards' ? hazard({ phenomena: x.value, significance: '' }) : x.value}
              </span>
              <b>{x.count}</b>
            </div>
          ))}
          {!list.length && <small>No activity recorded.</small>}
        </section>
      ))}
    </div>
  )
}
// Name a region by a city in the cell, or its center coordinates.
function cellLabel([west, east, south, north], towns) {
  // Prefer a familiar place to a geohash.
  const town = towns?.find(([, lat, lon]) => lon >= west && lon <= east && lat >= south && lat <= north)
  return town
    ? town[0] + ', ' + town[4]
    : ((south + north) / 2).toFixed(2) + '°, ' + ((west + east) / 2).toFixed(2) + '°'
}
// Display published labels consistently in the report list and inspector.
export const reportLabels = {
  tree_damage: 'Tree damage',
  building_damage: 'Building damage',
  power_equipment_damage: 'Power equipment damage',
  power_outage: 'Power outage',
  human_harm: 'Injury or death',
  delayed_report: 'Delayed report',
  estimated_time: 'Estimated event time',
  road_closed: 'Road closed',
  road_obstructed: 'Road obstructed',
  road_water: 'Water on the road',
  road_hazardous_surface: 'Hazardous road surface',
}
// Present both point observations and incident records in the map's activity dock.
export function Activity({
  pages,
  q,
  change,
  rows,
  open,
  areas,
  end,
  data,
  snapshot,
  filtered: hasFilters,
  atlas,
  cluster,
  back,
  close,
}) {
  // A report cluster can contain several records from the same bulletin.
  const tab = q.feed || 'all'
  // Keep list-only filters out of the map URL, severe counts and layer requests.
  const [label, selectLabel] = useState(pages.reportLabel || '')
  // Restore the same visible-report filter when the inspector closes.
  function setLabel(value) {
    pages.reportLabel = value
    selectLabel(value)
  }
  if (!snapshot?.end)
    return (
      <p class="empty" role="status">
        Loading weather...
      </p>
    )

  // Never interpret an unavailable layer as evidence of no weather.
  const missing = (...ids) =>
    snapshot.errors.some(
      ([path, , stamp]) =>
        !stamp && path.startsWith('layers/') && (!ids.length || ids.includes(path.slice(7))),
    )
  // Match the same layer dependencies for both the activity and hotspot panels.
  function unavailable(feed) {
    if (feed === 'all') return missing()
    if (feed === 'incidents') return missing('warnings', 'watches')
    if (feed === 'guidance') return missing('ero', 'mcd', 'spc_outlook')
    if (feed === 'severe') return missing('warnings', 'watches', 'lsr')
    return missing(feed)
  }
  if (cluster)
    return (
      <>
        <Subhead heading="Activity" back={back} close={close} />
        <h2 class="pad">Storm reports{cluster.length ? ' · ' + cluster.length : ''}</h2>
        <Rows unavailable={unavailable('lsr')} {...{ rows: cluster, open, areas, end }} />
      </>
    )
  if (q.cell)
    return (
      <>
        <Subhead heading="All hotspots" back={back} close={close} />
        <div class="pad">
          <h2>Hotspot · {cellLabel((q.cellBox || '').split(',').map(Number), atlas?.towns)}</h2>
          <small>
            {[...new Set(rows.filter((f) => f.properties.incident).map((f) => title(f)))].join(' · ')}
          </small>
        </div>
        {['Active incidents', 'Observed reports', 'Forecast guidance'].map((heading, n) => (
          <section>
            <h3 class="insetTitle">{heading}</h3>
            <Rows
              {...{ open, areas, end }}
              unavailable={unavailable(['incidents', 'lsr', 'guidance'][n])}
              rows={rows.filter((f) =>
                n === 0
                  ? f.properties.incident
                  : n === 1
                    ? f.layer === 'lsr'
                    : !f.properties.incident && f.layer !== 'lsr',
              )}
            />
          </section>
        ))}
      </>
    )
  // Keep the selected option even when a refresh removes the last match.
  const activeLabel = tab === 'lsr' ? label : ''
  // Only offer published labels from the report layer.
  const labels = tab === 'lsr'
    ? [...new Set(rows.filter(f => f.layer === 'lsr').flatMap(f => f.properties.weather?.lsr_labels || [])
      .concat(activeLabel).filter(Boolean))].sort()
    : []
  // Use explicitly selected list scopes, not implicit office or time filters.
  const filtered = rows.filter(
    (f) =>
      tab === 'all' ||
      (tab === 'incidents' && f.properties.incident) ||
      (f.layer === tab && (!activeLabel || f.properties.weather?.lsr_labels?.includes(activeLabel))) ||
      (tab === 'guidance' && !f.properties.incident && f.layer !== 'lsr') ||
      (tab === 'severe' &&
        f.layer === 'lsr' &&
        ((['IN', 'INCH', 'INCHES'].includes(f.properties.weather.magnitude_units) &&
          /hail/i.test(f.properties.weather.event_text) &&
          f.properties.weather.magnitude_value >= 2) ||
          (f.properties.weather.magnitude_units === 'MPH' &&
            /wind|wnd/i.test(f.properties.weather.event_text) &&
            f.properties.weather.magnitude_value >= 70))) ||
      (tab === 'severe' &&
        f.properties.weather?.measurements?.some(
          (m) =>
            (m.comparison == null || m.comparison === '>') &&
            (['IN', 'INCH', 'INCHES'].includes(m.units)
              ? m.value >= 2
              : m.units === 'MPH'
                ? m.value >= 70
                : ['KT', 'KTS', 'KN', 'KNOT', 'KNOTS'].includes(m.units) && m.value * 1.150779 >= 70),
        )),
  )
  return (
    <>
      <div class="row docktitle">
        <h2>
          <Icon icon={RadioTower} size={19} />
          Activity
        </h2>
        <Tool icon={PanelRightClose} label="Collapse activity" onClick={() => change({ collapsed: '1' })} />
      </div>
      <Tabs
        items={{ all: 'All', incidents: 'Incidents', lsr: 'Reports', hotspots: 'Hotspots' }}
        value={tab}
        change={(feed) => { setLabel(''); change({ feed }) }}
      />
      {tab === 'hotspots' ? (
        <>
          <h3 class="insetTitle">Ranked cells</h3>
          {data.hotspots.map((cell, i) => (
            <button class="item" onClick={() => open(cell)}>
              <span class="rank">{i + 1}</span>
              <span class="grow">
                <strong>
                  {cellLabel(Object.values(boundsOf(L.geoJSON(cell).getBounds())), atlas?.towns)}
                </strong>
                <small>
                  {cell.properties.active_incident_count} active · {cell.properties.updated_incident_count}{' '}
                  updated · {countOf(cell.properties.lsr_count, 'report')} ·{' '}
                  {countOf(cell.properties.severe_threshold_count, 'severe product')}
                </small>
              </span>
              <Icon icon={ChevronRight} />
            </button>
          ))}
          {!data.hotspots.length && (
            <p class="empty">
              {data.errors.some(([k]) => k === 'hotspots')
                ? 'Hotspots unavailable.'
                : 'No hotspot cells in view.'}
            </p>
          )}
          <Rankings summary={data.summary} />
        </>
      ) : (
        <>
          {labels.length > 0 && (
            <label class="report-filter">
              Visible reports by Jev label
              <select value={activeLabel} onChange={e => setLabel(e.currentTarget.value)}>
                <option value="">All reports</option>
                {labels.map(id => <option value={id}>{reportLabels[id]}</option>)}
              </select>
            </label>
          )}
          {tab === 'severe' && (
            <p class="pad">
              The ribbon counts severe products in the time window. This list shows visible reports and active
              incidents with wind of at least 70 mph or hail of at least 2 in.
            </p>
          )}
          {(filtered.length > 0 || !unavailable(tab)) && (
            <div class="row caption">
              <span>
                {tab === 'watches'
                  ? countOf(filtered.length, 'watch', 'watches')
                  : tab === 'severe'
                    ? countOf(filtered.length, 'severe wind or hail feature')
                    : filtered.length + ' in view'}
                {hasFilters && ' · Filtered'}
              </span>
              <button onClick={() => change({ order: q.order ? null : 'old' })}>
                <Icon icon={ListFilter} size={14} />
                {q.order ? 'Oldest first' : 'Latest first'}
              </button>
            </div>
          )}
          <Rows
            unavailable={unavailable(tab)}
            key={tab + q.order + activeLabel}
            {...{ open, areas, end }}
            rows={q.order ? filtered.reverse() : filtered}
          />
        </>
      )}
    </>
  )
}
