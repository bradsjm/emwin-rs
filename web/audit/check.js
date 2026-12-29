// Assertions use independent literal facts, not snapshots of the software under test.
import assert from 'node:assert/strict'
import { chromium } from 'playwright-core'
import { productShapes } from '../geometry.js'
import facts from './facts.json'
import events from './events.json'

const dir = process.env.VIEWER_DIR
const { ids, history } = await Bun.file(dir + '/stored.json').json()
const cases = await Bun.file(dir + '/inputs.json').json()
const api = process.env.EMWIN_API + '/v1/'
const findings = []
const totals = {}
function check(group, name, actual, expected, tolerance = 0.00001) {
  const counts = (totals[group] ??= { tested: 0, missing: 0, unexpected: 0, different: 0 })
  counts.tested++
  if (
    typeof expected === 'number' &&
    typeof actual === 'number' &&
    !Number.isInteger(expected) &&
    Math.abs(actual - expected) < tolerance
  )
    return
  if (JSON.stringify(actual) === JSON.stringify(expected)) return
  // Separate absent/extra features from incorrect nonempty values.
  const isCount = group === 'warning state' || (group === 'exclusion' && typeof actual === 'number')
  const reason =
    actual == null || (isCount && actual < expected) || (actual === false && expected === true)
      ? 'missing'
      : expected == null || isCount || (expected === false && actual === true)
        ? 'unexpected'
        : 'different'
  counts[reason]++
  findings.push({ group, name, reason, expected, actual })
}
async function get(path) {
  const r = await fetch(api + path, { signal: AbortSignal.timeout(10000) })
  assert.equal(r.status, 200, path)
  return r.json()
}
function verifyFacts(group, key, data) {
  // Decode 10032W independently from the first HDOB line.
  if (key === 'AHONT1-KBIX.202402082004.txt')
    check(group, key + ' longitude', data.artifact?.data?.observations?.[0]?.longitude, -(100 + 32 / 60), 0.000001)
  for (const [field, value] of Object.entries(facts[key] ?? {})) {
    check(
      group,
      key + ' ' + field,
      field.split('.').reduce((o, s) => o?.[s], data),
      value,
    )
  }
}

