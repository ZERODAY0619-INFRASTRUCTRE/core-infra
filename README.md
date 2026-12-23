# ICPM / PCPM Infrastructure

공개 배포 설정과 Caddy Proxy Manager 패치, Keycloak, 메일 중계기, 서비스별 Caddy 설정을 관리한다.
앱 원본은 공개 저장소의 **Ingressi v2.13.0 커밋**에 고정하고, 빌드 전에 패치를 적용한다.
CPM은 루트 `.env`를 읽는다. 다른 서비스의 설정과 키는 저장소 밖에 둔다.
새 서비스, 도구와 자동화 스크립트는 Rust로 작성하고 도메인별로 나눈다.

- [개발 원칙과 도메인 구조](docs/DEVELOPMENT.ko.md)
- [구성 요소, Caddy 전환과 복귀](docs/COMPONENTS.ko.md)
- [소스와 컨테이너 SBOM 생성](tools/sbom/README.md)
- [Keycloak과 메일 중계기](deployment/keycloak/README.md)
- [방문자 IP 처리 기본 설정과 선택 사항인 Rust Worker](workers/client-ip/README.md)

```sh
git clone git@github.com:ZERODAY0619-INFRASTRUCTRE/core-infra.git
cd core-infra
python3 scripts/app-source.py prepare
./scripts/validate.sh
umask 077
cp -n .env.example .env
# .env에 실제 환경값 입력
./scripts/build.sh
```

- `patches/caddy-proxy-manager/upstream.json`: 공식 원본 커밋, 패치 SHA-256, 적용 후 소스 트리
- `patches/caddy-proxy-manager/000N-*.patch`: 기능별 커스텀 변경 (메일 형식)
- `patches/caddy-proxy-manager/series`: 적용 순서; `0000-cover-letter.patch`는 전체 설명
- `apps/caddy-proxy-manager/`: 자동 준비된 앱 소스, Git 제외
- `.env.example`: CPM 환경설정 예제
- `config/templates/`: 환경값으로 생성할 방화벽·Caddy·Anubis 정책
- `deployment/`, `scripts/`: 배포 및 검증 도구

두 인스턴스는 같은 앱 소스와 이미지를 사용한다. 새 설치의 기본 프로젝트 이름은 `core-infra`다.
운영 전환 전 [이전 안내](docs/MIGRATION.ko.md)를 따른다. 같은 호스트에서 고정 네트워크와
공개 포트가 겹치는 구성을 병렬 실행하지 않는다.

[Anubis 콘솔 설정](docs/ANUBIS.ko.md) · [환경설정](docs/ENV.ko.md) · [패치 업데이트](docs/UPDATE.ko.md) · [Git 업로드](docs/GIT.ko.md)

실제 `.env`, DB, 키, 로그, 생성 소스와 백업은 업로드하지 않는다.
기존 운영 디렉터리와 과거 앱 저장소는 이전·복구용으로 보존하며 새 업로드 대상은 이 저장소다.

## 이미지와 컨테이너 이름

직접 빌드하는 이미지는 `localhost/tomori/<구성 요소>:<버전>-<플래버>[-r번호]`, 컨테이너는 `<프로젝트>-<역할>-<버전>-<플래버>[-r번호]` 형식으로 표기한다.
플래버는 이미지의 용도나 런타임을 나타낸다. 같은 버전에서 패치만 바뀌면 마지막 빌드 번호를 올린다.

| 구성 요소 | 로컬 이미지 | 컨테이너 예시 |
| --- | --- | --- |
| 관리 웹 | `localhost/tomori/ingressi:2.13.0-oidc-r1` | `cpm-icpm-web-2.13.0-oidc-r1` |
| Caddy | `localhost/tomori/caddy:2.11.9-coraza-r2` | `cpm-pcpm-caddy-2.11.9-coraza-r2` |
| Keycloak | `localhost/tomori/keycloak:26.8.4-jdk25-uds` | `sso-keycloak-26.8.4-jdk25-uds` |

