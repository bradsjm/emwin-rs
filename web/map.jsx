import L from 'leaflet'
import { useEffect, useRef, useState } from 'preact/hooks'
import {
  createElement,
  Plus,
  Minus,
  Maximize,
  LocateFixed,
  Layers,
  SlidersHorizontal,
  Search,
  X,
  PanelRightOpen,
} from 'lucide'
import { Icon, Tool, badgeIcon } from './ui.jsx'
import { boundsOf, layers, rank, title, color, locationName } from './weather.js'
import { demo } from './api.js'

// Keep the initial view regional for the exercise and national for an operator.
const home = demo ? [36.7, -97.25, 6.35] : [38.5, -97.5, 4.35]
// Supply state labels away from coastal boundaries and dense city names.
const labels =
  'WA 47.4 -120.6|OR 44 -120.5|CA 37 -120|NV 39 -117|ID 44 -114|MT 47 -109|UT 39.5 -111.5|AZ 34 -111.6|NM 34 -106|WY 43 -107.3|CO 39 -105.6|ND 47.6 -100.5|SD 44.4 -100|NE 41.6 -99.5|KS 38.55 -98.6|OK 35.9 -98.85|TX 31.4 -99.1|MN 46 -94|IA 42.1 -93.7|MO 38.5 -92.7|AR 34.8 -92.6|LA 31 -92.5|WI 44.6 -89.6|MI 43.6 -84.7|IL 40 -89|IN 40 -86|OH 40 -82.5|KY 37.6 -85|TN 35.8 -86|MS 33 -89.5|AL 33 -86.5|GA 32.6 -83|FL 27.6 -81.6|SC 34 -81|NC 35.6 -79|VA 37.5 -78.5|WV 38.7 -80.5|PA 41 -77.5|NY 43 -75|ME 45 -69|AK 64 -151|HI 20 -156'
    .split('|')
    .map((s) => s.split(' '))
