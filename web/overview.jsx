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
import { DraftSelect, Tool, Icon, Tabs, badgeIcon, Subhead } from './ui.jsx'
import L from 'leaflet'
import { demo } from './api.js'
import { boundsOf, countOf, hazard, identity, title, layers, utc, color, locationName } from './weather.js'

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
            Parser issues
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
      {rows.slice(offset, offset + 30).map((f) => (
        <FeatureRow key={f.layer + f.id} {...{ f, areas, open, end }} />
      ))}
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
// Present both point observations and incident records in the map's activity dock.
export function Activity({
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
  // Use explicitly selected list scopes, not implicit office or time filters.
  const filtered = rows.filter(
    (f) =>
      tab === 'all' ||
      (tab === 'incidents' && f.properties.incident) ||
      f.layer === tab ||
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
        change={(feed) => change({ feed })}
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
            key={tab + q.order}
            {...{ open, areas, end }}
            rows={q.order ? filtered.reverse() : filtered}
          />
        </>
      )}
    </>
  )
}
