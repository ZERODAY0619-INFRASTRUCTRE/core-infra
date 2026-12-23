# 기존 운영에서 새 구조로 이전

이 문서는 기존 배포에서 패치 기반 저장소로 운영을 전환하는 절차다.
현재 운영 엣지는 `netguard-compose@cpm.service`가 관리한다. 기존 소스·설정은 복구용으로 보존한다.
서버별 전환 기록과 비밀값을 포함하는 백업은 Git에서 제외된 `deployment/backups/`에 보관한다.

## 변경과 검증 범위

PCPM의 원본 f1257934를 기준으로 통합한 뒤 당시 정식 릴리스 v1.11.2 (7e579175)로 갱신했다. ICPM 기준 f6ff473a 이후 원본 커밋 7개가
포함되어 ICPM 의존성/Caddy pin도 갱신된다. PCPM의 Authentik 포트/TLS 및 입력 검증 수정은
공통 기능으로 적용한다. Anubis는 PCPM에서만 켜진다. 네트워크 namespace, 방화벽,
공개 포트, 서비스 의존성, 볼륨 이름과 마운트 대상은 기존 계약을 유지한다.

## 설정 준비

먼저 `python3 scripts/app-source.py prepare`로 원본과 패치를 적용한다. 앱 submodule은 사용하지 않는다.

1. 루트 `.env.example`을 `.env`로 복사하고 [환경설정](ENV.ko.md)을 따른다.
   현재 준비본의 `.env`에는 기존 서버 주소만 보존되어 있고 자격증명은 비어 있다.
2. 기존 내부 앱 `.env` 다음 기존 `deployment/secrets/icpm.env` 순서의 최종 값을 읽어
   `SESSION_SECRET` → `ICPM_SESSION_SECRET`, `ADMIN_USERNAME` → `ICPM_ADMIN_USERNAME`,
   `ADMIN_PASSWORD` → `ICPM_ADMIN_PASSWORD`, `OAUTH_CLIENT_ID` → `ICPM_OAUTH_CLIENT_ID`,
   `OAUTH_CLIENT_SECRET` → `ICPM_OAUTH_CLIENT_SECRET`으로 루트 `.env`에 입력한다.
   PCPM도 같은 순서로 최종 값을 읽고 `PCPM_` 접두사를 붙인다.
   현재 기본 구성에서는 `OAUTH_CLIENT_*` 대신 각 앱의 `VERIFIED_OIDC_*` 네 값을 사용한다.
3. 기존 Tailscale 키는 `TS_AUTHKEY`, Anubis의 `ED25519_PRIVATE_KEY_HEX`는
   `ANUBIS_PRIVATE_KEY_HEX`로 입력한다. GeoIP 계정/키에는 `ICPM_` 또는 `PCPM_` 접두사를 붙인다.
4. 기존 루트의 프로파일, ClickHouse 비밀번호, BASE_URL과 SESSION_SECRET을 보존한다.
   새 배포에서는 서비스별 env 파일을 읽지 않는다. 모든 설정을 루트 `.env` 하나에 모으고 권한을 0600으로 한다.
5. `deployment/runtime` 디렉터리를 만들고 기존 관측기 사용자의 쓰기 권한을 보존한다.
   systemd service의 `/opt/infra`는 최종 설치 경로에 맞춰 변경한다.

Compose의 `environment`는 `.env`의 접두사 변수를 각 서비스가 기대하는 원래 이름으로 전달한다.
서버별 값과 비밀값은 `.env`에서만 바꾸고, 고정 내부 연결과 서비스 분리는 Compose로 관리한다.
`python3 scripts/render-config.py`가 방화벽·Caddy·Anubis 템플릿에 같은 환경값을 적용한다.
운영 전환은 [NetGuard 인스턴스 설치 절차](../README.md)를 따른다.

## 이미지와 컨테이너 이름 변경

1. 기존 프로젝트 이름과 볼륨 연결을 먼저 기록한다. CPM 운영 유닛은 `-p cpm`을 사용한다.
   컨테이너 이름을 바꾸려고 프로젝트 이름을 변경하면 다른 볼륨을 사용할 수 있다.
2. `./scripts/build.sh all`로 관리 웹, Caddy, Anubis, NetGuard와 ClickHouse를 빌드한다.
   GeoIPUpdate를 사용하는 환경은 `deployment/security-hardening/build-brotli-images.sh`도 실행한다.
   `python3 scripts/images.py web`처럼 구성 요소별 기본 빌드 태그를 확인한다.
