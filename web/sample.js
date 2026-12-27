// This fictional fixed-clock exercise never contributes to a live response.
import L from 'leaflet'
import { demoTime } from './api.js'
import { hazard, identity } from './weather.js'

// Keep all illustrative timestamps relative to the exercise cutoff.
const when = (minutes) => new Date(demoTime + minutes * 60000).toISOString()
// Return a closed GeoJSON ring in longitude, latitude order.
const polygon = (points) => ({ type: 'Polygon', coordinates: [[...points, points[0]]] })
// All drill-down data comes from the same records as the map.
const features = [],
  products = [],
  events = []
// Create linked records with the public API's timestamp conventions.
function add(layer, geometry, title, office, age, weather, incident, changes = [], body = null) {
  // Use a separate identifier for each revision.
  const product_id = 3100 + products.length
  // Match source timestamp units in the archive.
  const source_timestamp_utc = Date.parse(when(-age)) / 1000
  // Give the sample an accessible issue and its affected line.
  const issues =
    product_id === 3101
      ? [
          {
            kind: 'ugc',
            code: 'missing_expiration',
            message: 'Missing geographic expiration time.',
            line: 'OKC027-087-',
          },
        ]
      : []
  // Set the product classification before projecting its map feature.
  const family = incident ? 'nws_text_product' : layer + '_bulletin'
  // Use the same briefing text in the technical inspector.
  const pil = {
    warnings: incident?.phenomena === 'TO' ? 'TOR' : incident?.phenomena === 'FF' ? 'FFW' : 'SVR',
    watches: 'WCN',
    lsr: 'LSR',
    mcd: 'SWO',
    ero: 'RBG',
    spc_outlook: 'PTS',
  }[layer]
  // Archive and situation share a small property projection.
  const common = { product_id, source_timestamp_utc, title, family, issue_count: issues.length }
  // Use the three-letter archive office convention.
  const office_code = office.slice(-3)
  // Specialized sections retain their coordinates and report facts.
  const ring =
    !incident && layer !== 'lsr' ? { points: geometry.coordinates[0].map(([x, y]) => [y, x]) } : null
  // Match the different shapes of the bulletin families in the archive.
  const artifact = incident
    ? undefined
    : {
        kind: layer,
        data:
          layer === 'lsr'
            ? { reports: [weather] }
            : layer === 'mcd'
              ? { ...weather, polygon: ring }
              : layer === 'spc_outlook'
                ? { days: [{ ...weather, outlooks: [{ ...weather, polygons: [ring] }] }] }
                : { ...weather, outlooks: [{ ...weather, polygons: [ring] }] },
      }
  products.push({
    ...common,
    office_code,
    area_changes: changes,
    pil,
    filename: pil + office_code + '-' + product_id + '.TXT',
    source_receiver: 'demo',
    source: 'text',
    artifact_kind: artifact?.kind,
    has_issues: !!issues.length,
    ingested_at: when(-age),
    product_json: { header: { cccc: office, afos: pil + office_code }, body, issues, artifact },
    raw:
      'EXERCISE ONLY · ' +
      title +
      '\n' +
      office +
      ' ' +
      when(-age) +
      '\n' +
      (incident ? identity(incident) + '\n' : '') +
      changes.map((c) => c.action + ' ' + c.ugc_code).join('\n') +
      '\n' +
      JSON.stringify(weather, null, 2),
  })
  features.push({
    type: 'Feature',
    id: incident ? identity(incident) : String(product_id),
    layer,
    geometry,
    properties: { ...common, office, incident, weather },
  })
  return product_id
}

