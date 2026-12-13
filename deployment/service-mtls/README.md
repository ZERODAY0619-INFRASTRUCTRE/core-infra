# Docker 서비스 간 상호 TLS

같은 호스트에서 전용 Docker 브리지로 연결된 두 네트워크 네임스페이스 사이에 TLS 1.3을 적용한다.
앱은 기존 서비스 이름과 TCP 포트를 계속 쓴다. 각 네임스페이스의 Rust 프록시 하나가 여러 경로를 처리한다.
별도 호스트 포트나 Docker 소켓을 프록시에 주지 않는다.

- 송신 네임스페이스에서 nftables가 지정한 IPv4 주소와 포트로 가는 새 연결을 루프백으로 전달한다.
  프록시는 고정된 수신 프록시와 상호 인증한다. 수신 측은 인증을 마친 뒤에만 같은 네임스페이스의 앱에 연결한다.
- 각 연결 방향마다 별도의 P-521 키를 발급한다. 수신 측은 등록한 클라이언트 인증서만 신뢰한다.
  송신 측은 지정한 서버 인증서와 SAN을 검사한다. 키 교환은 X25519MLKEM768을 우선하고 P-521만 추가로 허용한다.
  세션 티켓을 끄고 재연결 때마다 인증한다. [OpenSSL 인증 설정](https://docs.openssl.org/3.5/man3/SSL_CTX_set_verify/)
- 서비스 ID의 경계는 네트워크 네임스페이스다. 같은 네임스페이스에 신뢰 수준이 다른 앱을 넣지 않는다.
  Unix 소켓과 프록시 양끝의 로컬 통신은 이 터널을 통과하지 않는다. 호스트 간 연결과 외부 API에는 별도 양단 설정이 필요하다.
  UDP, IPv6 전달, 호스트 네트워크와 여러 복제본은 지원하지 않는다.

## 코드 구성

| 바꾸려는 동작 | 담당 모듈 |
| --- | --- |
| 호출자와 수신자 검증, 경로 계산 | `src/domains/access.rs`, `routing.rs` |
| 키 소유자, 인증서를 신뢰할 대상, 키 교환과 유효 기간 | `src/domains/certificates.rs` |
| 직접 연결 차단과 네임스페이스별 예외 | `src/domains/isolation.rs` |
| 최초 전환과 재적용의 차이, 버전 선택 | `src/domains/rollout.rs`, `releases.rs` |
| 준비, 인증, 적용, 복귀 순서 | `src/application/` |
| Docker, 네트워크 규칙, 키 저장, TLS 입출력 | `src/infrastructure/` |

도메인 크레이트는 실행 환경에 연결하지 않고 계획과 네트워크 상태만으로 판단한다.
도메인 규칙은 `cargo test -p service-mtls-domains --locked`로 따로 검사할 수 있다.

## 적용 전 확인

전용 Linux 브리지와 고정된 서비스 구성을 사용한다. 호스트 실행 도구에는 Docker, nsenter, nft와 네임스페이스 관리 권한이 필요하다.
서버 앱이 관찰하는 원격 주소는 자체 인터페이스 주소로 바뀐다. IP 기반 권한, 전달 헤더, DB 접근 규칙, 호출자와 헬스 체크를 먼저 확인한다.
ICPM과 PCPM에서는 [관리 화면 전용 설정](management/README.md)으로 앱이 읽는 접속자 주소를 보존한다.
수신 네임스페이스는 대상 포트로 들어오는 모든 새 비로컬 직접 연결을 거부한다.
브리지에서도 해당 포트의 새 직접 연결을 차단하므로 같은 브리지에서 포트를 재사용하는 서비스와 호스트 포워딩을 먼저 조사한다.
기존 TCP 세션은 그대로 유지된다. 전환 후 각 수신 측에서 기존 연결 수를 확인하고 안전한 시점에 연결 풀을 갱신한다.

[계획 예시](plan.example.json)를 저장소 밖의 전용 디렉터리에 복사한다.
디렉터리 권한은 0700으로 유지한다. 노드별 하위 디렉터리는 해당 프록시가 읽기 전용으로 마운트한다.
운영 계획, 실행 기록, 주소와 발급 파일은 Git에 넣지 않는다.

| 필드 | 설정 |
| --- | --- |
| `group` | 호스트에서 고유한 정책 이름이다. systemd 인스턴스 이름으로도 쓴다. |
| `nodes` | 역할과 Compose 프로젝트/서비스 또는 정확한 컨테이너 이름의 대응표다. 공유 네트워크에서는 소유자를 지정한다. |
| `links` | 망과 수신 주소, 앱 포트별로 허용할 호출자들을 묶는다. `secure`는 사용하지 않는 고유한 비공개 포트로 정한다. 다중 망의 각 경로를 따로 등록한다. |
| `guards` | 필요할 때만 역할별로 기존 `netguard` 또는 `cpm` 필터 테이블을 지정한다. 기존 연결 허용 규칙이 있어야 한다. 도구는 양단 주소와 포트를 제한한 표식 규칙만 추가하고 복귀할 때 제거한다. |
| `optional` | 평소 실행하지 않는 호출자 이름 배열이다. 일회성 작업은 실행 직후 경로를 다시 적용해야 하므로 기동 순서를 먼저 검증한다. |
| `one_off` | 일회성 역할을 실행 파일과 인자 배열에 연결한다. 이 역할은 `optional`에 등록하고 `nodes`에서 Compose 프로젝트와 서비스를 지정한다. |
| `release` | 새 계획은 예시에 적힌 버전을 명시한다. 필드가 없는 기존 계획은 최초 버전을 유지한다. 프록시를 교체할 때는 이전 버전으로 복귀할 수 있도록 이름과 이미지 ID를 함께 보존한다. |
| `image_id` | 로컬에서 검증한 이미지의 전체 SHA-256 ID다. 태그와 ID가 다르면 배포가 중단된다. |

### 앱과 상태 점검의 출발 주소 구분

앱이 자체 주소에서 온 요청을 상태 점검으로 취급하면 수신 측에 전용 내부 네트워크를 하나 더 연결한다.
해당 링크의 `backend_source_network`에 이 네트워크의 Docker 이름을 설정한다.
`2026.12.14-tcp` 프록시는 상호 인증 후 앱에 연결할 때 이 인터페이스의 사설 주소에 소켓을 바인딩한다.
인터페이스가 없거나 주소가 수신 주소와 같으면 적용을 중단한다. 앱의 허용 주소도 같은 값으로 설정한다.
[메일 중계기 예시](../keycloak/mail-relay/compose.mtls.yaml)를 기본 Compose 파일에 추가할 수 있다.
전환과 복귀를 시험할 때 발송 없이 SMTP 인사말과 `EHLO` 응답을 모두 확인한다.

### 호스트의 준비 상태 점검

Docker가 앱 포트를 호스트의 `127.0.0.1`에 하나만 게시한 경우에만 `host_probe`를 설정한다.
`gateway`는 수신 측 Docker 브리지의 게이트웨이 주소다. `port`는 같은 네임스페이스에서
점검 요청을 받을 별도 필터의 포트다. 도구는 게시 주소와 게이트웨이를 확인한 후 호스트 요청만 필터로 보낸다.
다른 컨테이너에서는 앱과 필터 포트에 직접 연결할 수 없다. 필터를 중지하면 호스트 점검도 실패한다.

Matrix에서는 [점검 전용 Caddy 구성](../matrix/compose.health.yaml)과 [경로 규칙](../matrix/health.Caddyfile)을 함께 사용한다.
`BRIDGE_ADDRESS`와 `BRIDGE_GATEWAY`는 수신 컨테이너의 주소와 게이트웨이에 맞춘다.
`BRIDGE_PORT`는 원래 앱 포트이고 `BRIDGE_CHECK_PORT`는 필터 포트다.
전환 후 호스트의 `GET /_matrix/mau/ready`만 성공해야 한다. POST와 쿼리가 붙은 요청은 거부해야 한다.
브리지 컨테이너를 교체할 때는 필터가 같은 네트워크 네임스페이스에 있는지 다시 확인한다.
복귀할 때는 프록시 정책을 먼저 내린 뒤 필터를 중지한다.

### 같은 서비스를 쓰는 일회성 작업

Compose 서비스 이름으로 상시 컨테이너를 찾을 때 `compose run` 작업은 제외한다.
일회성 작업에는 별도 역할과 인증서를 발급한다. 예를 들어 `"one_off": {"audit": ["inspect", "--revision"]}`은
Docker의 일회성 표시와 실행 파일, 인자가 모두 일치해야 한다. 인자에 자격 증명을 넣지 않는다.
같은 역할이 동시에 두 개 이상 실행되면 기존 정책을 유지하고 적용을 중단한다.

일회성 작업이 네트워크 정책보다 먼저 연결을 시작할 수 있다. 이 경우에만 호스트의 `/usr/sbin/conntrack`이 필요하다.
프록시를 인증하고 규칙을 설치한 뒤 작업 네임스페이스에서 지정한 송신 주소와 수신 주소, 포트가 일치하는
미응답 TCP 연결(`SYN_SENT`)의 직접 통신 기록을 지운다. 커널이 재전송할 때 새 규칙을 적용한다.
연결이 성립한 세션은 유지한다. 다음 `reconcile`에서 종료된 작업의 프록시를 제거한다.
작업의 연결 제한 시간 안에 정책 적용과 재전송이 끝나도록 별도 그룹의 타이머 주기를 정하고 실제 명령으로 검증한다.

## 빌드와 전환

대상 아키텍처의 정적 musl 실행 파일을 빌드한다. 아래는 x86-64 환경의 예다.
빈 빌드 디렉터리에 두 파일만 둔다. 설치 전에 서명한 소스와 실행 파일의 체크섬을 대조한다.

```sh
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
target=x86_64-unknown-linux-musl
cargo build --release --locked --target "$target"
build=$(mktemp -d)
install -m 0555 "target/$target/release/service-mtls" "$build/service-mtls"
install -m 0644 Dockerfile "$build/"
image=localhost/tomori/service-mtls:2026.12.14-tcp
docker build --network none -t "$image" "$build"
docker image inspect -f '{{.Id}}' "$image"
```

시스템 단위는 실행 파일을 `/usr/local/libexec`, 계획을 `/var/lib/service-mtls/<group>/plan.json`에서 읽는다.
사용자 단위는 `user/`의 서비스 두 개와 공통 타이머를 쓴다. 실행 파일은 `~/.local/libexec`에 두고
`~/.local/share/service-mtls/<group>/plan.json`에 `rootless`를 true로 설정한다.
사용자 Docker에서는 사용자 systemd와 해당 Docker 컨텍스트를 사용한다.

```sh
tool=/usr/local/libexec/service-mtls
group=example
state=/var/lib/service-mtls/$group
"$tool" issue "$state"
"$tool" stage "$state"
# Verify the application through each local listener before changing routes.
"$tool" activate "$state"
"$tool" check "$state"
# Enable these units only after positive and negative application tests pass.
systemctl enable --now "service-mtls-guard@$group.service" "service-mtls@$group.timer"
```

`stage`는 프록시를 시작하고 필요한 필터 예외를 추가한다. 앱 주소를 바꾸기 전에 모든 인증을 시험한다.
`check`는 프록시와 정책 상태를 검사한다. 앱이 데이터를 주고받는지와 미등록 클라이언트가 차단되는지는 별도로 검사한다.
실패하면 다음 그룹으로 넘어가지 않는다.

`guard`는 저장된 브리지 차단 규칙을 복구한다. `reconcile`은 컨테이너가 바뀌면 현재 주소와 네임스페이스에 맞춰 경로를 다시 적용한다.
교체 과정에서 새 연결이 일시적으로 거부될 수 있다. Docker 브리지를 삭제하면 새 브리지에는 예전 규칙이 적용되지 않는다.
브리지를 교체하거나 루트리스 Docker 데몬을 재기동할 때는 앱을 중지한 상태에서 차단 규칙부터 설치하고 앱별로 재검증한다.
타이머가 인증서를 자동 갱신하지 않는다. 유효 기간은 397일이다. 만료 30일 전까지 별도 비공개 디렉터리에 새 키를 발급하고
격리 시험 후 점검 시간에 호출자를 중지한다. 이전 정책을 내리고 디렉터리를 교체한 뒤 양쪽을 함께 전환한다.
기존 키는 복귀 확인 후 폐기한다.

## 복귀

타이머와 조정 작업을 먼저 중지한다. `rollback`은 해당 그룹의 규칙과 프록시를 제거하므로 진행 중인 터널 연결은 끊긴다.
기존 앱과 DB, 볼륨은 유지한다. 기존 연결 방식이 다시 허용되므로 원래 정책과 업무 동작을 함께 점검한다.

```sh
systemctl disable --now "service-mtls@$group.timer" "service-mtls-guard@$group.service"
systemctl stop "service-mtls@$group.service"
"$tool" rollback "$state"
```