3. 기존 `.env`의 `CPM_WEB_IMAGE`, `CPM_CADDY_IMAGE`, `CPM_ANUBIS_IMAGE`를 확인한다.
   기본 빌드를 사용하면 이 세 항목을 비운다. 다른 저장소의 이미지를 사용하면 전체 참조와
   일치하는 `CPM_WEB_TAG`, `CPM_CADDY_TAG`, `CPM_ANUBIS_TAG`를 각각 지정한다.
   예를 들어 웹의 태그가 `2.13.0-oidc-r2`라면 `CPM_WEB_TAG=2.13.0-oidc-r2`로 설정한다.
4. `docker compose --env-file .env --profile "*" config --images`로 이미지 목록을 확인한다.
   버전과 플래버를 바꾸면 Compose가 컨테이너를 다시 만든다. 같은 네트워크 네임스페이스를 쓰는
   서비스는 함께 전환한다. 외부 스크립트는 컨테이너 이름 대신 `docker compose ps -q icpm-web`처럼
   서비스 이름으로 조회한다. 고정된 컨테이너 이름은 단일 인스턴스용이다.
5. VPS용 `compose.images.yml`을 병합할 때도 기존 프로젝트 이름을 사용한다.
   Keycloak은 별도 프로젝트다. `deployment/keycloak/compose.names.yaml`을 단독으로 실행하지 않는다.
   비공개 기본 파일과 병합한 결과에서 실제 이미지 버전, 기존 네트워크, DB 경로를 확인한다.
   새 프로젝트로 이전할 때는 먼저 격리된 복구 시험을 마친 뒤 한쪽 DB에서만 쓰기를 허용한다.

### 서비스 교체와 부팅 검증

- Matrix 프록시의 이름은 `synapse`로 유지한다. 프록시 접근을 허용할 두 대상은
  `MATRIX_PCPM_PEER`와 `MATRIX_BRIDGE_PEER`로 지정한다. 기본값은 공유 네트워크의
  서비스 별칭 `pcpm-caddy-namespace`와 `bridge`다. 프록시 안에서 각 별칭이 의도한
  컨테이너의 주소 하나로만 해석되는지 확인한다. 교체와 재부팅 후에는 브리지 쪽에서
  Matrix 로그인 목록에 `m.login.sso`가 있는지 확인하고 브리지 준비 상태를 점검한다.
- 부팅 전후에 호출하는 Compose 명령에 같은 릴리스 설정을 적용한다. 이전 복구 프로필이
  공용 네트워크 네임스페이스를 다시 만들지 않도록 일반 기동 경로와 분리한다.
- Grafana가 Caddy의 네트워크 네임스페이스를 공유하면 Caddy를 먼저 시작한다.
  전송 컨테이너의 전체 ID와 이미지 다이제스트를 확인하고 웹 컨테이너의
  `HostConfig.NetworkMode`가 그 ID를 참조하는지 대조한다. 확인한 ID를
  `/etc/tomori-container-names/grafana-transport.env`에 `GRAFANA_TRANSPORT_ID`로
  저장하고 소유자만 읽고 쓸 수 있게 한다. Docker와 네트워크 준비 후에 기동하는 Grafana
  유닛에 [사전 기동 설정](../deployment/systemd/80-grafana-transport.conf.example)을
  적용한다. 전송 컨테이너를 교체하면 ID와 웹 컨테이너의 참조도 함께 갱신한다.