// Use asymmetric footprints to exercise overlapping reports and hazard selection.
for (const [office, phenomena, etn, codes, age, x, y, watch] of [
  ['KOUN', 'TO', 42, 'OKC027 OKC087', 2, -97.4, 35.2],
  ['KICT', 'SV', 67, 'KSC173 KSC015', 6, -97.35, 37.76],
  ['KSGF', 'FF', 18, 'MOC097 MOC145', 9, -94.38, 37.08],
  ['KTSA', 'SV', 85, 'OKC143', 13, -95.93, 36.12],
  ['KOUN', 'TO', 39, 'OKC119', 16, -97, 36.08],
  ['KTOP', 'SV', 76, 'KSC177 KSC045', 22, -95.6, 39.01],
  ['KAMA', 'SV', 21, 'TXC375 TXC381', 24, -101.89, 35.21],
  ['KSGF', 'FF', 15, 'MOC077', 29, -93.35, 37.21],
  ['KOUN', 'TO', 212, 'OKC109 OKC027 OKC087 OKC081 OKC125 OKC119', 68, -97.35, 35.45, true],
  ['KICT', 'SV', 209, 'KSC035 KSC191 KSC173 KSC015 KSC155', 92, -97.35, 37.56, true],
]) {
  // Each watch is an approximate outline, not administrative coverage.
  const key = { office, phenomena, significance: watch ? 'A' : 'W', etn, event_year: 2026 }
  // Make the report clusters visible within the regional shapes.
  const outline = watch
    ? [
        [-1.4, -1],
        [-0.8, 1.1],
        [1.5, 1.2],
        [1.14, -0.9],
      ]
    : [
        [-0.48, -0.14],
        [-0.31, 0.13],
        [0.52, 0.39],
        [0.62, -0.09],
        [-0.04, -0.24],
      ]
  // Draw the same outline in the map and the source bulletin.
  const geometry = polygon(outline.map(([a, b]) => [x + a, y + b]))
  // Create a chronological timeline, including a partial cancellation.
  const rows = []
  // Each older update extends the selected timeline.
  for (const [offset, action] of watch
    ? [[0, 'NEW']]
    : [
        [25, 'NEW'],
        [12, 'CON'],
        [0, 'EXT'],
      ]) {
    // Each transition carries its own validity period.
    const end_utc = when(watch ? 165 : offset ? 24 : 54)
    // Preserve the active and cancelled areas independently.
    const changes = codes
      .split(' ')
      .map((ugc_code) => ({ ugc_code, action, segment_index: 0, source_status: 'active', end_utc }))
    if (etn === 42 && offset)
      changes.push({
        ugc_code: 'OKC049',
        action: offset === 12 ? 'CAN' : 'NEW',
        segment_index: 1,
        source_status: offset === 12 ? 'cancelled' : 'active',
      })
    // A report position and a direction do not extrapolate a future storm.
    const motion =
      watch || phenomena === 'FF'
        ? []
        : [
            {
              speed_kt: 34,
              direction_degrees: 245,
              time_utc: when(-age - offset),
              path: { type: 'Point', coordinates: [x, y] },
            },
          ]
    // Include both radar and observer evidence.
    const measurements = motion.length
      ? [
          { kind: 'max_wind_gust', value: etn % 2 ? 70 : 60, units: 'MPH', threat: 'RADAR INDICATED' },
          { kind: 'max_hail_size', value: 2, units: 'IN', threat: 'OBSERVED' },
        ]
      : []
    // Store the area snapshot separately from this bulletin's transitions.
    const weather = {
      areas: changes.filter((c) => c.source_status === 'active'),
      start_utc: when(-age - 25),
      end_utc,
      motion,
      measurements,
      geometry_sources: [watch ? 'approximate_watch' : 'product'],
    }
    rows.push(
      add(
        watch ? 'watches' : 'warnings',
        geometry,
        hazard(key),
        office,
        age + offset,
        weather,
        key,
        changes,
        {
          kind: 'vtec_event',
          segments: [
            {
              vtec: [{ ...key, action }],
              polygons: [{ points: geometry.coordinates[0].map(([a, b]) => [b, a]) }],
              wind_hail: measurements,
            },
          ],
        },
      ),
    )
  }
  events.push({ ...key, ids: rows })
}
// Sample observations, separate from warning products.
for (const [city, state, x, y, age, type, amount] of [
  ['Norman', 'OK', -97.44, 35.22, 4, 'Hail', 2],
  ['Moore', 'OK', -97.49, 35.33, 5, 'Wind gust', 70],
  ['Stillwater', 'OK', -97.07, 36.12, 14, 'Hail', 1.25],
  ['Tulsa', 'OK', -95.97, 36.14, 19, 'Hail', 1.75],
  ['Wichita', 'KS', -97.33, 37.69, 7, 'Wind gust', 64],
  ['Derby', 'KS', -97.26, 37.54, 11, 'Hail', 2.5],
  ['Ponca City', 'OK', -97.08, 36.7, 12, 'Wind gust', 65],
  ['Enid', 'OK', -97.87, 36.4, 18, 'Hail', 1],
  ['Joplin', 'MO', -94.51, 37.1, 15, 'Heavy rain', 3.1],
  ['Fayetteville', 'AR', -94.16, 36.06, 22, 'Heavy rain', 2.8],
  ['Salina', 'KS', -97.61, 38.84, 32, 'Wind gust', 61],
  ['Clinton', 'OK', -98.96, 35.52, 25, 'Hail', 1],
  ['Lawton', 'OK', -98.39, 34.6, 37, 'Wind gust', 66],
  ['Amarillo', 'TX', -101.83, 35.21, 29, 'Hail', 2],
  ['Topeka', 'KS', -95.68, 39.05, 42, 'Wind gust', 72],
  ['Chanute', 'KS', -95.45, 37.68, 44, 'Hail', 1.5],
  ['Dodge City', 'KS', -100.02, 37.75, 39, 'Hail', 1.25],
  ['Fort Smith', 'AR', -94.42, 35.38, 55, 'Heavy rain', 2.1],
])
  add(
    'lsr',
    { type: 'Point', coordinates: [x, y] },
    type + ' · ' + city,
    { MO: 'KSGF', TX: 'KAMA', OK: 'KOUN', KS: 'KICT', AR: 'KTSA' }[state],
    age,
    {
      event_text: type,
      city,
      state,
      longitude: x,
      latitude: y,
      magnitude_value: amount,
      magnitude_units: type === 'Wind gust' ? 'MPH' : 'IN',
      source: 'Trained spotter',
      valid: when(-age - 1),
      observed_at: when(-age - 1),
      geometry_sources: ['report'],
    },
  )
