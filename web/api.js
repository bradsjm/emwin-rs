import { layers } from './weather.js'

// Display the case clock only in the explicitly selected sample session.
export const demoTime = Date.parse('2026-05-06T21:40:00Z')
// Keep mode changes separate from failed live requests.
export const demo = new URLSearchParams(location.search).get('mode') === 'demo'
// Do not allow untrusted search parameters to change the API origin.
export async function request(path, params, signal) {
  if (demo) return (await import('./sample.js')).sample(path, params || {})
  // Serialize only set query fields and keep empty cursors out of the request.
  const query = new URLSearchParams(Object.entries(params || {}).filter(([, v]) => v != null && v !== ''))
  // Only the raw payload endpoint returns non-JSON results.
  const response = await fetch('/v1/' + path + '?' + query, { signal, cache: 'no-store', redirect: 'error' })
  if (!response.ok)
    throw Error(
      {
        400: 'Invalid filters. Check the codes, location and time range.',
        401: 'Authorization required. Check your API gateway.',
        404: 'Not found. Check the archive and server address.',
        429: 'Request limit reached. Try again shortly.',
        503: 'Archive unavailable. Check database configuration.',
      }[response.status] || 'Server unavailable (' + response.status + ').',
    )
  if (path.endsWith('/raw')) return response.blob()
  if (!response.headers.get('Content-Type')?.includes('json')) throw Error('No EMWIN API on this host.')
  return response.json()
}
// Anchor all layers to a single snapshot without mixing the forecast and knowledge clocks.
export function queries(bounds, end, minutes, lead, precision) {
  // Determine which forecast period to display, not which bulletins were available.
  const asOf = new Date(end).toISOString()
  // Rolling counts always use the observation clock.
  const roll = { ...bounds, end: asOf, window_minutes: minutes }
  // Limit the number of spatial records per layer and expose caps to callers.
  const result = { summary: roll, hotspots: { ...roll, precision, limit: 30 } }
  // Use the time selectors accepted by each layer.
  for (const key of Object.keys(layers)) {
    result['layers/' + key] = {
      ...bounds,
      limit: 1000,
      ...(['warnings', 'watches'].includes(key)
        ? { active_at: asOf }
        : key === 'lsr'
          ? { start: new Date(end - minutes * 60000).toISOString(), end: asOf }
          : { end: asOf, valid_at: new Date(end + lead * 3600000).toISOString() }),
    }
  }
  return result
}
// Return partial service outages explicitly instead of treating failed layers as zero activity.
export async function snapshot(bounds, end, minutes, lead, precision, signal) {
  // Each request is independent and shares a single cancellation boundary.
  const entries = Object.entries(queries(bounds, end, minutes, lead, precision))
  // Retain successful layers even if the archive cannot serve another product.
  const data = { features: [], hotspots: [], errors: [], caps: [], end }
  await Promise.all(
    entries.map(async ([path, query]) => {
      try {
        // The public API returns GeoJSON except for summary counts.
        const rows = await request('situation/' + path, query, signal)
        if (path === 'summary') data.summary = rows
        else if (path === 'hotspots') data.hotspots = rows.features
        else {
          // GeoJSON feature IDs are unique within one layer.
          const layer = path.slice(7)
          if (rows.features.length === query.limit) data.caps.push(layers[layer])
          data.features.push(...rows.features.map((f) => ({ ...f, layer })))
        }
      } catch (e) {
        data.errors.push([path, e.message])
      }
    }),
  )
  return data
}
