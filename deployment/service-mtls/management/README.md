# ICPM과 PCPM 관리 화면

두 관리 앱은 기본 설정에서 `X-Forwarded-For`의 마지막 주소를 읽는다.
TCP 터널만 연결하면 앱은 수신 프록시의 주소를 보거나 사용자가 직접 보낸 헤더를 읽는다.
직접 접속은 Tailscale 네임스페이스의 [Caddy](Caddyfile)가 소켓의 상대 주소를 확인한다.
전달받은 주소 헤더를 제거한 뒤 [Caddy의 기본 처리](https://caddyserver.com/docs/caddyfile/directives/reverse_proxy#defaults)를 사용한다.
여기에 신뢰 프록시나 PROXY 프로토콜을 설정하지 않는다.

| 진입점 | mTLS 경로 | 접속자 IP를 결정하는 곳 |
| --- | --- | --- |
| Tailscale 3000, 3001 | `tail → innerweb`, `tail → outerweb` | 전용 Caddy |
| 기존 ICPM HTTPS | `inner → innerweb` | 기존 HTTPS 프런트엔드 |
| 기존 PCPM HTTPS | `inner → tail → outerweb` | 기존 HTTPS 프런트엔드 |

직접 접속자는 기존 포트와 Tailscale 암호화를 계속 사용한다. 네임스페이스 사이의 네 연결은
상호 인증한다. PCPM HTTPS 경로에서는 첫 터널의 수신자가 자기 주소로 연 연결만 두 번째 터널로 넘긴다.
같은 네임스페이스의 루프백 구간은 평문이다. 앱의 TCP 상대 주소와 감사 기록의 접속자 IP는 다르다.

## 준비와 적용

1. [계획](plan.example.json)을 비공개 상태 디렉터리의 `plan.json`으로 복사한다.
   이미지 ID와 브리지 이름을 채우고 Compose 프로젝트와 네임스페이스 소유자를 대조한다.
   [상위 절차](../README.md)에 따라 이미지 다이제스트를 확인하고 `issue`, `stage`로 네 연결을 검증한다.
2. [Compose 파일](compose.yaml)과 Caddyfile을 비공개 디렉터리에 둔다.
   `.env`에 `ADMIN_NAMESPACE`(Tailscale 네임스페이스 소유 컨테이너),
   `ADMIN_ADDRESS`(Tailscale 인터페이스의 고정 IPv4), `ADMIN_PEERS`(허용된 IPv4 CIDR)를 지정한다.
   와일드카드나 공용 주소는 사용하지 않는다. 로컬 Caddy 이미지 ID를 확인한 뒤
   `docker compose config --quiet`와 `docker compose up -d`를 실행한다.
   소유자를 교체할 때는 수신기도 새 네임스페이스에서 다시 생성한다.
3. [Tailscale 템플릿](../../../config/templates/policy/tailscale.nft.tmpl)에 관리망 규칙이 포함돼 있다.
   `METRICS_LISTEN_IP`는 2단계의 `ADMIN_ADDRESS`와 같아야 한다. `admin_peers`와 `ADMIN_PEERS`의 범위도 대조한다.
   `admin_relay`는 Tailscale 컨테이너가 ICPM 브리지에서 쓰는 고정 IPv4다.
   기본 템플릿은 PCPM의 로컬 재접속만 3001에서 26902로 보낸다. 전용 Caddy의 22902 → 21902 경로는 그대로 둔다.
   별도 26902 수신기가 없는 [기본 터널 예제](plan.example.json)에서는 [기존 규칙](guard.nft)처럼
   `management_relay`의 목적지를 21902로 조정한다. 규칙을 두 번 덧붙이지 않는다.
4. 기존 템플릿과 생성 파일을 백업하고 자동 복귀를 예약한다.
   별도 출력 디렉터리에 렌더링한 뒤 `management_relay` 체인이 한 번만 정의됐는지 확인한다.
   Tailscale 네임스페이스에서 전체 교체안을 `nft --check`로 검사한다.
   적용 후 마운트된 정책과 다음 기동용 파일을 대조한다. 운영 호스트에서는
   `/opt/infra-mldsa87/bin/management-link verify`로 여섯 경로의 HTTP 307 응답을 확인한다.
5. 직접 접속 두 경로와 기존 HTTPS 두 경로를 확인한다. `activate`, `check` 후
   기존 연결이 끝나면 평문 연결이 없는지 확인한다. 상위 절차에 따라 부팅 보호와 정기 검사를 활성화한다.
   접속자 IP와 원래 호스트, 로그인 이동, 헬스 체크와 차단 정책을 확인한 뒤에만 자동 복귀를 해제한다.

## 검증과 복귀

패키지 루트에서 Caddy를 PATH에 두고 다음 검사를 실행한다.

```sh
cargo test --locked --test management -- --ignored
```

격리망에서 두 포트로 서로 다른 전달 헤더를 중복 전송한다. 앱의 `getClientIp`가 실제 접속자 주소 하나만 읽어야 한다.
기존 HTTPS 경로의 주소와 스킴이 유지되는지 확인한다. 내부 수신 포트 직접 접속과 인증서 없는 연결은 실패해야 한다.
방화벽을 다시 읽고 `reconcile`을 실행한 뒤 같은 검사를 반복한다. 수신기를 중지하면 직접 접속도 실패해야 한다.

복귀할 때 해당 그룹의 타이머와 부팅 보호를 중지하고 `rollback`을 실행한다.
다른 그룹의 규칙을 보존하면서 `management-` 주석이 붙은 추가 규칙과 `management_relay` 체인만 제거한다.
템플릿과 마운트 파일을 원본으로 복구하고 전용 Caddy만 중지한다. 기존 두 포트와 HTTPS 경로를 다시 확인한다.