`python3 scripts/images.py web`는 공개 Compose 기본값에서 웹 이미지 이름을 읽는다.
빌드와 CI도 이 도구로 같은 태그를 사용한다. 원본 소스 식별자는 패치 명세와 이미지의 OCI revision 레이블에서 확인한다.
다이제스트로 고정한 외부 이미지는 원래 참조를 유지한다.

실행 중인 컨테이너의 이름만 바꿀 때는 [기존 이미지 유지 절차](docs/MIGRATION.ko.md#실행-중인-이미지-유지)를 따른다.
`scripts/release_names.py`는 검토한 이미지 ID에 로컬 태그를 붙이고 `docker ps`의 기본 표시를 맞춘다.
DNS에서 쓰는 이름은 표시 이름 옆에 괄호로 병기할 수 있다.

기존 배포에서는 [이전 절차](docs/MIGRATION.ko.md#이미지와-컨테이너-이름-변경)를 먼저 확인한다.
[Keycloak 이름 설정](deployment/keycloak/compose.names.yaml)은 별도 SSO 프로젝트의
비공개 서비스 정의 위에 적용하는 파일이다. 사용자 DB, 인증서, 정책과 접속 주소는 포함하지 않는다.

## 보안 이미지

`scripts/build.sh`는 보안 의존성 갱신이 포함된 앱 패치 시리즈를 검증한 뒤
웹 이미지를 빌드한다. 별도 보안 패치를 다시 적용하지 않는다. Bun 1.4.5와 갱신된 잠금 파일을 사용한다.
Caddy는 Go 1.27.5, Coraza 3.8.1 및 x/net 0.65.0으로 다시 빌드한다. Anubis는 공식 1.29.1 실행 파일과 Bun 1.4.5를 사용하고 Debian 패키지를 갱신한다. 의존성 변경은 원본 앱 패치 시리즈에 포함된다.

`deployment/brotli/build-brotli-images.sh`는 공식 Alpine APK의 SHA-256을 검사한 뒤,
GeoIPUpdate와 Discord 브리지의 Brotli 1.2.1 이미지를 빌드하고 Alpine 패키지를 갱신한다. ClickHouse는 `deployment/brotli/clickhouse-secure.Dockerfile`로 기존 서버 버전을 유지하며 빌드한다.
`deployment/brotli/build-bun-images.sh`는 이 호스트의 기존 웹·Anubis 이미지 ID를
검사한 뒤 Bun만 교체하는 긴급 복구용 빌드다. 새 앱 빌드에는 `scripts/build.sh`를 사용한다.

Compose의 웹 서비스에는 자동 빌드 설정이 없다. 배포 전 보안 이미지를 빌드하고,
`docker compose --env-file .env --profile "*" config --images`로 적용할 태그를 확인한다. 이미지가 없으면 배포를 중단한다.

### Keycloak을 기본 로그인으로 설정하기

서비스 포털과 관리 콘솔을 같은 호스트에 배치할 때는
[Keycloak SSO Worker](workers/keycloak-sso/README.md)의 설정과 검증 절차를 참고한다.
MonitoRSS에서 기존 Discord 계정과 피드를 유지하려면
[MonitoRSS 로그인 Worker](workers/monitorss/README.md)와
[로그인·피드 편집 API](deployment/vps/monitorss/keycloak/README.md)를 함께 구성한다.

각 관리 앱에 등록한 OIDC 공급자의 ID를 `.env`의 `ICPM_VERIFIED_OIDC_PROVIDER_ID`와
`PCPM_VERIFIED_OIDC_PROVIDER_ID`에 각각 지정한다. 같은 접두사의 `VERIFIED_OIDC_ISSUER`에는
ID 토큰의 `iss`와 일치하는 HTTPS 발급자 주소를, `VERIFIED_OIDC_AUDIENCE`에는 그 앱의
클라이언트 ID를, `VERIFIED_OIDC_JWKS_URI`에는 앱에서 접근할 수 있는 HTTPS 서명 키 주소를 넣는다.
브라우저용 인증 URL은 발급자와 같은 origin이어야 한다. 토큰·사용자 정보 URL은 서명 키 주소와
같은 origin이어야 한다. 네 값은 사이트의 비공개 배포 설정에 보관한다.

선택한 공급자는 로그인 화면의 첫 번째 버튼이 된다. 앱은 인증 코드 교환에서 받은 ES512 ID
토큰의 서명과 nonce를 검증하고 사용자 정보의 `sub`를 대조한다. 공급자 ID를 비워 두면
기존 로그인 순서를 사용한다. 기존 OAuth 설정은 예비 공급자에 계속 적용된다.

PCPM의 네 값이 모두 있으면 `netguard-compose@cpm.service`는 Authentik 릴레이를 먼저
기동하고 나머지 서비스의 준비 상태를 기다린다. 릴레이 이미지가 없거나 원격 outpost가
응답하지 않아도 PCPM은 기동한다. 다른 필수 서비스가 실패하면 기동도 실패한다.
기동 후 릴레이를 한 번 더 시도한다. 릴레이 상태는 `docker compose -p cpm ps --all pcpm-authentik-relay`로
확인한다. outpost가 복구되면 기존 Authentik 보호 경로가 다시 요청을 처리한다.
PCPM 값을 비워 둔 배포에서는 기존과 같이 릴레이가 정상이어야 PCPM이 기동한다.

### Authentik을 사용하지 않는 별도 배포

기존 로그인과 계정 복구에 outpost가 필요한 동안은 위 구성을 유지한다.
두 관리 앱에 Keycloak 공급자를 등록했고 기존 경로가 모두 이전된 배포에서만
[`--keycloak-only` 절차](docs/ENV.ko.md#keycloak-단독-구성)를 사용한다.
이 구성은 릴레이, 기존 OAuth 환경변수와 Authentik 전용 Anubis 예외를 제외한다.
기존 계정이나 데이터베이스에 등록된 공급자를 삭제하지 않는다.

## GitHub Actions 검증

Push, Pull Request 및 Actions의 수동 실행에서 다음 검사를 수행한다.

1. 고정한 원본에 패치 적용, 해시·소스 트리 검증, Compose 계약 검사
2. 배포 도구·패치 관리 테스트와 업로드 파일 및 Git 이력의 크레덴셜 패턴 검사
3. Node 24 / Bun 1.4.5에서 패치 시리즈에 포함된 잠금 파일로 앱 테스트, 커스텀 테스트, TypeScript 검사
4. web(Next.js 프로덕션 빌드 포함), Caddy, Anubis, netguard Docker 이미지 빌드 및 실행 파일 검사
5. 격리된 실제 Anubis에서 세부 설정 적용·거부·재시작 후 유지 검사

앞 단계가 통과해야 다음 단계가 실행되며, 이미지 빌드는 컴포넌트별로 병렬 실행한다.
실제 `.env`나 GitHub Secrets 없이 공개 원본과 `.env.example`을 사용한다.
이미지 게시·운영 배포는 수행하지 않으며, 브라우저 E2E나 운영 서비스 연결은 검증 범위에 포함하지 않는다.

## Ingressi 2.13.0 및 Origin CA

원본은 `ingres-si/ingressi`의 `5a95dc27dcf38edb1a72c222359d6581f4a3d720`에 고정한다.
ICPM과 PCPM은 인증·Anubis 코드와 반응형 관리 화면을 공유한다.
패치 적용 후 검증할 Git 트리는 `upstream.json`의 `patched_tree`에 기록한다.
Caddy 빌드는 보안 오버라이드를 검토한 `docker/caddy` 소스 트리도 별도로 대조한다. [앱 소스와 패치 해시](patches/caddy-proxy-manager/upstream.json)

프록시 호스트, 인증서, WAF 목록은 콘텐츠 폭에 따라 표와 카드 사이를 전환한다.
좁은 화면에서는 탐색과 추가 필터를 버튼으로 열 수 있다. 보고서 인쇄 미리보기에서는 넓은 표만 가로로 스크롤할 수 있다.

탐색 바와 저장 바, 메뉴, 대화상자는 Fluent 2의 Acrylic을 사용한다. 표와 입력 폼에는 불투명한 배경을 사용한다.
공개 오류·점검 페이지는 HTTP 상태와 브라우저·프록시·원본 상태를 같은 Acrylic 패널에 표시한다.
방문자는 재시도하거나 진단 정보를 복사할 수 있다. Anubis의 브라우저 검증·접근 거부 화면과 관리 화면의 전역 보호 패널도 같은 재질을 사용한다.
Caddy가 보내는 기본 오류 응답은 필요한 스타일을 HTML에 포함하므로 관리 앱이 중단된 동안에도 표시된다.
브라우저가 투명도 줄이기나 고대비 설정을 전달하면 단색 표면으로 전환한다. 인쇄할 때와 배경 흐림을 지원하지 않는 브라우저에서도 단색 표면을 쓴다.

폐기 가능한 로컬 테스트 인스턴스와 관리 계정을 준비한 뒤 앱 디렉터리에서 `bun run test:e2e:responsive`로 Chromium, Firefox, WebKit 회귀 테스트를 실행한다.
`RESPONSIVE_BASE_URL`에는 로컬 주소를 지정한다. 인증에는 Playwright의 `RESPONSIVE_STORAGE_STATE` 파일이나 테스트 계정의 `RESPONSIVE_USERNAME`과 `RESPONSIVE_PASSWORD`를 사용한다. 인쇄 검사는 보고서와 사고 기록을 생성한 뒤 삭제한다.

두 웹 서비스는 공개 Cloudflare Origin CA ECC 루트 인증서를 읽기 전용으로 마운트한다.
`NODE_EXTRA_CA_CERTS`는 인증서 검증을 유지하면서 해당 CA를 신뢰하게 한다.
서버 인증서와 개인키는 저장소에 포함하지 않는다. Cloudflare의 Full (strict) 설정과
운영 서버의 Origin 인증서는 별도로 유지한다.

## 2026-12-04 운영 버전

이 릴리스는 Caddy 2.11.9, ClickHouse 26.9.59.12, Synapse 1.167.1, PostgreSQL 17.12와 18.7, Tailscale 1.106.6를 기준으로 한다. 운영 호스트에서 실제로 실행 중인 이미지와 버전은 별도 배포 목록으로 확인한다.

| VPS 서비스 | 배포 버전 |
| --- | --- |
| 인증 | Authentik 2026.11.1, PostgreSQL 18.7 |
| 관측 | Grafana 13.4.1, Loki 3.7.11, OpenTelemetry Collector 0.166.0, Caddy 2.11.9 |
| The Lounge | 4.5.2 |
| MonitoRSS 7.5.1 저장소와 메시지 큐 | MongoDB 9.0.8, PostgreSQL 18.7, RabbitMQ 4.4.2, Redis 8.12.0 |

기존 설치에서 구성을 렌더링하기 전에 로컬 환경 파일에 모니터링 클라이언트의 Tailscale 주소를 `METRICS_SCRAPER_IP`로, CPM Tailscale 컨테이너 주소를 `METRICS_LISTEN_IP`로 지정한다.

`deployment/vps/<서비스>/compose.images.yml`은 해당 서비스의 기존 Compose 파일과 운영 오버라이드 뒤에 추가한다. 기존 볼륨·환경·서비스 정의가 필요하다. Grafana, Authentik 및 MonitoRSS feed-requests의 커스텀 이미지는 각 디렉터리에서 해당 오버라이드의 이미지 이름으로 빌드한다. Matrix 보안 이미지 레시피는 `deployment/matrix/`에 있다.

### Netguard 재시작 복구

`deployment/systemd/cpm-netguard-reconcile.service`와 같은 이름의 타이머를 설치하고 `systemctl enable --now cpm-netguard-reconcile.timer`로 활성화한다. 서비스의 기본 스크립트 경로는 `/opt/infra/deployment/reconcile-netguard.py`다. 다른 경로에 설치했다면 systemd 드롭인에서 `ExecStart`를 재설정한다. 타이머는 CPM이 활성 상태일 때 실행 중인 컨테이너의 네트워크 네임스페이스를 대조한다. 정상 상태인 netguard와 네임스페이스가 다른 종속 컨테이너만 재시작한다. 복구 대상은 `journalctl -u cpm-netguard-reconcile.service`에서 확인한다.

Anubis 수집 경로에서 `tailscale-namespace`와 `pcpm-caddy-namespace`가 각각 네임스페이스를 소유한다. 두 컨테이너는 기존 netguard 이미지에서 권한 없이 실행된다. 방화벽을 다시 시작할 때는 `tailscale-net`과 `pcpm-caddy-net`만 재시작한다. 규칙은 기존 네임스페이스에서 원자적으로 교체되며 앱의 최초 기동은 netguard 상태 검사에 의존한다. 네임스페이스 소유자 자체를 교체하는 작업은 종속 컨테이너를 함께 재생성하는 유지보수 작업이다.

### CV container shutdown

The edge CV site uses a separate Compose project. From its checkout, apply
`deployment/cv/compose-init.patch` from this repository to `compose.cpm.yaml`
with `git apply --unidiff-zero`, then run
`docker compose -f compose.cpm.yaml up -d --no-build cv`. Docker's built-in
init forwards SIGTERM to the Python server during host shutdown.

### NetGuard 정책 컴파일러

배포 호스트에는 TomoriLab/netguard 패키지 워크플로 실행 47161727907의 아키텍처별 Debian 패키지 `0.2.0-4`가 필요하다. 다운로드한 ZIP의 SHA-256을 해당 GitHub Actions 아티팩트의 digest와 대조한 뒤 설치한다.

최초 설치 시 프로젝트 디렉터리에서 `sudo python3 scripts/init-netguard-policies.py`를 실행한다. 운영 정책은 `/etc/netguard/cpm-*.policy` 다섯 개이며 초기화 도구는 기존 파일을 보존한다. `sudo netguard list`로 등록 상태를 확인한다. 공개 바인딩 주소 변경 시 icpm-web 정책의 HTTPS 목적지도 함께 갱신한다.

기동 전 렌더러는 이 파일의 입력·출력 기본값과 allow 행을 같은 네임스페이스의 nftables 체인에 삽입한다. 상태 검사, 인터페이스 조건, 복합 차단, NAT, 포워딩, 인증서 동적 집합은 기존 템플릿이 담당한다. 호스트에서 이 파일에 직접 `netguard apply`를 실행하면 적용 대상과 규칙 구성이 달라진다. 오프라인 예제 검증에는 `--use-policy-templates`를 사용한다.

### CPM 서비스 관리

운영 엣지에서는 패키지의 `netguard-compose@cpm.service`가 기존 Compose 프로젝트 `cpm`을 관리한다. 프로젝트 루트에 `compose.release.yaml`을 배포한다. `deployment/systemd/netguard-cpm.env.example`는 `/etc/netguard/instances/cpm.env`에, 인스턴스 드롭인 `60-cpm.conf`는 `/etc/systemd/system/netguard-compose@cpm.service.d/`에 설치한다. 네임스페이스 복구 서비스와 스크립트도 함께 배포한다.

인스턴스 등록은 `sudo netguard service create compose cpm`을 사용한다. 드롭인 설치 후 `sudo systemctl daemon-reload`와 `sudo netguard service check compose cpm`을 실행한다. 기존 `cpm.service`의 부팅 등록과 실행을 해제한 뒤 `sudo netguard service enable compose cpm --now`로 전환한다. 이후 상태와 로그는 `sudo netguard service status compose cpm`, `sudo netguard service logs compose cpm`으로 확인한다. `netguard service restart compose cpm`은 전체 CPM 프로젝트를 중단한 뒤 다시 시작한다.
