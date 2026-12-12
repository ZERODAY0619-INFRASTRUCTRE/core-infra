# 공개 서비스의 방문자 IP 처리

기본 구성은 Cloudflare의 **Add Header**와 PCPM의 신뢰 프록시 설정을 사용한다.
이 디렉터리의 Rust Worker는 선택 사항이다. 기본 배포는 Worker를 만들거나 라우트를 연결하지 않는다.
식별할 수 있는 범위는 Cloudflare가 관측한 접속 주소까지다. VPN, NAT, 사내 프록시 뒤의
개별 단말은 IP만으로 구별할 수 없다. 로그인이나 권한 판단에는 계정과 기기 인증을 사용한다.

| 접속 경로 | 구성 |
| --- | --- |
| 공개 PCPM에서 IPv6를 그대로 수용할 수 있음 | [Pseudo IPv4](https://developers.cloudflare.com/network/pseudo-ipv4/)를 `Add Header`로 설정하고 Caddy가 검증한 `CF-Connecting-IP`를 사용한다. 영역 전체의 IPv4 전용 앱을 먼저 점검한다. |
| 다른 서비스 때문에 `Overwrite Headers`를 유지해야 함 | 필요한 공개 호스트 하나에만 이 Worker와 [원본 수신 설정](origin.caddy)을 적용한다. |
| ICPM에 Tailscale로 직접 접속 | Tailscale 주소와 장치 정보를 사용한다. Worker를 설치하거나 인터넷에 공개할 필요가 없다. |

## 기본 구성과 검증

1. 공개 호스트의 Cloudflare 프록시를 켜고 [Pseudo IPv4](https://developers.cloudflare.com/network/pseudo-ipv4/)를
   `Add Header`로 설정한다. IPv6 요청의 `CF-Connecting-IP`에는 원래 IPv6가 남고
   `CF-Pseudo-IPv4`에는 가상 IPv4가 추가된다. 가상 주소를 방문자 식별에 쓰지 않는다.
2. PCPM의 `/proxy-hosts/defaults#trusted-proxies`에서 직전 상대가 Cloudflare인 수신기에
   [공식 IPv4·IPv6 대역](https://www.cloudflare.com/ips/)만 등록한다. 엄격한 해석을 켜고
   `CF-Connecting-IP`를 첫 번째로 읽는다. `X-Forwarded-For`를 함께 쓰는 경로는
   마지막 프록시가 기록한 주소부터 검증한다. ICPM의 Tailscale 직접 접속에는 이 설정을 복사하지 않는다.
3. IPv4와 IPv6로 각각 요청한다. Caddy의 `request.client_ip`와 Ingressi 통계의
   `traffic_events.client_ip`가 같은 요청의 `CF-Connecting-IP`와 일치하는지 확인한다.
   집계 결과만 기록하고 로그 원본, 실제 주소, 인증값은 저장소에 넣지 않는다.
4. 백엔드의 요청 제한도 점검한다. 접근 통계와 앱이 참조하는 헤더는 다를 수 있다.
   Ingressi의 `getClientIp()`는 기본적으로 `X-Forwarded-For`의 마지막 주소를 읽는다.
   앱에 들어오는 모든 경로에서 값을 덮어쓰는지 확인한 뒤에만 별도 신뢰 헤더를 지정한다.

복귀할 때는 변경 전 영역 설정과 PCPM의 신뢰 대역·헤더 순서를 복원한다.
공개 호스트의 Cloudflare 프록시는 계속 켜 둔다.

## 선택 사항인 Rust Worker의 주소 처리

1. 등록된 HTTPS 호스트만 허용한다. [Cloudflare가 지정한 주소](https://developers.cloudflare.com/fundamentals/reference/http-request-headers/) 중
   `CF-Connecting-IP`가 일반 IPv4나 IPv6이면 그 값을 쓴다. 가상 IPv4 대역이면 원래의
   `CF-Connecting-IPv6`가 있어야 한다. 주소 중복, 형식 오류, 내부 주소와 알려진 Worker 대체 주소는 거절한다.
2. 클라이언트가 보낸 전달 헤더와 전용 헤더를 지운 뒤 `X-Tomori-Client-IP`와
   `X-Tomori-Edge-Auth`를 새로 설정한다. 원래 요청의 메서드, URL과 본문을 유지한다.
   리다이렉트는 브라우저로 돌려주며 두 전용 헤더는 응답에서 제거한다.
3. Caddy는 허용된 상대와 호스트 전용 인증값을 검사한다. 주소를 해석하지 못해 프록시 IP로
   대체된 경우를 포함해 프록시 범위에 속하는 방문자 주소도 거절한다. 전용 헤더를 지우고
   `X-Real-IP`와 `X-Forwarded-For`를 검증한 주소 하나로 덮어쓴다.
   Ingressi는 기본 설정에서 `X-Forwarded-For`의 마지막 값을 읽는다.

## Worker 적용 전 확인

저장소의 `wrangler.toml`은 빌드용이다. 배포 이름, [Worker Route](https://developers.cloudflare.com/workers/configuration/routing/routes/)와 바인딩은 저장소 밖에 둔다.
프록시가 켜진 기존 호스트에만 적용한다. Keycloak이나 MonitoRSS 등 이미 Worker가 맡은 경로와 겹치지 않게 한다.
같은 영역의 Worker가 보낸 하위 요청은 주소가 바뀔 수 있다. `CF-Worker` 헤더 검사에만 의존하지 말고
[cf.worker.upstream_zone](https://developers.cloudflare.com/ruleset-engine/rules-language/fields/reference/cf.worker.upstream_zone/)으로 선행 Worker가 없는지 확인한다.

| 위치 | 설정 |
| --- | --- |
| Worker 변수 `PUBLIC_HOST` | 소문자로 된 호스트 이름 하나. 스킴, 포트와 경로는 제외한다. |
| Worker Secret `ORIGIN_TOKEN` | 호스트마다 독립적으로 생성한 난수 32바이트를 16진수 64자로 저장한다. |
| Caddy 환경 변수 `CLIENT_IP_ORIGIN_TOKEN` | 위 Secret과 같은 값이다. 다른 서비스의 토큰과 공유하지 않는다. |

공개 원본에는 호스트 또는 영역 전용 인증서를 검증하는 [인증된 원본 연결](https://developers.cloudflare.com/ssl/origin-configuration/authenticated-origin-pull/)이나
동등하게 격리된 전송 경로를 사용한다. Cloudflare 전체 IP 범위만으로 어느 영역에서 온 요청인지 증명할 수 없다.
앱 포트 직접 접근을 막고 요청 헤더와 비밀값이 접근 로그나 오류 기록에 남지 않도록 한다.

전용 수신기의 [Caddy 서버 옵션](https://caddyserver.com/docs/caddyfile/options#trusted-proxies)에
`trusted_proxies static`으로 실제 직전 프록시의 CIDR만 지정하고 `trusted_proxies_strict`와
`client_ip_headers X-Tomori-Client-IP`를 설정한다. Caddy는 요청 처리 전에 주소를 정하므로
여러 호스트가 공유하는 수신기에 이 전용 헤더를 전역으로 추가하면 안 된다.
인증된 사이트 블록에서 다음처럼 불러온다. 첫 인자는 직접 연결된 앱 주소이며
이후 인자는 앞서 지정한 프록시 CIDR 목록과 같아야 한다.

```caddyfile
import origin.caddy {$LOCAL_APP_UPSTREAM} {$TRUSTED_PROXY_CIDRS}
```

추가 프록시가 있으면 각 구간의 신뢰 범위와 최종 앱의 헤더를 다시 확인한다.
[Caddy 프록시](https://caddyserver.com/docs/caddyfile/directives/reverse_proxy#headers)가 앱에 직접 연결되는 경우
앱이 읽는 IP 헤더를 `{http.vars.client_ip}`로 덮어쓸 수 있다. 다른 프록시를 거치는 경로의 헤더는 별도로 검증한다.

## 격리 시험과 복귀

이 디렉터리에서 Rust의 `wasm32-unknown-unknown` 대상과 `worker-build` 0.9.0을 사용한다.
Linux 통합 시험에는 `workerd` 2026-12-08과 Caddy 2.11.9가 필요하다. 시험 때마다 임시 인증값을 만들고
모든 통신을 루프백으로 제한한다. `tests/Caddyfile`은 로컬 시험 전용이다.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
worker-build --release -- --locked
cargo test --locked --test edge -- --ignored
wrangler deploy --dry-run
```

기본 경로 시험은 Caddy가 가상 IPv4와 외부 전달 헤더보다 원래 주소를 우선하는지 검사한다.
Worker 시험은 실제 Wasm을 실행해 IPv4, IPv6, 가상 IPv4 복원, 헤더 위조, 원본 직접 접속과 잘못된 호스트를 검사한다.
이 시험은 Cloudflare 운영망에서의 헤더 생성이나 실제 TLS 인증을 검증하지 않는다.

전환 전 기존 수신 설정과 라우트를 보관한다. 먼저 한 호스트에서 실제 IPv4와 IPv6, 로그인,
요청 제한, 리다이렉트, WebSocket, 인증 실패 시 차단을 검증한다.
[무료 한도](https://developers.cloudflare.com/workers/platform/limits/)는 계정 전체에서 하루 10만 요청이며
UTC 자정에 초기화된다. 한도 초과 시 인증을 우회하지 않도록 구성한다.
복귀 시 기존 인증된 수신 경로를 먼저 복원하고 Worker 라우트를 해제한 뒤
앱의 주소와 로그인을 다시 확인한다. 사용이 끝난 전용 인증값을 폐기한다.