// Keep outlook periods independent from the report lookback.
for (const [layer, threshold, coords] of [
  [
    'spc_outlook',
    'MRGL',
    [
      [-102.5, 34],
      [-101, 37.8],
      [-99.5, 40],
      [-95, 41],
      [-92, 39],
      [-91.5, 36],
      [-94, 33.5],
      [-98, 32.1],
      [-101, 32.8],
    ],
  ],
  [
    'spc_outlook',
    'SLGT',
    [
      [-100, 34.6],
      [-99.2, 37.8],
      [-97.7, 39.7],
      [-95.4, 39.4],
      [-93.7, 37],
      [-95, 34.3],
      [-97.3, 33.4],
      [-99.1, 33.8],
    ],
  ],
  [
    'ero',
    'MRGL',
    [
      [-95, 34],
      [-95.9, 37],
      [-94, 38.6],
      [-91.4, 38.8],
      [-90, 36.1],
      [-91.7, 34.5],
    ],
  ],
  [
    'mcd',
    null,
    [
      [-101.2, 36.6],
      [-99, 38.1],
      [-96.9, 38.4],
      [-96, 36.4],
      [-97.4, 34.9],
      [-99.7, 35],
    ],
  ],
])
  add(
    layer,
    polygon(coords),
    layer === 'ero'
      ? 'Excessive rainfall outlook'
      : layer === 'mcd'
        ? 'Mesoscale discussion'
        : 'Convective outlook',
    layer === 'ero' ? 'KWBC' : 'KWNS',
    35,
    {
      valid_from: when(-40),
      valid_to: when(layer === 'mcd' ? 80 : 800),
      geometry_sources: ['product'],
      ...(threshold
        ? { threshold, category: 'Categorical', day: 1 }
        : { discussion_number: 734, concerning: 'Severe thunderstorms', watch_probability_percent: 80 }),
    },
  )