try {
  for (const [key, event] of Object.entries(events)) {
    const data = await get('incidents/' + key + '/products')
    check(
      'timeline',
      key,
      data.items.map((t) => t.product_id),
      event.products.map((id) => ids[id]),
    )
    const rows = history[key] ?? []
    for (const [area, action, time] of event.areas) {
      const t = Date.parse(time) / 1000
      check(
        'history',
        key + ' ' + area + ' ' + time,
        rows.find((a) => a[0] === area && a[2] === t)?.[1],
        action,
      )
    }
    const expectedAreas = new Set(event.areas.map((a) => a[0]))
    for (const area of new Set(rows.map((a) => a[0]))) {
      check('area inventory', key + ' ' + area, true, expectedAreas.has(area))
    }
  }
  for (const { key, sha256, timestamp } of cases) {
    const { product: p } = await get('products/' + ids[key])
    check('timestamp', key, p.source_timestamp_utc, timestamp)
    verifyFacts('fields', key, p.product_json)
    if (key === 'AHONT1-KBIX.202402082004.txt') {
      const point = productShapes(p)[0]?.geometry
      check('geometry', 'HDOB point', point?.type, 'Point')
      check('geometry', 'HDOB longitude', point?.coordinates[0], -(100 + 32 / 60), 0.000001)
      check('geometry', 'HDOB latitude', point?.coordinates[1], 32.75)
    }
    const r = await fetch(api + 'products/' + ids[key] + '/raw', { signal: AbortSignal.timeout(10000) })
    assert.equal(r.status, 200, key)
    check('raw', key, new Bun.CryptoHasher('sha256').update(await r.bytes()).digest('hex'), sha256)
  }

  async function layer(name, query) {
    return (await get('situation/layers/' + name + '?' + new URLSearchParams(query))).features
  }
  const tornado = 'KOAX/TO/W/38/2024'
  const stormTime = (t) => '2024-04-26T' + t + ':00Z'
  const warnings = async (id, at) => (await layer('warnings', { active_at: at })).filter((f) => f.id === id)
  // The expiration announcement is not a cancellation. The last second is inclusive.
  for (const [number,announced,until] of [[34,'03:21','03:30'],[37,'03:36','03:45']]) {
    const key='KPAH/TO/W/'+number+'/2021'
    for (const [time,count] of [[announced+':00',1],[until+':00',1],[until+':01',0]]) {
      const at='2021-12-11T'+time+'Z'
      check('warning state',key+' '+at,(await warnings(key,at)).length,count)
      const archive=await get('incidents?active_at='+at)
      check('archive',key+' '+at,archive.items.filter(i=>i.office==='KPAH' && i.etn===number).length,count)
    }
  }
  const comparison=await get('situation/point?lat=36.6&lon=-88.9&since=2021-12-11T03:30:00Z&at=2021-12-11T03:30:01Z')
  check('point','34 ends',comparison.left.some(i=>i.office==='KPAH'&&i.etn===34),true)
  const mayfield='2021-12-11T03:27:00Z'
  const flood='2025-07-04T09:03:00Z'
  for (const [id,at] of [['KPAH/TO/W/38/2021',mayfield],['KEWX/FF/W/38/2025',flood]]) {
    const w=(await warnings(id,at))[0]?.properties.weather
    check('emergency',id,[w?.emergency,w?.damage_threat],[true,'CATASTROPHIC'])
  }
  const tornadoContext = 'incidents/KPAH/TO/W/36/2021/context?at='
  check('links','before declaration',(await get(tornadoContext+'2021-12-11T03:25:00Z')).possible_links,[])
  const links=(await get(tornadoContext+mayfield)).possible_links
  check('links','independent nearby 37 excluded',links.map(l=>l.incident.etn),[38])
  check('links','motion agreement',links[0]?.separation_m,3032.58,1)
  check('warning state','broader survives',(await warnings('KPAH/TO/W/36/2021','2021-12-11T03:35:00Z')).length,1)
  check('warning state','emergency cancelled',(await warnings('KPAH/TO/W/38/2021','2021-12-11T03:35:00Z')).length,0)
  const helene='2024-09-27T03:15:00Z'
  const storm=await get('incidents/KJAX/HU/W/1009/2024/context?at='+helene)
  check('cyclone','official id',storm.cyclone?.id,'AL092024')
  const children=await layer('warnings',{active_at:helene})
  check('cyclone','active children',children.filter(f=>f.properties.weather.cyclone?.id==='AL092024').map(f=>[f.id,f.properties.weather.areas.length]).sort(),[
    ['KJAX/HU/W/1009/2024',14],['KJAX/TR/W/1009/2024',33],
    ['KTAE/HU/W/1009/2024',49],['KTAE/SS/W/1009/2024',10],['KTAE/TR/W/1009/2024',16],
  ])
  const membership=Object.entries(events).filter(([k])=>k.endsWith('/1009/2024'))
    .flatMap(([k,e])=>e.products.filter(p=>p.startsWith('2024')&&p.slice(0,12)<='202409270315').map(p=>[ids[p],k]))
    .sort(([a,x],[b,y])=>a-b||x.localeCompare(y))
  check('cyclone','chronological child membership',storm.timeline.map(({product_id,incident:i})=>[product_id,[i.office,i.phenomena,i.significance,i.etn,i.event_year].join('/')]),membership)
  const initial = [
    [-95.78, 41],
    [-95.85, 41.05],
    [-95.68, 41.51],
    [-95.41, 41.5],
  ]
  const changed = [
    [-95.69, 41.17],
    [-95.79, 41.18],
    [-95.68, 41.51],
    [-95.41, 41.5],
  ]
  const updated = [
    [-95.62, 41.27],
    [-95.72, 41.28],
    [-95.64, 41.51],
    [-95.42, 41.5],
  ]
  const corrected = [
    [-95.55, 41.35],
    [-95.65, 41.36],
    [-95.6, 41.51],
    [-95.42, 41.5],
  ]
  for (const [time, ring] of [
    ['21:58'],
    ['21:59', initial],
    ['22:17', initial],
    ['22:18', changed],
    ['22:27', updated],
    ['22:36', corrected],
    ['22:43', corrected],
    ['23:01'],
  ]) {
    const features = await warnings(tornado, stormTime(time))
    check('warning state', time, features.length, ring ? 1 : 0)
    if (!ring) continue
    const w = features[0]?.properties.weather
    check('geometry', time, features[0]?.geometry?.coordinates, [ring.concat([ring[0]])])
    check(
      'areas',
      time,
      w?.areas.map((a) => a.ugc_code).sort(),
      ring === initial ? ['IAC129', 'IAC155'] : ['IAC155'],
    )
    if (time === '22:18') {
      check('motion', 'point', w?.motion[0]?.path.coordinates, [-95.68, 41.28])
      check('motion', 'speed kt', w?.motion[0]?.speed_kt, 39)
      check('motion', 'degrees', w?.motion[0]?.direction_degrees, 200)
    }
  }
  for (const [id, at, active] of [
    ['KFFC/FF/W/32/2022', '2022-09-04T15:30Z', true],
    ['KFFC/FF/W/32/2022', '2022-09-05T02:31Z', false],
    ['KMLB/HU/W/1009/2022', '2022-09-28T21:32Z', true],
    ['KMLB/HU/W/1009/2022', '2022-09-30T03:13Z', false],
    ['KBMX/SV/W/148/2012', '2012-05-31T23:38Z', true],
    ['KBMX/SV/W/148/2012', '2012-06-01T00:01Z', false],
  ])
    check(
      'warning state',
      id + ' ' + at,
      (await warnings(id, new Date(at).toISOString())).length,
      active ? 1 : 0,
    )

  const reportTime = '2026-03-10T00:15:00Z'
  const reportId = 'lsr_bulletin:' + ids['specialized/lsr/202603100015-KBMX-NWUS54-LSRBMX.txt'] + ':0'
  const reports = await layer('lsr', { end: reportTime })
  check(
    'geometry',
    'Brooksville',
    reports.find((f) => f.id === reportId)?.geometry.coordinates,
    [-86.47, 34.18],
  )
  for (const q of [
    { end: '2026-03-09T23:49:00Z' },
    { end: reportTime, min_lat: 35, max_lat: 36, min_lon: -87, max_lon: -86 },
  ]) {
    check(
      'exclusion',
      'Brooksville ' + JSON.stringify(q),
      (await layer('lsr', q)).some((f) => f.id === reportId),
      false,
    )
  }
  const end = '2013-07-26T02:09:00Z'
  const discussion = await layer('mcd', { end, valid_at: end })
  check('geometry', 'MCD 1525', discussion[0]?.geometry.coordinates, [
    [
      [-87.86, 44.73],
      [-89.92, 45.37],
      [-90.78, 45.82],
      [-90.61, 46.36],
      [-89.62, 46.63],
      [-88.01, 46.33],
      [-86.98, 45.86],
      [-87.86, 44.73],
    ],
  ])
  check('exclusion', 'MCD expiry', (await layer('mcd', { end, valid_at: '2013-07-26T04:16:00Z' })).length, 0)

  const watches = await layer('watches', { active_at: '2017-01-14T12:00:00Z' })
  check(
    'areas',
    'winter watch',
    watches
      .find((f) => f.id === 'KAMA/WS/A/1/2017')
      ?.properties.weather.areas.map((a) => a.ugc_code)
      .sort(),
    ['OKZ003', 'TXZ004', 'TXZ005', 'TXZ009', 'TXZ010', 'TXZ015'],
  )
  for (const [name, valid, expiry] of [
    ['ero', '2021-07-13T22:00:00Z', '2021-07-14T12:00:00Z'],
    ['spc_outlook', '2014-05-06T13:00:00Z', '2014-05-07T12:00:00Z'],
  ]) {
    const data = await layer(name, { end: valid, valid_at: valid })
    if (name === 'ero') {
      check('forecast', 'rainfall risk polygons', data.map((f) => f.properties.weather.threshold).sort(), [
        'MRGL',
        'MRGL',
        'MRGL',
        'MRGL',
        'SLGT',
        'SLGT',
        'SLGT',
      ])
    } else {
      for (const [category, starts] of [
        [
          'HAIL',
          [
            [-90.62, 41.42],
            [-103.78, 44.35],
            [-78.01, 36.68],
          ],
        ],
        [
          'WIND',
          [
            [-101.74, 40.82],
            [-79.27, 36.54],
          ],
        ],
      ]) {
        const selected = data.filter((f) => f.properties.weather.category === category)
        check(
          'forecast',
          category,
          selected.map((f) => f.properties.weather.threshold),
          starts.map(() => '0.05'),
        )
        check('geometry', category, selected.map((f) => f.geometry.coordinates[0][0]).sort(), starts.sort())
      }
    }
    check('exclusion', name + ' expiry', (await layer(name, { end: valid, valid_at: expiry })).length, 0)
  }

  const server = Bun.spawn(['bun', 'server.js'], { stdout: 'pipe', env: { ...process.env, PORT: '0' } })
  let browser
  try {
    const { value } = await server.stdout.getReader().read()
    const origin = new TextDecoder().decode(value).trim().split(' ').at(-1)
    browser = await chromium.launch({
      executablePath: process.env.CHROMIUM || '/usr/bin/chromium',
      args: ['--no-sandbox'],
    })
    const page = await browser.newPage({ viewport: { width: 1366, height: 830 } })
    page.setDefaultTimeout(7000)
    const errors = []
    page.on('pageerror', (e) => errors.push(e.message))
    page.on('response', (r) => {
      if (r.status() >= 400 && r.url().includes('/v1/')) errors.push(r.url())
    })
    const panel = page.locator('#workspace')
    const see = (text) => panel.getByText(text, { exact: false }).first().waitFor()
    const click = (name) => panel.getByRole('button', { name, exact: true }).first().click()
    async function open(params) {
      await page.goto(origin + '?' + new URLSearchParams(params))
      assert.ok(!page.url().includes('mode=demo'))
    }
    await open({at:Date.parse(helene),view:'30.6,-83,6',layers:'warnings'})
    await see('Helene (AL092024)')
    check('render','one storm group',await panel.getByText('Helene (AL092024)').count(),1)
    check('render','five independent children',await panel.locator('button.item').filter({hasText:/K(?:JAX|TAE).*\.W 1009/}).count(),5)
    await open({at:Date.parse(helene),incident:'KJAX/HU/W/1009/2024'})
    await see('Helene (AL092024)')
    await see('KTAE')
    await open({at:Date.parse(mayfield),incident:'KPAH/TO/W/34/2021'})
    await see('Bulletin 5 of 5')
    await click('Earlier bulletin')
    await see('36.61, -88.94')
    await see('03:09 UTC')
    await open({at:Date.parse(mayfield),incident:'KPAH/TO/W/36/2021'})
    await see('Possibly related warnings')
    await see('KPAH/TO/W/38/2021')
    await panel.getByText('KPAH/TO/W/38/2021').first().click()
    await see('Tornado emergency')
    await see('Catastrophic damage threat')
    await open({at:Date.parse(flood),incident:'KEWX/FF/W/38/2025'})
    await see('Flash flood emergency')
    await see('Catastrophic damage threat')
    await see('Bulletin 5 of 5')
    await open({ at: Date.parse(reportTime), view: '34.18,-86.47,9', layers: 'lsr' })
    const marker = page.locator('.map [data-feature="' + reportId + '"]')
    await marker.waitFor()
    const map = await page.locator('.map').boundingBox()
    const dot = await marker.boundingBox()
    const offset = Math.hypot(
      dot.x + dot.width / 2 - map.x - map.width / 2,
      dot.y + dot.height / 2 - map.y - map.height / 2,
    )
    console.log('Marker error px', offset)
    check('render', 'Brooksville within two pixels', offset <= 2, true)
    await marker.click()
    await see('Brooksville')
    await see('Tstm Wnd Dmg')
    await open({ at: Date.parse(stormTime('22:19')), view: '41.3,-95.60,9', layers: 'warnings' })
    const warning = page.locator('.map [data-feature="' + tornado + '"]')
    await warning.waitFor()
    // Compare the painted overlay, excluding the basemap, at known geographic positions.
    const fills = await page.locator('.map .leaflet-overlay-pane canvas').evaluate(async (canvas) => {
      await new Promise(requestAnimationFrame)
      // Read after Leaflet's pending canvas redraw.
      const ctx = canvas.getContext('2d')
      const bounds = canvas.getBoundingClientRect()
      const viewport = canvas.closest('.map').getBoundingClientRect()
      const scale = 256 * 2 ** 9
      const y = (lat) => (Math.asinh(Math.tan((lat * Math.PI) / 180)) * scale) / (2 * Math.PI)
      return [
        [-95.65, 41.3],
        [-95.76, 41.1],
      ].map(([lon, lat]) => {
        const dx = ((lon + 95.6) * scale) / 360,
          dy = y(41.3) - y(lat)
        const px = ((viewport.left + viewport.width / 2 + dx - bounds.left) * canvas.width) / bounds.width
        const py = ((viewport.top + viewport.height / 2 + dy - bounds.top) * canvas.height) / bounds.height
        return ctx.getImageData(px, py, 1, 1).data[3] > 0
      })
    })
    check('render', 'continued county filled', fills[0], true)
    check('render', 'removed footprint clear', fills[1], false)
    await warning.click()
    await see('Bulletin 2 of 2')
    await see('CAN / CON')
    await click('Earlier bulletin')
    await see('Bulletin 1 of 2')
    await click('Later bulletin')
    await see('Bulletin 2 of 2')
    await click('Areas')
    await see('Active coverage on the map')
    await see('IAC155')
    check('render', 'cancelled county', (await panel.innerText()).includes('IAC129'), false)
    await open({ product: ids['AAGABA.txt'], at: Date.parse('2026-12-29T16:46Z') })
    await see('No source geometry')
    await click('Issues')
    await see('aag_temporal_conflict')
    await click('Raw')
    await see('29 Dec 2027')
    await see('29 December 2026')
    for (const [key, station, values] of [
      ['generic/regional_weather_roundup/RWRALYNY.TXT', 'ALBANY', ['33 °F', '29 mph']],
      ['wmo/metar_collective/first.txt', 'KSPS', ['25 °C', '15 kt', '302352Z']],
      ['specialized/shef/202610101008-KTOP-SRUS43-RRMTOP.txt', 'MRYK1', ['2.75 ft']],
    ]) {
      await open({ product: ids[key], at: Date.parse('2026-12-29T18:00Z'), tab: 'summary' })
      const row = panel.locator('details').filter({ hasText: station }).first()
      await row.waitFor()
      if (!(await row.evaluate((node) => node.open))) await row.locator('summary').first().click()
      const readings = row.locator('dl').filter({ has: page.getByText(station, { exact: true }) }).first()
      for (const value of values)
        check('summary', station + ' ' + value, await readings.getByText(value, { exact: true }).isVisible(), true)
    }
    await open({ product: ids['AHONT1-KBIX.202402082004.txt'], at: Date.parse('2026-12-29T18:00Z'), tab: 'geometry' })
    await panel.locator('.inset').waitFor()
    await see('HDOB 2024-02-08T20:01:00+00:00 (Q 03)')
    for (const key of Object.keys(facts)) {
      await open({ product: ids[key], at: Date.parse('2026-12-29T18:00Z'), tab: 'data' })
      verifyFacts('rendered data', key, JSON.parse(await panel.locator('pre').innerText()))
    }
    assert.deepEqual(errors, [])
  } finally {
    try {
      await browser?.close()
    } finally {
      server.kill()
      await server.exited
    }
  }
  assert.equal(findings.length, 0)
  await Bun.write(dir + '/results.json', JSON.stringify(totals))
} finally {
  // Preserve completed measurements even when a later request or cleanup fails.
  console.table(totals)
  for (const f of findings) console.error(JSON.stringify(f))
}
