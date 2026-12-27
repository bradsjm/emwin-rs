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
import { Tool, Icon, Tabs, badgeIcon, Subhead } from './ui.jsx'
import { hazard, identity, title, layers, utc, color, locationName } from './weather.js'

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
          title={tab === 'severe' ? 'Products with wind ≥70 mph or hail ≥2 in' : text}
        >
          <Icon icon={icon} size={20} />
          <strong>{count ?? '—'}</strong>
          {text}
        </button>
      ))}
      <div class="totals">
        {s ? (
          <>
            <b>{s.new_incident_count}</b> new <span>·</span> <b>{s.updated_incident_count}</b> updated
          </>
        ) : (
          'Activity in view'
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
// Apply only properties explicitly provided by situation features.
export function Tray({ q, change, enabled, toggle }) {
  if (!q.tray) return null
  // Dismiss the tray without altering the active map selection.
  const close = () => change({ tray: null })
  return (
    <aside class="tray">
      <div class="row">
        <h2>{q.tray === 'layers' ? 'Map layers' : 'Map filters'}</h2>
        <Tool label="Close controls" icon={X} onClick={close} />
      </div>
      {q.tray === 'layers' ? (
        <>
          <Layers enabled={enabled} toggle={toggle} />
          <p class="hint">
            Dashed: watch or discussion. Dots: observed reports. Outlook shading shows forecast risk.
          </p>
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
            <select name="hazard" value={q.hazard || ''}>
              <option value="">All hazards</option>
              {['TO', 'SV', 'FF', 'FL', 'FA', 'FW', 'WS', 'HU', 'HW', 'MA'].map((x) => (
                <option value={x}>{hazard({ phenomena: x, significance: '' })}</option>
              ))}
            </select>
          </label>
          <label>
            Watch type
            <select name="watch" value={q.watch || ''}>
              <option value="">All features</option>
              <option value="TO">Tornado watches</option>
              <option value="SV">Severe thunderstorm watches</option>
            </select>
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
            <select name="issues" value={q.issues || ''}>
              <option value="">Any</option>
              <option value="yes">Has issues</option>
              <option value="no">No issues</option>
            </select>
          </label>
          <small>Filters match known map fields. Totals cover the whole viewport.</small>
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
          {p.issue_count > 0 && <b class="warn"> · {p.issue_count} issues</b>}
        </small>
      </span>
      <span class="age" title={utc(w?.observed_at || p.source_timestamp_utc)}>
        {age < 60 ? age + 'm' : Math.floor(age / 60) + 'h'} ago
      </span>
    </button>
  )
}
// Incrementally mount short pages rather than thousands of offscreen items.
export function Rows({ rows, open, areas, end }) {
  // Keep keyboard focus on the paging controls across updates.
  const [index, set] = useState(0)
  // Clamp when the visible viewport loses features.
  const offset = Math.max(0, Math.min(index, Math.floor((rows.length - 1) / 30) * 30))
  if (!rows.length) return <p class="empty">No matching features in this view.</p>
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
          {offset + 1}–{Math.min(rows.length, offset + 30)} of {rows.length}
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
              <span>{x.value}</span>
              <b>{x.count}</b>
            </div>
          ))}
          {!list.length && <small>No activity recorded.</small>}
        </section>
      ))}
    </div>
  )
}
// Present both point observations and incident records in the map's activity dock.
export function Activity({ q, change, rows, open, areas, end, data, cluster, back, close }) {
  // A report cluster can contain several records from the same bulletin.
  const tab = q.feed || 'all'
  if (cluster)
    return (
      <>
        <Subhead heading="Activity" back={back} close={close} />
        <h2 class="pad">Storm reports · {cluster.length}</h2>
        <Rows {...{ rows: cluster, open, areas, end }} />
      </>
    )
  if (q.cell)
    return (
      <>
        <Subhead heading="All hotspots" back={back} close={close} />
        <div class="pad">
          <h2>Hotspot · {q.cell}</h2>
          <small>
            {[...new Set(rows.filter((f) => f.properties.incident).map((f) => title(f)))].join(' · ')}
          </small>
          <small>Features intersecting this cell</small>
        </div>
        {['Active incidents', 'Observed reports', 'Forecast guidance'].map((heading, n) => (
          <section>
            <h3 class="insetTitle">{heading}</h3>
            <Rows
              {...{ open, areas, end }}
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
        f.properties.weather?.measurements?.some(
          (m) =>
            m.comparison !== '<' &&
            (m.units === 'IN'
              ? m.value >= 2
              : m.units === 'MPH'
                ? m.value >= 70
                : ['KT', 'KTS'].includes(m.units) && m.value * 1.15078 >= 70),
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
                <strong>Cell {cell.id}</strong>
                <small>
                  {cell.properties.active_incident_count} active · {cell.properties.updated_incident_count}{' '}
                  updated · {cell.properties.lsr_count} reports · {cell.properties.severe_threshold_count}{' '}
                  severe products
                </small>
              </span>
              <Icon icon={ChevronRight} />
            </button>
          ))}
          {!data.hotspots.length && <p class="empty">No hotspot cells in view.</p>}
          <Rankings summary={data.summary} />
        </>
      ) : (
        <>
          <div class="row caption">
            <span>
              {filtered.length}{' '}
              {tab === 'watches' ? 'watches' : tab === 'severe' ? 'severe wind or hail features' : 'in view'}
            </span>
            <button onClick={() => change({ order: q.order ? null : 'old' })}>
              <Icon icon={ListFilter} size={14} />
              {q.order ? 'Oldest first' : 'Latest first'}
            </button>
          </div>
          <Rows
            key={tab + q.order}
            {...{ open, areas, end }}
            rows={q.order ? filtered.reverse() : filtered}
          />
        </>
      )}
    </>
  )
}
