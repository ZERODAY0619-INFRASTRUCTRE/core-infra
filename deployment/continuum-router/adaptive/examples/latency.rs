//! Closed-loop SSE benchmark using an isolated loopback backend and the real adapter.
#![forbid(unsafe_code)]
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::{
    Request, Response,
    body::{Bytes, Frame, Incoming},
    client::conn::http1 as client,
    server::conn::http1 as server,
    service,
};
use hyper_util::rt::TokioIo;
use std::{
    env, io,
    net::Ipv4Addr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, TcpSocket, TcpStream},
    sync::Barrier,
    task::JoinSet,
    time,
};
type Error = Box<dyn std::error::Error + Send + Sync>;
const DONE: &[u8] = b"data: [DONE]\n\n";
const DELTA: &[u8] = b"data: {\"choices\":[{\"delta\":{\"content\":\"test\"}}]}\n\n";

async fn backend(listener: TcpListener, connections: Arc<AtomicUsize>, gap: u64) -> io::Result<()> {
    loop {
        let (socket, _) = listener.accept().await?;
        socket.set_nodelay(true)?;
        connections.fetch_add(1, Ordering::Relaxed);
        tokio::spawn(async move {
            let handler = service::service_fn(move |req: Request<Incoming>| async move {
                req.into_body().collect().await?;
                let stream = async_stream::stream! {
                    for _ in 0..4 {
                        yield Ok::<_,io::Error>(Frame::data(Bytes::from_static(DELTA)));
                        if gap>0 {time::sleep(Duration::from_millis(gap)).await;}
                    }
                    yield Ok(Frame::data(Bytes::from_static(DONE)));
                };
                let mut res = Response::new(StreamBody::new(stream));
                res.headers_mut().insert(
                    "content-type",
                    hyper::header::HeaderValue::from_static("text/event-stream"),
                );
                Ok::<_, hyper::Error>(res)
            });
            let _ = server::Builder::new()
                .serve_connection(TokioIo::new(socket), handler)
                .await;
        });
    }
}

async fn worker(
    port: u16,
    rounds: usize,
    barrier: Arc<Barrier>,
    payload: Bytes,
) -> Result<Vec<(u128, u128)>, Error> {
    let socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
    socket.set_nodelay(true)?;
    let (mut tx, conn) = client::handshake(TokioIo::new(socket)).await?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let mut samples = Vec::with_capacity(rounds);
    barrier.wait().await;
    for _ in 0..rounds {
        let req = Request::post("/v1/chat/completions")
            .header("host", "localhost")
            .header("content-type", "application/json")
            .body(Full::new(payload.clone()))?;
        let start = Instant::now();
        tx.ready().await?;
        let response = tx.send_request(req).await?;
        if !response.status().is_success() {
            return Err(response.status().to_string().into());
        }
        let mut body = response.into_body();
        let mut first = None;
        let mut data = Vec::new();
        while let Some(frame) = body.frame().await {
            if let Ok(chunk) = frame?.into_data() {
                first.get_or_insert_with(|| start.elapsed().as_micros());
                data.extend_from_slice(&chunk);
            }
        }
        if data.len() != DELTA.len() * 4 + DONE.len() || !data.ends_with(DONE) {
            return Err("incomplete SSE".into());
        }
        samples.push((first.ok_or("missing data")?, start.elapsed().as_micros()));
    }
    Ok(samples)
}

fn percentiles(mut values: Vec<u128>) -> [u128; 3] {
    values.sort_unstable();
    [50, 95, 99].map(|q| values[(values.len() * q).div_ceil(100) - 1])
}

async fn run() -> Result<(), Error> {
    let mut args = env::args().skip(1);
    let front: u16 = args.next().ok_or("listener port")?.parse()?;
    let back: u16 = args.next().ok_or("fixture port")?.parse()?;
    let tasks: usize = args.next().ok_or("clients")?.parse()?;
    let rounds: usize = args.next().ok_or("rounds")?.parse()?;
    let gap: u64 = args.next().ok_or("gap ms")?.parse()?;
    if tasks == 0 || rounds == 0 || tasks > 1024 || rounds > 10000 {
        return Err("invalid test size".into());
    }
    let payload = Bytes::from(format!(
        r#"{{"model":"demo","stream":true,"messages":[{{"role":"user","content":"{}"}}]}}"#,
        "x".repeat(1024)
    ));
    let connections = Arc::new(AtomicUsize::new(0));
    let socket = TcpSocket::new_v4()?;
    socket.set_reuseaddr(true)?;
    socket.bind((Ipv4Addr::LOCALHOST, back).into())?;
    let listener = socket.listen(1024)?;
    tokio::spawn(backend(listener, connections.clone(), gap));
    let barrier = Arc::new(Barrier::new(tasks + 1));
    let mut workers = JoinSet::new();
    for _ in 0..tasks {
        workers.spawn(worker(front, rounds, barrier.clone(), payload.clone()));
    }
    tokio::select! {
        _=barrier.wait()=>{},
        Some(result)=workers.join_next()=>{
            result??;
            return Err("worker stopped before start".into());
        }
    }
    let start = Instant::now();
    let mut samples = Vec::new();
    while let Some(batch) = workers.join_next().await {
        samples.extend(batch??);
    }
    let rps = samples.len() as f64 / start.elapsed().as_secs_f64();
    let (first, total): (Vec<_>, Vec<_>) = samples.iter().copied().unzip();
    println!(
        "clients={tasks} gap_ms={gap} samples={} connections={} rps={rps:.0} first_us={:?} total_us={:?}",
        samples.len(),
        connections.load(Ordering::Relaxed),
        percentiles(first),
        percentiles(total)
    );
    Ok(())
}
#[tokio::main(worker_threads = 6)]
async fn main() -> Result<(), Error> {
    time::timeout(Duration::from_secs(60), run()).await?
}
