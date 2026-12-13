use super::*;

#[tokio::test]
async fn authenticate_both_peers_before_connecting_the_application() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path();
    for (name, server) in [
        ("receiver", true),
        ("caller", false),
        ("other", false),
        ("different", true),
    ] {
        crate::infrastructure::certificates::issue(path, name, server)?;
    }
    let server = tls::context(path, "receiver", &["caller".into()], true)?;
    let socket = TcpListener::bind("127.0.0.1:0").await?;
    let address = match socket.local_addr()? {
        std::net::SocketAddr::V4(v) => v,
        _ => unreachable!(),
    };
    let backend = TcpListener::bind("127.0.0.1:0").await?;
    let endpoint = Endpoint {
        server: true,
        backend_source: None,
        identity: "receiver".into(),
        trust: vec!["caller".into()],
        listen: address,
        destination: SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, backend.local_addr()?.port()),
    };
    for (name, pin, expect) in [
        ("caller", "receiver", true),
        ("other", "receiver", false),
        ("caller", "different", false),
    ] {
        let client = tls::context(path, name, &[pin.into()], false)?;
        let accept = async {
            let (s, _) = socket.accept().await?;
            connect(&endpoint, &server, s).await
        };
        let (a, b) = timeout(DEADLINE, async {
            tokio::join!(accept, dial(address, &client, CHECK))
        })
        .await?;
        assert_eq!(a.is_ok(), expect);
        assert_eq!(b.is_ok(), expect);
    }
    assert!(
        timeout(Duration::from_millis(25), backend.accept())
            .await
            .is_err()
    );
    Ok(())
}
