use crate::application::schedule::{AcquireError, PrefillGate};
use crate::application::stream::{self, Output, RequestLoad};
use crate::domains::{
    idle::Phase,
    prefix::{PrefixCache, compute_hash},
    telemetry::Counters,
};
use crate::infrastructure::metrics::Shared;
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Bytes, Frame, Incoming};
use hyper::client::conn::http1 as client;
use hyper::server::conn::http1 as server;
use hyper::{Method, Request, Response, StatusCode, header, service};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::collections::hash_map::RandomState;
use std::convert::Infallible;
use std::hash::BuildHasher;
use std::io;
use std::net::Ipv4Addr;
use std::pin::Pin;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::task::{Context, Poll};
use tokio::net::{TcpSocket, TcpStream};
use tokio::sync::{Semaphore, watch};
use tokio::time::{self, Duration};

// Zero-overhead Body adapter replacing async_stream::stream! on the upload hot path.
struct PeekBody<B> {
    first: Option<Frame<Bytes>>,
    rest: B,
    bytes: Option<Arc<AtomicUsize>>,
}

impl<B> Body for PeekBody<B>
where
    B: Body<Data = Bytes> + Unpin,
{
    type Data = Bytes;
    type Error = B::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        if let Some(frame) = this.first.take() {
            if let (Some(count), Some(data)) = (&this.bytes, frame.data_ref()) {
                count.fetch_add(data.len(), Ordering::Relaxed);
            }
            return Poll::Ready(Some(Ok(frame)));
        }
        let next = Pin::new(&mut this.rest).poll_frame(cx);
        if let Poll::Ready(Some(Ok(ref frame))) = next
            && let (Some(count), Some(data)) = (&this.bytes, frame.data_ref())
        {
            count.fetch_add(data.len(), Ordering::Relaxed);
        }
        next
    }
}

fn reject(status: StatusCode) -> Response<Output> {
    let mut result = Response::new(
        Full::new(Bytes::from(format!(
            r#"{{"error":{{"message":"{}","type":"{}","code":"{}","param":null}}}}"#,
            status.canonical_reason().unwrap_or("Gateway error"),
            if status.is_client_error() {
                "invalid_request_error"
            } else {
                "server_error"
            },
            status.as_u16()
        )))
        .map_err(|e| match e {})
        .boxed_unsync(),
    );
    *result.status_mut() = status;
    result.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json"),
    );
    result.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    result.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("private, no-store, no-transform"),
    );
    result
}

fn strip(headers: &mut header::HeaderMap) {
    let names: Vec<_> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|v| v.trim().parse::<header::HeaderName>().ok())
        .collect();
    for name in names {
        headers.remove(name);
    }
    for name in [
        "connection",
        "proxy-authorization",
        "proxy-authenticate",
        "proxy-connection",
        "keep-alive",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        headers.remove(name);
    }
}

type UpstreamBody = http_body_util::combinators::UnsyncBoxBody<Bytes, hyper::Error>;
type Sender = client::SendRequest<UpstreamBody>;

// One downstream HTTP/1 connection owns one sender. A slow stream never holds
// a shared route lock or queues unrelated clients behind its response.
#[derive(Default)]
struct Session(Mutex<Option<Sender>>);

impl Session {
    fn take(&self) -> Option<Sender> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn save(&self, sender: Sender) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(sender);
    }

    async fn send(
        &self,
        port: u16,
        mut request: Request<UpstreamBody>,
    ) -> Result<Response<Incoming>, Box<dyn std::error::Error + Send + Sync>> {
        if let Some(mut sender) = self.take().filter(Sender::is_ready) {
            match sender.try_send_request(request).await {
                Ok(response) => {
                    self.save(sender);
                    return Ok(response);
                }
                Err(mut failure) => {
                    // Hyper returns the original request only before serialization.
                    request = match failure.take_message() {
                        Some(unsent) => unsent,
                        None => return Err(failure.into_error().into()),
                    };
                }
            }
        }
        let socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
        socket.set_nodelay(true)?;
        let (mut sender, connection) = client::handshake(TokioIo::new(socket)).await?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        let response = sender.send_request(request).await?;
        self.save(sender);
        Ok(response)
    }
}

enum ForwardError {
    BadRequest,
    Timeout,
    Gateway,
    Overloaded(u64),
}

