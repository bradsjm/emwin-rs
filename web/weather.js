// Order the broadest guidance beneath discussions, watches and urgent warnings.
export const layers = {
  spc_outlook: 'SPC outlooks',
  ero: 'Rainfall outlooks',
  mcd: 'Discussions',
  watches: 'Watches',
  warnings: 'Warnings',
  lsr: 'Storm reports',
}
// Use the same names for map symbols, lists and the incident header.
const names = {
  TO: 'Tornado',
  SV: 'Severe thunderstorm',
  FF: 'Flash flood',
  FL: 'Flood',
  FA: 'Flood',
  FW: 'Red flag',
  MA: 'Special marine',
  WS: 'Winter storm',
  BZ: 'Blizzard',
  HU: 'Hurricane',
  TR: 'Tropical storm',
  EW: 'Extreme wind',
  HW: 'High wind',
  EH: 'Excessive heat',
  EC: 'Extreme cold',
  IS: 'Ice storm',
  SQ: 'Snow squall',
  CF: 'Coastal flood',
  DS: 'Dust storm',
  GL: 'Gale',
  TS: 'Tsunami',
  WW: 'Winter weather',
  HT: 'Heat',
  WI: 'Wind',
}
// Distinguish an unknown code from a warning.
export function hazard(key) {
  return [
    names[key.phenomena] || key.phenomena,
    { W: 'warning', A: 'watch', Y: 'advisory', S: 'statement', O: 'outlook' }[key.significance] ||
      key.significance,
  ].join(' ')
}
// Include the event year even for events that cross New Year's Day.
export function identity(key) {
  return [key.office, key.phenomena, key.significance, key.etn, key.event_year].join('/')
}
// Give each outlook threshold a stable stacking order.
const scales = ['TSTM', 'MRGL', 'SLGT', 'ENH', 'MDT', 'HIGH']
// Keep decimal probabilities and categorical guidance in their respective order.
export function rank(feature) {
  // The categorical label is independent of the product family.
  const label = String(feature.properties.weather?.threshold || '').toUpperCase()
  return scales.includes(label) ? scales.indexOf(label) : parseFloat(label) || 0
}
// Weather colors are paired with text, icons and different stroke patterns.
export function color(feature) {
  // Use the event code rather than inferring a warning from the bulletin title.
  const code = feature.properties.incident?.phenomena
  if (feature.layer === 'lsr') return '#0878b6'
  if (feature.layer === 'mcd') return '#7954b4'
  if (feature.layer === 'ero') return '#138679'
  if (feature.layer === 'spc_outlook')
    return ['#3c9858', '#479846', '#cfab00', '#dd7b04', '#cb3a49', '#a6388d'][rank(feature)] || '#a27316'
  if (feature.layer === 'watches') return code === 'TO' ? '#c23f72' : '#c28a08'
  if (code === 'TO') return '#d83046'
  if (['FA', 'FL', 'FF'].includes(code)) return '#00885f'
  return code === 'SV' ? '#d96105' : '#7954b4'
}
// Format the map and archive timestamps in UTC, without changing the source value.
export function utc(value, date = true) {
  if (value == null || value === '') return '—'
  // Archive summaries use seconds while the other endpoints return RFC 3339.
  const d = new Date(typeof value === 'number' ? value * 1000 : value)
  if (!Number.isFinite(+d)) return String(value)
  return (date ? d.toUTCString().slice(5, 16) + ' · ' : '') + d.toISOString().slice(11, 16) + ' UTC'
}
// Preserve unknown source codes verbatim except for separators.
export function human(s) {
  return String(s ?? '—').replaceAll('_', ' ')
}
// Name a feature without retrieving product detail.
export function title(f) {
  // Map weather fields vary by layer.
  const { incident, weather: w, title } = f.properties
  if (incident) return hazard(incident)
  if (f.layer === 'lsr') return w?.event_text || 'Storm report'
  if (f.layer === 'mcd') return 'Mesoscale discussion ' + (w?.discussion_number || '')
  return (
    [f.layer === 'ero' ? 'Rainfall outlook' : 'SPC outlook', w?.day && 'Day ' + w.day, w?.threshold]
      .filter(Boolean)
      .join(' · ') || title
  )
}
// Give a human location even if the administrative catalog is incomplete.
export function locationName(f, areas) {
  // Group county labels separately from forecast zones.
  const w = f.properties.weather
  if (w?.city) return [w.city, w.state].filter(Boolean).join(', ')
  // Only use actual supplied UGC identifiers.
  const ids = [...new Set((w?.areas || []).map((a) => a.ugc_code).filter(Boolean))]
  if (ids.length) {
    // Keep all affected states visible even for a regional watch.
    const states = [...new Set(ids.map((id) => id.slice(0, 2)))].join(', ')
    return (
      (ids.length > 2
        ? ids.length + ' areas'
        : ids.map((id) => (areas[id] || id) + (id[2] === 'C' && areas[id] ? ' County' : '')).join(' & ')) +
      ', ' +
      states
    )
  }
  return w?.areas_affected || human(w?.category || f.properties.office || f.properties.family)
}
// Intersect bbox requests with the legal geographic range.
export function boundsOf(b) {
  return {
    min_lon: Math.max(-180, b.getWest()),
    max_lon: Math.min(180, b.getEast()),
    min_lat: Math.max(-90, b.getSouth()),
    max_lat: Math.min(90, b.getNorth()),
  }
}
// Compare the fields available on situation features. The summary remains viewport-wide.
export function matches(f, q) {
  // Only the incident key supplies a four-letter VTEC office.
  const { incident: i, office, issue_count, weather: w } = f.properties
  if (q.office && ![i?.office, office, office?.slice(-3), i?.office?.slice(-3)].includes(q.office))
    return false
  if (q.state && w?.state !== q.state && !w?.areas?.some((a) => a.ugc_code?.startsWith(q.state))) return false
  if (q.hazard && i?.phenomena !== q.hazard) return false
  if (q.watch && (f.layer !== 'watches' || i?.phenomena !== q.watch)) return false
  if (q.issues && issue_count > 0 !== (q.issues === 'yes')) return false
  return true
}