// Leaflet accepts DOM nodes, so no feature or city value is parsed as HTML.
function label(text, cls) {
  // Place cartographic labels in their own noninteractive pane.
  const node = document.createElement('span')
  node.className = cls
  node.textContent = text
  return node
}
// Use the bundled atlas even when every weather request fails.
function basemap(map, a, small) {
  // Keep base rendering separate from frequently changing overlays.
  const base = L.layerGroup().addTo(map)
  // Render all reference geometry into one passive canvas.
  const renderer = L.canvas({ padding: 0.3, pane: 'base' }).addTo(map)
  // Give land, outlines and water distinct neutral tones.
  const draw = (geo, stroke, weight, fill) =>
    L.geoJSON(geo, {
      renderer,
      interactive: false,
      style: { color: stroke, weight, fill: !!fill, fillColor: fill, fillOpacity: 1 },
    }).addTo(base)
  draw(a.land, '#b8c9ca', 1, '#f5f5ee')
  draw(a.counties, '#dee0d9', 0.7)
  draw({ type: 'MultiLineString', coordinates: a.rivers }, '#bed8df', 1.15)
  draw({ type: 'MultiLineString', coordinates: a.roads }, '#e3d7bd', 1.1)
  draw(a.states, '#a5afaa', 1.35)
  draw({ type: 'MultiPolygon', coordinates: a.lakes }, '#a8cbd6', 0.7, '#c9e2ed')
  // Reflow labels by geographic priority rather than drawing every place at low zoom.
  const names = L.layerGroup().addTo(map)
  // Reserve space for larger towns before nearby small settlements.
  function relabel() {
    names.clearLayers()
    // Recompute collisions for the visible area only.
    const view = map.getBounds(),
      zoom = map.getZoom(),
      placed = []
    // Reserve space for state codes and high-population cities first.
    function place(text, lat, lon, cls) {
      if (!view.contains([lat, lon])) return
      // Use the actual pixel projection at this fractional zoom.
      const { x, y } = map.latLngToContainerPoint([lat, lon])
      // Keep halos disjoint.
      const width = text.length * 6.8 + 16
      if (placed.some((p) => Math.abs(p.y - y) < 24 && Math.abs(p.x - x) < (p.width + width) / 2)) return
      placed.push({ x, y, width })
      L.marker([lat, lon], {
        pane: 'labels',
        interactive: false,
        keyboard: false,
        icon: L.divIcon({ className: 'place', html: label(text, cls), iconSize: [0, 0] }),
      }).addTo(names)
    }
    if (zoom >= 4 && !small) for (const [name, y, x] of labels) place(name, +y, +x, 'state')
    // Use the atlas population rank to control label density.
    for (const [name, y, x, z] of a.towns)
      if (z <= zoom + (small ? -0.3 : 0.45)) place(name, y, x, z <= zoom - 1 ? 'city major' : 'city')
  }
  relabel()
  map.on('moveend', relabel)
  return () => {
    map.off('moveend', relabel)
    names.remove()
    base.remove()
    renderer.remove()
  }
}
// A shared canvas permits offline maps and keyboard pan without any tile requests.
function createMap(node, mini = false) {
  // Avoid repeated world copies, which cannot be sent as a single API envelope.
  const map = L.map(node, {
    zoomControl: false,
    attributionControl: false,
    zoomSnap: 0.1,
    zoomDelta: 1,
    preferCanvas: true,
    scrollWheelZoom: !mini,
    keyboard: !mini,
    dragging: !mini,
    touchZoom: !mini,
    doubleClickZoom: !mini,
    minZoom: mini ? 1 : 2,
    maxZoom: 12,
    maxBounds: [
      [-85, -180],
      [85, 180],
    ],
    maxBoundsViscosity: 1,
    zoomAnimation: false,
    fadeAnimation: false,
  })
  map.createPane('base').style.zIndex = '210'
  map.createPane('labels').style.zIndex = '420'
  map.getPane('labels').style.pointerEvents = 'none'
  return map
}
// Fit only a selected observation, footprint or group of shapes.
function fit(map, features, mini = false) {
  // A single point should not force street-level zoom.
  const box = L.geoJSON(features).getBounds()
  if (box.isValid())
    map.fitBounds(box, {
      padding: mini ? [15, 15] : [Math.min(55, map.getSize().x / 5), Math.min(75, map.getSize().y / 5)],
      maxZoom: 8.7,
      animate: false,
    })
}
// Show source geometry even when an incident has moved off the main map.
export function Inset({ features, atlas, locate }) {
  // Keep the miniature read-only and accessible via its main map button.
  const node = useRef()
  useEffect(() => {
    if (!features.length) return
    // The inset shares the base and uses the selected geometry only.
    const map = createMap(node.current, true)
    fit(map, features, true)
    if (atlas) basemap(map, atlas, true)
    L.geoJSON(features, {
      style: { color: features[0].layer ? color(features[0]) : '#006e70', weight: 2, fillOpacity: 0.25 },
      pointToLayer: (_, p) => L.circleMarker(p, { radius: 5, color: '#006e70' }),
    }).addTo(map)
    return () => map.remove()
  }, [features, atlas])
  return features.length ? (
    <button class="inset" onClick={() => locate(features)}>
      <span ref={node} aria-hidden="true" />
      <b>
        <Icon icon={LocateFixed} /> Show on map
      </b>
    </button>
  ) : (
    <p class="notice">No mapped geometry for this selection.</p>
  )
}
// Place a hazard symbol above its outline rather than using a generic pin.
function symbol(f, count) {
  // Icons are trusted Lucide primitives, not bulletin markup.
  const node = label(count > 1 ? String(count) : '', 'mark ' + f.layer)
  node.style.setProperty('--hazard', color(f))
  if (!count) node.append(createElement(badgeIcon(f), { width: 15, height: 15, 'stroke-width': 2.4 }))
  return L.divIcon({ html: node, iconSize: [24, 24], className: 'symbol' })
}
// Replace weather overlays as a batch without replacing the map or base.
function overlay(map, features, selected, areas, onSelect, onCluster, hotspots, step) {
  // Separate event geometry, clustered observations and hotspot markers.
  const group = L.layerGroup().addTo(map),
    clusters = []
  // A selected report anchors its cluster. Draw selected polygons last.
  const priority = (f) => (f !== selected ? 0 : f.layer === 'lsr' ? -1 : 1)
  // Within each layer, draw higher thresholds on top.
  const sorted = features
    .slice()
    .sort(
      (a, b) =>
        priority(a) - priority(b) ||
        Object.keys(layers).indexOf(a.layer) - Object.keys(layers).indexOf(b.layer) ||
        rank(a) - rank(b),
    )
  // Keep labels text-only in all Leaflet tooltips.
  function bind(target, f) {
    if (target instanceof L.Marker) target.getElement().dataset.feature = f.id
    target.bindTooltip(label([title(f), locationName(f, areas)].filter(Boolean).join(' · '), 'tip'), {
      direction: 'top',
      offset: [0, -9],
    })
    target.on('click', () => onSelect(f))
  }
  // Keep forecast polygons below the active hazard layer.
  for (const f of sorted) {
    // Group nearby point reports into screen cells at low zoom.
    const w = f.properties.weather
    if (f.layer === 'lsr') {
      // Project longitude-first GeoJSON into the current view.
      const pos = L.GeoJSON.coordsToLatLng(f.geometry.coordinates)
      // Anchor each group to a report. Adjacent grid cells can have overlapping centers.
      const point = map.project(pos)
      // Group markers within one symbol width, including across grid boundaries.
      const neighbor = clusters.find((c) => c.point.distanceTo(point) < 30)
      if (neighbor) neighbor.rows.push(f)
      else clusters.push({ point, pos, rows: [f] })
      continue
    }
    // Guidance fills are deliberately quieter than warning polygons.
    const warning = f.layer === 'warnings',
      watch = f.layer === 'watches',
      isActive = f === selected
    if (isActive)
      L.geoJSON(f, { interactive: false, style: { color: '#162b38', weight: 6, fill: false } }).addTo(group)
    // Dashes identify watches and discussions without relying on color alone.
    const shape = L.geoJSON(f, {
      style: {
        color: color(f),
        weight: warning ? 2.7 : watch ? 2.4 : 1.8,
        dashArray: watch ? '9 5' : f.layer === 'mcd' ? '9 4 2 4' : f.layer === 'ero' ? '4 4' : null,
        fillOpacity: isActive ? 0.36 : warning ? 0.27 : watch ? 0.09 : 0.12,
      },
    }).addTo(group)
    bind(shape, f)
    if ((warning || watch) && (map.getZoom() >= 5 || isActive || sorted.length < 70)) {
      // Anchor the keyboard alternative to the feature center.
      const marker = L.marker(shape.getBounds().getCenter(), {
        icon: symbol(f),
        title: title(f),
        opacity: selected && !isActive ? 0.5 : 1,
        zIndexOffset: isActive ? 500 : warning ? 200 : 0,
      }).addTo(group)
      bind(marker, f)
    }
    if (isActive && !step)
      for (const m of w?.motion || [])
        if (m.path) {
          L.geoJSON(m.path, {
            interactive: false,
            style: { color: '#152a36', weight: 3 },
            pointToLayer: (_, p) => L.circleMarker(p, { radius: 3 }),
          }).addTo(group)
          if (m.direction_degrees != null) {
            // NWS motion bearings specify the direction from which the storm moves.
            const arrow = label('↑', 'motion')
            arrow.style.transform = 'rotate(' + (m.direction_degrees + 180) + 'deg)'
            L.marker(L.geoJSON(m.path).getBounds().getCenter(), {
              interactive: false,
              keyboard: false,
              icon: L.divIcon({ className: 'symbol', html: arrow }),
            }).addTo(group)
          }
        }
  }
  // Represent colocated observations by a single target.
  for (const { pos, rows } of clusters) {
    // Open a list even when coincident reports cannot be separated by zoom.
    const f = rows[0],
      n = rows.length
    // Make report dots distinguishable from forecast shapes.
    const marker = L.marker(pos, {
      opacity: selected && f !== selected ? 0.55 : 1,
      zIndexOffset: f === selected ? 500 : 0,
      title: n === 1 ? title(f) : n + ' storm reports',
      icon: symbol(f, n),
    }).addTo(group)
    marker.getElement().dataset.feature = f.id
    if (f === selected) marker.getElement().classList.add('picked')
    if (n === 1) bind(marker, f)
    else marker.bindTooltip(n + ' storm reports').on('click', () => onCluster(rows))
  }
  hotspots.forEach((f, i) => {
    // Match cell rank to the numbered sidebar entry.
    const polygon = L.geoJSON(f, { style: { color: '#006c70', fillOpacity: 0.16, weight: 1.5 } }).addTo(group)
    polygon.on('click', () => onSelect(f))
    L.marker(polygon.getBounds().getCenter(), {
      title: 'Hotspot ' + (i + 1),
      icon: L.divIcon({ className: 'rank', html: String(i + 1), iconSize: [25, 25] }),
    })
      .addTo(group)
      .on('click', () => onSelect(f))
  })
  return () => {
    // Restore the same keyboard target after synchronizing the map with the archive.
    const focus = document.activeElement?.dataset?.feature
    group.remove()
    if (focus)
      requestAnimationFrame(() => {
        if (document.activeElement !== document.body) return
        // Marker identities survive a full overlay replacement.
        const node = map.getContainer()
        ;(node.querySelector('[data-feature="' + CSS.escape(focus) + '"]') || node).focus({
          preventScroll: true,
        })
      })
  }
}

