// Convert raw latitude-first rings to longitude-first GeoJSON for the product inset.
export function productShapes(p) {
  // Normalized point output never borrows a position from another bulletin.
  const result = [],
    d = p.product_json,
    a = d.artifact?.data,
    b = d.body
  // Guard against non-numeric coordinates and absent reference positions.
  function shape(type, points, label) {
    if (!Array.isArray(points) || !points.length) return
    // SAW and county reference lists contain named coordinates.
    const path = points.map((x) => (Array.isArray(x) ? [x[1], x[0]] : [x.lon, x.lat]))
    if (
      !path.every(
        ([x, y]) => Number.isFinite(x) && Number.isFinite(y) && Math.abs(x) <= 180 && Math.abs(y) <= 90,
      )
    )
      return
    if (type === 'Polygon' && new Set(path.map(String)).size < 3) return
    // GeoJSON polygons require a closed ring.
    if (type === 'Polygon' && String(path[0]) !== String(path.at(-1))) path.push(path[0])
    result.push({
      type: 'Feature',
      geometry: { type, coordinates: type === 'Point' ? path[0] : type === 'Polygon' ? [path] : path },
      properties: { label },
    })
  }
  // The generic body uses latlon and the event body uses per-segment polygons.
  const segments = b?.segments || (b ? [b] : [])
  // Keep unrelated segments separate.
  for (const s of segments) {
    // Draw only the original footprint.
    for (const poly of s.polygons || s.latlon || []) shape('Polygon', poly.points, 'Bulletin')
    // Use only station positions resolved by the hydrologic parser.
    for (const code of s.hvtec || [])
      if (code.location)
        shape('Point', [[code.location.latitude, code.location.longitude]], 'Hydrologic station')
    // A track denotes observations, not predicted motion.
    for (const motion of s.time_mot_loc || [])
      shape(motion.points?.length === 1 ? 'Point' : 'LineString', motion.points, 'Reported position')
  }
  if (a?.polygon)
    shape(
      'Polygon',
      a.polygon.points || a.polygon,
      d.artifact.kind === 'saw' ? 'Approximate watch' : 'Bulletin',
    )
  // Aviation advisories can have explicit polygons. Empty buffer definitions are not footprints.
  if (a?.geometry?.kind === 'polygon') shape('Polygon', a.geometry.points, 'Center weather advisory')
  for (const section of a?.sections || [])
    if (section.geometry?.points)
      shape('Polygon', section.geometry.points, section.hazard || 'Aviation advisory')
  // Plot HDOB observations individually without inferring a track.
  if (d.artifact?.kind === 'hurricane_recon')
    for (const o of a?.observations || [])
      shape('Point', [[o.latitude, o.longitude]], 'HDOB ' + o.observed_at + (o.quality_flags ? ' (Q ' + o.quality_flags + ')' : ''))
  // Preserve individual observed report locations.
  for (const r of a?.reports || [])
    shape(
      'Point',
      r.location ? [r.location] : [[r.latitude, r.longitude]],
      r.event_text || (d.artifact.kind === 'pirep' ? 'Pilot report' : 'Storm report'),
    )
  // Rainfall guidance has one day while SPC can supply several.
  for (const day of a?.days || (a ? [a] : []))
    for (const o of day.outlooks || [day]) {
      // Label each component of a multipart threshold.
      for (const poly of o.polygons || [])
        shape(
          'Polygon',
          poly.points,
          [
            'Day',
            day.day,
            o.threshold,
            o.boundary_closures?.[o.polygons.indexOf(poly)] ? '· boundary closure' : '',
          ].join(' '),
        )
    }
  if (!result.length)
    for (const s of segments)
      for (const group of s.ugc_sections || s.ugc || []) {
        // Offer reference points when a source has no mapped footprint.
        for (const k of ['counties', 'zones', 'fire_zones', 'marine_zones'])
          for (const point of Object.values(group[k] || {}).flat()) {
            if (point.lat || point.lon)
              shape('Point', [point], 'Representative location · ' + (point.name || k.replaceAll('_', ' ')))
          }
      }
  return result
}