// Evaluate a fixed observation window against the illustrative archive.
export function sample(path, q) {
  // Use the same year-qualified identity as live incident routes.
  const end = Date.parse(q.active_at || q.end || when(0)) / 1000
  // Return only products known by the selected time.
  const known = products.filter((p) => p.source_timestamp_utc <= end).reverse()
  // Resolve an incident from the latest eligible bulletin.
  const incidents = events.flatMap(({ ids, ...key }) => {
    // The timeline in the public API runs oldest first.
    const timeline = known.filter((p) => ids.includes(p.product_id)).reverse()
    if (!timeline.length) return []
    // Derive the summary from the correct source revision.
    const latest = timeline.at(-1)
    return [
      {
        ...key,
        current_status: 'active',
        issued_at: timeline[0].ingested_at,
        start_utc: timeline[0].ingested_at,
        last_updated_at: latest.ingested_at,
        end_utc: latest.area_changes[0].end_utc,
        latest_vtec_action: latest.area_changes[0].action,
        latest_product_id: latest.product_id,
        timeline,
      },
    ]
  })
  if (path === 'incidents')
    return page(
      incidents.filter(
        (i) =>
          ['office', 'phenomena', 'significance', 'etn', 'event_year'].every(
            (k) => !q[k] || String(i[k]) === q[k],
          ) &&
          (!q.status || i.current_status === q.status),
      ),
      q,
    )
  if (path.startsWith('incidents/')) {
    // Match the complete route suffix.
    const incident = incidents.find(
      (i) => path === 'incidents/' + identity(i) || path === 'incidents/' + identity(i) + '/products',
    )
    if (!incident) throw Error('Incident not found in demo.')
    return path.endsWith('/products') ? page(incident.timeline, q) : { incident }
  }
  if (path === 'products')
    return page(
      known.filter((p) => productMatch(p, q)).sort((a, b) => b.source_timestamp_utc - a.source_timestamp_utc),
      q,
    )
  if (path.startsWith('products/')) {
    // Include raw text only on request.
    const product = known.find((p) => p.product_id === Number(path.split('/')[1]))
    if (!product) throw Error('Product not found in demo.')
    return path.endsWith('/raw') ? new Blob([product.raw], { type: 'text/plain' }) : { product }
  }
  // Approximate local windows by the feature bounds for the exercise only.
  const start = q.start ? Date.parse(q.start) / 1000 : end - 60 * q.window_minutes
  // Select every event once, even when more than one bulletin is in the window.
  const eligible = features.filter((f) => {
    // This adapter does not replace spatial selection on the live API.
    const p = f.properties,
      w = p.weather
    if (p.source_timestamp_utc > end) return false
    if (p.incident) return incidents.some((i) => i.latest_product_id === p.product_id)
    if (f.layer === 'lsr') return Date.parse(w.observed_at) / 1000 > start
    return !q.valid_at || w.valid_to > q.valid_at
  })
  // Each hotspot drill-down uses the same eligible sources as the main view.
  const selected = eligible.filter((f) => inside(f, q))
  if (path.startsWith('situation/layers/'))
    return { features: selected.filter((f) => path.endsWith('/' + f.layer)) }
  if (path === 'situation/summary') return counts(selected, start)
  // Group the exercise into geographic cells for the regional drill-down.
  const cells = new Map()
  // Group only active events and observed impacts.
  for (const f of selected) {
    if (!['warnings', 'watches', 'lsr'].includes(f.layer)) continue
    // Score every cell touched by the feature envelope, as in the demo drill-down.
    const extent = L.geoJSON(f).getBounds()
    for (let x = Math.floor(extent.getWest()); x <= extent.getEast(); x++)
      for (let y = Math.floor(extent.getSouth()); y <= extent.getNorth(); y++) {
        // Each cell occurs only once even when several reports overlap.
        const id = x + ':' + y
        if (!cells.has(id))
          cells.set(id, {
            id,
            type: 'Feature',
            geometry: polygon([
              [x, y],
              [x + 1, y],
              [x + 1, y + 1],
              [x, y + 1],
            ]),
          })
      }
  }
  return {
    features: [...cells.values()]
      .map((f) => ({
        ...f,
        properties: {
          cell: f.id,
          ...counts(
            eligible.filter((g) => L.geoJSON(f).getBounds().intersects(L.geoJSON(g).getBounds())),
            start,
          ),
        },
      }))
      .sort(
        (a, b) =>
          b.properties.active_incident_count - a.properties.active_incident_count ||
          b.properties.lsr_count - a.properties.lsr_count,
      ),
  }
}
// Evaluate the viewport once per source feature in the small sample.
function inside(f, q) {
  if (q.min_lat == null) return true
  return L.geoJSON(f)
    .getBounds()
    .intersects([
      [q.min_lat, q.min_lon],
      [q.max_lat, q.max_lon],
    ])
}
// Match supported archive criteria on illustrative products.
function productMatch(p, q) {
  // Project incident and measurement data from this source.
  const f = features.find((v) => v.properties.product_id === p.product_id),
    { incident: i, weather: w } = f.properties
  if (
    (q.office && p.office_code !== q.office) ||
    (q.family && p.family !== q.family) ||
    (q.state && q.state !== w.state && !p.area_changes.some((a) => a.ugc_code.startsWith(q.state)))
  )
    return false
  if (q.filename && !p.filename.toLowerCase().includes(q.filename.replaceAll('*', '').toLowerCase()))
    return false
  if (
    (q.has_issues && String(p.has_issues) !== q.has_issues) ||
    (q.issue_code && !p.product_json.issues.some((a) => a.code === q.issue_code))
  )
    return false
  if (
    (q.vtec_phenomena && q.vtec_phenomena !== i?.phenomena) ||
    (q.vtec_significance && q.vtec_significance !== i?.significance)
  )
    return false
  if (q.min_wind_mph && !w.measurements?.some((m) => m.units === 'MPH' && m.value >= +q.min_wind_mph))
    return false
  if (q.min_hail_inches && !w.measurements?.some((m) => m.units === 'IN' && m.value >= +q.min_hail_inches))
    return false
  if (
    (q.source_timestamp_before && p.source_timestamp_utc > q.source_timestamp_before) ||
    (q.source_timestamp_after && p.source_timestamp_utc < q.source_timestamp_after)
  )
    return false
  if (
    q.lat &&
    L.latLng(q.lat, q.lon).distanceTo(L.geoJSON(f).getBounds().getCenter()) > +q.distance_miles * 1609.344
  )
    return false
  return inside(f, q)
}
// Calculate exercise trends from the selected revisions.
function counts(rows, start) {
  // Unknown hazards never contribute to active event totals.
  const active = rows.filter((f) => f.properties.incident)
  // Rank the most frequent values in this window.
  const rank = (keys) =>
    [...new Set(keys)]
      .map((value) => ({ value, count: keys.filter((k) => k === value).length }))
      .sort((a, b) => b.count - a.count)
  // Count an update separately from the initial issue.
  const recent = active.filter((f) => f.properties.source_timestamp_utc > start)
  return {
    active_incident_count: active.length,
    active_watch_count: active.filter((f) => f.layer === 'watches').length,
    lsr_count: rows.filter((f) => f.layer === 'lsr').length,
    warning_product_count: recent.filter((f) => f.layer === 'warnings').length,
    new_incident_count: active.filter(
      (f) => features.find((g) => g.id === f.id).properties.source_timestamp_utc > start,
    ).length,
    updated_incident_count: recent.filter((f) => f.properties.weather.areas[0].action !== 'NEW').length,
    severe_threshold_count: recent.filter((f) => f.properties.weather.measurements.length).length,
    active_incidents_by_phenomena: rank(active.map((f) => f.properties.incident.phenomena)),
    top_states: rank(recent.map((f) => f.properties.weather.areas[0].ugc_code.slice(0, 2))),
    top_offices: rank(recent.map((f) => f.properties.office)),
  }
}
// Keep archive pagination accessible in the exercise.
function page(items, q) {
  // The sample cursor is an offset, never used in live mode.
  const start = Number(q.cursor || 0),
    end = start + Number(q.limit)
  return { items: items.slice(start, end), next_cursor: items.length > end ? String(end) : null }
}
