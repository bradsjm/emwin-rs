mod session;
mod stanza;

use self::session::{SM3_NS, append_with_read_limit, connect_session};
use self::stanza::{
    is_supported_top_level_stanza, parse_element_with_default_ns, pop_next_top_level_element,
    stanza_root_tag_name,
};
use crate::wxwire_receiver::error::{WxWireReceiverResult, WxWireTransportError};
use std::pin::Pin;
use std::time::{Duration, Instant};
use tracing::{debug, warn};
use xmpp_parsers::jid::BareJid;

const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(20);

/// Abstraction over weather wire transport.
pub trait WxWireTransport: Send {
    /// Label for diagnostics and client events.
    fn label(&self) -> String;

    /// Reads one next weather-wire groupchat message stanza.
    fn next_stanza<'a>(
        &'a mut self,
    ) -> Pin<Box<dyn std::future::Future<Output = WxWireReceiverResult<String>> + Send + 'a>>;

    /// Disconnects and cleans up the transport.
    fn disconnect<'a>(
        &'a mut self,
    ) -> Pin<Box<dyn std::future::Future<Output = WxWireReceiverResult<()>> + Send + 'a>>;
}

/// Minimal XMPP transport with only the functionality needed for NWWS product reception.
#[derive(Debug)]
pub struct XmppWxWireTransport {
    socket: Option<session::XmppSocket>,
    room_bare: BareJid,
    label: String,
    /// Keeps raw XML bytes until a complete stanza is available.
    read_buf: Vec<u8>,
    sm_enabled: bool,
    sm_handled_stanzas: u64,
    last_heartbeat: Instant,
    write_timeout: Duration,
}

impl XmppWxWireTransport {
    /// Connects and joins the fixed room.
    pub async fn connect(
        endpoint_host: &str,
        username: &str,
        password: &str,
        connect_timeout: Duration,
        write_timeout: Duration,
    ) -> WxWireReceiverResult<Self> {
        let session = connect_session(
            endpoint_host,
            username,
            password,
            connect_timeout,
            write_timeout,
        )
        .await?;
        Ok(Self {
            socket: session.socket,
            room_bare: session.room_bare,
            label: session.label,
            read_buf: session.read_buf,
            sm_enabled: session.sm_enabled,
            sm_handled_stanzas: 0,
            last_heartbeat: Instant::now(),
            write_timeout,
        })
    }

    /// Appends one bounded read without decoding a partial UTF-8 character.
    async fn read_more(&mut self, timeout: Duration) -> WxWireReceiverResult<()> {
        let socket = self
            .socket
            .as_mut()
            .ok_or(WxWireTransportError::ClientNotConnected)?;
        let mut buf = [0u8; 8192];
        // A quiet read interval only schedules a heartbeat check. The room owns idle recovery.
        let Ok(result) = tokio::time::timeout(timeout, socket.read_some(&mut buf)).await else {
            return Ok(());
        };
        // EOF and socket errors still require an immediate reconnect.
        let read = result.map_err(|err| WxWireTransportError::ReadFailed(err.to_string()))?;

        if read == 0 {
            return Err(WxWireTransportError::StreamEnded.into());
        }

        append_with_read_limit(
            &mut self.read_buf,
            &buf[..read],
            "xmpp read buffer exceeded limit",
        )?;
        Ok(())
    }

    async fn send_raw(&mut self, xml: &str) -> WxWireReceiverResult<()> {
        let socket = self
            .socket
            .as_mut()
            .ok_or(WxWireTransportError::ClientNotConnected)?;
        socket.write_all(xml.as_bytes(), self.write_timeout).await
    }

    async fn maybe_send_heartbeat(&mut self) -> WxWireReceiverResult<()> {
        if !self.sm_enabled {
            return Ok(());
        }
        if self.last_heartbeat.elapsed() < HEARTBEAT_INTERVAL {
            return Ok(());
        }

        self.send_raw("<r xmlns='urn:xmpp:sm:3'/>").await?;
        self.last_heartbeat = Instant::now();
        debug!("sent xmpp sm heartbeat request");
        Ok(())
    }
}

impl WxWireTransport for XmppWxWireTransport {
    fn label(&self) -> String {
        self.label.clone()
    }