// Reject duplicate/invalid Content-Length headers and CL+TE combinations to prevent request smuggling.
fn validate_framing(headers: &header::HeaderMap) -> bool {
    let has_te = headers.contains_key(header::TRANSFER_ENCODING);
    let mut lengths = headers.get_all(header::CONTENT_LENGTH).iter();
    let Some(first) = lengths.next() else {
        return true;
    };
    if has_te || lengths.next().is_some() {
        return false;
    }
    first
        .to_str()
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .is_some()
}

fn is_inference(method: &Method, uri: &hyper::Uri) -> bool {
    method == Method::POST && (uri == "/v1/chat/completions" || uri == "/v1/responses")
}

#[test]
fn only_exact_inference_posts_are_admitted() {
    for path in ["/v1/chat/completions", "/v1/responses"] {
        let uri = path.parse().unwrap();
        assert!(is_inference(&Method::POST, &uri));
        assert!(!is_inference(&Method::GET, &uri));
    }
    for path in [
        "/v1/responses/",
        "/v1/responses?id=x",
        "/v1/responses/x/cancel",
    ] {
        assert!(!is_inference(&Method::POST, &path.parse().unwrap()));
    }
}

#[test]
fn validates_framing_and_sets_error_security_headers() {
    let mut h = header::HeaderMap::new();
    assert!(validate_framing(&h));
    h.insert(header::CONTENT_LENGTH, "128".parse().unwrap());
    assert!(validate_framing(&h));
    h.append(header::CONTENT_LENGTH, "256".parse().unwrap());
    assert!(!validate_framing(&h));

    let mut cl_te = header::HeaderMap::new();
    cl_te.insert(header::CONTENT_LENGTH, "10".parse().unwrap());
    cl_te.insert(header::TRANSFER_ENCODING, "chunked".parse().unwrap());
    assert!(!validate_framing(&cl_te));

    let mut bad_cl = header::HeaderMap::new();
    bad_cl.insert(header::CONTENT_LENGTH, "abc".parse().unwrap());
    assert!(!validate_framing(&bad_cl));

    let err = reject(StatusCode::BAD_REQUEST);
    assert_eq!(
        err.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );
    assert_eq!(
        err.headers().get(header::CACHE_CONTROL).unwrap(),
        "private, no-store, no-transform"
    );
}

fn client_key(headers: &header::HeaderMap, hasher: &RandomState) -> u64 {
    headers
        .get(header::AUTHORIZATION)
        .map(|v| hasher.hash_one(v.as_bytes()))
        .unwrap_or(0)
}

