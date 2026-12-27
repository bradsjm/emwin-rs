# Weather Wire Protocol and Runtime Specification

Version: 1.0.3
Last Updated: 2026-03-05
Status: Authoritative for `emwin-protocol` Weather Wire runtime

## 1. Purpose

This document defines the normative runtime behavior and event contract for the Weather Wire implementation in `emwin-protocol`.

## 2. Fixed Upstream Contract

Weather Wire uses fixed upstream constants, not dynamic server lists:

- Host: `nwws-oi.weather.gov`
- Port: `5222`
- Room: `nwws@conference.nwws-oi.weather.gov`

These values are compile-time constants exposed by `emwin-protocol`.

## 3. Connection and Failover Policy

Policy: single host with DNS-level IP selection and in-process reconnect state machine.

Rules:
1. Runtime connects to `nwws-oi.weather.gov:5222` only.
2. DNS provides available IP addresses for that hostname.
3. Runtime performs the full XMPP handshake internally on every (re)connect:
   TCP, STARTTLS, SASL auth, resource bind, optional XEP-0198 enable, room join, join confirmation.
4. Runtime reconnects with bounded exponential backoff after connection failures, transport errors, or room inactivity.
5. Connection and transport warnings/errors are logged and emitted as warning frame events.
6. Runtime emits `Connected` only after room join presence confirmation is observed.
7. Runtime emits `Disconnected` on reconnect transitions and clean shutdown.

Stopping or dropping the receiver cancels pending connection attempts and reconnect delays.
Closing the shutdown channel also terminates the loop. Explicit `stop()` waits up to five seconds
before aborting a task that has not stopped. On shutdown, drop, or reconnect, the receiver
releases the transport if disconnect fails or takes more than five seconds.

## 4. Message Scope and Filtering

The runtime accepts only XMPP `groupchat` messages whose `from` bare JID equals the fixed room bare JID.

All other stanza types are ignored after parse and transport-level validation.
Top-level stanza extraction uses an event-driven XML reader for streamed stanza framing.
The receiver retains partial XML and UTF-8 sequences across reads, including the transition
from the handshake to live delivery. The 1 MiB limit includes all unread bytes.
The receiver decodes complete stanzas as UTF-8 and replaces malformed sequences with U+FFFD.

## 5. Payload Decoding Rules

A message is projected to a file event only when it contains a payload element:

- element name: `x`
- namespace: `nwws-oi`

Required/used payload fields:
- `id`
- `issue`
- `ttaaii`
- `cccc`
- `awipsid`
- text body inside `x`

Semantics:
1. Missing `x` namespace payload emits `Warning::MissingNwwsNamespace`.
2. Empty payload body emits `Warning::EmptyBody`.
3. Invalid `issue` timestamp emits `Warning::TimestampParseFallback` and uses current UTC fallback.
4. Optional `delay` payload (`urn:xmpp:delay`) is parsed when present.
5. File body is converted to NOAAPort framing (`SOH` prefix, normalized line endings, `ETX` suffix).

## 6. Event Model

Weather Wire emits full-file events only. It does not emit chunk/segment data events.

- `WxWireClientEvent::Frame(WeatherWireFrameEvent::File(_))`
- `WxWireClientEvent::Frame(WeatherWireFrameEvent::Warning(_))`
- `WxWireClientEvent::Connected(String)`
- `WxWireClientEvent::Disconnected`
- `WxWireClientEvent::Telemetry(WxWireTelemetrySnapshot)`

## 7. Backpressure and Handler Isolation

1. Event queue is bounded.
2. If queue is full, events are dropped and accounted.
3. Runtime emits `Warning::BackpressureDrop` with window and total counters.
4. Handler failures are isolated and converted to `Warning::HandlerError`.

After a successful send, the receiver puts any pending drop report in a separate
one-slot queue. If that slot is full, the receiver counts further drops for the next report.
The stream delivers queued events before reports. Reports never use event capacity
or increase the drop counters.

## 8. Idle Timeout

If no accepted room message is received for `idle_timeout_secs`, runtime:
1. emits `Warning::TransportError` with an idle-timeout diagnostic message
2. logs the timeout warning
3. increments `idle_reconnects_total` and follows the normal disconnect and reconnect sequence.

The default interval is 90 seconds. A new room connection starts a new interval. Heartbeats and telemetry do not reset it. A quiet room can cause a reconnect even if the socket is healthy. Reconnection does not recover missed bulletins.

## 9. Keepalive and Stream Management (XEP-0198)

1. If server features advertise `urn:xmpp:sm:3`, runtime sends `<enable resume='true'/>`.
2. Runtime handles server `<r/>` requests by replying with `<a h='...'/>`.
3. Runtime sends periodic `<r/>` heartbeat requests while connected.
4. Runtime accepts `<a/>` acknowledgements and keeps session counters for diagnostics.
5. If stream management negotiation fails when advertised, connection attempt fails and enters reconnect backoff.

## 10. Unstable Ingress Surface

Raw stanza injection is unstable-only API:

- `emwin_core::unstable::UnstableWxWireIngress`

No stability guarantees apply to this surface.

## 11. Test Mapping

- Decoder behavior and warning projection: `weather_wire::codec::tests::*`
- Transport stanza framing and join parsing: `weather_wire::transport::tests::*`
- Config validation: `weather_wire::config::tests::*`
- Runtime reconnect, handler, and unstable ingress behavior: `weather_wire::client::tests::*`