    fn next_stanza<'a>(
        &'a mut self,
    ) -> Pin<Box<dyn std::future::Future<Output = WxWireReceiverResult<String>> + Send + 'a>> {
        Box::pin(async move {
            loop {
                if let Some(stanza) = pop_next_top_level_element(&mut self.read_buf) {
                    if !is_supported_top_level_stanza(stanza.as_str()) {
                        debug!(
                            root = stanza_root_tag_name(stanza.as_str())
                                .as_deref()
                                .unwrap_or("unknown"),
                            "ignoring non-xmpp top-level element"
                        );
                        continue;
                    }
                    let Ok(element) = parse_element_with_default_ns(stanza.as_str()) else {
                        warn!(
                            root = stanza_root_tag_name(stanza.as_str())
                                .as_deref()
                                .unwrap_or("unknown"),
                            "dropping unparsable xmpp top-level stanza"
                        );
                        continue;
                    };
                    if element.name() == "r" && element.ns() == SM3_NS {
                        let ack = format!("<a xmlns='{SM3_NS}' h='{}'/>", self.sm_handled_stanzas);
                        self.send_raw(ack.as_str()).await?;
                        continue;
                    }
                    if element.name() == "a" && element.ns() == SM3_NS {
                        continue;
                    }
                    if matches!(element.name(), "message" | "presence" | "iq") {
                        self.sm_handled_stanzas = self.sm_handled_stanzas.saturating_add(1);
                    }
                    if element.name() != "message" {
                        continue;
                    }
                    let type_ok = element.attr("type") == Some("groupchat");
                    if !type_ok {
                        continue;
                    }
                    let from_room = element
                        .attr("from")
                        .and_then(|from| from.split_once('/').map(|(bare, _)| bare.to_string()))
                        .map(|bare| bare == self.room_bare.to_string())
                        .unwrap_or(false);
                    if !from_room {
                        continue;
                    }
                    return Ok(stanza);
                }

                self.maybe_send_heartbeat().await?;
                self.read_more(Duration::from_secs(5)).await?;
            }
        })
    }

    fn disconnect<'a>(
        &'a mut self,
    ) -> Pin<Box<dyn std::future::Future<Output = WxWireReceiverResult<()>> + Send + 'a>> {
        Box::pin(async move {
            if let Some(mut socket) = self.socket.take() {
                let _ = socket
                    .write_all(b"</stream:stream>", self.write_timeout)
                    .await;
                let _ = socket.shutdown().await;
            }
            Ok(())
        })
    }
}

// Whole-stanza decoder tests miss damaged UTF-8 when the final handshake read
// contains only a prefix of the first live product.
#[cfg(test)]
mod tests {
    use super::{
        WxWireTransport, XmppWxWireTransport,
        session::{XmppSession, XmppSocket},
    };
    use crate::wxwire_receiver::codec::{WxWireDecoder, WxWireFrameDecoder};
    use crate::wxwire_receiver::model::WxWireReceiverFrameEvent;
    use std::time::{Duration, Instant};
    use tokio::io::AsyncWriteExt;
    use tokio::net::{TcpListener, TcpStream};

    #[tokio::test(start_paused = true)]
    async fn quiet_read_preserves_pending_xml_and_detects_eof() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (socket, _) = listener.accept().await.unwrap();
        let mut transport = XmppWxWireTransport {
            socket: Some(XmppSocket::Plain(socket)),
            room_bare: "room@host".parse().unwrap(),
            read_buf: b"<message".to_vec(),
            label: String::new(),
            sm_enabled: false,
            sm_handled_stanzas: 0,
            last_heartbeat: Instant::now(),
            write_timeout: Duration::from_secs(1),
        };
        let start = tokio::time::Instant::now();
        transport
            .read_more(Duration::from_secs(5))
            .await
            .expect("quiet read is not EOF");
        assert!(start.elapsed() >= Duration::from_secs(5));
        assert_eq!(transport.read_buf, b"<message");
        drop(peer);
        tokio::time::resume();
        assert!(transport.read_more(Duration::from_secs(1)).await.is_err());
    }

    #[tokio::test]
    async fn split_product_survives_handshake_to_live_transition() {
        let stanza = "<message xmlns='jabber:client' type='groupchat' from='room@host/nick'><x xmlns='nwws-oi' issue='2026-03-05T00:00:00Z'>é雪🌧</x></message>".as_bytes();
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        for split in 0..=stanza.len() {
            let mut peer = TcpStream::connect(listener.local_addr().expect("address"))
                .await
                .expect("connect");
            let (socket, _) = listener.accept().await.expect("accept");
            let mut session = XmppSession::new("host".into(), XmppSocket::Plain(socket));
            peer.write_all(&[&b"<presence/>"[..], &stanza[..split]].concat())
                .await
                .expect("join and product prefix");
            session
                .wait_for_tag("presence", Duration::from_secs(1))
                .await
                .expect("join confirmation");
            let (socket, read_buf) = session.into_parts();
            let mut transport = XmppWxWireTransport {
                socket,
                read_buf,
                room_bare: "room@host".parse().expect("room"),
                label: String::new(),
                sm_enabled: false,
                sm_handled_stanzas: 0,
                last_heartbeat: Instant::now(),
                write_timeout: Duration::from_secs(1),
            };
            peer.write_all(&stanza[split..])
                .await
                .expect("product suffix");
            drop(peer);
            let xml = transport
                .next_stanza()
                .await
                .unwrap_or_else(|err| panic!("split {split}: {err}"));
            let events = WxWireDecoder.feed(&xml).expect("decode stanza");
            let [WxWireReceiverFrameEvent::File(file)] = events.as_slice() else {
                panic!("split {split}: {events:?}")
            };
            assert_eq!(
                file.data.as_ref(),
                "\x01é雪🌧\r\r\n\x03".as_bytes(),
                "split {split}"
            );
        }
    }
}
