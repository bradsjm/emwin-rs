import { useEffect, useMemo, useState } from 'preact/hooks'
import { ArrowLeft, ArrowRight, ChevronRight, Download, TriangleAlert, Search, PanelRightClose } from 'lucide'
import L from 'leaflet'
import {
  Threat,
  DraftSelect,
  useRequest,
  Tool,
  Icon,
  Tabs,
  Pager,
  Pending,
  Subhead,
  ProductRow,
  Issues,
  Facts,
} from './ui.jsx'
import { demo, demoTime, queries } from './api.js'
import { Inset } from './map.jsx'
import { caps, reportLabels, Rows } from './overview.jsx'
import { countOf, utc, human, hazard, identity, boundsOf, locationName } from './weather.js'
import { productShapes } from './geometry.js'

// Keep incident and product field namespaces separate across map navigation.
const incidentFields = ['office', 'phenomena', 'significance', 'etn', 'event_year', 'status']
// Only send flat product criteria to the archive.
const productFields = [
  'filename',
  'office',
  'family',
  'state',
  'vtec_phenomena',
  'vtec_significance',
  'has_issues',
  'issue_code',
  'min_wind_mph',
  'min_hail_inches',
  'lat',
  'lon',
  'distance_miles',
  'local',
  'hours',
]
// Opaque server cursors are only valid for the same query.
function usePage(path, params, rev, pages) {
  // Previous cursors permit backward paging without loading unbounded lists.
  const [history, set] = useState(pages[path] || [])
  // Never reuse a cursor after a filter change.
  const key = JSON.stringify(params)
  // Keep the first page live. Older pages retain their own navigation anchor.
  const stack = history[0] === key ? history.slice(1) : []
  // Do not refresh a user's position on a stable older page.
  const state = useRequest(path, { ...params, cursor: stack.at(-1), limit: 30 }, stack.length ? 0 : rev)
  // Page both ways, restarting at the top of the visible list.
  function page(cursors) {
    pages[path] = [key, ...cursors]
    set(pages[path])
    document.getElementById('workspace')?.scrollTo(0, 0)
  }
  return {
    ...state,
    pager: (
      <Pager
        page={stack.length + 1}
        previous={stack.length ? () => page(stack.slice(0, -1)) : null}
        next={state.data?.next_cursor ? () => page([...stack, state.data.next_cursor]) : null}
      />
    ),
  }
}
// Use native field validation and leave unconstrained values out of the request.
function SearchForm({ product, values, onApply, at }) {
  // Radius requests need all three values and cannot include a viewport box.
  const [radius, set] = useState(!!values.lat)
  return (
    <form
      class="fields pad"
      onSubmit={(e) => {
        e.preventDefault()
        onApply(Object.fromEntries(new FormData(e.target)))
      }}
    >
      {product && (
        <label>
          Filename pattern
          <input name="filename" placeholder="SVR*" defaultValue={values.filename} />
        </label>
      )}
      <div class="duo">
        <label>
          Office
          <input
            name="office"
            onInput={caps}
            placeholder={product ? 'OUN' : 'KOUN'}
            maxLength={4}
            pattern={product ? '[A-Z0-9]{3,4}' : '[A-Z0-9]{4}'}
            title={product ? 'Product office, e.g. OUN or KOUN' : 'Four-letter VTEC office, e.g. KOUN'}
            defaultValue={values.office}
          />
        </label>
        {product ? (
          <label>
            State
            <input name="state" onInput={caps} maxLength="2" placeholder="OK" defaultValue={values.state} />
          </label>
        ) : (
          <label>
            Status
            <DraftSelect
              name="status"
              disabled={!!at}
              initial={at ? 'active' : values.status === 'all' ? '' : values.status}
            >
              <option value="">Any</option>
              {['active', 'expired', 'cancelled', 'upgraded'].map((s) => (
                <option value={s}>{s[0].toUpperCase() + s.slice(1)}</option>
              ))}
            </DraftSelect>
          </label>
        )}
      </div>
      <div class="duo">
        {['phenomena', 'significance'].map((k, i) => {
          // Archive product criteria use the VTEC prefix.
          const name = (product ? 'vtec_' : '') + k
          return (
            <label>
              {i ? 'Significance' : 'VTEC hazard'}
              <input
                name={name}
                maxLength={i ? 1 : 2}
                onInput={caps}
                placeholder={i ? 'W' : 'TO'}
                defaultValue={values[name]}
              />
            </label>
          )
        })}
      </div>
      {!product ? (
        <div class="duo">
          <label>
            Event number
            <input type="number" min="0" name="etn" defaultValue={values.etn} />
          </label>
          <label>
            Event year
            <input name="event_year" type="number" min="1" max="9999" defaultValue={values.event_year} />
          </label>
        </div>
      ) : (
        <>
          <label>
            Product family
            <input name="family" list="product-families" placeholder="lsr_bulletin" defaultValue={values.family} />
            <datalist id="product-families">
              <option value="rwr_bulletin">Regional weather roundup</option>
              <option value="metar_collective">METAR collective</option>
              <option value="shef_bulletin">SHEF hydrologic bulletin</option>
              <option value="hurricane_recon_bulletin">Hurricane reconnaissance</option>
            </datalist>
          </label>
          <div class="duo">
            <label>
              Parser issues
              <DraftSelect name="has_issues" initial={values.has_issues}>
                <option value="">Any</option>
                <option value="true">With issues</option>
                <option value="false">No issues</option>
              </DraftSelect>
            </label>
            <label>
              Issue code
              <input name="issue_code" defaultValue={values.issue_code} />
            </label>
          </div>
          <div class="duo">
            <label>
              Minimum wind (mph)
              <input
                type="number"
                min="0"
                step="any"
                name="min_wind_mph"
                defaultValue={values.min_wind_mph}
              />
            </label>
            <label>
              Minimum hail (in)
              <input
                type="number"
                min="0"
                step="any"
                name="min_hail_inches"
                defaultValue={values.min_hail_inches}
              />
            </label>
          </div>
          <label>
            Lookback
            <DraftSelect name="hours" initial={values.hours}>
              <option value="">All available</option>
              {[1, 3, 6, 12, 24, 48, 168].map((n) => (
                <option value={n}>{countOf(n, 'hour')}</option>
              ))}
            </DraftSelect>
          </label>
          <label class="check">
            <input type="checkbox" checked={radius} onChange={() => set(!radius)} />
            Within a radius
          </label>
          {radius ? (
            <>
              <div class="duo">
                <label>
                  Latitude
                  <input
                    required
                    name="lat"
                    type="number"
                    min="-90"
                    max="90"
                    step="any"
                    defaultValue={values.lat}
                  />
                </label>
                <label>
                  Longitude
                  <input
                    required
                    name="lon"
                    type="number"
                    min="-180"
                    max="180"
                    step="any"
                    defaultValue={values.lon}
                  />
                </label>
              </div>
              <label>
                Radius (miles)
                <input
                  required
                  name="distance_miles"
                  type="number"
                  min=".01"
                  step="any"
                  defaultValue={values.distance_miles}
                />
              </label>
            </>
          ) : (
            <label class="check">
              <input name="local" type="checkbox" defaultChecked={values.local} />
              Current map bounds
            </label>
          )}
        </>
      )}
      <div class="row">
        <button type="button" onClick={() => onApply({})}>
          Clear
        </button>
        <button class="primary">Apply search</button>
      </div>
    </form>
  )
}
// Search can include unmapped and inactive material.
export function Archive({ pages, q, change, box, openProduct, rows, at, end, rev }) {
  // Screen-specific fields avoid conflicts with situation filters.
  const product = q.screen === 'products',
    prefix = product ? 'p_' : 'i_',
    fields = product ? productFields : incidentFields
  // Select active incidents by default, unless a broader search is requested.
  const values = Object.fromEntries(fields.map((k) => [k, q[prefix + k] ?? (k === 'status' ? 'active' : '')]))
  // Translate UI selectors into the narrow endpoint grammar.
  const { local, hours, ...params } = values
  if (product) {
    if (params.office?.length === 4) params.office = params.office.slice(-3)
    if (local) Object.assign(params, box)
    if (hours)
      params.source_timestamp_after =
        Math.floor((at || Number(q.p_anchor) || end) / 1000) - Number(hours) * 3600
    if (at) params.source_timestamp_before = Math.floor(at / 1000)
  } else if (at) {
    params.active_at = new Date(at).toISOString()
    params.status = 'active'
  }
  if (params.status === 'all') delete params.status
  // Keep the results visible as a keyboard-accessible alternative to map symbols.
  const state = usePage(q.screen, params, rev, pages)
  // Editing a search must not trigger requests until the user applies it.
  const [editing, edit] = useState(false)
  // Reset pagination when a search changes.
  function apply(input) {
    if (!product) input.status = at ? values.status : input.status || 'all'
    delete pages[q.screen]
    change({
      ...Object.fromEntries(fields.map((k) => [prefix + k, input[k] || null])),
      ...(product ? { p_anchor: input.hours ? (demo ? demoTime : Date.now()) : null } : {}),
    })
    edit(false)
  }
  return (
    <>
      <div class="row docktitle">
        <h2>{product ? 'Products' : 'Incidents'}</h2>
        <Tool icon={PanelRightClose} label="Collapse results" onClick={() => change({ collapsed: '1' })} />
      </div>
      <div class="row caption">
        <span>
          {!product && at
            ? 'Active at cutoff'
            : product
              ? 'Archive'
              : human(params.status || 'All').replace(/^./, (c) => c.toUpperCase())}
          {fields.some((k) => q[prefix + k]) ? ' · Filtered' : ''}
        </span>
        <button onClick={() => edit(!editing)} aria-expanded={editing}>
          <Icon icon={Search} />
          Search
        </button>
      </div>
      {state.data && state.error && <Pending state={state} />}
      {editing && (
        <SearchForm
          key={JSON.stringify([values, !!at])}
          at={at}
          product={product}
          values={values}
          onApply={apply}
        />
      )}
      {!state.data ? (
        <Pending state={state} />
      ) : (
        <>
          {!state.data.items.length && <p class="empty">No matches.</p>}
          {state.data.items.map((i) =>
            product ? (
              <ProductRow product={i} open={openProduct} />
            ) : (
              <button class="item" onClick={() => change({ incident: identity(i), tab: null, step: null })}>
                <span class="grow">
                  <strong>{hazard(i)}</strong>
                  <Threat evidence={i} phenomena={i.phenomena} />
                  <small>
                    {identity(i)} · {i.current_status}
                  </small>
                  <small>
                    {i.latest_vtec_action} · {utc(i.last_updated_at)}
                  </small>
                  {!rows.some((r) => r.id === identity(i)) && <small>Not on the current map</small>}
                </span>
                <Icon icon={ChevronRight} />
              </button>
            ),
          )}
          {state.pager}
        </>
      )}
    </>
  )
}
// Summarize evidence with its units, comparison and observed or indicated status intact.
function Evidence({ weather: w }) {
  return (
    <>
      {w?.measurements?.map((m) => (
        <div class="stat">
          <b>{human(m.kind).replace(/^./, (c) => c.toUpperCase())}</b> {m.comparison}
          {m.value ?? m.numeric_value} {m.units} {m.threat && human(m.threat)}
        </div>
      ))}
      {w?.motion?.map((m) => (
        <div class="stat">
          <b>Motion</b> from {m.direction_degrees}° · {m.speed_kt} kt · {m.points?.map(p => Array.isArray(p) ? p.join(', ') : [p.lat,p.lon].join(', ')).join('; ')} · Source {utc(m.time_utc)}
        </div>
      ))}
    </>
  )
}
// Inspect geometry provenance without presenting administrative shapes as storm polygons.
function Sources({ weather: w, openProduct }) {
  return (
    <>
      {w?.geometry_sources?.length > 0 && (
        <p class="byline">
          Geometry:{' '}
          {w.geometry_sources
            .map(
              (k) =>
                ({
                  product: 'bulletin',
                  report: 'reported position',
                  approximate_watch: 'approximate watch outline',
                  administrative: 'area boundaries',
                })[k] || human(k),
            )
            .join(', ')}
        </p>
      )}
      {w?.watch_product_id && (
        <button class="link" onClick={() => openProduct(w.watch_product_id)}>
          Watch notice #{w.watch_product_id}
        </button>
      )}
    </>
  )
}
// Show area transitions instead of assigning the last action to every county.
function Areas({ rows, areas, phenomena }) {
  return rows?.length ? (
    rows.map((a) => (
      <div class="stat row">
        <span>
          {a.ugc_code || 'Unspecified area'} {areas[a.ugc_code]}
        </span>
        <b>
          {a.action} {a.source_status}
          <Threat evidence={a} phenomena={phenomena} />
          <small>{a.end_utc && 'Until ' + utc(a.end_utc)}</small>
        </b>
      </div>
    ))
  ) : (
    <p class="empty">No area codes supplied.</p>
  )
}
// Keep verified membership separate from uncertain motion matches.
function Related({ state, change }) {
  if (state.error || !state.data) return <Pending state={state} />
  // Do not restate the selected warning's own ungrouped history.
  const { cyclone, timeline, possible_links, truncated } = state.data
  if (!cyclone && !possible_links.length && !truncated) return null
  return <section class="pad">
    {cyclone && <>
      <h3>{cyclone.name} ({cyclone.id})</h3>
      {timeline.map(t => <button class="item" onClick={() => change({incident:identity(t.incident),step:t.product_id})}>
        <span>{hazard(t.incident)} · {t.incident.office} · {t.action} · {t.status}<small>{utc(t.source_timestamp_utc)}</small></span>
      </button>)}
    </>}
    {possible_links.length > 0 && <>
      <h3>Possibly related warnings</h3>
      <p>Matched by polygon overlap and reported motion. Not confirmed as the same storm.</p>
      {possible_links.map(l => <button class="item" onClick={() => change({incident:identity(l.incident),step:null})}>
        <span>{hazard(l.incident)} · {identity(l.incident)}
          <small>{utc(l.source_utc)} to {utc(l.target_utc)} · {(l.separation_m/1000).toFixed(1)} km separation</small>
        </span>
      </button>)}
    </>}
    {truncated && <p class="notice">Response limit reached. Some entries are omitted.</p>}
  </section>
}
// Attribute each narrative finding to its source bulletin, not the official warning status.
function Narrative({ item, areas, openProduct }) {
  if (!item.warning_evolution?.length) return null
  return (
    <section class="stat narrative">
      <h3>Jev classifications</h3>
      {item.warning_evolution.map(change => (
        <div class="stat">
          <h4>{human(change.topic).replace(/^./, (c) => c.toUpperCase())} · {human(change.change)}</h4>
          {change.ugc_codes.length > 0 && (
            <small>Segment coverage: {change.ugc_codes.map(code => [code, areas[code]].filter(Boolean).join(' ')).join(', ')}</small>
          )}
          {change.history_incomplete && <small>Earlier bulletin history is incomplete.</small>}
          {change.change === 'omitted' && (
            <p>This segment of bulletin #{item.product_id} no longer mentions this. It does not say the situation ended.</p>
          )}
          {[change.current_evidence, change.previous_evidence].map((source, i) => source && (
            <div>
              <button class="link" onClick={() => openProduct(source.product_id)}>
                {i ? 'Previous' : 'Current'} source #{source.product_id} · {utc(source.source_timestamp_utc)}
              </button>
              {i && source.text === change.current_evidence?.text ? (
                <small>Same wording as the current source.</small>
              ) : (
                <blockquote>{source.text}</blockquote>
              )}
              <small>Classification confidence: {source.confidence_percent}%</small>
            </div>
          ))}
        </div>
      ))}
    </section>
  )
}
// Preserve the matching event identity even if many events share a product.
export function Incident({
  q,
  change,
  focus,
  atlas,
  areas,
  end,
  at,
  rev,
  minutes,
  open,
  openProduct,
  back,
  close,
  locate,
}) {
  // Check a user-supplied route suffix before constructing the request.
  const id = /^[A-Z0-9]{4}\/[A-Z0-9]{2}\/[A-Z]\/[0-9]+\/[0-9]{1,4}$/.test(q.incident) ? q.incident : null
  // The live detail endpoint must not supply state to historical snapshots.
  const [office, phenomena, significance, etn, event_year] = (id || '').split('/')
  // Use the exact key rather than picking the first incident in the viewport.
  const detail = useRequest(
    id && (at ? 'incidents' : 'incidents/' + id),
    at ? { office, phenomena, significance, etn, event_year, active_at: new Date(at).toISOString() } : {},
    rev,
  )
  // Page in server order and never show products after the frozen clock.
  const timeline = useRequest(id && 'incidents/' + id + '/products', { cutoff: at }, rev)
  // Preserve chronological order even for equal source times.
  const items = timeline.data?.items || []
  // Restore the selected product even after a refresh.
  const requested = items.findIndex((p) => String(p.product_id) === q.step)
  // Mark unreachable deep links instead of silently switching to unrelated evidence.
  const index = requested < 0 ? items.length - 1 : requested
  // Retrieve source detail only when a revision or evidence tab is selected.
  const current = items[index]
  // The as-of projection exposes its winning product, not original issuance.
  const incident = detail.data?.incident || detail.data?.items?.find((i) => identity(i) === id)
  // Use the timeline summary for issue counts without downloading full products.
  const tab = q.tab || 'timeline',
    selectedId = current?.product_id
  // Preserve the displayed clock and avoid asking the sample archive for context.
  const related = !demo && id && tab === 'timeline' && (['HU','TR','SS'].includes(phenomena) || (significance==='W' && ['TO','SV'].includes(phenomena)))
  // A changed cutoff invalidates older context immediately.
  const context = useRequest(related ? 'incidents/'+id+'/context' : null, {at:new Date(end).toISOString()}, rev)
  // Look up an active footprint even when selection came from an off-screen search.
  const needsLayer = !focus && incident?.current_status === 'active' && ['A', 'W'].includes(significance)
  // Inactive and advisory incidents use their bulletin rather than a current layer.
  const offscreen = useRequest(
    needsLayer ? 'situation/layers/' + (significance === 'A' ? 'watches' : 'warnings') : null,
    { active_at: new Date(end).toISOString(), limit: 2000 },
    rev,
  )
  // Never substitute a stale bulletin for active coverage.
  const mapped = focus || offscreen.data?.features.find((f) => f.id === id),
    w = mapped?.properties?.weather
  // Source evidence is not the active warning footprint.
  const needSource = !mapped && (!needsLayer || offscreen.data || offscreen.error)
  // Do not reuse cached evidence across cutoffs, revisions or step changes.
  const source = useRequest(selectedId && (q.step ? requested >= 0 && !timeline.error : needSource || tab === 'issues') ? 'products/' + selectedId : null, {}, 0, q.step ? [id,at,rev,q.step].join('/') : 0)
  // Keep sibling products and other VTEC segments out of an incident's source view.
  const segments = useMemo(() => {
    // Apply source geometry only to the matching office and event.
    const body = !source.error && source.data?.product.product_json.body
    return (body?.segments || []).filter((s) =>
      (!q.step || current?.area_changes?.some(a => a.segment_index === s.segment_index)) && s.vtec?.some(
        (v) =>
          v.office === office &&
          v.phenomena === phenomena &&
          v.significance === significance &&
          String(v.etn) === etn &&
          v.status === 'O',
      ),
    )
  }, [source.data, source.error, id, current, q.step])
  // Keep source geometry independent from the report search footprint.
  const sourceShapes = useMemo(() => productShapes({product_json:{body:{segments}}}), [segments])
  // Keep the inset stable across unrelated renders.
  const shapes = useMemo(
    () => mapped ? [mapped] : sourceShapes, [mapped,sourceShapes],
  )
  // Search the coverage envelope, independently of hidden layers and map filters.
  const envelope = shapes.length ? L.geoJSON(shapes).getBounds() : null
  // Require a positive report envelope for single stations and axis-aligned tracks.
  const box = envelope && boundsOf(envelope)
  // Point and axis-aligned bounds otherwise fail the archive's range check.
  const expanded = box && (box.min_lat === box.max_lat || box.min_lon === box.max_lon)
  if (box && box.min_lat === box.max_lat) {
    box.min_lat = Math.max(-90, box.min_lat - 0.01)
    box.max_lat = Math.min(90, box.max_lat + 0.01)
  }
  if (box && box.min_lon === box.max_lon) {
    box.min_lon = Math.max(-180, box.min_lon - 0.01)
    box.max_lon = Math.min(180, box.max_lon + 0.01)
  }
  // A pending footprint cannot establish the absence of reports or motion.
  const waiting =
    !mapped &&
    (needsLayer && !offscreen.data && !offscreen.error
      ? offscreen
      : !timeline.data
        ? timeline
        : selectedId && !source.data
          ? source
          : null)
  // Refresh reports independently of the active bulletin.
  const reports = useRequest(
    tab === 'reports' && envelope ? 'situation/layers/lsr' : null,
    box ? queries(box, end, minutes, 0, 4)['layers/lsr'] : {},
  )
  // Keep source motion and active motion explicitly separate.
  const motion = !q.step && mapped ? w?.motion : segments.flatMap((s) => s.time_mot_loc || [])
  // Withhold motion during errors and while a selected bulletin is pending.
  const pending = q.step ? (requested < 0 || timeline.error ? timeline : source.error || !source.data ? source : null) : waiting
  // Keep the summary and motion tab on the same source.
  const evidence = pending ? null : <>
    {q.step && <h3>Bulletin #{selectedId} motion</h3>}
    <Evidence weather={!q.step && mapped ? w : { motion, measurements: tab === 'timeline' ? segments.flatMap(s=>s.wind_hail || []) : [] }} />
    {!motion?.length && (q.step ? <p>No motion reported.</p> : tab === 'motion' && <p>No mapped motion.</p>)}
  </>
  if (!id)
    return (
      <>
        <Subhead heading="Back" {...{ back, close }} />
        <p class="notice">Invalid incident link.</p>
      </>
    )
  return (
    <>
      <Subhead heading="Back" {...{ back, close }} />
      {[detail, timeline].map((s) => s.data && s.error && <Pending state={s} />)}
      {!detail.data ? (
        <Pending state={detail} />
      ) : !incident ? (
        <>
          <p class="notice">Not active at this cutoff.</p>
          {items.map(p => <ProductRow product={p} open={openProduct} />)}
          {related && <Related state={context} change={change} />}
        </>
      ) : (
        <>
          <div class="pad">
            <div class="row">
              <span class="eyebrow">{id.replaceAll('/', ' · ')}</span>
              <b class="pill">{incident.current_status}</b>
            </div>
            <h2 class="headline">{hazard(incident)}</h2>
            <Threat evidence={q.step ? requested >= 0 && !timeline.error && current.area_changes : incident} phenomena={phenomena} />
            {mapped && <small>{locationName(mapped, areas)}</small>}
            {q.step && requested < 0 && timeline.data && (
              <p class="notice">
                Selected bulletin unavailable at this cutoff.
              </p>
            )}
            <div class="times">
              <Facts
                rows={{
                  'Latest action': incident.latest_vtec_action,
                  [at ? 'As-of source' : 'Issued']: utc(incident.issued_at),
                  Updated: utc(incident.last_updated_at),
                  Start: utc(incident.start_utc),
                  End: utc(incident.end_utc),
                }}
              />
            </div>
            {(q.step ? sourceShapes.length : !mapped && shapes.length) > 0 && (
              <p class="notice">Bulletin #{selectedId} geometry, not current coverage.</p>
            )}
            {pending ? (
              (!pending.data || pending.error) && <Pending state={pending} />
            ) : (
              <Inset features={q.step ? sourceShapes : shapes} atlas={atlas} locate={locate} />
            )}
            {offscreen.error && <Pending state={offscreen} />}
            {!q.step && <Sources weather={w} openProduct={openProduct} />}

            {source.error && pending !== source && tab !== 'issues' && <Pending state={source} />}
            {current?.issue_count > 0 && (
              <button class="warn" onClick={() => change({ tab: 'issues' })}>
                <Icon icon={TriangleAlert} />
                {countOf(current.issue_count, 'parser issue')} · #{selectedId}
              </button>
            )}
            <button class="primary wide" onClick={() => openProduct(incident.latest_product_id)}>
              Open latest product <Icon icon={ChevronRight} />
            </button>
          </div>
          <Tabs
            items={{
              timeline: 'Timeline',
              areas: 'Areas',
              motion: 'Motion',
              reports: 'Reports',
              issues: 'Issues',
            }}
            value={tab}
            change={(tab) => change({ tab })}
          />
          {tab === 'timeline' && (
            <div class="pad">
              {evidence}
            </div>
          )}
          {tab === 'timeline' &&
            (!timeline.data ? (
              !waiting && <Pending state={timeline} />
            ) : (
              <>
                <div class="row caption">
                  <Tool
                    label="Earlier bulletin"
                    icon={ArrowLeft}
                    disabled={index <= 0}
                    onClick={() => change({ step: items[index - 1].product_id })}
                  />
                  {current ? 'Bulletin ' + (index + 1) + ' of ' + items.length : 'No linked bulletins.'}
                  <Tool
                    label="Later bulletin"
                    icon={ArrowRight}
                    disabled={index < 0 || index === items.length - 1}
                    onClick={() => change({ step: items[index + 1].product_id })}
                  />
                </div>
                {items.map((p, n) => (
                  <section class={'timeline ' + (n === index ? 'chosen' : '')} key={p.product_id}>
                    <button
                      aria-current={index === n ? 'step' : undefined}
                      onClick={() => change({ step: p.product_id })}
                    >
                      <b>
                        {[...new Set((p.area_changes || []).map((a) => a.action))].join(' / ') || 'Update'}
                      </b>{' '}
                      {utc(p.source_timestamp_utc)}
                      <Threat evidence={p.area_changes} phenomena={phenomena} />
                    </button>
                    {n === index && <Areas phenomena={phenomena} rows={p.area_changes} areas={areas} />}
                    {n === index && !pending && !timeline.error && !detail.error && !source.error &&
                      <Narrative item={p} areas={areas} openProduct={openProduct} />}
                    <ProductRow product={p} open={openProduct} />
                  </section>
                ))}
              </>
            ))}
          {related && <Related state={context} change={change} />}
          {tab === 'areas' && (!waiting || current) && (
            <div class="pad">
              <h3>
                {mapped
                  ? 'Active coverage on the map'
                  : selectedId
                    ? 'Area changes in bulletin #' + selectedId
                    : 'Area changes'}
              </h3>
              <Areas phenomena={phenomena} rows={mapped ? w?.areas : current?.area_changes} areas={areas} />
            </div>
          )}
          {tab === 'motion' && <div class="pad">{evidence}</div>}
          {tab === 'reports' && !waiting && (
            <>
              <p class="pad">
                Reports in the {mapped ? 'active' : 'source'} footprint's bounding box and time window.
                {expanded &&
                  ' For a point or line, the search extends 0.01° in each direction where the box has no width or height.'}
              </p>
              {!envelope ? (
                <p class="notice">No footprint for a report search.</p>
              ) : !reports.data ? (
                <Pending state={reports} />
              ) : (
                <>
                  {reports.data.features.length > 1000 && <p class="notice">First 1,000 reports only.</p>}
                  <Rows
                    rows={reports.data.features.slice(0, 1000).map((f) => ({ ...f, layer: 'lsr' }))}
                    {...{ open, areas, end }}
                  />
                </>
              )}
            </>
          )}
          {tab === 'issues' && (
            <div class="pad">
              {selectedId && <h3>Product #{selectedId}</h3>}
              {!selectedId ? (
                timeline.data ? (
                  <p>No linked bulletin.</p>
                ) : (
                  !waiting && <Pending state={timeline} />
                )
              ) : source.data ? (
                <Issues issues={source.data.product.product_json.issues} />
              ) : (
                !waiting && <Pending state={source} />
              )}
            </div>
          )}
        </>
      )}
    </>
  )
}

// Offer original bytes even if they cannot be rendered as a text bulletin.
function Raw({ id, filename }) {
  // Fetch only while the operator is inspecting this tab.
  const state = useRequest('products/' + id + '/raw')
  // Keep an object URL only as long as its download link exists.
  const [preview, set] = useState(null)
  useEffect(() => {
    if (!state.data) return
    // Limit text rendering without truncating the source download.
    const blob = state.data,
      url = URL.createObjectURL(blob)
    // Prevent an old preview from resurfacing after navigation.
    let current = true
    blob
      .slice(0, 200000)
      .arrayBuffer()
      .then((bytes) => {
        if (!current) return
        try {
          // A clipped preview may end inside a valid multibyte character.
          const text = new TextDecoder('utf-8', { fatal: true }).decode(bytes, { stream: blob.size > 200000 })
          set({ url, text: /[\x00\x7f]/.test(text) ? null : text })
        } catch {
          set({ url, text: null })
        }
      })
    return () => {
      current = false
      URL.revokeObjectURL(url)
    }
  }, [state.data])
  if (!preview) return <Pending state={state} />
  return (
    <div class="pad">
      <a class="primary" href={preview.url} download={filename}>
        <Icon icon={Download} />
        Download · {state.data.size.toLocaleString()} bytes
      </a>
      {preview.text === null ? (
        <p>Binary payload.</p>
      ) : (
        <>
          {state.data.size > 200000 && <p>Preview limited to 200,000 bytes.</p>}
          <pre>{preview.text}</pre>
        </>
      )}
    </div>
  )
}
// Present scalar fields separately from nested data and raw bulletin text.
function Scalars({ data }) {
  return (
    <Facts
      rows={Object.fromEntries(
        Object.entries(data || {})
          .filter(([k, v]) => k !== 'raw' && v != null && typeof v !== 'object')
          .map(([k, v]) => [
            human(k)
              .replace(/^./, (c) => c.toUpperCase())
              .replace(/\butc\b/gi, 'UTC'),
            typeof v === 'string' && /^\d{4}-\d\d-\d\dT/.test(v) ? utc(v) : String(v),
          ]),
      )}
    />
  )
}
// Preserve zero measurements and the units actually supplied by the source.
function measurement(value, unit) {
  return value == null ? null : [value, unit].filter((v) => v != null).join(' ')
}
// Show nested station readings alongside any other scalar fields.
function Observation({ row }) {
  // Keep station tokens distinct from resolved UTC observation times.
  const { station, observation_time, temperature_c, temperature_f, dewpoint_c, dewpoint_f,
    wind, pressure_inhg, six_hour_precipitation, parameter, observed_at, value, units, ...rest } = row
  return (
    <>
      <Facts rows={{
        Station: station,
        'Observation token': observation_time,
        Observed: observed_at && utc(observed_at),
        Parameter: parameter,
        'Value kind': value?.kind && (value.kind[0].toUpperCase() + value.kind.slice(1)),
        Value: measurement(value?.value, units),
        Units: value?.value == null ? units : null,
        Temperature: measurement(temperature_c, '°C') ?? measurement(temperature_f, '°F'),
        Dewpoint: measurement(dewpoint_c, '°C') ?? measurement(dewpoint_f, '°F'),
        'Wind direction': wind?.direction ?? (wind?.is_variable ? 'Variable' : measurement(wind?.direction_degrees, '°')),
        Wind: measurement(wind?.speed_mph, 'mph') ?? measurement(wind?.speed_kt, 'kt'),
        'Wind gust': measurement(wind?.gust_mph, 'mph') ?? measurement(wind?.gust_kt, 'kt'),
        Pressure: measurement(pressure_inhg, 'inHg'),
        '6-hour precipitation': six_hour_precipitation?.kind === 'trace'
          ? 'Trace'
          : measurement(six_hour_precipitation?.inches, 'in'),
      }} />
      <Scalars data={rest} />
    </>
  )
}
// Interpret bulletin types without flattening geographic segments.
function Parsed({ data, reportIndex, findings }) {
  // Specialized bulletins wrap the projections in artifact.data.
  const body = data.body,
    artifact = data.artifact?.data
  return (
    <>
      {body?.cap && (
        <>
          <h3>CAP message</h3>
          <Scalars data={body.cap} />
        </>
      )}
      {(body?.segments || [body]).map(
        (s, i) =>
          s && (
            <section>
              {body.segments && <h3>Segment {i + 1}</h3>}
              {s.vtec?.map((v) => (
                <div class="stat">
                  <strong>
                    {v.action} · {hazard(v)}
                    <Threat evidence={v} phenomena={v.phenomena} />
                  </strong>
                  <small>
                    {v.office} · {v.etn} · {v.status_description || v.status}
                  </small>
                  <small>
                    {utc(v.begin)} to {utc(v.end)}
                  </small>
                </div>
              ))}
              {s.hvtec?.map((h) => (
                <Scalars data={h} />
              ))}
              {(s.ugc_sections || s.ugc || []).map((section) =>
                ['counties', 'zones', 'fire_zones', 'marine_zones'].map((kind) =>
                  Object.entries(section[kind] || {}).map(([state, areas]) => (
                    <p>
                      {state} {human(kind)} · {areas.map((a) => a.name || a.id).join(', ')}
                    </p>
                  )),
                ),
              )}
              <Evidence weather={{ measurements: s.wind_hail, motion: s.time_mot_loc }} />
            </section>
          ),
      )}
      {artifact && (
        <>
          <h3>{human(data.artifact.kind)}</h3>
          <Scalars data={artifact} />
          <Scalars data={artifact.most_probable} />
          {artifact.reports?.map((r, n) => (
            <details open={n === (reportIndex ?? 0)}>
              <summary>
                {[r.event_text || r.station || 'Observation', r.city, r.state, r.valid && utc(r.valid)]
                  .filter(Boolean)
                  .join(' · ')}
              </summary>
              {data.family === 'metar_collective' ? <Observation row={r} /> : <Scalars data={r} />}
              {n !== reportIndex && <ReportFindings findings={findings} index={n} />}
            </details>
          ))}
          {['sections', 'observations', 'rows', 'documents', 'summaries', 'forecasts'].map((k) =>
            artifact[k]?.map((entry, n) => (
              <details>
                <summary>
                  {human(k)} · {entry.station || entry.name || entry.station_id || n + 1}
                </summary>
                {data.family === 'shef_bulletin' && k === 'observations'
                  ? <Observation row={entry} />
                  : <Scalars data={entry} />}
                {entry.observations?.map((o) => data.family === 'rwr_bulletin'
                  ? <Observation row={o} />
                  : <Scalars data={o} />)}
              </details>
            )),
          )}
          {artifact.days?.map((d) => (
            <section>
              <h3>Day {d.day}</h3>
              <Scalars data={d} />
              {d.outlooks?.map((a) => (
                <Scalars data={a} />
              ))}
            </section>
          ))}
          {artifact.outlooks?.map((a) => (
            <Scalars data={a} />
          ))}
        </>
      )}
      {!body && !artifact && <p>No structured body available.</p>}
    </>
  )
}
// Show scores only beside the remark at its original source index.
function ReportFindings({ findings, index }) {
  // A selected report can have several independent impacts.
  const matched = findings?.filter(f => f.source_index === index)
  if (!matched?.length) return null
  return (
    <div class="stat">
      <h3>Jev classification confidence</h3>
      {matched.map(f => <div>{reportLabels[f.label]} · {f.confidence_percent}%</div>)}
    </div>
  )
}
// Represent source geometry independently of any incident-wide union.
export function Inspector({ q, at, rev, change, focus, atlas, back, close, locate, openProduct }) {
  // Reject path-shaped or nonnumeric product parameters before requesting data.
  const valid = /^[1-9][0-9]*$/.test(q.product)
  // Refresh LSR classifications without replacing unrelated bulletins during inspection.
  const [reportRevision, refreshReport] = useState(rev)
  // The inspector remounts for each selected product.
  const state = useRequest(valid ? 'products/' + q.product : null, {}, reportRevision)
  // Reuse the ordinary refresh cadence without a new timer.
  const family = state.data?.product.family
  useEffect(() => {
    if (family === 'lsr_bulletin') refreshReport(rev)
  }, [family, rev])
  // Omit cached classifications when a refresh fails.
  const findings = !state.error ? state.data?.product.lsr_enrichment : null
  // The server flattens archive metadata alongside the full parser output.
  const p = state.data?.product,
    d = p?.product_json,
    tab = q.tab || 'summary'
  // An LSR feature ID ends in the zero-based report index of the source bulletin.
  const reportIndex = q.feature?.startsWith('lsr_bulletin:' + q.product + ':')
    ? Number(q.feature.split(':')[2])
    : undefined
  const report = d?.artifact?.data?.reports?.[reportIndex]
  // Keep all source polygons in a multipolygon outlook, not just the clicked feature.
  const shapes = useMemo(() => {
    if (!p) return []
    // Prefer original geometry; active coverage can be clipped by later cancellations.
    const original = productShapes(p)
    return original.length ? original : focus && !focus.properties.incident ? [focus] : []
  }, [p, focus])
  return (
    <>
      <Subhead heading={q.incident ? 'Incident' : 'Back'} {...{ back, close }} />
      {!valid ? (
        <p class="notice">Invalid product link.</p>
      ) : !p ? (
        <Pending state={state} />
      ) : at && p.source_timestamp_utc * 1000 > at ? (
        <p class="notice">Product issued after the cutoff. Choose a later cutoff to inspect it.</p>
      ) : (
        <>
          {state.error && <Pending state={state} />}
          <div class="pad">
            <div class="row">
              <span class="eyebrow">
                {p.office_code || p.cccc} · #{p.product_id}
              </span>
              {p.issue_count > 0 && (
                <button class="warn" onClick={() => change({ tab: 'issues' })}>
                  <Icon icon={TriangleAlert} />
                  {countOf(p.issue_count, 'issue')}
                </button>
              )}
            </div>
            <h2 class="headline">{p.title || p.filename}</h2>
            <small>
              {p.filename} · {utc(p.source_timestamp_utc)}
            </small>
          </div>
          <Tabs
            value={tab}
            items={{ summary: 'Summary', geometry: 'Geometry', data: 'Data', raw: 'Raw', issues: 'Issues' }}
            change={(tab) => change({ tab })}
          />
          {tab === 'summary' && (
            <div class="pad">
              {report && (
                <section class="stat">
                  <h3>{['Selected report', report.event_text].filter(Boolean).join(' · ')}</h3>
                  <Scalars data={report} />
                  <ReportFindings findings={findings} index={reportIndex} />
                </section>
              )}
              <Facts
                rows={{
                  Family: human(p.family),
                  Artifact: human(p.artifact_kind),
                  Source: p.source,
                  Receiver: p.source_receiver,
                  Office: [p.office_code, p.office_city, p.office_state].filter(Boolean).join(' · '),
                  'Parser issues': p.issue_count,
                }}
              />
              {!shapes.length && <p class="notice">No source geometry. See the office and area codes.</p>}
              <h3>Bulletin header</h3>
              <Scalars data={d.header} />
              <Parsed data={d} reportIndex={reportIndex} findings={findings} />
            </div>
          )}
          {tab === 'geometry' && (
            <div class="pad">
              <Inset features={shapes} {...{ atlas, locate }} />
              <Sources weather={focus?.properties.weather} openProduct={openProduct} />
              {shapes.map((s, i) => (
                <div class="stat">
                  {i + 1} · {s.geometry.type} ·{' '}
                  {s.properties?.label || s.properties?.source || 'Mapped coverage'}
                </div>
              ))}
              {focus?.properties.weather && <Scalars data={focus.properties.weather} />}
            </div>
          )}
          {tab === 'data' && (
            <div class="pad">
              <pre>{JSON.stringify(d, null, 2)}</pre>
            </div>
          )}
          {tab === 'raw' && <Raw id={p.product_id} filename={p.filename} />}
          {tab === 'issues' && (
            <div class="pad">
              <Issues issues={d.issues} />
            </div>
          )}
        </>
      )}
    </>
  )
}