// Keep pan and zoom independent of live refreshes.
export function WeatherMap({
  point, selectPoint,
  atlas,
  mapRef,
  q,
  change,
  move,
  rows,
  pin,
  open,
  onCluster,
  hotspots,
  reset,
  filtered,
  children,
}) {
  // Keep event listeners current without moving the map on every render.
  const node = useRef(),
    events = useRef()
  events.current = { move, open, onCluster }
  // Search remains local to avoid sharing the operator's viewport.
  const [search, setSearch] = useState('')
  useEffect(() => {
    // Initialize the map only once; selection and filters change independently.
    const map = (mapRef.current = createMap(node.current))
    // National and exercise starting extents should fit the available width.
    const adjust = Math.min(0, Math.log2(node.current.clientWidth / 880))
    // Restore deep-linked views before publishing the initial request bounds.
    const [lat, lon, zoom] = (q.view || '').split(',').map(Number)
    if (Math.abs(lat) <= 85 && Math.abs(lon) <= 180 && zoom >= 2 && zoom <= 12) map.setView([lat, lon], zoom)
    else map.setView(home.slice(0, 2), home[2] + adjust)
    // Keep zoom helpers outside Leaflet's shadow controls.
    const locate = () => {
      if (node.current?.clientWidth && node.current.clientHeight)
        events.current.move(map, boundsOf(map.getBounds()))
    }
    // Only an explicit pan restores shared views after a private point search.
    map.on('dragstart', () => { map.privateView = false })
    map.on('moveend', locate)
    // Recalculate the geographic box when opening or resizing a dock.
    const size = new ResizeObserver(() => map.invalidateSize({ animate: false }))
    size.observe(node.current)
    locate()
    return () => {
      size.disconnect()
      map.remove()
      mapRef.current = null
    }
  }, [])
  useEffect(() => {
    if (!q.view) return
    // Deep links and browser history are also valid sources of location.
    const [lat, lon, zoom] = q.view.split(',').map(Number)
    if (Math.abs(lat) <= 85 && Math.abs(lon) <= 180 && zoom >= 2 && zoom <= 12) {
      // Avoid feedback from the URL serialization of a completed pan.
      const map = mapRef.current
      if (map.getZoom() !== zoom || map.getCenter().distanceTo([lat, lon]) > 20)
        map.setView([lat, lon], zoom, { animate: false })
    }
  }, [q.view])
  useEffect(() => atlas && basemap(mapRef.current, atlas, false), [atlas])
  useEffect(
    () =>
      overlay(
        mapRef.current,
        rows,
        pin,
        atlas?.areas || {},
        (f) => events.current.open(f),
        (r) => events.current.onCluster(r),
        hotspots, q.step,
      ),
    [rows, pin, atlas, hotspots, q.view, q.step],
  )
  // Use a local marker, independent of weather overlays.
  useEffect(()=>{
    if (!point) return
    // A ring distinguishes the location from report markers.
    const renderer=L.svg()
    // Draw the marker above the weather canvas.
    const marker=L.circleMarker([point.lat,point.lon], {radius:9,color:'#152a36',fillColor:'white',fillOpacity:0.85,interactive:false,renderer,className:'selected-point'}).addTo(mapRef.current)
    return ()=>{marker.remove();renderer.remove()}
  },[point])
  // Search the bundled cities and match coordinates without a network geocoder.
  const results = search.trim()
    ? atlas?.towns
        .filter(([name, , , , region]) =>
          (name + ', ' + region).toLowerCase().includes(search.trim().toLowerCase()),
        )
        .slice(0, 6) || []
    : []
  if (/^[-+]?\d+(\.\d+)?\s*,\s*[-+]?\d+(\.\d+)?$/.test(search.trim())) {
    // Geographic latitude precedes longitude in the text field.
    const [lat, lon] = search.split(',').map(Number)
    if (Math.abs(lat) <= 85 && Math.abs(lon) <= 180) results.unshift([search, lat, lon, 0, ''])
  }
  // Center on a city at regional scale.
  function find([name, lat, lon, , region]) {
    mapRef.current.privateView = !demo
    selectPoint({label: region ? name+', '+region : name, lat, lon})
    mapRef.current.setView([lat, lon], 8, {animate:false})
    setSearch('')
  }
  return (
    <section class="canvas" aria-label="Weather map">
      <div class="map" ref={node} aria-label="Pan with arrow keys. Use plus and minus to zoom." />
      <div class="mapbar">
        <form
          class="search"
          role="search"
          onSubmit={(e) => {
            e.preventDefault()
            if (results[0]) find(results[0])
          }}
        >
          <Icon icon={Search} />
          <input
            aria-label="Find city or coordinates"
            placeholder="Find city or coordinates"
            value={search}
            onInput={(e) => setSearch(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape') {
                setSearch('')
                e.stopPropagation()
              }
            }}
          />
          {search && (
            <>
              <Tool label="Clear search" icon={X} onClick={() => setSearch('')} />
              <div class="suggestions">
                {results.map((r) => (
                  <button type="button" onClick={() => find(r)}>
                    {r[0]} {r[4]}
                  </button>
                ))}
                {!results.length && <p>No city or coordinate match.</p>}
              </div>
            </>
          )}
        </form>
        <button
          id="layers"
          aria-label="Map layers"
          aria-expanded={q.tray === 'layers'}
          onClick={() => change({ tray: q.tray === 'layers' ? null : 'layers' })}
        >
          <Icon icon={Layers} />
          <span>Layers</span>
        </button>
        <button
          id="filters"
          aria-label="Map filters"
          aria-description={filtered ? 'Filtered' : undefined}
          aria-expanded={q.tray === 'filters'}
          onClick={() => change({ tray: q.tray === 'filters' ? null : 'filters' })}
        >
          <Icon icon={SlidersHorizontal} />
          <span>Filters</span>
          {filtered && <b class="dot" />}
        </button>
      </div>
      <div class="zoom">
        {q.collapsed && (
          <Tool icon={PanelRightOpen} label="Open workspace" onClick={() => change({ collapsed: null })} />
        )}
        <Tool icon={Plus} label="Zoom in" onClick={() => mapRef.current.zoomIn()} />
        <Tool icon={Minus} label="Zoom out" onClick={() => mapRef.current.zoomOut()} />
        <Tool
          icon={Maximize}
          label="Contiguous US view"
          onClick={() =>
            mapRef.current.fitBounds([
              [24, -125],
              [50, -66],
            ])
          }
        />
        <Tool
          icon={LocateFixed}
          label="Reset map"
          onClick={() => {
            reset()
            mapRef.current.setView(
              home.slice(0, 2),
              home[2] + Math.min(0, Math.log2(node.current.clientWidth / 880)),
            )
          }}
        />
      </div>
      {children}
      <a class="credit" href="./licenses.txt" target="_blank" rel="noreferrer">
        Natural Earth · US Census · Leaflet
      </a>
    </section>
  )
}
export { fit }