- OpenTelemetry Collector 0.167.0의 Prometheus 내보내기 설정에서 기존에
  `add_metric_suffixes: false`를 썼다면 `translation_strategy: UnderscoreEscapingWithoutSuffixes`로
  바꾼다. 두 이미지의 `validate` 명령으로 같은 설정을 검사하고 교체 후 재시작 횟수를 확인한다.
  [Prometheus exporter 설정](https://github.com/open-telemetry/opentelemetry-collector-contrib/blob/main/exporter/prometheusexporter/README.md)을 참고한다.
- 이미지를 바꾸면 표시 규칙도 새 이미지 ID와 컨테이너 ID로 다시 검증한다.
  이전 로컬 태그가 다른 이미지를 가리키면 새 빌드 번호를 지정하거나 이전 태그를
  복구용으로 보존한 뒤 진행한다. 재부팅 후 운영 계정의 `docker ps`와
  `docker inspect`를 대조해 이름, 태그와 실제 이미지 ID가 모두 일치하는지 확인한다.

### 교체할 이미지의 표시 규칙을 기동 전에 적용하기

Docker는 다이제스트로 고정한 이미지를 기본 목록에서 저장소 이름만으로 표시할 수 있다.
컨테이너 이름에 버전이 있어도 `IMAGE` 열은 별도로 확인한다. 배포 파일의
`저장소@sha256:…` 참조는 그대로 둔다. 앱이 이 참조를 검사하면 같은 이미지를 가리키는
로컬 ID로 바꿔도 기동이 실패한다.

1. 복귀에 필요한 기존 CLI 설정과 실행 계획을 저장소 밖에 백업한다. 실행 중인 다른
   서비스도 계획에 포함한다. 새 컨테이너는 Compose에서 이름을 지정하고
   `up --no-start --no-build --pull never`로 만든다. 이 단계에서 기존 컨테이너가
   교체될 수 있으므로 먼저 트래픽과 데이터 쓰기를 처리한다.
2. 아래 형식으로 전체 컨테이너 ID와 이미지 ID를 갱신한다. `sudo docker ps`를
   기준으로 운영하면 같은 Docker 컨텍스트와 CLI 설정을 쓰는 관리자 계정에서 실행한다.
3. `python3 scripts/release_names.py "$plan" --prepare`로 시작 전에 별칭을 적용한다.
   이 명령은 실행 중이거나 생성 직후인 컨테이너만 처리한다. 이름 변경과 서비스 기동은
   수행하지 않는다. 기존 `psFormat`을 교체할 때는 내용을 검토하고 출력된 SHA-256을
   `--previous-format` 인자로 전달한다. 기존 태그가 다른 이미지를 가리키면 중단한다.
4. `docker ps -a`에서 두 열의 버전과 플래버를 확인하고 검증한 컨테이너를 그대로 시작한다.
   서비스가 준비되면 `python3 scripts/release_names.py "$plan" --verify-all`로 기본
   `docker ps` 출력과 실제 이미지 ID를 검사한다. 누락된 컨테이너가 있으면 실패한다.
   일부 서비스만 점검할 때는 `--verify`를 쓴다. 재부팅 후에도 같은 검사를 반복한다.

MonitoRSS의 RabbitMQ는 `rabbitmq` 사용자로 실행한다. 루트로 시작하는 공식 이미지의
진입점은 데이터 디렉터리 아래 보호 파일의 소유권도 바꾼다. 기존 볼륨에서는 브로커 계정이
데이터와 쿠키를 읽고 쓸 수 있는지 격리 복원으로 먼저 확인한다. 전용 소켓과 인증서의
소유권과 권한을 유지하고 영구 큐는 이름까지 대조한다. 자동 삭제 큐는 클라이언트 재연결
후에 확인한다.

### 실행 중인 이미지 유지

이미지와 볼륨은 그대로 두고 이름만 정리하는 절차다. 먼저 기존 이름을 참조하는 감시 프로그램,
부팅 설정, DNS, `network_mode: container:...`와 복구 절차를 확인한다. 이름이 바뀌면
컨테이너를 제거하는 감시 프로그램은 기존 ID를 인계하도록 먼저 수정한다.
격리 환경에서 연결 유지와 원복을 확인한 뒤 실제 배포에 적용한다.

저장소 밖에 권한이 `0600`인 JSON 배열 파일을 만든다. 아래 예시의 자리에는
`docker inspect --format '{{.Id}} {{.Image}}'`로 확인한 전체 ID를 입력한다.
버전과 플래버는 빌드 명세나 실행 파일을 대조해 정한다.

```json
[
  {
    "id": "<full container ID>",
    "image_id": "sha256:<full image ID>",
    "name": "demo-cache-8.12.0-alpine",
    "tag": "localhost/tomori/redis:8.12.0-alpine",
    "keep_name": true
  }
]
```

다른 서비스가 기존 이름을 DNS 주소로 쓰면 `keep_name`을 켠다.
이 경우 기본 `docker ps`에는 `demo-cache-8.12.0-alpine (기존이름)`이 표시된다.
실제 이름을 바꿀 항목은 `keep_name`을 `false`로 설정한다. 같은 이미지를 쓰는 컨테이너도
각각 등록한다. 도구는 대상 이름과 이미지 식별자가 모두 일치할 때만 태그를 표시한다.

```sh
plan="$HOME/.config/container-release.json"
python3 scripts/release_names.py "$plan"
python3 scripts/release_names.py "$plan" --compose demo
python3 scripts/release_names.py "$plan" --apply
docker ps
docker ps --no-trunc --format '{{.Names}} {{.Image}}'
```

기본 실행은 계획만 검사한다. `--compose`는 해당 프로젝트의 서비스별 `container_name`만 출력한다.
결과를 저장소 밖에 보관하고 기존 Compose 파일 뒤에 병합해 `config`로 검증한다.
기동 시 기존 컨테이너를 재사용할 때는 `up --no-recreate --no-build --pull never`를 쓴다.
새 이미지 배포에는 별도 교체 절차가 필요하다.

`--apply`는 기존 이미지 ID에 로컬 태그를 붙이고 지정한 컨테이너에만 `docker rename`을 실행한다.
태그 충돌이나 DNS 이름 유실 위험이 있으면 중단한다. PID, 시작 시각, 마운트와 네트워크 연결을 대조한 뒤
현재 Docker CLI 사용자의 `config.json`에 [`psFormat`](https://docs.docker.com/reference/cli/docker/#customize-the-default-output-format-for-commands)을 저장한다.
다른 사용자나 명시적인 `--format` 출력에는 적용되지 않는다. 기존 사용자 지정 형식은 자동으로 덮어쓰지 않는다.

적용 전에 CLI 설정과 기존 이름을 비공개로 백업한다. 검사에 실패하면 변경한 이름을 역순으로 복원하며
추가한 로컬 태그는 남긴다. 적용 후에는 실제 서비스와 DNS를 다시 확인한다.
기존 이름으로 돌아가려면 같은 컨테이너 ID를 사용해 역순으로 이름을 복구하고 이전 CLI 설정과 기동 파일을 복원한다.
계획, 생성한 설정, 검사 결과와 백업은 커밋하지 않는다.

## 전환 시점

- 위에서 확인한 이미지 태그와 실제 실행할 이미지 ID를 대조한다.
- 운영 DB·볼륨과 기존 환경설정 백업을 준비하고 기존 이미지 ID/태그를 기록한다.
- 기존 Compose 프로젝트 이름 `cpm`과 볼륨이 맞는지 확인한다. 운영 유닛은 `-p cpm`을 지정해 기존 `cpm_*` 볼륨을 사용한다.
- 기존 서비스 관리 방식과 systemd 타이머를 함께 전환한다. 같은 서버에서 두 구성을 동시에 올리지 않는다.
- 새 설치 경로에서 `python3 deployment/validate.py`로 실제 비밀값/방화벽 계약을 검사한다.
  이후 계획한 점검 시간에 서비스를 전환하고 네임스페이스 의존 서비스도 함께 재생성한다.
- 두 관리 UI 로그인, OAuth 역할 동기화, Keycloak 보호 경로, 외부 Anubis, 인증서,
  오류 페이지의 진단 복사, Metrics, ClickHouse를 확인한다. 관측기 systemd 경로도 확인한다.

이전 투표 수집기가 있는 설치에서는 전환 후 다음 명령으로 해당 컨테이너를 정리한다. 기존 투표 기록은 명명된 볼륨에 남는다.

```sh
docker ps -aq --filter label=com.docker.compose.project=cpm --filter label=com.docker.compose.service=pcpm-feedback | xargs -r docker rm -f
```

문제가 생기면 새 구성을 중지하고 기존 Compose/이미지/설정으로 복귀한다. DB 스키마가 바뀌었다면
이전 DB 백업 복원 여부를 먼저 판단한다. `docker compose down -v`는 사용하지 않는다.

`./scripts/validate.sh`는 비밀값 없이 구조만 검증한다. 운영 로그인/실제 배포 검증을 대신하지 않는다.

## v1.11.2 배포 점검

기존 공통 앱 이후 변경은 gRPC v1.83.1 → v1.83.2와 로그 권한 관련 주석/진단 안내다.
이 구간에 추가된 DB 마이그레이션은 없다. TOMORI 및 인스턴스 분리 설정은 유지한다.
현재 두 Caddy의 `/logs`는 named volume이다. 추후 bind mount로 변경하면 Caddy UID/GID에
디렉터리 읽기·쓰기·실행 권한을 줘야 로그 압축·삭제가 동작한다.
`waf-audit.log`는 web의 보조 그룹(GID 10000)이 쓸 수 있어야 읽은 로그를 비울 수 있다.
운영 파일 권한은 이번 소스 갱신에서 변경하지 않는다.

## 전환 후 운영 확인

```sh
sudo netguard service status compose cpm
python3 deployment/validate.py --live
systemctl status cpm-tailnet-observer.timer
```

`--live`는 Keycloak 단독 서비스 계약, 실제 네트워크 namespace 연결과
두 web의 ClickHouse 연결을 검사한다. 추가로 두 관리 UI 로그인과 인증된 API 조회,
OAuth 제공자 discovery, 기존 DB 무결성·주요 데이터 개수·프록시 호스트 보존을 확인한다.
OAuth discovery 성공만으로 실제 사용자의 SSO 로그인·역할 동기화까지 검증되지는 않는다.

서비스 중지 후 모든 named volume을 백업하고 체크섬을 기록해야 한다. 복구용 Compose에는
프로파일 서비스를 포함하고 이미지 ID를 고정한다. 기존 DB 복원은 전환 이후 데이터를
되돌리므로, 장애 원인과 스키마 호환성을 확인한 후 별도로 판단한다.

관측기 systemd unit의 `ExecStart`와 `ReadWritePaths`를 새 저장소의 절대 경로로 바꾸고
`systemctl daemon-reload` 후 service와 timer를 시작한다. 전환 완료 후 모든 컨테이너의
Compose 작업 경로와 bind mount가 새 저장소를 가리키는지 확인한다.
