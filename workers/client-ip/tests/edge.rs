use std::fs::File;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(command: &mut Command, address: SocketAddr) -> Process {
    let mut process = Process(command.stdout(Stdio::null()).spawn().unwrap());
    for _ in 0..120 {
        assert!(process.0.try_wait().unwrap().is_none(), "listener exited");
        if TcpStream::connect(address).is_ok() {
            return process;
        }
        sleep(Duration::from_millis(25));
    }
    panic!("listener did not start");
}

fn request(address: SocketAddr, path: &str, headers: &str, status: u16) -> String {
    let mut client = TcpStream::connect(address).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    write!(client, "GET {path} HTTP/1.1\r\nHost: edge.example.invalid\r\nConnection: close\r\n{headers}\r\n\r\n").unwrap();
    let mut reply = String::new();
    client.read_to_string(&mut reply).unwrap();
    assert_eq!(
        reply.split_whitespace().nth(1),
        Some(status.to_string().as_str())
    );
    reply
}

#[test]
#[ignore = "requires caddy on Linux"]
fn add_header_keeps_the_native_address_without_a_worker() {
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = reservation.local_addr().unwrap();
    drop(reservation);
    let _caddy = start(
        Command::new("caddy")
            .args([
                "run",
                "--adapter",
                "caddyfile",
                "--config",
                "tests/native.Caddyfile",
            ])
            .env("LAB_PROXY_PORT", proxy.port().to_string()),
        proxy,
    );
    for (address, extra) in [
        ("192.0.2.1", ""),
        ("2001:db8::1234", "\r\nCF-Pseudo-IPv4: 240.10.20.30"),
    ] {
        let headers = format!(
            "CF-Connecting-IP: {address}{extra}\r\nX-Forwarded-For: 192.0.2.50\r\nX-Tomori-Client-IP: 192.0.2.51"
        );
        let reply = request(proxy, "/", &headers, 200);
        assert_eq!(reply.split_once("\r\n\r\n").unwrap().1, address);
    }
}

#[test]
#[ignore = "requires worker-build output, workerd and caddy on Linux"]
fn worker_to_caddy() {
    // Keep all three reservations until the OS has selected distinct loopback ports.
    let reservations = [(); 3].map(|_| TcpListener::bind("127.0.0.1:0").unwrap());
    let [edge, proxy, app] = reservations.each_ref().map(|s| s.local_addr().unwrap());
    let mut bytes = [0; 32];
    File::open("/dev/urandom")
        .unwrap()
        .read_exact(&mut bytes)
        .unwrap();
    let token = bytes.map(|b| format!("{b:02x}")).concat();
    drop(reservations);
    let _caddy = start(
        Command::new("caddy")
            .args([
                "run",
                "--adapter",
                "caddyfile",
                "--config",
                "tests/smoke.Caddyfile",
            ])
            .env("LAB_PROXY_PORT", proxy.port().to_string())
            .env("LAB_APP_PORT", app.port().to_string())
            .env("CLIENT_IP_ORIGIN_TOKEN", &token),
        proxy,
    );
    let _worker = start(
        Command::new("workerd")
            .args([
                "serve",
                "-s",
                &format!("local={edge}"),
                "-e",
                &format!("origin={proxy}"),
                "tests/lab.capnp",
            ])
            .env("LAB_TOKEN", token),
        edge,
    );

    let path = "https://edge.example.invalid/";
    let spoof = "X-Forwarded-For: 192.0.2.51\r\nX-Real-IP: 192.0.2.52\r\nX-Tomori-Client-IP: 192.0.2.53\r\nX-Tomori-Edge-Auth: forged";
    request(proxy, "/", spoof, 403);
    for (primary, expected) in [
        ("240.10.20.30", "2001:db8::1234"),
        ("192.0.2.1", "192.0.2.1"),
        ("2001:db8::2", "2001:db8::2"),
    ] {
        let headers =
            format!("CF-Connecting-IP: {primary}\r\nCF-Connecting-IPv6: 2001:db8::1234\r\n{spoof}");
        let reply = request(edge, path, &headers, 200);
        assert!(reply.contains(&format!("{expected}|{expected}")));
    }
    for headers in [
        spoof,
        "CF-Connecting-IP: 240.10.20.30",
        "CF-Connecting-IP: 192.0.2.1, 192.0.2.2",
        "CF-Connecting-IP: 192.0.2.1\r\nCF-Worker: example.invalid",
    ] {
        request(edge, path, headers, 403);
    }
    request(
        edge,
        "https://elsewhere.example.invalid/",
        "CF-Connecting-IP: 192.0.2.1",
        403,
    );
}
