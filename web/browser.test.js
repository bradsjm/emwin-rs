import { test, expect, beforeAll, afterAll } from 'bun:test'
import { chromium } from 'playwright-core'
import { productShapes } from './geometry.js'
import { identity, matches, color, rank, title } from './weather.js'

let feed = 'receiving', failMetrics = false, poll = null
let server,
  upstream,
  browser,
  origin,
  unmapped = false,
  dense = false,
  html = false,
  stall = false,
  archiveError = false
const enc = new TextEncoder(),
  feeds = {},
  reads = [],
  errors = []
const key = { office: 'KOUN', phenomena: 'TO', significance: 'W', etn: 42, event_year: 2026 }
const sampleFeature = {
  type: 'Feature',
  id: identity(key),
  geometry: {
    type: 'Polygon',
    coordinates: [
      [
        [-98, 35],
        [-97, 36],
        [-96, 35],
        [-98, 35],
      ],
    ],
  },
  properties: {
    incident: key,
    office: 'KOUN',
    product_id: 3,
    source_timestamp_utc: 1750000000,
    weather: { emergency:true,damage_threat:'CATASTROPHIC',motion:[{direction_degrees:250,speed_kt:18,time_utc:'2025-06-15T15:06:40Z',path:{type:'Point',coordinates:[-97.5,35.2]}}], areas: [{ ugc_code: 'OKC027', action: 'NEW' }] },
  },
}
beforeAll(async () => {
  upstream = Bun.serve({
    hostname: '127.0.0.1',
    port: 0,
    fetch(req) {
      const url = new URL(req.url),
        path = url.pathname.split('/').at(-1)
      if (url.pathname.includes('/streams/')) {
        return new Response(
          new ReadableStream({
            start(ctrl) {
              feeds[path] = ctrl
              ctrl.enqueue(enc.encode(': open\n\n'))
            },
          }),
          { headers: { 'Content-Type': 'text/event-stream' } },
        )
      }
      reads.push(url)
      if (archiveError) return new Response(null, { status: 503 })
      const route = url.pathname,
        query = url.searchParams
      if (route === '/v1/situation/point') {
        if (query.get('lat')==='34') return new Response(null,{status:503})
        return Response.json({at:query.get('at'),since:query.get('since'),entered:[key],remaining:[],left:[],unknown:[{...key,etn:99}],truncated:true})
      }
      if (route === '/v1/health') {
        if (!feed) return new Response(null, {status: 503})
        return Response.json({
          status: feed === 'receiving' ? 'ok' : 'degraded',
          freshness: {state: feed, persistence_enabled: true, received_ago_secs: 0,
            processed_ago_secs: 0, persisted_ago_secs: feed === 'stale' ? 301 : 1},
          archive: {configured: true, healthy: true},
        })
      }
      if (route === '/v1/metrics') {
        if (failMetrics) return new Response(null, {status: 503})
        const counts = {
          parsed: 3, partial: 1, unsupported: 1, unstructured: 0, malformed: 0, unknown: 0,
          missing_required_geometry_total: 1, required_geometry_total: 2,
          unknown_ugc_identifiers_total: 3, ugc_identifiers_total: 11,
          metar_missing_reports_total: 4, metar_source_reports_total: 21, unresolved_stations_total: 2,
        }
        return Response.json({
          event_queue_drop_total: 1,
          processing_queue_len: 0, processing_queue_capacity: 50, processing_evicted_total: 3,
          processing_rejected_total: 8, processing_failed_total: 6,
          persistence_evicted_total: 9, persistence_rejected_total: 10,
          persistence_queue_len: 1, persistence_queue_capacity: 50, persistence_failed_total: 7,
          persistence_retry_exhausted_total: 4, persistence_unconfirmed_commit_total: 2,
          extraction_totals: {
            ...counts, partial: 59, malformed: 1, products_with_issues_total: 59,
            source_contradictions_total: 153, parse_issues_total: 2,
          },
          extraction_families: {
            aag_bulletin: {
              ...counts, parsed: 0, partial: 58, unsupported: 0, products_with_issues_total: 58,
              source_contradictions_total: 153, parse_issues_total: 0,
            },
            rwr_bulletin: {...counts, malformed: 1, metar_missing_reports_total: 0, metar_source_reports_total: 0},
          },
        })
      }
      if (route === '/v1/alerting/status') return Response.json({
        last_poll_at: poll, pending_sources: 0, pending: 0, in_progress: 0, retry_pending: 0,
        delivered_24h: 0, failed_24h: 0, suppressed_24h: 0,
      })
      const endpoint = '/v1/incidents/' + identity(key)
      const incident = { ...key, current_status: 'active', latest_product_id: 3 }
      if (route === endpoint + '/context') return Response.json({
        cyclone:null,timeline:[],possible_links:[{incident:{...key,office:'KOUN',etn:86},source_utc:'2025-06-15T15:00Z',target_utc:'2025-06-15T15:10Z',separation_m:1200}]
      })
      if (route === endpoint) return Response.json({ incident })
      if (route === endpoint + '/products')
        return Response.json(
          query.get('cursor') === 'opaque+/='
            ? {
                items: [
                  { product_id: 3, source_timestamp_utc: 1750000000, filename: 'Second.txt', issue_count: 1,area_changes:[{segment_index:0,action:'CON',emergency:true,damage_threat:'CATASTROPHIC'}] },
                ],
              }
            : {
                items: [{ product_id: 2, source_timestamp_utc: 1749999900, filename: 'First.txt',area_changes:[{segment_index:2,action:'NEW'}] }],
                next_cursor: 'opaque+/=',
              },
        )
      if (route === '/v1/incidents') return Response.json({ items: [incident] })
      if (dense && /^\/v1\/products\/\d+$/.test(route))
        return Response.json({
          product: {
            product_id: Number(path),
            filename: 'LSROUN.txt',
            source_timestamp_utc: 1750000000,
            product_json: {
              artifact: {
                kind: 'lsr',
                data: { reports: [{ event_text: 'Hail', city: 'Norman', state: 'OK' }] },
              },
            },
          },
        })
      if (route === '/v1/products/44')
        return Response.json({ product: {
          product_id: 44, filename: 'RWR.txt', source_timestamp_utc: 1750000000,
          product_json: { family: 'rwr_bulletin', artifact: { kind: 'rwr', data: {
            sections: [{ observations: [
              { station: 'A', six_hour_precipitation: {kind: 'measured', inches: 0} },
              { station: 'B', six_hour_precipitation: {kind: 'trace'} },
              { station: 'C', six_hour_precipitation: {kind: 'measured', inches: 0.11} },
              { station: 'D' },
            ] }],
          } } },
        } })
      if (route === '/v1/products/3')
        return Response.json({
          product: {
            product_id: 3,
            filename: 'Second.txt',
            source_timestamp_utc: 1750000000,
            product_json: {
              body: {
                segments: [
                  {
                    segment_index:0,
                    vtec: [{ ...key, status: 'O' }],
                    time_mot_loc: [
                      {
                        points: [[35.2, -97.5]],
                        direction_degrees: 250,
                        speed_kt: 18,
                        time_utc: '2025-06-15T15:06:40Z',
                      },
                    ],
                  },
                ],
              },
              issues: [{ message: 'Check source', code: 'shef_creation_date_mismatch' }],
            },
          },
        })
      if (route === '/v1/products')
        return Response.json({
          items: [{ product_id: 4, title: 'Observed wind', source_timestamp_utc: 1750000000 }],
        })
      if (route === '/v1/products/4')
        return Response.json({
          product: {
            filename: 'SVR.txt',
            title: 'Observed wind',
            product_id: 4,
            source_timestamp_utc: 1750000000,
            product_json: {
              issues: [
                { code: 'aag_temporal_conflict', message: 'Forecast before issue time' },
                { code: 'invalid_aag_period', message: '<b>parser text</b>', line: 'bad source line' },
              ],
            },
          },
        })
      if (route === '/v1/products/3/raw')
        return html
          ? new Response('<html>Sign in</html>', { headers: { 'Content-Type': 'text/html' } })
          : new Response(new Uint8Array([0xff, 0xfe]))
      if (route === '/v1/products/4/raw') return new Response(null, { status: 404 })
      const selectors = {
        summary: 'end window_minutes',
        hotspots: 'end window_minutes precision limit',
        warnings: 'active_at limit',
        watches: 'active_at limit',
        lsr: 'start end limit',
        mcd: 'end valid_at limit',
        ero: 'end valid_at limit',
        spc_outlook: 'end valid_at limit',
      }
      if (
        !selectors[path] ||
        route !== '/v1/situation/' + (['summary', 'hotspots'].includes(path) ? '' : 'layers/') + path
      )
        return new Response(null, { status: 404 })
      const expected = selectors[path].split(' ')
      const offscreen = ['warnings', 'watches'].includes(path) && query.get('limit') === '2000'
      if (!offscreen) expected.push('min_lat', 'max_lat', 'min_lon', 'max_lon')
      if (!offscreen && !['summary', 'hotspots'].includes(path) && query.get('limit') !== '1001')
        errors.push('Layer cap: ' + url.href)
      if ([...query.keys()].sort().join() !== expected.sort().join()) {
        errors.push('Selectors: ' + url.href)
        return new Response(null, { status: 400 })
      }
      if (path === 'summary')
        return Response.json({
          active_incident_count: 1,
          active_incidents_by_phenomena: [],
          top_offices: [],
          top_states: [],
        })
      if (path === 'lsr' && stall)
        return new Promise((resolve) =>
          req.signal.addEventListener('abort', () => resolve(new Response(null, { status: 499 })), {
            once: true,
          }),
        )
      if (path === 'lsr' && dense)
        return Response.json({
          features: Array.from({ length: 1001 }, (_, i) => ({
            type: 'Feature',
            id: 'lsr_bulletin:' + (i + 1) + ':0',
            geometry: { type: 'Point', coordinates: [-98 + (i % 20) / 50, 35.2 + Math.floor(i / 20) / 50] },
            properties: {
              product_id: i + 1,
              office: 'OUN',
              source_timestamp_utc: 1750000000,
              weather: {
                event_text: 'Hail',
                magnitude_units: i % 2 ? 'INCH' : 'INCHES',
                magnitude_value: 2.25,
                city: 'Norman',
                state: 'OK',
              },
            },
          })),
        })
      const covers =
        offscreen ||
        (+query.get('min_lat') < 36 &&
          +query.get('max_lat') > 35 &&
          +query.get('min_lon') < -96 &&
          +query.get('max_lon') > -98)
      return Response.json({ features: path === 'warnings' && covers && !unmapped ? [sampleFeature] : [] })
    },
  })
  server = Bun.spawn(['bun', 'server.js'], {
    stdout: 'pipe',
    env: { ...process.env, PORT: '0', EMWIN_API: upstream.url.origin },
  })
  const { value } = await server.stdout.getReader().read()
  origin = new TextDecoder().decode(value).split(' ').at(-1).trim()
  browser = await chromium.launch({
    executablePath: process.env.CHROMIUM || '/usr/bin/chromium',
    args: ['--no-sandbox'],
  })
})
afterAll(async () => {
  await browser?.close()
  server?.kill()
  upstream?.stop(true)
  expect(errors).toEqual([])
})
async function open(url = '?mode=demo', width = 1366) {
  const p = await browser.newPage({ viewport: { width, height: 830 } })
  p.setDefaultTimeout(4500)
  p.on('pageerror', (e) => errors.push(e.message))
  await p.goto(origin + url)
  return p
}
const click = (p, name) => p.getByRole('button', { name, exact: true }).first().click()
const see = (p, text) => p.getByText(text, { exact: false }).first().waitFor()
test('geometry uses lat-lon, closes rings and never invents a county position', () => {
  const points = [
    [35, -98],
    [35, -97],
    [36, -98],
  ]
  const from = (body) => productShapes({ product_json: { body } })
  expect(from({ latlon: [{ points }] })[0].geometry.coordinates[0]).toEqual([
    [-98, 35],
    [-97, 35],
    [-98, 36],
    [-98, 35],
  ])
  expect(from({ segments: [{ ugc_sections: [{ counties: { OK: [{ lat: 0, lon: 0 }] } }] }] })).toEqual([])
  expect(
    from({ segments: [{ polygons: [{ points }], time_mot_loc: [{ points: [[35, -97]] }] }] }).map(
      (f) => f.geometry.type,
    ),
  ).toEqual(['Polygon', 'Point'])
  expect(
    productShapes({
      product_json: {
        artifact: { data: { days: [{ day: 2, outlooks: [{ threshold: 'SLGT', polygons: [{ points }] }] }] } },
      },
    })[0].properties.label,
  ).toContain('SLGT')
  expect(matches(sampleFeature, { state: 'OK', office: 'OUN', hazard: 'TO' })).toBe(true)
  expect(matches(sampleFeature, { state: 'KS' })).toBe(false)
  const contour = (threshold) => ({
    layer: 'spc_outlook',
    properties: { office: 'OUN', weather: { threshold, category: 'TORNADO' } },
  })
  expect(matches(contour('SIGN'), { office: 'KOUN' })).toBe(true)
  expect(title(contour('0.10'))).toContain('TORNADO · 10%')
  expect(rank(contour('SIGN'))).toBeGreaterThan(rank(contour('HIGH')))
  expect(color(contour('0.05'))).not.toBe(color(contour('0.30')))
  expect(identity(key)).not.toBe(identity({ ...key, event_year: 2027 }))
})
test('map, partial cancellation, issue line, raw source, download and deep link', async () => {
  const p = await open()
  await p.locator('.item').first().click()
  await click(p, 'Reports')
  await p.locator('#workspace .item').first().click()
  await click(p, 'Incident')
  await see(p, 'active footprint')
  await click(p, 'Timeline')
  await click(p, 'Earlier bulletin')
  await see(p, 'CAN cancelled')
  await click(p, 'Areas')
  expect(await p.locator('#workspace').innerText()).not.toContain('OKC049')
  await click(p, 'Timeline')
  await p.locator('.timeline.chosen .item').click()
  await click(p, 'Issues')
  await see(p, 'OKC027-087-')
  await click(p, 'Geometry')
  await p.locator('.inset canvas').first().waitFor()
  await click(p, 'Raw')
  await see(p, 'EXERCISE ONLY')
  const download = p.waitForEvent('download')
  await p.getByRole('link', { name: /Download/ }).click()
  expect((await download).suggestedFilename()).toContain('3101')
  await p.reload()
  await see(p, 'EXERCISE ONLY')
  await click(p, 'Incident')
  await see(p, 'CAN cancelled')
  await p.close()
}, 20000)
test('hotspot, filtering, time controls, viewport search, layers and mobile navigation', async () => {
  const p = await open('?mode=demo', 390)
  await see(p, 'Tornado warning')
  expect(await p.evaluate(() => document.documentElement.scrollWidth)).toBe(390)
  await click(p, 'Hotspots')
  await p.locator('.item').first().click()
  await see(p, 'Observed reports')
  await click(p, 'All hotspots')
  await click(p, 'All')
  await click(p, 'Reset map')
  await click(p, 'Map filters')
  await p.locator('[name=hazard]').selectOption('TO')
  await click(p, 'Apply filters')
  await see(p, 'Tornado warning')
  expect(await p.locator('.item').allTextContents()).not.toContainEqual(
    expect.stringContaining('thunderstorm'),
  )
  await click(p, 'Map filters')
  expect(await p.locator('[name=hazard]').inputValue()).toBe('TO')
  await click(p, 'Reset')
  await click(p, 'Map layers')
  await p.getByLabel('Warnings', { exact: true }).uncheck()
  await click(p, 'Close controls')
  expect(await p.locator('.item').allTextContents()).not.toContainEqual(
    expect.stringContaining('Tornado warning'),
  )
  await click(p, '15m')
  await click(p, 'Window')
  await p.getByLabel('Forecast lead time').selectOption('24')
  await click(p, 'Close time controls')
  await p.locator('.search input').fill('35.7,-97')
  await p.keyboard.press('Enter')
  await p.waitForURL(/view=35\.7/)
  await p.reload()
  await see(p, 'Demo')
  await p.locator('.place span').first().waitFor()
  expect(new URL(p.url()).searchParams.get('view')).toStartWith('35.7')
  await click(p, 'Products')
  await click(p, 'Next page')
  await see(p, 'Page 2')
  await p.locator('.item').first().click()
  await click(p, 'Back')
  await see(p, 'Page 2')
  await p.locator('header nav button').nth(1).click()
  await click(p, 'Search')
  await p.locator('input[name=etn]').fill('42')
  await click(p, 'Apply search')
  await see(p, 'KOUN/TO/W/42/2026')
  await p.close()
}, 20000)
test('severe activity excludes inclusive and strict upper limits', async () => {
  const weather = sampleFeature.properties.weather
  try {
    for (const comparison of ['≤', '<', null]) {
      weather.measurements = [{ kind: 'max_hail_size', comparison, units: 'INCHES', value: 2.5 }]
      const p = await open('')
      await see(p, 'Tornado warning')
      await p.getByRole('button', { name: /Severe wind/ }).click()
      await see(p, 'severe wind or hail feature')
      expect(await p.getByText('Tornado warning', { exact: true }).count()).toBe(comparison ? 0 : 1)
      await p.close()
    }
  } finally {
    delete weather.measurements
  }
}, 15000)

