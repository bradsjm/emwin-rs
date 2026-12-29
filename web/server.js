// Without an upstream the local preview explicitly opens an illustrative scenario.
const api = process.env.EMWIN_API ? new URL(process.env.EMWIN_API) : null
// Serve only the build outputs and the read-only API routes used by this workspace.
const assets = new Set(Array.from(new Bun.Glob('*').scanSync('dist')))
// A fixed origin and restricted path prevent arbitrary forwarding through the local server.
const reads =
  /^\/v1\/(?:health|metrics|alerting\/status|streams\/(?:products|incidents)|situation\/(?:point|hotspots|summary|layers\/[a-z_]+)|incidents(?:\/[A-Z0-9]+\/[A-Z0-9]+\/[A-Z]\/[0-9]+\/[0-9]+(?:\/(?:products|context))?)?|products(?:\/[0-9]+(?:\/raw)?)?)$/
// Never inject credentials into a preview session.
const server = Bun.serve({
  hostname: '127.0.0.1',
  port: Number(process.env.PORT || 5173),
  idleTimeout: 60,
  async fetch(request) {
    // Do not resolve user-supplied paths on disk.
    const url = new URL(request.url)
    if (request.method !== 'GET') return new Response(null, { status: 405 })
    if (url.pathname === '/' && !api && !url.searchParams.has('mode')) {
      url.searchParams.set('mode', 'demo')
      return Response.redirect(url)
    }
    // Serve the entry point on the same origin as the archive.
    const file = url.pathname === '/' ? 'index.html' : url.pathname.slice(1)
    if (assets.has(file)) return new Response(Bun.file('dist/' + file))
    if (!api || !reads.test(url.pathname)) return new Response(null, { status: 404 })
    try {
      // Pass streams through without buffering or following redirects.
      const upstream = await fetch(api.origin + url.pathname + url.search, {
        signal: request.signal,
        redirect: 'error',
      })
      return new Response(upstream.body, {
        status: upstream.status,
        headers: {
          'Content-Type': upstream.headers.get('Content-Type') || 'application/octet-stream',
          ...(url.pathname.endsWith('/raw') ? { 'Content-Disposition': 'attachment' } : {}),
          'X-Content-Type-Options': 'nosniff',
          'Cache-Control': 'no-store',
        },
      })
    } catch {
      return new Response(null, { status: 502 })
    }
  },
})
console.log('Stormscope:', server.url.href)
