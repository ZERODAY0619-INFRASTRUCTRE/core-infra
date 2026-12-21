# 구성 요소와 전환 절차

공개 파일에는 이미지 출처, 빌드 절차, 연결 규칙과 설정 양식을 둔다.
실제 주소, 사용자, 식별자, 인증서와 키, 연결별 권한, 볼륨 데이터, 복귀 자료는 저장소 밖에 둔다.
각 `.env.example`을 복사한 뒤 운영 환경에 맞춰 채운다. 암호와 개인 키는 파일 경로로 전달한다.

| 구성 요소 | 공개 파일 | 별도 준비 사항 |
| --- | --- | --- |
| Docker 서비스 간 상호 TLS | [빌드·배포와 복귀](../deployment/service-mtls/README.md) | 호스트별 연결 계획과 노드별 인증서 |
| ICPM·PCPM, Caddy, Anubis, ClickHouse, GeoIP, Tailscale, NetGuard | `compose.yaml`, `config/templates/`, `deployment/`, `patches/` | CPM 설정과 장치 등록 정보 |
| AI:GO, Continuum Router | [PCPM 프록시 호스트와 추론 API](../deployment/continuum-router/README.md) | Tailscale 경로, 모델 서버 주소, 로컬 이미지 ID, 관리자 키와 사용자별 추론 키 |
| Continuum Router 키별 모델 권한 | [선택형 권한 설정과 복귀](../deployment/continuum-router/ACCESS.ko.md) | 비공개 백엔드 이름과 모델 범위, 각 키의 비밀 파일 |
| Continuum Router 메트릭 | [Prometheus와 Grafana](../deployment/continuum-router/observability/README.md) | Tailscale 전용 수집 주소, 상호 TLS 인증서와 수집 토큰 |
| Adaptive SSE 익스포터 | [요청별 대기 시간과 스트림 종료 사유](../deployment/continuum-router/observability/README.md#adaptive-sse-익스포터) | 수집용 루프백 포트와 백엔드 이름 |
| 공개 호스트의 방문자 IP | [Cloudflare와 PCPM 설정](../workers/client-ip/README.md) | 기본은 Add Header. 선택 사항인 Rust Worker에만 별도 라우트와 전용 인증값이 필요하다. |
| Keycloak, PostgreSQL, 접근 정책, 메일 중계기 | [배포 안내](../deployment/keycloak/README.md), `workers/keycloak-sso/` | realm, 토큰, DB, 인증서 |
| MonitoRSS, Discord 로그인, 피드 편집, 큐·캐시·DB | `deployment/vps/monitorss/`, `workers/monitorss/`, `deployment/caddy/` | 개인별 권한, 앱 비밀 파일과 소켓 |
| Grafana, PostgreSQL, Loki, Tempo, Prometheus, OpenTelemetry | [데이터 소스와 메트릭](../deployment/vps/grafana/README.md), `deployment/caddy/observability/` | 데이터 볼륨, 대시보드 ID, 수집기 주소 |
| Matrix, Synapse, Discord 브리지, PostgreSQL | `deployment/matrix/` | 브리지 등록 파일, 홈서버 설정과 자체 빌드 브리지 이미지 |
| CV, The Lounge | `deployment/cv/`, `deployment/vps/thelounge/` | 사이트 콘텐츠, CV 이미지와 사용자 데이터 |
| 이전 인증 시스템 | `deployment/vps/authentik/` | 복구용 설정과 백업 |

`compose.images.*`는 이미지와 이름을 지정하는 오버레이다. 기존 서비스를 복원하려면
해당 사이트의 네트워크, 볼륨과 실행 설정도 필요하다. `localhost/tomori/`로 시작하는 이미지는
로컬에서 준비한다. 태그를 붙이기 전에 플랫폼과 원본 다이제스트를 확인한다.
Matrix의 `synapse`는 브리지가 조회하는 이름이므로 유지한다.

## Caddy 설정 선택

`deployment/caddy/compose.<역할>.yaml`과 같은 디렉터리의 `<역할>.env.example`을 함께 쓴다.
기본 Caddy 이미지는 대상 아키텍처에 맞는 다이제스트에 고정한다.
인증서 파일 경로는 컨테이너 기준이며 디렉터리 마운트의 원본은 호스트 절대 경로다.

| 역할 | 연결 및 검증할 동작 |
| --- | --- |
| `identity` | ICPM·PCPM 각각의 네트워크에서 루프백으로만 수신한다. 두 앱의 인증서 이름과 발급자 소켓을 확인한다. 토큰 교환은 폼 POST, 사용자 정보와 공개 키 조회는 GET만 허용한다. |
| `edge` | 외부 네트워크 없이 OAuth2 Proxy와 네트워크를 공유한다. `identity/issuer.caddy`도 함께 마운트한다. OAuth 비밀 디렉터리에는 `client-secret`, `cookie-secret`, `allowed-emails`, `issuer-ca.crt`가 필요하다. 로그인 쿠키와 편집 권한을 각각 확인한다. |
| `origin` | 지정한 사설 주소에서 상호 TLS로 허용된 송신자만 받는다. 편집 API와 Discord 콜백 소켓을 분리한다. 이전 콜백 응답 코드 418만 기존 처리기로 넘긴다. |
| `rail-metrics` | PC의 Tailscale 주소에서 상호 TLS로 인증된 `GET /metrics`만 Railwait API에 전달한다. |
| `observability` | 정적 콘텐츠, 대시보드 이전 주소와 OTLP 수집 경로를 제공한다. 기존 두 Docker 네트워크에 연결하고 지정한 로컬 주소로만 포트를 게시한다. |

`edge`의 `SCRIPT_HASH`는 승인된 로그인 페이지의 인라인 스크립트 바이트를 SHA-256으로 해시한 뒤 Base64로 인코딩한 값이다.
`EDITOR_ASSET_DIR`은 검증한 정적 파일 디렉터리다. `FEED_HOST`와 `ISSUER_HOST`에는 호스트 이름만 넣는다.
`origin`은 host 네트워크를 사용하므로 바인딩 주소를 와일드카드로 지정하지 않는다.
Caddy 설정과 템플릿에는 관리자가 검증한 값만 주입한다.

## 시험과 복귀

```sh
umask 077
work="$(mktemp -d)"
rustc --edition 2024 -Dwarnings tools/check-deployment.rs -o "$work/check"
"$work/check" "$work/fixtures"
```

이 도구는 Docker Compose, OpenSSL과 Caddy를 사용해 예제 변수와 임시 인증서로 구성을 검사한다.
임시 디렉터리에는 시험용 키가 남으므로 검증 후 폐기한다. 실제 연결은 다음 순서로 검증한다.

1. 기존 컨테이너, 이미지 ID, 네트워크 소유자, DNS 별칭, 포트, 소켓 권한과 시작 단위를 비공개로 기록한다.
2. 격리된 주소와 별도 소켓으로 후보를 띄운다. 올바른 요청과 거부해야 할 요청을 모두 시험한다.
   운영 쿠키와 DB를 복사하지 않는다. 메일, Discord 메시지와 피드 변경은 가짜 수신기로 보낸다.
3. 기존 연결을 유지한 채 새 연결만 후보로 보내고 다시 돌린다. 응답 누락, 중복, 접근 정책 변경,
   오래 열린 연결 단절이 있으면 전환하지 않는다.
4. 검증한 경로부터 하나씩 전환한다. 오류가 생기면 새 연결을 기존 수신기로 돌리고
   이전 설정과 시작 단위를 복원한다. 기존 연결이 끝나기 전에 수신기나 네트워크를 제거하지 않는다.
   마지막으로 실제 이미지 ID, 서비스 이름, 인증 상태와 재기동 경로를 대조한다.