#[allow(clippy::too_many_arguments)]
async fn forward(
    req: Request<Incoming>,
    session: Arc<Session>,
    port: u16,
    active: Arc<Counters>,
    pressure: Shared,
    gate: Arc<PrefillGate>,
    prefixes: Arc<Mutex<PrefixCache>>,
    key_hasher: Arc<RandomState>,
    server: routing_policy::settings::Server,
) -> Result<Response<Output>, ForwardError> {
    let (mut parts, mut body) = req.into_parts();
    if !validate_framing(&parts.headers) {
        return Err(ForwardError::BadRequest);
    }
    let inference = is_inference(&parts.method, &parts.uri);
    if !(inference || parts.method == Method::GET && parts.uri == "/v1/models") {
        return Ok(reject(StatusCode::NOT_FOUND));
    }
    let mut peeked: Option<Frame<Bytes>> = None;
    let mut load = inference
        .then(|| RequestLoad::begin(Arc::clone(&active), pressure).with_gate(Arc::clone(&gate)));
    if let Some(request) = load.as_mut() {
        let estimated = parts
            .headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(server.policy.step_bytes);
        let client = client_key(&parts.headers, &key_hasher);
        let first_frame = body
            .frame()
            .await
            .transpose()
            .map_err(|_| ForwardError::Gateway)?;
        let prefill_bytes = if let Some(frame) = first_frame {
            // Compute multi-block hash outside the mutex to minimize lock hold time.
            let cost = if let Some(hash) = frame
                .data_ref()
                .and_then(|data| compute_hash(&key_hasher, data))
            {
                let (delta, hit) = prefixes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .estimate_prefill_hashed(
                        client,
                        hash,
                        estimated,
                        (server.policy.step_bytes / 4).max(1),
                    );
                if hit {
                    active.prefix_hits.fetch_add(1, Ordering::Relaxed);
                }
                delta
            } else {
                estimated
            };
            peeked = Some(frame);
            cost
        } else {
            estimated
        };
        request.bytes.store(prefill_bytes, Ordering::Relaxed);
        let interval =
            Duration::from_secs(server.policy.interval.min(server.policy.first_byte_minimum));
        let permit = match gate
            .acquire_for(
                client,
                prefill_bytes,
                estimated,
                request.started,
                interval,
                || request.allowance(Phase::FirstByte),
            )
            .await
        {
            Ok(permit) => permit,
            Err(AcquireError::Timeout) => {
                active
                    .prefill_queue_timeouts
                    .fetch_add(1, Ordering::Relaxed);
                return Err(ForwardError::Timeout);
            }
            Err(AcquireError::Overloaded { retry_after }) => {
                active.prefill_shed.fetch_add(1, Ordering::Relaxed);
                return Err(ForwardError::Overloaded(retry_after));
            }
        };
        active.prefill_queue.elapsed(request.started.elapsed());
        request.set_permit(permit);
        // Reset before streaming so forwarded frames record exact bytes without double-counting.
        request.bytes.store(0, Ordering::Relaxed);
    }
    let bytes = load.as_ref().map(|r| r.bytes.clone());
    // Retries for 502/503 are owned solely by AI:GO Continuum Router (adaptive.conf)
    // to prevent nested retry amplification across proxy layers.
    let stream_body = PeekBody {
        first: peeked,
        rest: body,
        bytes,
    };
    strip(&mut parts.headers);
    parts.headers.insert(
        header::HOST,
        format!("127.0.0.1:{port}")
            .parse()
            .map_err(|_| ForwardError::Gateway)?,
    );
    parts.headers.insert(
        header::ACCEPT_ENCODING,
        header::HeaderValue::from_static("identity"),
    );
    let header_budget = match &load {
        Some(request) => Duration::from_secs(server.response.max(server.policy.first_byte_maximum))
            .saturating_sub(request.started.elapsed())
            .max(Duration::from_secs(1)),
        None => Duration::from_secs(server.response),
    };
    let response = match time::timeout(
        header_budget,
        session.send(port, Request::from_parts(parts, stream_body.boxed_unsync())),
    )
    .await
    {
        Ok(Ok(response)) => response,
        Ok(Err(_)) => return Err(ForwardError::Gateway),
        Err(_) => {
            if let Some(request) = &load {
                request.timeout();
            }
            return Err(ForwardError::Timeout);
        }
    };
    let (mut parts, body) = response.into_parts();
    if let Some(request) = &load {
        request.headers(parts.status.as_u16());
    }
    strip(&mut parts.headers);
    let sse = inference
        && parts.status == StatusCode::OK
        && !parts.headers.contains_key(header::CONTENT_ENCODING)
        && parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.split(';').next())
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("text/event-stream"));
    if sse {
        parts.headers.remove(header::CONTENT_LENGTH);
        parts.headers.insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("private, no-store, no-transform"),
        );
        parts.headers.insert(
            header::HeaderName::from_static("x-accel-buffering"),
            header::HeaderValue::from_static("no"),
        );
    } else if let Some(request) = load.as_mut() {
        request.release_prefill();
    }
    Ok(Response::from_parts(parts, stream::relay(body, load, sse)))
}

