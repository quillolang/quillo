//! Native HTTP/3 server (QUIC + QPACK via `quinn`, `h3`, `h3-quinn`).

#[cfg(feature = "realtime")]
mod imp {
    use crate::h2srv::{run_direct, server_config_with_alpn, to_trailer_map, ActiveStreamGuard, DirectResult, Look, OutMsg, OutRx, Quiet};
    use crate::server::App;
    use bytes::{Buf, Bytes};
    use h3::error::Code;
    use h3::quic::{self, ConnectionErrorIncoming, StreamErrorIncoming, StreamId, WriteBuf};
    use std::cell::Cell;
    use std::future::Future;
    use std::net::SocketAddr;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicU16, Ordering};
    use std::sync::Arc;
    use std::task::{ready, Context, Poll};
    use tokio_rustls::rustls;

    thread_local! {
        static H3_CORK: Cell<bool> = const { Cell::new(false) };
    }

    struct H3CorkGuard(bool);
    impl H3CorkGuard {
        fn enter() -> Self {
            let prev = H3_CORK.with(|c| c.replace(true));
            Self(prev)
        }
    }
    impl Drop for H3CorkGuard {
        fn drop(&mut self) {
            H3_CORK.with(|c| c.set(self.0));
        }
    }

    type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send>>;

    /// Lightweight `h3::quic::Connection` over `quinn::Connection` that avoids `ReusableBoxFuture`
    /// allocations per stream and coalesces `HEADERS + DATA + FIN` into a single `quinn` write.
    struct FastH3Conn {
        conn: quinn::Connection,
        accept_bi: Option<BoxFut<Result<(quinn::SendStream, quinn::RecvStream), quinn::ConnectionError>>>,
        accept_uni: Option<BoxFut<Result<quinn::RecvStream, quinn::ConnectionError>>>,
        open_bi: Option<BoxFut<Result<(quinn::SendStream, quinn::RecvStream), quinn::ConnectionError>>>,
        open_uni: Option<BoxFut<Result<quinn::SendStream, quinn::ConnectionError>>>,
    }

    impl FastH3Conn {
        fn new(conn: quinn::Connection) -> Self {
            Self {
                conn,
                accept_bi: None,
                accept_uni: None,
                open_bi: None,
                open_uni: None,
            }
        }
    }

    /// Done once the client wants no more of a stream: true when it took the request back, false when
    /// the answer has all come there or the connection is lost.
    type Left = BoxFut<bool>;

    thread_local! {
        static ASKED: Cell<bool> = const { Cell::new(false) };
        static LEFT: Cell<Option<Left>> = const { Cell::new(None) };
    }

    /// `stream`'s `Left`. h3 keeps the QUIC stream to itself: asked for through the one call it
    /// passes on as it is, so that only a request that has to wait pays for it.
    fn leaving<T: h3::quic::BidiStream<Bytes>>(stream: &mut h3::server::RequestStream<T, Bytes>) -> Option<Left> {
        ASKED.with(|a| a.set(true));
        stream.stop_sending(Code::H3_NO_ERROR);
        ASKED.with(|a| a.set(false));
        LEFT.with(Cell::take)
    }

    struct FastOpenStreams {
        conn: quinn::Connection,
        open_bi: Option<BoxFut<Result<(quinn::SendStream, quinn::RecvStream), quinn::ConnectionError>>>,
        open_uni: Option<BoxFut<Result<quinn::SendStream, quinn::ConnectionError>>>,
    }

    impl Clone for FastOpenStreams {
        fn clone(&self) -> Self {
            Self {
                conn: self.conn.clone(),
                open_bi: None,
                open_uni: None,
            }
        }
    }

    struct FastRecvStream {
        stream: quinn::RecvStream,
    }

    struct FastSendStream<B: Buf> {
        stream: quinn::SendStream,
        writing: Option<WriteBuf<B>>,
        small: [u8; 512],
        small_len: usize,
        buf: Vec<u8>,
        pos: usize,
    }

    impl<B: Buf> FastSendStream<B> {
        fn new(stream: quinn::SendStream) -> Self {
            Self {
                stream,
                writing: None,
                small: [0u8; 512],
                small_len: 0,
                buf: Vec::new(),
                pos: 0,
            }
        }

        fn push_slice(&mut self, s: &[u8]) {
            if self.buf.is_empty() && self.small_len + s.len() <= self.small.len() {
                self.small[self.small_len..self.small_len + s.len()].copy_from_slice(s);
                self.small_len += s.len();
                return;
            }
            if self.small_len > 0 {
                self.buf.reserve(self.small_len + s.len());
                self.buf.extend_from_slice(&self.small[..self.small_len]);
                self.small_len = 0;
            }
            self.buf.extend_from_slice(s);
        }

        fn drain_writing(&mut self) {
            if let Some(mut wb) = self.writing.take() {
                while wb.has_remaining() {
                    let s = wb.chunk();
                    let n = s.len();
                    self.push_slice(s);
                    wb.advance(n);
                }
            }
        }

        fn poll_flush_buf(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
            if self.buf.is_empty() && self.small_len > 0 {
                while self.pos < self.small_len {
                    let n = ready!(Pin::new(&mut self.stream).poll_write(cx, &self.small[self.pos..self.small_len]))
                        .map_err(conv_write_err)?;
                    self.pos += n;
                }
                self.small_len = 0;
                self.pos = 0;
                return Poll::Ready(Ok(()));
            }
            while self.pos < self.buf.len() {
                let n = ready!(Pin::new(&mut self.stream).poll_write(cx, &self.buf[self.pos..]))
                    .map_err(conv_write_err)?;
                self.pos += n;
            }
            if !self.buf.is_empty() {
                self.buf.clear();
                self.pos = 0;
            }
            Poll::Ready(Ok(()))
        }
    }

    struct FastBidiStream<B: Buf> {
        send: FastSendStream<B>,
        recv: FastRecvStream,
    }

    fn conv_conn_err(e: quinn::ConnectionError) -> ConnectionErrorIncoming {
        match e {
            quinn::ConnectionError::ApplicationClosed(c) => ConnectionErrorIncoming::ApplicationClose {
                error_code: c.error_code.into(),
            },
            quinn::ConnectionError::TimedOut => ConnectionErrorIncoming::Timeout,
            other => ConnectionErrorIncoming::Undefined(Arc::new(other)),
        }
    }

    fn conv_read_err(e: quinn::ReadError) -> StreamErrorIncoming {
        match e {
            quinn::ReadError::Reset(v) => StreamErrorIncoming::StreamTerminated {
                error_code: v.into_inner(),
            },
            quinn::ReadError::ConnectionLost(c) => StreamErrorIncoming::ConnectionErrorIncoming {
                connection_error: conv_conn_err(c),
            },
            other => StreamErrorIncoming::Unknown(Box::new(other)),
        }
    }

    fn conv_write_err(e: quinn::WriteError) -> StreamErrorIncoming {
        match e {
            quinn::WriteError::Stopped(v) => StreamErrorIncoming::StreamTerminated {
                error_code: v.into_inner(),
            },
            quinn::WriteError::ConnectionLost(c) => StreamErrorIncoming::ConnectionErrorIncoming {
                connection_error: conv_conn_err(c),
            },
            other => StreamErrorIncoming::Unknown(Box::new(other)),
        }
    }

    impl<B: Buf> quic::OpenStreams<B> for FastH3Conn {
        type BidiStream = FastBidiStream<B>;
        type SendStream = FastSendStream<B>;

        fn poll_open_bidi(&mut self, cx: &mut Context<'_>) -> Poll<Result<Self::BidiStream, StreamErrorIncoming>> {
            let fut = self.open_bi.get_or_insert_with(|| {
                let c = self.conn.clone();
                Box::pin(async move { c.open_bi().await })
            });
            let res = ready!(fut.as_mut().poll(cx));
            self.open_bi = None;
            let (send, recv) = res.map_err(|e| StreamErrorIncoming::ConnectionErrorIncoming {
                connection_error: conv_conn_err(e),
            })?;
            Poll::Ready(Ok(FastBidiStream {
                send: FastSendStream::new(send),
                recv: FastRecvStream { stream: recv },
            }))
        }

        fn poll_open_send(&mut self, cx: &mut Context<'_>) -> Poll<Result<Self::SendStream, StreamErrorIncoming>> {
            let fut = self.open_uni.get_or_insert_with(|| {
                let c = self.conn.clone();
                Box::pin(async move { c.open_uni().await })
            });
            let res = ready!(fut.as_mut().poll(cx));
            self.open_uni = None;
            let send = res.map_err(|e| StreamErrorIncoming::ConnectionErrorIncoming {
                connection_error: conv_conn_err(e),
            })?;
            Poll::Ready(Ok(FastSendStream::new(send)))
        }

        fn close(&mut self, code: Code, reason: &[u8]) {
            self.conn.close(quinn::VarInt::from_u64(code.value()).unwrap_or(quinn::VarInt::MAX), reason);
        }
    }

    impl<B: Buf> quic::OpenStreams<B> for FastOpenStreams {
        type BidiStream = FastBidiStream<B>;
        type SendStream = FastSendStream<B>;

        fn poll_open_bidi(&mut self, cx: &mut Context<'_>) -> Poll<Result<Self::BidiStream, StreamErrorIncoming>> {
            let fut = self.open_bi.get_or_insert_with(|| {
                let c = self.conn.clone();
                Box::pin(async move { c.open_bi().await })
            });
            let res = ready!(fut.as_mut().poll(cx));
            self.open_bi = None;
            let (send, recv) = res.map_err(|e| StreamErrorIncoming::ConnectionErrorIncoming {
                connection_error: conv_conn_err(e),
            })?;
            Poll::Ready(Ok(FastBidiStream {
                send: FastSendStream::new(send),
                recv: FastRecvStream { stream: recv },
            }))
        }

        fn poll_open_send(&mut self, cx: &mut Context<'_>) -> Poll<Result<Self::SendStream, StreamErrorIncoming>> {
            let fut = self.open_uni.get_or_insert_with(|| {
                let c = self.conn.clone();
                Box::pin(async move { c.open_uni().await })
            });
            let res = ready!(fut.as_mut().poll(cx));
            self.open_uni = None;
            let send = res.map_err(|e| StreamErrorIncoming::ConnectionErrorIncoming {
                connection_error: conv_conn_err(e),
            })?;
            Poll::Ready(Ok(FastSendStream::new(send)))
        }

        fn close(&mut self, code: Code, reason: &[u8]) {
            self.conn.close(quinn::VarInt::from_u64(code.value()).unwrap_or(quinn::VarInt::MAX), reason);
        }
    }

    impl<B: Buf> quic::Connection<B> for FastH3Conn {
        type RecvStream = FastRecvStream;
        type OpenStreams = FastOpenStreams;

        fn poll_accept_recv(&mut self, cx: &mut Context<'_>) -> Poll<Result<Self::RecvStream, ConnectionErrorIncoming>> {
            let fut = self.accept_uni.get_or_insert_with(|| {
                let c = self.conn.clone();
                Box::pin(async move { c.accept_uni().await })
            });
            let res = ready!(fut.as_mut().poll(cx));
            self.accept_uni = None;
            let recv = res.map_err(conv_conn_err)?;
            Poll::Ready(Ok(FastRecvStream { stream: recv }))
        }

        fn poll_accept_bidi(&mut self, cx: &mut Context<'_>) -> Poll<Result<Self::BidiStream, ConnectionErrorIncoming>> {
            let fut = self.accept_bi.get_or_insert_with(|| {
                let c = self.conn.clone();
                Box::pin(async move { c.accept_bi().await })
            });
            let res = ready!(fut.as_mut().poll(cx));
            self.accept_bi = None;
            let (send, recv) = res.map_err(conv_conn_err)?;
            Poll::Ready(Ok(FastBidiStream {
                send: FastSendStream::new(send),
                recv: FastRecvStream { stream: recv },
            }))
        }

        fn opener(&self) -> Self::OpenStreams {
            FastOpenStreams {
                conn: self.conn.clone(),
                open_bi: None,
                open_uni: None,
            }
        }
    }

    impl quic::RecvStream for FastRecvStream {
        type Buf = Bytes;

        fn poll_data(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<Self::Buf>, StreamErrorIncoming>> {
            let mut scratch = [std::mem::MaybeUninit::<u8>::uninit(); 4096];
            let mut rb = tokio::io::ReadBuf::uninit(&mut scratch);
            ready!(self.stream.poll_read_buf(cx, &mut rb)).map_err(conv_read_err)?;
            let n = rb.filled().len();
            if n == 0 {
                Poll::Ready(Ok(None))
            } else {
                Poll::Ready(Ok(Some(Bytes::copy_from_slice(rb.filled()))))
            }
        }

        fn stop_sending(&mut self, error_code: u64) {
            let _ = self.stream.stop(quinn::VarInt::from_u64(error_code).unwrap_or(quinn::VarInt::MAX));
        }

        fn recv_id(&self) -> StreamId {
            let num: u64 = self.stream.id().into();
            num.try_into().expect("invalid stream id")
        }
    }

    /// A request let go before its end was read (answered already, or too large) is stopped with
    /// H3_NO_ERROR: quinn's own stop says 0, which is no HTTP/3 code (RFC 9114, 4.1 and 8.1;
    /// FEEDBACK142.md, Q-2302; branch h3-stop). A request that has all come is told nothing, and a
    /// code given before stays.
    impl Drop for FastRecvStream {
        fn drop(&mut self) {
            let _ = self.stream.stop(quinn::VarInt::from_u32(Code::H3_NO_ERROR.value() as u32));
        }
    }

    impl<B: Buf> quic::SendStream<B> for FastSendStream<B> {
        fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
            self.drain_writing();
            if H3_CORK.with(|c| c.get()) && self.buf.len() < 32 * 1024 {
                return Poll::Ready(Ok(()));
            }
            self.poll_flush_buf(cx)
        }

        fn send_data<T: Into<WriteBuf<B>>>(&mut self, data: T) -> Result<(), StreamErrorIncoming> {
            if self.writing.is_some() {
                return Err(StreamErrorIncoming::ConnectionErrorIncoming {
                    connection_error: quic::ConnectionErrorIncoming::Undefined(Arc::new(std::io::Error::new(
                        std::io::ErrorKind::Other,
                        "send_data called before ready",
                    ))),
                });
            }
            self.writing = Some(data.into());
            Ok(())
        }

        fn poll_finish(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
            self.drain_writing();
            ready!(self.poll_flush_buf(cx))?;
            Poll::Ready(
                self.stream
                    .finish()
                    .map_err(|e| StreamErrorIncoming::Unknown(Box::new(e))),
            )
        }

        fn reset(&mut self, reset_code: u64) {
            self.writing = None;
            self.buf.clear();
            self.small_len = 0;
            self.pos = 0;
            let _ = self.stream.reset(quinn::VarInt::from_u64(reset_code).unwrap_or(quinn::VarInt::MAX));
        }

        fn send_id(&self) -> StreamId {
            let num: u64 = self.stream.id().into();
            num.try_into().expect("invalid stream id")
        }
    }

    impl<B: Buf> quic::SendStreamUnframed<B> for FastSendStream<B> {
        fn poll_send<D: Buf>(&mut self, cx: &mut Context<'_>, buf: &mut D) -> Poll<Result<usize, StreamErrorIncoming>> {
            let n = ready!(Pin::new(&mut self.stream).poll_write(cx, buf.chunk())).map_err(conv_write_err)?;
            buf.advance(n);
            Poll::Ready(Ok(n))
        }
    }

    impl<B: Buf> quic::BidiStream<B> for FastBidiStream<B> {
        type SendStream = FastSendStream<B>;
        type RecvStream = FastRecvStream;

        fn split(self) -> (Self::SendStream, Self::RecvStream) {
            (self.send, self.recv)
        }
    }

    impl<B: Buf> quic::RecvStream for FastBidiStream<B> {
        type Buf = Bytes;

        fn poll_data(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<Self::Buf>, StreamErrorIncoming>> {
            self.recv.poll_data(cx)
        }

        fn stop_sending(&mut self, error_code: u64) {
            if ASKED.with(|a| a.replace(false)) {
                let stopped = self.send.stream.stopped();
                LEFT.with(|l| l.set(Some(Box::pin(async move { matches!(stopped.await, Ok(Some(_))) }))));
                return;
            }
            self.recv.stop_sending(error_code);
        }

        fn recv_id(&self) -> StreamId {
            self.recv.recv_id()
        }
    }

    impl<B: Buf> quic::SendStream<B> for FastBidiStream<B> {
        fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
            self.send.poll_ready(cx)
        }

        fn send_data<T: Into<WriteBuf<B>>>(&mut self, data: T) -> Result<(), StreamErrorIncoming> {
            self.send.send_data(data)
        }

        fn poll_finish(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), StreamErrorIncoming>> {
            self.send.poll_finish(cx)
        }

        fn reset(&mut self, reset_code: u64) {
            self.send.reset(reset_code);
        }

        fn send_id(&self) -> StreamId {
            self.send.send_id()
        }
    }

    impl<B: Buf> quic::SendStreamUnframed<B> for FastBidiStream<B> {
        fn poll_send<D: Buf>(&mut self, cx: &mut Context<'_>, buf: &mut D) -> Poll<Result<usize, StreamErrorIncoming>> {
            self.send.poll_send(cx, buf)
        }
    }

    static H3_PORT: AtomicU16 = AtomicU16::new(0);

    pub(crate) fn port() -> u16 {
        H3_PORT.load(Ordering::Relaxed)
    }

    /// Starts the HTTP/3 QUIC listener on `addr` using `cert_key` (ALPN `h3`).
    pub(crate) fn start(
        addr: SocketAddr,
        cert_key: &Arc<rustls::sign::CertifiedKey>,
        apps: Vec<Arc<App>>,
    ) -> Result<u16, String> {
        if apps.is_empty() {
            return Err("HTTP/3: no app instances".into());
        }
        let tls = server_config_with_alpn(cert_key, &[b"h3"])?;
        let quic_tls = quinn::crypto::rustls::QuicServerConfig::try_from(tls)
            .map_err(|e| format!("HTTP/3 TLS setup failed: {}", e))?;
        let mut srv_cfg = quinn::ServerConfig::with_crypto(Arc::new(quic_tls));
        let mut transport = quinn::TransportConfig::default();
        transport.keep_alive_interval(Some(std::time::Duration::from_secs(5)));
        transport.max_idle_timeout(Some(std::time::Duration::from_secs(30).try_into().unwrap()));
        // 128 streams, as HTTP/2's: 1,024 each read a body whole (FEEDBACK110.md, Q-1732; branch
        // feedback110).
        transport.max_concurrent_bidi_streams(128u32.into());
        transport.max_concurrent_uni_streams(64u32.into());
        transport.stream_receive_window((512 * 1024u32).into());
        transport.receive_window((4 * 1024 * 1024u32).into());
        transport.send_window(4 * 1024 * 1024);
        transport.initial_rtt(std::time::Duration::from_millis(2));
        transport.mtu_discovery_config(None);
        transport.send_fairness(false);
        let mut cc = quinn::congestion::CubicConfig::default();
        cc.initial_window(256 * 1024);
        transport.congestion_controller_factory(Arc::new(cc));
        srv_cfg.transport_config(Arc::new(transport));

        let apps = Arc::new(apps);
        let (init_tx, init_rx) = std::sync::mpsc::sync_channel::<Result<u16, String>>(1);
        std::thread::Builder::new()
            .name("quillo-h3-io".into())
            .spawn(move || {
                let h3_rt = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .thread_name("quillo-h3-w")
                    .enable_all()
                    .build()
                {
                    Ok(r) => r,
                    Err(e) => {
                        let _ = init_tx.send(Err(format!("HTTP/3 runtime failed: {}", e)));
                        return;
                    }
                };
                h3_rt.block_on(async move {
                    let mut bound_addrs = vec![addr];
                    if addr.ip() == std::net::IpAddr::from(std::net::Ipv4Addr::LOCALHOST) && addr.port() != 0 {
                        bound_addrs.push(SocketAddr::new(std::net::Ipv6Addr::LOCALHOST.into(), addr.port()));
                    }
                    let mut endpoints = Vec::new();
                    for (idx, at) in bound_addrs.into_iter().enumerate() {
                        let udp_sock = match std::net::UdpSocket::bind(at) {
                            Ok(s) => s,
                            Err(e) if idx == 0 => {
                                let _ = init_tx.send(Err(format!("cannot listen for HTTP/3 on UDP {}: {}", at, e)));
                                return;
                            }
                            Err(_) => continue,
                        };
                        #[cfg(unix)]
                        {
                            use std::os::fd::AsRawFd;
                            let size: libc::c_int = 4 << 20;
                            for opt in [libc::SO_RCVBUF, libc::SO_SNDBUF] {
                                for want in [size, size / 2, size / 4] {
                                    let ok = unsafe {
                                        libc::setsockopt(
                                            udp_sock.as_raw_fd(),
                                            libc::SOL_SOCKET,
                                            opt,
                                            &want as *const libc::c_int as *const libc::c_void,
                                            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                                        )
                                    };
                                    if ok == 0 {
                                        break;
                                    }
                                }
                            }
                        }
                        let Some(runtime) = quinn::default_runtime() else {
                            let _ = init_tx.send(Err("HTTP/3: no async runtime".to_string()));
                            return;
                        };
                        let endpoint = match quinn::Endpoint::new(Default::default(), Some(srv_cfg.clone()), udp_sock, runtime) {
                            Ok(e) => e,
                            Err(e) if idx == 0 => {
                                let _ = init_tx.send(Err(format!("cannot listen for HTTP/3 on UDP {}: {}", at, e)));
                                return;
                            }
                            Err(_) => continue,
                        };
                        endpoints.push(endpoint);
                    }
                    let Some(first) = endpoints.first() else {
                        let _ = init_tx.send(Err(format!("cannot listen for HTTP/3 on UDP {}", addr)));
                        return;
                    };
                    let bound_port = first.local_addr().map_or(addr.port(), |a| a.port());
                    H3_PORT.store(bound_port, Ordering::Relaxed);
                    eprintln!("quillo: HTTP/3 (QUIC) on UDP port {}", bound_port);
                    let _ = init_tx.send(Ok(bound_port));

                    let mut tasks = Vec::with_capacity(endpoints.len());
                    for endpoint in endpoints {
                        let apps = apps.clone();
                        tasks.push(tokio::spawn(async move {
                            serve_h3_endpoint(endpoint, apps).await;
                        }));
                    }
                    for t in tasks {
                        let _ = t.await;
                    }
                    H3_PORT.store(0, Ordering::Relaxed);
                });
            })
            .map_err(|e| format!("cannot start HTTP/3 thread: {}", e))?;
        init_rx.recv().unwrap_or_else(|_| Err("HTTP/3 listener failed to start".into()))
    }

    /// Most streams of one connection whose bodies wait for room in --max-bodies: each may hold its
    /// window (512 KB) of the connection's (4 MB) unread, and seven leave room for the streams let
    /// in (FEEDBACK110.md, Q-1732; branch feedback110).
    const H3_WAITING: usize = 7;

    async fn serve_h3_endpoint(endpoint: quinn::Endpoint, apps: Arc<Vec<Arc<App>>>) {
        let stop = crate::httpd::stop_notice().notified();
        tokio::pin!(stop);
        loop {
            let incoming = tokio::select! {
                biased;
                // The requests being answered are answered first (`h2srv::owed`), as over HTTP/1.1:
                // they were cut off (FEEDBACK143.md, Q-2308; branch h2-waits).
                _ = &mut stop => {
                    endpoint.set_server_config(None);
                    while crate::h2srv::owed() > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                    endpoint.close(0x100u32.into(), b"shutting down");
                    break;
                }
                inc = endpoint.accept() => inc,
            };
            let Some(incoming) = incoming else { break };
            let apps = apps.clone();
            tokio::spawn(async move {
                let Ok(Ok(conn)) = tokio::time::timeout(std::time::Duration::from_secs(10), incoming).await else { return };
                // Held to the limits for as long as it lasts, as HTTP/1 and HTTP/2 are; past them
                // closed as it comes. Once its handshake is done, when its address is proven: a
                // QUIC Initial's can be made up, and places taken before it would let made-up
                // addresses fill them, and keep out every visitor. Unheld, 20 of 20 got in under
                // `--max-connections 4` (FEEDBACK110.md, Q-1732; branch feedback110).
                let Some(_held) = crate::httpd::hold(&conn.remote_address()) else {
                    conn.close(0x107u32.into(), b"too many connections");
                    return;
                };
                crate::metrics::tls_handshake(crate::server::TLS_QUIC);
                let peer_ip: Arc<str> = Arc::from(conn.remote_address().ip().to_string());
                let h3_conn = FastH3Conn::new(conn);
                let mut builder = h3::server::builder();
                builder.max_field_section_size(64 * 1024).send_grease(false);
                let Ok(mut server_conn) = builder.build(h3_conn).await else { return };
                let stop_conn = crate::httpd::stop_notice().notified();
                tokio::pin!(stop_conn);
                // Its streams whose bodies wait for room in --max-bodies (see `handle_h3_stream`).
                let waiting = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                // Closed once it has had nothing to answer for `idle`, as one over HTTP/1.1 or
                // HTTP/2 is: the pings that keep it open in QUIC are the server's own, so its
                // idle time there never came (FEEDBACK143.md, Q-2307; branch h2-waits).
                let active = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                let idle = crate::httpd::idle();
                let mut quiet = Quiet::default();
                let mut stopped = false;
                let look = tokio::time::sleep(idle);
                tokio::pin!(look);
                loop {
                    let accepted = tokio::select! {
                        biased;
                        // Told, and gone on with until its answers are sent; the endpoint's stop
                        // closes it then.
                        _ = &mut stop_conn, if !stopped => {
                            stopped = true;
                            let _ = server_conn.shutdown(0).await;
                            continue;
                        }
                        res = server_conn.accept() => res,
                        _ = &mut look => {
                            let now = tokio::time::Instant::now();
                            match quiet.look(active.load(Ordering::Relaxed)) {
                                Look::Busy => look.as_mut().reset(now + idle),
                                Look::Idle => {
                                    let _ = server_conn.shutdown(0).await;
                                    look.as_mut().reset(now + std::time::Duration::from_secs(1));
                                }
                                Look::Over => break,
                            }
                            continue;
                        }
                    };
                    match accepted {
                        Ok(Some(resolver)) => {
                            quiet.came();
                            let guard = ActiveStreamGuard::new(&active);
                            let apps = apps.clone();
                            let peer_ip = peer_ip.clone();
                            let waiting = waiting.clone();
                            // Most often it has come whole: read here, not in the task, of which each
                            // byte is copied as it starts, and with no timer made.
                            let mut head = Box::pin(resolver.resolve_request());
                            match std::future::poll_fn(|cx| Poll::Ready(head.as_mut().poll(cx))).await {
                                Poll::Ready(Ok((req, stream))) => {
                                    tokio::spawn(handle_h3_stream(req, Box::new(stream), apps, 0, peer_ip, waiting, guard));
                                }
                                Poll::Ready(Err(_)) => {}
                                // It has as long to come as HTTP/1.1's: with no limit, 128 half ones
                                // kept a connection's streams for good (FEEDBACK143.md, Q-2307;
                                // branch h2-waits).
                                Poll::Pending => {
                                    tokio::spawn(async move {
                                        let Ok(Ok((req, stream))) = tokio::time::timeout(crate::httpd::SLOW, head).await else { return };
                                        handle_h3_stream(req, Box::new(stream), apps, 0, peer_ip, waiting, guard).await;
                                    });
                                }
                            }
                        }
                        Ok(None) | Err(_) => break,
                    }
                }
            });
        }
    }

    async fn handle_h3_stream<T>(
        request: http::Request<()>,
        mut stream: Box<h3::server::RequestStream<T, Bytes>>,
        apps: Arc<Vec<Arc<App>>>,
        start: usize,
        peer_ip: Arc<str>,
        waiting: Arc<std::sync::atomic::AtomicUsize>,
        active: ActiveStreamGuard,
    ) where
        T: h3::quic::BidiStream<Bytes> + Send + 'static,
        T::RecvStream: Send,
        T::SendStream: Send,
    {
        let (parts, _) = request.into_parts();
        let (method, url, mut hs, has_ce) = match crate::h2srv::normalize_h2_h3_request(&parts) {
            Ok(v) => v,
            Err((status, msg)) => {
                let _ = send_simple(&mut stream, status, &format!("{}\n", msg)).await;
                return;
            }
        };
        let max_body = apps[start % apps.len()].max_body;
        let mut body = Vec::new();
        let may_have_body = !matches!(parts.method, http::Method::GET | http::Method::HEAD)
            || parts.headers.contains_key(http::header::CONTENT_LENGTH);
        // Its size set aside of --max-bodies before any of it is read, until the request ends, as
        // HTTP/2's: unread meanwhile, so the client is given no more room to send. One connection
        // held 679 MB under --max-memory 64MB (FEEDBACK110.md, Q-1732; the user's decision A;
        // branch feedback110).
        let mut held = if may_have_body {
            let n = crate::httpd::body_set_aside(&hs, max_body);
            match crate::httpd::take_body(n, &peer_ip, false) {
                Some(h) => h,
                None => {
                    use std::sync::atomic::Ordering::SeqCst;
                    // As HTTP/2's (`h2srv::H2_WAITING`): a waiting stream's window (512 KB) stays
                    // unread in the connection's (4 MB); past H3_WAITING of them the streams let in
                    // would be sent nothing more. One more is refused as not taken
                    // (H3_REQUEST_REJECTED), which a client may send again.
                    if waiting.fetch_add(1, SeqCst) >= H3_WAITING {
                        waiting.fetch_sub(1, SeqCst);
                        stream.stop_sending(h3::error::Code::H3_REQUEST_REJECTED);
                        stream.stop_stream(h3::error::Code::H3_REQUEST_REJECTED);
                        return;
                    }
                    let h = crate::httpd::wait_body(n, &peer_ip).await;
                    waiting.fetch_sub(1, SeqCst);
                    h
                }
            }
        } else {
            crate::httpd::BodyHeld::none()
        };
        if may_have_body {
            let slow = std::time::Duration::from_secs(30);
            let body_started = std::time::Instant::now();
            loop {
                match tokio::time::timeout(slow, stream.recv_data()).await {
                    Ok(Ok(Some(mut chunk))) => {
                        let n = chunk.remaining();
                        if body.len().saturating_add(n) > max_body {
                            // The limit as it was set, in the log; the client is told as before
                            // (FEEDBACK108.md, Q-1685, and its review; branch feedback107-109).
                            crate::httpd::log_refused_stream(&method, &url, "HTTP/3.0", 413, &crate::httpd::body_over(None, max_body, ""));
                            let _ = send_simple(&mut stream, 413, "request body too large\n").await;
                            return;
                        }
                        while chunk.has_remaining() {
                            let slice = chunk.chunk();
                            body.extend_from_slice(slice);
                            let len = slice.len();
                            chunk.advance(len);
                        }
                        let elapsed = body_started.elapsed();
                        if elapsed > slow && body.len() < (elapsed.as_secs_f64() * 1024.0) as usize {
                            let _ = send_simple(&mut stream, 408, "request took too long\n").await;
                            return;
                        }
                    }
                    Ok(Ok(None)) | Ok(Err(_)) => break,
                    Err(_) => {
                        let _ = send_simple(&mut stream, 408, "request took too long\n").await;
                        return;
                    }
                }
            }
            held.fit(body.len());
        }
        let body = if body.is_empty() || !has_ce {
            body
        } else {
            match crate::httpd::decode_gzip_body(&mut hs, body, max_body) {
                Ok(b) => b,
                Err((status, msg)) => {
                    if msg == crate::httpd::DECOMPRESSED_TOO_LARGE {
                        crate::httpd::log_refused_stream(&method, &url, "HTTP/3.0", status, &crate::httpd::body_over(None, max_body, " once decompressed"));
                    }
                    let _ = send_simple(&mut stream, status, &format!("{}\n", msg)).await;
                    return;
                }
            }
        };
        let req = crate::httpd::finish_request(method, url, hs, body, &peer_ip, "HTTP/3.0", Some(crate::server::TLS_QUIC));
        let direct = run_direct(
            &apps,
            start,
            req,
            (stream, None::<Left>, active),
            |(mut stream, _, mut active), rx| {
                tokio::spawn(async move {
                    let mut left = leaving(&mut stream);
                    pump_h3_stream(&mut stream, rx, &mut left, &mut active).await;
                    all_come(left).await;
                });
            },
            |(stream, left, _), cx| {
                if left.is_none() {
                    *left = leaving(stream);
                }
                let gone = match left {
                    Some(f) => ready!(f.as_mut().poll(cx)),
                    None => return Poll::Pending,
                };
                // Said once: it may be asked again on an event loop.
                *left = Some(Box::pin(std::future::pending()));
                Poll::Ready(gone)
            },
        )
        .await;
        match direct {
            Some(DirectResult::Complete { stream: (mut stream, _, _active), msg: OutMsg::Complete { status, headers, body, trailers } }) => {
                let Some(h3_resp) = build_h3_response(status, headers) else {
                    let _ = send_simple(&mut stream, 500, "invalid headers\n").await;
                    return;
                };
                let use_cork = body.len() < 16 * 1024;
                if use_cork {
                    let _ = tokio::task::unconstrained(async {
                        let _cork = H3CorkGuard::enter();
                        if stream.send_response(h3_resp).await.is_err() {
                            return;
                        }
                        if !body.is_empty() && stream.send_data(body).await.is_err() {
                            return;
                        }
                        if !trailers.is_empty() && stream.send_trailers(to_trailer_map(trailers)).await.is_err() {
                            return;
                        }
                        let _ = stream.finish().await;
                    })
                    .await;
                    // The endpoint is closed once this has ended: with it sent.
                    if crate::httpd::stopping() {
                        let left = leaving(&mut stream);
                        all_come(left).await;
                    }
                } else {
                    if stream.send_response(h3_resp).await.is_err() {
                        return;
                    }
                    if !send_body(&mut stream, body).await {
                        return;
                    }
                    if !trailers.is_empty() && stream.send_trailers(to_trailer_map(trailers)).await.is_err() {
                        return;
                    }
                    let _ = stream.finish().await;
                    let left = leaving(&mut stream);
                    all_come(left).await;
                }
            }
            Some(DirectResult::Complete { stream: (mut stream, ..), msg: OutMsg::Abort }) => {
                stream.stop_stream(h3::error::Code::H3_INTERNAL_ERROR);
            }
            Some(DirectResult::Complete { stream: (mut stream, ..), .. }) => {
                let _ = send_simple(&mut stream, 500, "internal error\n").await;
            }
            Some(DirectResult::Streamed) | None => {}
        }
    }

    fn build_h3_response(status: u16, headers: Vec<(String, String)>) -> Option<http::Response<()>> {
        let code = http::StatusCode::from_u16(status).ok()?;
        let mut resp = http::Response::new(());
        *resp.status_mut() = code;
        let map = resp.headers_mut();
        map.reserve(headers.len());
        for (k, v) in headers {
            let name = http::HeaderName::from_lowercase(k.as_bytes()).ok()?;
            let val = http::HeaderValue::from_maybe_shared(Bytes::from(v)).ok()?;
            map.insert(name, val);
        }
        Some(resp)
    }

    /// A body sent a piece at a time, each within `SLOW`: false, its stream cut off, when the client
    /// takes under about 1 KB a second, as slow as an upload may be. HTTP/3's had no limit
    /// (FEEDBACK143.md, Q-2304; branch h2-waits).
    async fn send_body<T>(stream: &mut h3::server::RequestStream<T, Bytes>, mut body: Bytes) -> bool
    where
        T: h3::quic::BidiStream<Bytes>,
    {
        while !body.is_empty() {
            let piece = body.split_to(body.len().min(32 << 10));
            match tokio::time::timeout(crate::httpd::SLOW, tokio::task::unconstrained(stream.send_data(piece))).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => return false,
                Err(_) => {
                    stream.stop_stream(h3::error::Code::H3_REQUEST_CANCELLED);
                    return false;
                }
            }
        }
        true
    }

    /// Waits until the client has all of an answer, some of which is still to be sent as it is
    /// finished: a connection counted idle meanwhile was closed with it unsent. Five minutes at
    /// most, for a client that takes nothing (FEEDBACK143.md, Q-2307; branch h2-waits).
    async fn all_come(left: Option<Left>) {
        if let Some(left) = left {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(300), left).await;
        }
    }

    /// `left` is None where the stream was cut off: nothing of it is left to come.
    async fn pump_h3_stream<T>(
        stream: &mut h3::server::RequestStream<T, Bytes>,
        mut rx: OutRx,
        left: &mut Option<Left>,
        active: &mut ActiveStreamGuard,
    ) where
        T: h3::quic::BidiStream<Bytes> + Send + 'static,
        T::RecvStream: Send,
        T::SendStream: Send,
    {
        let mut first = rx.recv().await;
        if let Some(OutMsg::Waits) = first {
            active.owe(false);
            first = tokio::select! {
                m = rx.recv() => m,
                _ = async { left.as_mut().expect("asked").await }, if left.is_some() => {
                    *left = None;
                    return;
                }
                _ = crate::h2srv::stopped() => {
                    *left = None;
                    return;
                }
            };
            active.owe(true);
        }
        match first {
            Some(OutMsg::Complete { status, headers, body, trailers }) => {
                let Some(h3_resp) = build_h3_response(status, headers) else {
                    let _ = send_simple(stream, 500, "invalid headers\n").await;
                    return;
                };
                if stream.send_response(h3_resp).await.is_err() {
                    return;
                }
                if !send_body(stream, body).await {
                    *left = None;
                    return;
                }
                if !trailers.is_empty() {
                    let _ = stream.send_trailers(to_trailer_map(trailers)).await;
                }
                let _ = stream.finish().await;
            }
            Some(OutMsg::Head { status, headers, end }) => {
                let Some(h3_resp) = build_h3_response(status, headers) else {
                    let _ = send_simple(stream, 500, "invalid headers\n").await;
                    return;
                };
                if end {
                    let _ = tokio::task::unconstrained(async move {
                        if stream.send_response(h3_resp).await.is_ok() {
                            let _ = stream.finish().await;
                        }
                    })
                    .await;
                    return;
                }
                let mut queued_buf: Vec<u8> = Vec::new();
                let mut queued_trailers: Option<Vec<(String, String)>> = None;
                let mut queued_aborted = false;
                let mut queued_done = false;
                loop {
                    match rx.try_recv() {
                        Ok(OutMsg::Data(more)) => {
                            if !more.is_empty() {
                                queued_buf.extend_from_slice(&more);
                            }
                        }
                        Ok(OutMsg::Trailers(ts)) => {
                            queued_trailers = Some(ts);
                            queued_done = true;
                            break;
                        }
                        Ok(OutMsg::Abort) => {
                            queued_aborted = true;
                            break;
                        }
                        Ok(_) => {}
                        Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                            queued_done = true;
                            break;
                        }
                        Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                    }
                }
                if queued_aborted {
                    if !queued_buf.is_empty() && tokio::task::unconstrained(stream.send_response(h3_resp)).await.is_ok() {
                        let _ = tokio::task::unconstrained(stream.send_data(Bytes::from(queued_buf))).await;
                    }
                    *left = None;
                    stream.stop_stream(h3::error::Code::H3_INTERNAL_ERROR);
                    return;
                }
                if queued_done {
                    let _ = tokio::task::unconstrained(async move {
                        let _cork = H3CorkGuard::enter();
                        if stream.send_response(h3_resp).await.is_err() {
                            return;
                        }
                        if !queued_buf.is_empty() && stream.send_data(Bytes::from(queued_buf)).await.is_err() {
                            return;
                        }
                        if let Some(ts) = queued_trailers {
                            let _ = stream.send_trailers(to_trailer_map(ts)).await;
                        }
                        let _ = stream.finish().await;
                    })
                    .await;
                    return;
                }
                if tokio::task::unconstrained(stream.send_response(h3_resp)).await.is_err() {
                    return;
                }
                if !send_body(stream, Bytes::from(queued_buf)).await {
                    *left = None;
                    return;
                }
                loop {
                    // A client that goes while nothing is sent is seen at once, as over HTTP/2.
                    let next = tokio::select! {
                        biased;
                        next = rx.recv() => next,
                        _ = async { left.as_mut().expect("asked").await }, if left.is_some() => {
                            *left = None;
                            return;
                        }
                    };
                    let Some(msg) = next else { break };
                    match msg {
                        OutMsg::Abort => {
                            *left = None;
                            stream.stop_stream(h3::error::Code::H3_INTERNAL_ERROR);
                            return;
                        }
                        OutMsg::Data(bytes) => {
                            let mut buf: Vec<u8> = Vec::from(bytes);
                            buf.reserve(rx.waiting().min(64 << 10));
                            let mut pending_trailers = None;
                            let mut aborted = false;
                            let mut disconnected = false;
                            while buf.len() < 64 * 1024 {
                                match rx.try_recv() {
                                    Ok(OutMsg::Data(more)) => {
                                        if !more.is_empty() {
                                            buf.extend_from_slice(&more);
                                        }
                                    }
                                    Ok(OutMsg::Trailers(ts)) => {
                                        pending_trailers = Some(ts);
                                        break;
                                    }
                                    Ok(OutMsg::Abort) => {
                                        aborted = true;
                                        break;
                                    }
                                    Ok(_) => {}
                                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                                        disconnected = true;
                                        break;
                                    }
                                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                                }
                            }
                            if aborted {
                                if !buf.is_empty() {
                                    let _ = tokio::task::unconstrained(stream.send_data(Bytes::from(buf))).await;
                                }
                                *left = None;
                                stream.stop_stream(h3::error::Code::H3_INTERNAL_ERROR);
                                return;
                            }
                            if !send_body(stream, Bytes::from(buf)).await {
                                *left = None;
                                return;
                            }
                            if let Some(ts) = pending_trailers {
                                let _ = tokio::task::unconstrained(async {
                                    let _ = stream.send_trailers(to_trailer_map(ts)).await;
                                    let _ = stream.finish().await;
                                })
                                .await;
                                return;
                            }
                            if disconnected {
                                break;
                            }
                        }
                        OutMsg::Trailers(ts) => {
                            let _ = tokio::task::unconstrained(async {
                                let _ = stream.send_trailers(to_trailer_map(ts)).await;
                                let _ = stream.finish().await;
                            })
                            .await;
                            return;
                        }
                        OutMsg::Head { .. } | OutMsg::Complete { .. } | OutMsg::Waits => {}
                    }
                }
                let _ = tokio::task::unconstrained(stream.finish()).await;
            }
            Some(OutMsg::Abort) => {
                *left = None;
                stream.stop_stream(h3::error::Code::H3_INTERNAL_ERROR);
            }
            _ => {
                let _ = send_simple(stream, 500, "internal error\n").await;
            }
        }
    }

    async fn send_simple<T>(
        stream: &mut h3::server::RequestStream<T, Bytes>,
        status: u16,
        body: &str,
    ) -> Result<(), h3::error::StreamError>
    where
        T: h3::quic::BidiStream<Bytes>,
    {
        let resp = http::Response::builder()
            .status(status)
            .header("content-type", "text/plain; charset=utf-8")
            .header("content-length", body.len().to_string())
            .body(())
            .unwrap();
        stream.send_response(resp).await?;
        if !body.is_empty() {
            stream.send_data(Bytes::copy_from_slice(body.as_bytes())).await?;
        }
        stream.finish().await
    }
}

#[cfg(feature = "realtime")]
pub(crate) use imp::{port, start};

#[cfg(not(feature = "realtime"))]
pub(crate) fn port() -> u16 {
    0
}
