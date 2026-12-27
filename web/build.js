import { mesh, feature } from 'topojson-client'
import usa from 'us-atlas/counties-10m.json'
import world from 'world-atlas/land-50m.json'
import reference from './reference.json'
import counties from '../crates/emwin-parser/data/ugc_counties.json'
import zones from '../crates/emwin-parser/data/ugc_zones.json'

// Ship a static workspace with no runtime package or tile service.
const result = await Bun.build({
  entrypoints: ['./app.jsx'],
  outdir: './dist',
  minify: true,
  target: 'browser',
  naming: { entry: '[name].[ext]', asset: '[name]-[hash].[ext]' },
})
if (!result.success) throw new AggregateError(result.logs)
await Bun.write('dist/index.html', Bun.file('index.html'))
// Keep the base geography separate from the frequently refreshed weather layers.
const atlas = {
  ...reference,
  land: feature(world, world.objects.land),
  states: mesh(usa, usa.objects.states),
  counties: mesh(usa, usa.objects.counties, (a, b) => a.id.slice(0, 2) === b.id.slice(0, 2)),
  areas: Object.fromEntries(
    Object.entries({ ...zones, ...counties }).map(([key, value]) => [key, value.name]),
  ),
}
await Bun.write(
  'dist/atlas.json',
  JSON.stringify(atlas, (_, v) => (typeof v === 'number' ? +v.toFixed(4) : v)),
)
// Retain redistributed software, atlas and typeface licenses in the static release.
const packages = [
  'leaflet',
  'lucide',
  'preact',
  '@fontsource-variable/inter',
  'us-atlas',
  'world-atlas',
  'topojson-client',
]
await Bun.write(
  'dist/licenses.txt',
  (
    await Promise.all(
      packages.map(
        async (name) => name + '\n' + (await Bun.file('node_modules/' + name + '/LICENSE').text()),
      ),
    )
  ).join('\n\n'),
)