test('SSE refresh, freeze, recovery, API errors, filters and optional geometry', async () => {
  const p = await open('')
  await see(p, 'Tornado warning')
  await waitForLive(p)
  await click(p, 'Window')
  const cutoff = p.getByLabel('Data cutoff in UTC')
  await cutoff.focus()
  await p.clock.setFixedTime(new Date(Date.now() + 120000))
  const refreshed = p.waitForResponse((r) => r.url().includes('/summary?'), { timeout: 7000 })
  feeds.incidents.enqueue(enc.encode('event: warning\ndata: {"message":"Missing changes"}\n\n'))
  await see(p, 'Missing changes')
  await refreshed
  await p.getByText(/Missing changes/).waitFor({ state: 'hidden' })
  await cutoff.blur()
  expect(new URL(p.url()).searchParams.has('at')).toBe(false)
  for (const invalid of ['2999-01-01T00:00', '']) {
    await cutoff.fill(invalid)
    await cutoff.press('Enter')
    expect(await cutoff.evaluate((e) => e === document.activeElement && !e.validity.valid)).toBe(true)
  }
  await cutoff.press('Escape')
  feeds.products.close()
  await see(p, 'Reconnecting')
  await waitForLive(p)
  await click(p, 'Pause live')
  await see(p, 'Paused')
  await p.locator('progress').waitFor({ state: 'hidden' })
  expect(reads.some((u) => u.searchParams.has('active_at'))).toBe(true)
  await click(p, 'Resume live')
  await waitForLive(p)
  archiveError = true
  await click(p, 'Refresh')
  await see(p, 'Archive unavailable')
  await see(p, 'Stale data')
  await see(p, 'Tornado warning')
  await p.reload()
  await see(p, 'Weather layers unavailable.')
  expect(await p.locator('#workspace').innerText()).not.toContain('0 in view')
  archiveError = false
  await click(p, 'Retry')
  await see(p, 'Tornado warning')
  await click(p, 'Products')
  await click(p, 'Search')
  await p.locator('[name=office]').fill('koun')
  await p.getByLabel('Within a radius').check()
  for (const [name, v] of Object.entries({ lat: '35', lon: '-97', distance_miles: '10' }))
    await p.locator('[name=' + name + ']').fill(v)
  const filtered = p.waitForResponse((r) => r.url().includes('office=OUN'))
  await click(p, 'Apply search')
  expect(new URL((await filtered).url()).searchParams.get('distance_miles')).toBe('10')
  await p.locator('.item').first().click()
  await click(p, 'Geometry')
  await see(p, 'No mapped geometry')
  await click(p, 'Issues')
  await see(p, '<b>parser text</b>')
  await see(p, 'Source date/time contradiction')
  await see(p, 'Parser diagnostic')
  await click(p, 'Raw')
  await see(p, 'Not found')
  await p.close()
}, 30000)
test('point selection uses paused time without serializing the location',async()=>{
  const p=await open('?at=1750000100000&minutes=15',390)
  const search=p.getByLabel('Find city or coordinates')
  await search.fill('35.789,-97.123')
  await search.press('Enter')
  await see(p,'Unknown coverage')
  await see(p,'Limited to 200')
  await p.locator('.selected-point').waitFor()
  const request=reads.findLast(u=>u.pathname.endsWith('/point'))
  expect(Date.parse(request.searchParams.get('at'))).toBe(1750000100000)
  expect(Date.parse(request.searchParams.get('since'))).toBe(1750000100000-900000)
  expect(p.url()).not.toContain('35.789')
  await p.locator('aside .item').first().click()
  await see(p,'Bulletin 2 of 2')
  await p.goBack()
  await see(p,'Unknown coverage')
  expect(new URL(p.url()).searchParams.get('view')).toBeNull()
  await search.fill('34,-97')
  await search.press('Enter')
  await see(p,'Archive unavailable')
  expect(await p.getByText('Unknown coverage').count()).toBe(0)
  await click(p,'Clear point')
  await p.locator('.selected-point').waitFor({state:'detached'})
  await p.close()
},15000)
test('Jev findings stay with visible reports and the selected warning step', async () => {
  for (const width of [390, 1366]) {
    const p = await open('?mode=demo', width)
    try {
      let matching = true, fail = false
      const reports = [{event_text:'Hail',remark:'Measured hail.'},{event_text:'Wind',remark:'Tree down.'}]
      await p.route('**/v1/situation/layers/lsr?*', r => r.fulfill({json:{features:reports.map((report,i)=>({
        type:'Feature', id:'lsr_bulletin:8:'+i, geometry:{type:'Point',coordinates:[-97.5+i*0.1,35.2]},
        properties:{product_id:8,source_timestamp_utc:1750000000, weather:{...report,lsr_labels:matching && i?['tree_damage','power_equipment_damage','road_hazardous_surface']:[]}},
      }))}}))
      await p.route('**/v1/products/8?*', r => fail ? r.fulfill({status:503}) : r.fulfill({json:{product:{
        product_id:8,family:'lsr_bulletin',filename:'LSR.txt',source_timestamp_utc:1750000000,
        product_json:{artifact:{kind:'lsr',data:{reports}}},
        lsr_enrichment:[{source_index:1,label:'tree_damage',confidence_percent:97}],
      }}}))
      await p.goto(origin+'?feed=lsr&view=35.5,-97.8,6&at=1750000100000')
      const selector = p.getByLabel('Visible reports by Jev label')
      for (const option of ['power_equipment_damage', 'road_hazardous_surface']) {
        await selector.selectOption(option)
        await see(p, '1 in view')
        const {fontSize, room} = await selector.evaluate(el => {
          const style = getComputedStyle(el)
          const ctx = document.createElement('canvas').getContext('2d')
          ctx.font = style.font
          const width = ctx.measureText(el.selectedOptions[0].text).width
          return {fontSize: parseFloat(style.fontSize), room: el.clientWidth - width}
        })
        if (width === 390) expect(fontSize).toBeGreaterThanOrEqual(16)
        expect(room).toBeGreaterThanOrEqual(32)
      }
      await selector.selectOption('tree_damage')
      await see(p,'1 in view')
      await selector.selectOption('')
      await see(p,'2 in view')
      await selector.selectOption('tree_damage')
      await p.locator('#workspace .item').first().click()
      await see(p, 'Selected report · Wind')
      await see(p, 'Tree damage · 97%')
      expect(await p.getByText('Tree damage · 97%').count()).toBe(1)
      expect(await p.locator('.narrative').count()).toBe(0)
      fail = true
      await click(p, 'Refresh')
      await p.getByRole('alert').getByText('Retry').waitFor()
      expect(await p.getByText('Tree damage · 97%').count()).toBe(0)
      fail = false
      await p.getByRole('alert').getByText('Retry').click()
      await see(p, 'Tree damage · 97%')
      await click(p, 'Back')
      await see(p, '1 in view')
      expect(await selector.inputValue()).toBe('tree_damage')
      expect((await p.locator('.report-filter').boundingBox()).height).toBeLessThan(66)
      matching = false
      await click(p, 'Refresh')
      await see(p, '0 in view')
      expect(await selector.inputValue()).toBe('tree_damage')
      await selector.selectOption('')
      await see(p,'2 in view')
      await p.goto(origin+'?product=8')
      await p.getByText('Wind',{exact:true}).first().click()
      await see(p, 'Tree damage · 97%')
      const other={...key, phenomena:'FF'}
      const path='incidents/'+identity(other)
      await p.route('**/v1/'+path+'?*',r=>r.fulfill({json:{incident:{...other,current_status:'active',latest_product_id:3}}}))
      await p.route('**/v1/incidents?*',r=>r.fulfill({json:{items:[{...other,current_status:'active',latest_product_id:3}]}}))
      await p.route('**/v1/'+path+'/products?*',r=>r.fulfill({json:{items:[
        {product_id:4,filename:'Observed.txt',source_timestamp_utc:1749999900},
        {product_id:3,filename:'Second.txt',source_timestamp_utc:1750000000,warning_evolution:[
          {topic:'flooding',change:'repeated',ugc_codes:['OKC027'],
            current_evidence:{product_id:3,source_timestamp_utc:1750000000,confidence_percent:97,text:'Flooding continues.'},
            previous_evidence:{product_id:4,source_timestamp_utc:1749999900,confidence_percent:96,text:'Flooding continues.'}},
          {topic:'rescues',change:'omitted',ugc_codes:['OKC027'],previous_evidence:{
            product_id:4,source_timestamp_utc:1749999900,confidence_percent:98,text:'Rescues are underway.',
          }},
        ]},
      ]}}))
      let warningLoads = 0
      p.on('request', req => {
        if (new URL(req.url()).pathname === '/v1/products/4') warningLoads++
      })
      const url=origin+'?incident='+identity(other)
      // Keep the active-area lookup on the same clock while the initial map snapshot loads.
      await p.clock.setFixedTime(new Date(1750000100000))
      await p.goto(url)
      await see(p,'Rescues are underway.')
      await see(p,'This segment of bulletin #3 does not confirm the earlier finding. It does not say the situation ended.')
      await see(p,'Rescues · omitted')
      const repeated = p.locator('.narrative .stat').filter({hasText:'Flooding · repeated'})
      await repeated.getByText('Same wording as the current source.').waitFor()
      expect(await repeated.locator('blockquote').allTextContents()).toEqual(['Flooding continues.'])
      expect(await repeated.getByRole('button',{name:/Current source #3/}).count()).toBe(1)
      expect(await repeated.getByRole('button',{name:/Previous source #4/}).count()).toBe(1)
      await see(p,'Segment coverage: OKC027')
      expect(await p.locator('.narrative').evaluate(el=>el.scrollWidth<=el.clientWidth)).toBe(true)
      await click(p,'Earlier bulletin')
      await see(p,'Bulletin 1 of 2')
      expect(await p.locator('.narrative').count()).toBe(0)
      await click(p,'Later bulletin')
      const omission = p.locator('.narrative .stat').filter({hasText:'Rescues · omitted'})
      const before = warningLoads
      await omission.getByRole('button',{name:/Previous source #4/}).click()
      await see(p,'Observed wind')
      expect(new URL(p.url()).searchParams.get('product')).toBe('4')
      expect(warningLoads).toBe(before + 1)
      const refreshed = p.waitForResponse(r => r.url().includes('/summary?'))
      await click(p, 'Refresh')
      await refreshed
      expect(warningLoads).toBe(before + 1)
      await p.goto(url+'&at=1749999900000&step=3')
      await see(p,'Selected bulletin unavailable')
      expect(await p.locator('.narrative').count()).toBe(0)
      await p.goto(origin+'?incident='+identity(key))
      await see(p,'Tornado warning')
      expect(await p.locator('.narrative').count()).toBe(0)
    } finally {
      await p.close()
    }
  }
},30000)

test('selected bulletin motion replaces the map motion and never falls back', async()=>{
  for (const width of [390,1366]) {
    const p=await open('?incident='+identity(key),width)
    let mode='ok'
    await p.route('**/v1/products/2?*',r=>r.fulfill(mode==='failed'?{status:503}:{json:{product:{product_json:{body:{segments:[1,2].map(segment_index=>({segment_index,vtec:[{...key,status:'O'}],time_mot_loc:mode==='empty' ? []:[{direction_degrees:230,speed_kt:segment_index===2?41:91,time_utc:'2025-06-15T15:04:00Z',points:[[35.1,-97.6]]}]}))}}}}}))
    await see(p,'Possibly related warnings')
    await see(p,'1.2 km separation')
    await see(p,'Tornado emergency')
    await see(p,'Catastrophic damage threat')
    await see(p,'18 kt')
    const first=p.getByRole('button',{name:'Earlier bulletin'})
    await first.press('Enter')
    await see(p,'41 kt')
    await see(p,'35.1, -97.6')
    await see(p,'15:04 UTC')
    expect(await p.getByText(/91 kt|18 kt/).count()).toBe(0)
    expect(await p.locator('.map .motion').count()).toBe(0)
    await click(p,'Later bulletin')
    await see(p,'18 kt')
    await p.goBack()
    await see(p,'41 kt')
    for(mode of ['empty','failed']){
      await click(p,'Later bulletin')
      await see(p,'18 kt')
      await first.press('Enter')
      await see(p,mode==='empty'?'No motion reported.':'Archive unavailable')
      expect(await p.getByText(/18 kt/).count()).toBe(0)
    }
    await p.close()
  }
},30000)
test('year-qualified timeline cursor, historical cutoff, binary source and keyboard controls', async () => {
  const p = await open('?lead=2&at=9999999999999')
  await see(p, 'Tornado warning')
  await click(p, 'Pause live')
  await p.locator('.item').first().click()
  await see(p, 'Bulletin 2 of 2')
  await p.reload()
  await see(p, 'Bulletin 2 of 2')
  await click(p, 'Earlier bulletin')
  await see(p, 'Bulletin 1 of 2')
  await click(p, 'Window')
  const field = p.getByLabel('Data cutoff in UTC')
  const paused = new URL(p.url()).searchParams.get('at')
  await field.fill('2025-06-16T12:00')
  await field.press('Escape')
  await p.locator('.clock:focus').waitFor()
  expect(new URL(p.url()).searchParams.get('at')).toBe(paused)
  await click(p, 'Window')
  await field.fill('2025-06-16T12:00')
  await field.press('Enter')
  await p.locator('.clock:focus').waitFor()
  expect(Number(new URL(p.url()).searchParams.get('at'))).toBe(Date.parse('2025-06-16T12:00Z'))
  await see(p, 'Bulletin 1 of 2')
  await click(p, 'Later bulletin')
  await click(p, 'Issues')
  await see(p, 'Check source')
  await see(p, 'Source date/time contradiction')
  await click(p, 'Open latest product')
  await click(p, 'Raw')
  await see(p, 'Binary payload')
  await p.goto(origin + '?product=3&tab=raw&at=1749999900000')
  await see(p, 'Product issued after')
  expect(await p.getByRole('link', { name: /Download/ }).count()).toBe(0)
  await p.close()
}, 20000)
test('a single reported position requests a positive-area report envelope', async () => {
  unmapped = true
  const p = await open('?at=1750000100000&incident=' + identity(key))
  try {
    await see(p, 'Bulletin #3 geometry')
    const read = p.waitForRequest(
      (r) => r.url().includes('/layers/lsr?') && new URL(r.url()).searchParams.get('max_lon') === '-97.49',
    )
    await click(p, 'Reports')
    const query = new URL((await read).url()).searchParams
    expect(Number(query.get('max_lat')) - Number(query.get('min_lat'))).toBeCloseTo(0.02, 6)
    expect(Number(query.get('min_lon'))).toBeCloseTo(-97.51, 6)
    await see(p, 'No matching features')
  } finally {
    unmapped = false
    await p.close()
  }
}, 10000)
test('truncated links, bounded dense reports, request timeouts and HTML gateway fallbacks', async () => {
  const p = await open('?mode=demo&cell=abc')
  await see(p, 'Ranked cells')
  dense = true
  try {
    await p.goto(origin + '?at=1750000100000&view=35.5,-97.8,6')
    await see(p, 'Limit reached: Storm reports')
    await p.locator('.ribbon button').last().click()
    await see(p, '1-30 of 1000')
    expect(await p.locator('.item').count()).toBe(30)
    const points = p.locator('.lsr.mark')
    const centers = await points.evaluateAll((nodes) =>
      nodes.map((node) => {
        const r = node.getBoundingClientRect()
        return [r.x + r.width / 2, r.y + r.height / 2]
      }),
    )
    expect(centers.length).toBeGreaterThan(0)
    expect(centers.length).toBeLessThan(1000)
    expect(
      centers.every(([x, y], i) => centers.slice(0, i).every(([a, b]) => Math.hypot(x - a, y - b) >= 26)),
    ).toBe(true)
    await points.first().click()
    await see(p, 'Storm reports ·')
    await p.locator('.item').first().click()
    await see(p, 'Selected report · Hail')
    await click(p, 'Back')
    await see(p, 'Storm reports ·')
    stall = true
    await p.evaluate(() => {
      const timeout = AbortSignal.timeout.bind(AbortSignal)
      AbortSignal.timeout = (n) => timeout(n === 30000 ? 300 : n)
    })
    await click(p, 'Refresh')
    await see(p, 'Request timed out')
    await see(p, 'Stale data')
    stall = false
    html = true
    await p.goto(origin + '?at=1750000100000&product=3&tab=raw')
    await see(p, 'Check the API proxy')
    expect(await p.getByRole('link', { name: /Download/ }).count()).toBe(0)
  } finally {
    dense = stall = html = false
    await p.close()
  }
}, 20000)
test('regional precipitation distinguishes zero, trace, measured and absent values', async () => {
  const p = await open('?product=44&at=1750000001000')
  try {
    await p.locator('#workspace details summary').click()
    const values = p.locator('#workspace dt').filter({hasText: /precipitation/i}).locator('..').locator('dd')
    expect(await values.allInnerTexts()).toEqual(['0 in', 'Trace', '0.11 in'])
  } finally {
    await p.close()
  }
})

test('operations distinguishes feed stalls, losses, health failures and worker inactivity', async () => {
  for (const width of [390, 1366]) {
    const p = await browser.newPage({viewport: {width, height: 830}})
    p.setDefaultTimeout(4500)
    p.on('pageerror', (e) => errors.push(e.message))
    const status = p.locator('.status')
    const fact = (name) => p.locator('dl div').filter({has: p.getByText(name, {exact:true})}).locator('dd')
    try {
      await p.clock.install()
      await p.goto(origin + '?office=OUN')
      await waitForLive(p)
      await status.press('Enter')
      await p.locator('#workspace:focus').waitFor()
      await see(p, 'Never observed')
      expect(await fact('Pending deliveries').innerText()).toBe('0')
      expect(await fact('Other persistence failures').innerText()).toBe('5')
      expect(await fact('Retries exhausted').innerText()).toBe('4')
      expect(await fact('Missing required geometry').first().innerText()).toBe('1 / 2')
      expect(await fact('Unknown UGC codes').first().innerText()).toBe('3 / 11')
      expect(await fact('Missing METAR reports').first().innerText()).toBe('4 / 21')
      for (const [label, expected] of [
        ['Receiver queue drops', '1'], ['Processing evicted', '3'], ['Processing rejected', '8'],
        ['Processing failed', '6'], ['Persistence evicted', '9'], ['Persistence rejected', '10'],
        ['Unconfirmed commits', '2'],
      ]) expect(await fact(label).innerText()).toBe(expected)
      await p.getByText('aag_bulletin', {exact:true}).click()
      for (const [label, total, family] of [
        ['Partial', '59', '58'], ['Malformed', '1', '0'],
        ['Products with diagnostics', '59', '58'], ['Source date/time contradictions', '153', '153'],
        ['Other parser diagnostics', '2', '0'],
      ]) {
        expect(await fact(label).first().innerText()).toBe(total)
        expect(await fact(label).nth(1).innerText()).toBe(family)
      }
      await p.getByText('rwr_bulletin', {exact:true}).click()
      expect(await fact('Source date/time contradictions').last().innerText()).toBe('Unavailable')
      expect(await p.evaluate(() => document.documentElement.scrollWidth)).toBe(width)
      expect(await fact('Missing METAR reports').last().innerText()).toBe('N/A')
      feed = 'stale'
      poll = '2020-01-01T12:00:00Z'
      await p.clock.fastForward(30000)
      await see(p, '301s ago')
      await see(p, '2020')
      expect(await status.innerText()).toBe('Stale')
      expect(await fact('Event streams').innerText()).toBe('Connected')
      feed = null
      failMetrics = true
      await p.clock.fastForward(30000)
      await see(p, 'Metrics unavailable')
      await see(p, 'Health unavailable')
      expect(await fact('Retries exhausted').count()).toBe(0)
      expect(await p.evaluate(() => document.documentElement.scrollWidth)).toBe(width)
      feed = 'receiving'
      failMetrics = false
      await p.clock.fastForward(30000)
      await waitForLive(p)
      await p.goBack()
      expect(new URL(p.url()).searchParams.get('office')).toBe('OUN')
      expect(new URL(p.url()).searchParams.has('screen')).toBe(false)
      const monitoring = () => reads.filter(u => /health|metrics|alerting/.test(u.pathname)).length
      await click(p, 'Pause live')
      await see(p, 'Paused')
      const before = monitoring()
      await status.press('Enter')
      await see(p, 'available in live mode only')
      await p.clock.fastForward(61000)
      await p.goto(origin + '?mode=demo&screen=operations')
      await see(p, 'available in live mode only')
      await p.clock.fastForward(61000)
      expect(monitoring()).toBe(before)
    } finally {
      poll = null
      feed = 'receiving'
      failMetrics = false
      await p.close()
    }
  }
  const beforeBlocked = reads.length
  for (const path of ['alerting/deliveries', 'alerting/rules', 'alerting/status/1'])
    expect((await fetch(origin + 'v1/' + path)).status).toBe(404)
  expect((await fetch(origin + 'v1/alerting/status', {method: 'POST'})).status).toBe(405)
  expect(reads.slice(beforeBlocked).filter(url => url.pathname.startsWith('/v1/alerting/'))).toEqual([])
}, 30000)

async function waitForLive(p) {
  await p.locator('.status.ok').waitFor({ timeout: 9000 })
}