pub async fn listen(
    port: u16,
    target: u16,
    pressure: Shared,
    gate: Arc<PrefillGate>,
    server: routing_policy::settings::Server,
    active: Arc<Counters>,
    mut shutdown: watch::Receiver<bool>,
) -> io::Result<()> {
    // Size the listen queue for a burst of router connections on this route.
    let socket = TcpSocket::new_v4()?;
    socket.set_reuseaddr(true)?;
    socket.bind((Ipv4Addr::LOCALHOST, port).into())?;
    let listener = socket.listen(server.connections as u32)?;

    let slots = Arc::new(Semaphore::new(server.connections));
    let prefixes = Arc::new(Mutex::new(PrefixCache::new(256)));
    let key_hasher = Arc::new(RandomState::new());
    loop {
        let accepted = tokio::select! {
            biased;
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break Ok(());
                }
                continue;
            }
            permit = slots.clone().acquire_owned() => {
                let permit = permit.map_err(io::Error::other)?;
                let (socket, _) = listener.accept().await?;
                (permit, socket)
            }
        };
        let (permit, socket) = accepted;
        if socket.set_nodelay(true).is_err() {
            continue;
        }
        let count = active.clone();
        let snapshot = pressure.clone();
        let route_gate = gate.clone();
        let route_prefixes = prefixes.clone();
        let route_hasher = key_hasher.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let connection = Arc::<Session>::default();
            let handler = service::service_fn(move |req| {
                let active = count.clone();
                let session = connection.clone();
                let pressure = snapshot.clone();
                let gate = route_gate.clone();
                let prefixes = route_prefixes.clone();
                let key_hasher = route_hasher.clone();
                async move {
                    let response = match forward(
                        req,
                        session,
                        target,
                        active.clone(),
                        pressure,
                        gate,
                        prefixes,
                        key_hasher,
                        server,
                    )
                    .await
                    {
                        Ok(response) => response,
                        Err(ForwardError::BadRequest) => reject(StatusCode::BAD_REQUEST),
                        Err(ForwardError::Gateway) => {
                            active.gateway_errors.fetch_add(1, Ordering::Relaxed);
                            reject(StatusCode::BAD_GATEWAY)
                        }
                        Err(ForwardError::Timeout) => {
                            active.response_timeouts.fetch_add(1, Ordering::Relaxed);
                            reject(StatusCode::GATEWAY_TIMEOUT)
                        }
                        Err(ForwardError::Overloaded(retry_after)) => {
                            let mut response = reject(StatusCode::SERVICE_UNAVAILABLE);
                            if let Ok(value) = retry_after.to_string().parse() {
                                response.headers_mut().insert(header::RETRY_AFTER, value);
                            }
                            response
                        }
                    };
                    Ok::<_, Infallible>(response)
                }
            });
            let _ = server::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(server.header))
                .serve_connection(TokioIo::new(socket), handler)
                .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Session, UpstreamBody};
    use http_body_util::{BodyExt, Full};
    use hyper::{
        Request, Response,
        body::{Bytes, Incoming},
        server::conn::http1,
        service,
    };
    use hyper_util::rt::TokioIo;
    use std::{
        net::Ipv4Addr,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    use tokio::net::TcpListener;

    fn request() -> Request<UpstreamBody> {
        let body = Full::new(Bytes::from_static(b"chat"))
            .map_err(|e| match e {})
            .boxed_unsync();
        Request::post("/v1/chat/completions")
            .header("host", "localhost")
            .body(body)
            .unwrap()
    }

    #[tokio::test]
    async fn reuse_is_scoped_to_the_downstream_session() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepts = Arc::new(AtomicUsize::default());
        let count = accepts.clone();
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::Relaxed);
                tokio::spawn(async move {
                    let handler = service::service_fn(|req: Request<Incoming>| async move {
                        let bytes = req.into_body().collect().await?.to_bytes();
                        Ok::<_, hyper::Error>(Response::new(Full::new(bytes)))
                    });
                    let _ = http1::Builder::new()
                        .serve_connection(TokioIo::new(socket), handler)
                        .await;
                });
            }
        });
        for _ in 0..2 {
            let session = Session::default();
            for _ in 0..3 {
                let response = session.send(port, request()).await.unwrap();
                assert_eq!(response.collect().await.unwrap().to_bytes(), "chat");
            }
        }
        assert_eq!(accepts.load(Ordering::Relaxed), 2);
        task.abort();
    }
}

#[cfg(test)]
mod failure_tests {
    use super::Session;
    use http_body_util::{BodyExt, Full};
    use hyper::{Request, body::Bytes};
    use std::{net::Ipv4Addr, time::Duration};
    use tokio::{net::TcpListener, time};

    #[tokio::test]
    async fn submitted_chat_is_not_replayed_after_upstream_disconnect() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let backend = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut buffer = [0; 4096];
            loop {
                socket.readable().await.unwrap();
                match socket.try_read(&mut buffer) {
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
                    Ok(n) if n > 0 => break,
                    result => panic!("unexpected backend read: {result:?}"),
                }
            }
            drop(socket);
            assert!(
                time::timeout(Duration::from_millis(150), listener.accept())
                    .await
                    .is_err()
            );
        });
        let body = Full::new(Bytes::from_static(b"chat"))
            .map_err(|e| match e {})
            .boxed_unsync();
        let req = Request::post("/v1/chat/completions")
            .header("host", "localhost")
            .body(body)
            .unwrap();
        assert!(Session::default().send(port, req).await.is_err());
        backend.await.unwrap();
    }
}
