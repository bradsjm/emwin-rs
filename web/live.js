// The streams invalidate archive snapshots; their sequence numbers are not resume tokens.
export function connect({ onState, onRefresh, onLoss }) {
  // Each stream owns its retry and backoff after a terminal close.
  const feeds = ['products', 'incidents'].map((name) => ({ name, delay: 1000 }))
  // Delay product updates briefly to let the asynchronous archive catch up.
  let timer,
    stopped = false,
    recovering = false
  // Coalesce bursts without postponing refreshes indefinitely on busy feeds.
  function queue() {
    if (!stopped && !timer)
      timer = setTimeout(() => {
        timer = null
        onRefresh()
      }, 3000)
  }
  // Only report connected when both event sources are available.
  function status() {
    if (stopped) return
    // Native retries leave the source in CONNECTING.
    const ready = feeds.every((f) => f.stream?.readyState === EventSource.OPEN)
    onState(!navigator.onLine ? 'offline' : ready ? 'connected' : recovering ? 'reconnecting' : 'connecting')
    if (ready) recovering = false
  }
  // Never restrict the incident feed to active events: cancellations must invalidate too.
  function start(feed) {
    // Deployment provides authentication at the same-origin gateway.
    const stream = (feed.stream = new EventSource('/v1/streams/' + feed.name))
    stream.addEventListener(feed.name === 'products' ? 'product_available' : 'incident_change', queue)
    stream.addEventListener('warning', (event) => {
      if (stopped) return
      try {
        onLoss(JSON.parse(event.data).message || 'Stream updates missed.')
      } catch {
        onLoss('Stream updates missed.')
      }
      queue()
    })
    stream.onopen = () => {
      feed.delay = 1000
      status()
      queue()
    }
    stream.onerror = () => {
      if (stopped) return
      recovering = true
      status()
      if (stream.readyState === EventSource.CLOSED) {
        feed.retry = setTimeout(() => start(feed), feed.delay)
        feed.delay = Math.min(feed.delay * 2, 30000)
      }
    }
  }
  window.addEventListener('online', status)
  window.addEventListener('offline', status)
  feeds.forEach(start)
  status()
  return () => {
    stopped = true
    clearTimeout(timer)
    feeds.forEach((f) => {
      clearTimeout(f.retry)
      f.stream.close()
    })
    window.removeEventListener('online', status)
    window.removeEventListener('offline', status)
  }
}
