# PCPM에서 관리하는 Continuum Router

PCPM의 **Proxy Hosts**에서 공개 도메인, 인증서, 업스트림과 사용 여부를 관리한다.
PCPM은 Unix 소켓으로 요청을 보낸다. 소켓 수신기는 `GET /v1/models`와
`POST /v1/chat/completions`, `POST /v1/responses`만 허용한다. 모든 경로에서 쿼리 문자열을 받지 않는다.
기존 추론 키와 공급자는 AI:GO 관리 CLI로 관리한다. [키별 모델 권한](ACCESS.ko.md)을
사용하면 별도 발급한 키를 특정 백엔드와 모델로 제한할 수 있다.

PCPM 뒤의 [Caddy 수신기](https://caddyserver.com/docs/caddyfile/directives/request_body)는
[Cloudflare Free의 업로드 한도](https://developers.cloudflare.com/support/troubleshooting/http-status-codes/4xx-client-error/error-413/)에
맞춰 요청 본문을 100MB(100,000,000바이트)까지 허용한다. 격리 시험에서 수신기는 이보다
1바이트 큰 요청에 413을 반환했다. Continuum Router 2.3.1의 채팅 API는 별도로
10MiB(10,485,760바이트)까지 처리했고 1바이트를 초과하면 413을 반환했다.
업그레이드 때 두 경계를 각각 재검증한다. 모델의 컨텍스트 길이는 요청 크기와 별개다.

## 이미지 준비

[AI:GO 2.1.0-canary.261217](https://github.com/lablup/backend.ai-go-releases/releases/tag/v2.1.0-canary.261217)의
서버에 Continuum Router 2.4.0이 포함된다. 이 디렉터리에서 대상 CPU용 파일을 준비한다.
이 버전은 추론 키에 파일 권한을 추가하므로 Compose에서 파일 API에 관리자 권한을 요구한다.

```sh
set -eu
arch=$(uname -m)
mkdir -p dist
for component in server cli; do
    archive="aigo-$component-linux-$arch.tar.gz"
    curl -fLSs "https://github.com/lablup/backend.ai-go-releases/releases/download/v2.1.0-canary.261217/$archive" -o "dist/$archive"
    (cd dist && grep -F "  $archive" ../SHA256SUMS | sha256sum --strict --check -)
done
docker build --network=none -t localhost/tomori/aigo:2.1.0-canary.261217-continuum-2.4.0-r2 .
```

기존 Caddy TLS 이미지를 재사용한다. 두 이미지의 출처와 플랫폼을 확인한 뒤
`docker image inspect -f '{{.Id}}' IMAGE`로 얻은 전체 ID를 각각 기록한다.
서비스는 시작 전에 두 ID를 대조한다. 태그가 가리키는 이미지가 바뀌면 기동을 중단한다.

## 첫 기동

배포 파일은 Git 밖의 `/opt/continuum-router`에 설치한다. 디렉터리 권한은 0700,
`.env`는 0600, 컨테이너가 읽는 `server.toml`과 `Caddyfile`은 0644로 한다.
`.env.example`을 복사해 다음 값을 채운다.

| 변수 | 설정 |
| --- | --- |
| `TAILSCALE_NAMESPACE` | CPM의 실행 중인 Tailscale 네임스페이스 컨테이너 이름 |
| `UPSTREAM_BASE_URL` | Tailscale IPv4 주소와 포트만 포함한 HTTP 주소. 경로와 끝의 슬래시는 생략한다. |
| `PUBLIC_HOST` | PCPM에 등록할 도메인. DNS 프록시는 활성화한다. |
| `AIGO_STATE_DIR` | UID와 GID 41983 소유의 0700 전용 디렉터리. 최초 한 번만 `settings.initial.json`을 `settings.json`으로 복사한다. |
| `CA_BUNDLE` | 호스트의 신뢰할 수 있는 CA 번들 파일 |
| `PCPM_SOCKET_DIR` | PCPM Caddy의 `/config` 볼륨 아래 `continuum-router` 디렉터리의 호스트 경로. 소유자는 65532:10000, 모드는 2710이다. |
| `AIGO_IMAGE_ID`, `CADDY_IMAGE_ID` | 승인한 로컬 이미지의 전체 SHA-256 ID |
| `METRICS_TOKEN_FILE` | 추론 키와 다른 32바이트 난수의 16진수 표현을 담은 파일. UID 41983 소유, 권한 0600으로 준비한다. |
| `METRICS_PKI_DIR` | UID 65532 전용 디렉터리. [메트릭 수집 준비](observability/README.md)에 따라 서버 키와 인증서, 클라이언트 인증서 검증용 CA를 넣는다. |

두 컨테이너는 CPM의 Tailscale 네트워크를 공유한다. 호스트 포트는 게시하지 않는다.
[헤드리스 서버](https://go.backend.ai/ko/manual/advanced/headless-mode/)는 관리 API를
루프백에 바인딩한다. 이 버전은 로컬 모드에서 키 없이 추론을 허용하므로
`external_access`를 켜고 관리 주소를 명시한다. `--external` 플래그는 사용하지 않는다.
관리 API와 추론 리스너가 다른 장치에 노출되지 않도록 CPM 입력 체인의 기본 차단,
Tailscale 인바운드 차단과 모델 서버 경로를 기동 전에 확인한다.

관리 키를 새 상태 디렉터리에서 한 번만 만든다. 아래 명령은 배포 디렉터리에서 실행한다.
관리 키와 사용자 키 파일은 별도의 비공개 디렉터리에 보관한다.

```sh
set -eu
umask 077
set -C
set -a
. ./.env
set +a
mkdir -m 0700 credentials
docker compose run --rm --no-deps -T router --config /etc/aigo.toml --generate-admin-key >credentials/bootstrap
awk '/^  sk-admin-/{print $1}' credentials/bootstrap >credentials/admin
test "$(wc -l <credentials/admin)" = 1
rm credentials/bootstrap
install -m 0644 continuum-router.service /etc/systemd/system/
systemctl daemon-reload
systemctl start continuum-router
```

## 공급자와 사용자 키

AI:GO 2.0.4는 사설망 접근을 허용해도 Tailscale의 공유 주소 대역에 속한 공급자를 거부할 수 있다.
기존 수신기의 루프백 포트에서 위 두 경로만 고정된 모델 서버로 전달한다. 공개 호스트에서
이 포트로 직접 연결하지 않는다. 추론 키와 쿠키는 모델 서버로 전달하지 않는다.
관리 토큰은 표준 입력으로 전달한다. 사용자마다 별도 키를 발급한다.
공급자 등록은 한 번만 실행한다. 아래 예시는 업스트림 자체에 별도 키가 없는 경우다.

```sh
router_cli() {
    docker compose exec -T router sh -ec '
        read -r BACKEND_AI_GO_TOKEN
        export BACKEND_AI_GO_TOKEN
        exec aigo -e http://127.0.0.1:8001 -o json "$@"
    ' aigo "$@" <credentials/admin
}
router_cli provider add custom --name Tailnet --base-url http://127.0.0.1:39081/v1 --allow-private-network >credentials/provider.json
router_cli key create --name first-client --scopes inference_read,inference_write >credentials/client.json
router_cli router config | jq -e '.api_keys.mode == "blocking"'
```

`credentials/client.json`의 `.data.secret`만 해당 사용자에게 비공개로 전달한다.
원본 상태에는 관리자와 키 정보가 있으므로 백업은 암호화한다.

외부 공급자로 [Mindlogic BAZE](BAZE.md)를 추가할 수 있다. 기존 사용자 키로
호출한 BAZE 모델의 사용량은 해당 공급자 계정에 청구된다. 기본 배포는
Tailnet만 사용하며 BAZE 설정이나 모델 목록이 필요 없다.

## 모니터링

[수집 설정과 Grafana 대시보드](observability/README.md)를 참고한다.
메트릭은 Tailscale 전용 경로로 전달한다. 공개 PCPM 호스트에는 추론 경로 두 개만 유지한다.

## 공개와 복귀

1. 소켓에서 키 누락과 잘못된 키에 401이 오는지 확인한다. 유효한 키로 모델 목록과 짧은 채팅을 확인한다.
   관리, 메트릭, 파일 경로와 허용하지 않은 메서드는 404여야 한다. 재기동 후 같은 키로 다시 검사한다.
2. PCPM의 **Proxy Hosts**에서 `Continuum Router`를 추가한다. 도메인은 `PUBLIC_HOST`,
   업스트림은 `unix//config/continuum-router/api.sock`으로 지정한다. 도메인을 포함하는 인증서를
   선택하고 HTTPS 강제와 HSTS를 켠다. API에는 브라우저용 인증 페이지를 연결하지 않는다.
3. 공개 주소에서도 같은 검사를 반복하고 스트리밍 종료를 확인한다. SDK 기본 주소는
   `https://${PUBLIC_HOST}/v1`이다. 인증은 `Authorization: Bearer <추론 키>`로 전달한다.
   검증이 끝나면 `systemctl enable continuum-router`로 자동 시작을 켠다.
4. 공개를 중단하려면 PCPM에서 해당 호스트만 비활성화한다. 서버까지 중지하려면
   `systemctl disable --now continuum-router`를 실행한다. 상태와 키 파일은 유지한다.
   재개할 때는 CPM 네임스페이스, 이미지 ID와 소켓 응답을 다시 확인한 뒤 호스트를 활성화한다.

## 요청별 SSE 대기 시간

백엔드별 대기 시간과 종료 사유는 [Adaptive SSE 익스포터와 Grafana 설정](observability/README.md#adaptive-sse-익스포터)을 따른다.

선택형 `compose.adaptive.yaml`은 Rust 런처와 스트림 처리기에 같은 설정 파일을
읽기 전용으로 마운트한다. `cp adaptive.conf.example adaptive.conf`로 시작한다.
실제 설정은 Git에서 제외한다. 각 백엔드에 대해 다음 형식으로 한 줄씩 작성한다.

```ini
route.tailnet-example = 39091 39081
route.baze-example = 39096 39086
```

`route.` 뒤에는 AI:GO 백엔드 이름을 정확히 적는다. 첫 포트는 처리기가 수신하는 포트이고
둘째는 기존 Caddy의 대상 포트다. 사용하지 않는 예시 경로는 삭제한다. 대상은 IPv4 루프백으로
제한한다. 백엔드 이름과 대상 포트가 AI:GO 설정과 일치해야 한다. 포트 중복, 알 수 없는 키,
모델별 시간 재정의, 원본 청크 제한보다 낮은 라우터 상한은 기동 시 거부한다.
`metrics_port`를 바꾸면 외부 수집기의 Caddy 경로도 맞춘다. 인증 토큰은 파일에 넣지 않는다.

설정은 시작할 때 읽는다. 변경 후 두 서비스를 함께 다시 만든다. 실행 중에는 요청별 대기
시간과 프리필 입장을 자동으로 조절한다. 아래 수치는 예시 파일 기준이다. 런처는 AI:GO 원본을 보존하고
실행용 YAML에 수신 포트와 스트리밍 `first_byte`(255초) 및 `chunk_interval`(195초) 상한을 적용한다.
비스트리밍 요청의 첫 응답과 전체 시간 제한은 유지한다.

### OpenAI Chat Completions와 Pi

Responses API는 `POST /v1/responses`로 요청한다. 응답 ID로 조회하거나 취소하는 경로는 공개하지 않는다.
첫 SSE 데이터 전의 주석과 빈 줄을 제거해 라우터가 연결 유지 신호를 첫 토큰으로 집계하지 않게 한다.
이후 추론 필드, 분할된 tool_calls, finish_reason 뒤의 usage와 [DONE]은 그대로 전달한다.
백엔드의 429와 Retry-After를 유지한다. 자체 HTTP 오류는 JSON error 객체로 보낸다.
이벤트 경계에서 대기 시간이 끝나면 stream_idle_timeout 오류를 보내고, 이벤트 중간이라면
JSON을 오염시키지 않도록 연결을 종료한다.

### 계산 기준과 동적 스케줄링

- 요청 본문 128 KiB마다 기본 60초에 15초를 더한다. 본문에는 도구와 이미지도 포함된다.
- 다른 요청당 10초씩 최대 60초를 더한다. 같은 경로의 로컬 요청 수,
  `continuum_backend_http_in_flight`에서 각각 자신 한 건을 뺀 값, 현재 프리필 중인
  다른 요청 바이트 합계(`128 KiB` 단위) 중 큰 값을 사용한다.
- `continuum_backend_ttft_seconds_sum`과 `_count`의 구간 증가량으로 첫 토큰까지 걸린
  평균 시간을 구한다. `source="streamed_first_token"`만 사용한다. 새 표본에 40%,
  이전 평균에 60% 가중치를 주고 평균 절대 편차(MAD)와 감쇠 피크(`max(ewma + 2*mad, decayed_peak)`)를
  함께 추적해 로컬 모델의 변동성 큰 응답 시간을 반영한다. 5초 초과분은 올림해 최대
  `ttft_limit_seconds`(45초)를 더한다. 첫 수집은 기준값만 저장한다.
- 청크 간격(`chunk_interval`) 단계에서는 토큰 단위 평균으로 꼬리 지연이 희석되지 않도록
  스트림별 최대 프레임 간격을 기록하고, 진행 중 `ttft_grace_seconds`를 넘는 공백이
  해소되는 즉시 피크 엔벨로프에 반영한다. 청크 간격 가산은 `gap_limit_seconds`(기본값은
  `ttft_limit_seconds`, 예시 120초)와 `gap_expiry_seconds`(기본값은 `ttft_expiry_seconds`,
  예시 600초) 안에서 TTFT 가산과 큰 값을 사용한다.
- 첫 데이터 전(`first_byte`)은 `first_byte_minimum_seconds`~`first_byte_maximum_seconds`(예시 60~240초),
  첫 데이터 이후(`chunk_interval`)는 `minimum_seconds`~`maximum_seconds`(예시 60~180초)를
  별도 상한으로 적용한다. 한 무응답 구간 안에서는 피어가 종료되어도 마감 시각이 줄어들지 않도록
  구간 최고 예산을 유지하고, 다음 SSE `data` 필드가 도착하면 시계와 구간 예산을 초기화한다.
  라우터 2.4.0은 백엔드의 첫 주석도 TTFT로 집계할 수 있어 연결 유지 신호는 라우터에서만 보낸다.
- `prefill_bytes_budget`은 경로별로 동시에 프리필을 처리할 요청의 바이트 합계를 제한한다.
  예시 설정과 운영 상한은 모두 4.8 GB(4,800,000,000바이트)다. 값을 생략하면 1 MiB가 적용되고
  `0`으로 설정하면 제한이 해제된다. 단일 요청의 크기 제한은 별도로 적용한다.
  유휴 상태에서는 예산을 넘는 요청도 하나씩 허용한다.
  첫 SSE `data`가 도착하거나 요청이 취소되면 점유량을 반환한다. 승인 직후 취소된 요청도 포함한다.
- 승인부터 첫 SSE 데이터까지 걸린 시간을 경로별로 최대 128건까지 기록한다. 대기열에서 보낸 시간은
  제외한다. `ttft_expiry_seconds` 이내 표본의 P50, P90, P95를
  `continuum_adaptive_local_ttft_p{50,90,95}_seconds`로 노출한다. 첫 응답 제한 시간은
  같은 크기 구간의 P95와 라우터 지연 가산 중 큰 쪽을 따른다. 구간 표본이 4건 미만이면 전체 P95를 쓴다.
- 프리필 예산은 `step_bytes`와 설정 상한 사이에서 조절한다. 유예 시간을 넘기면 남은 조절 폭을
  첫 응답 지연 시 75%, 디코딩 공백 시 50%로 줄인다. 지연이 크면 더 줄이고 응답 헤더 또는
  SSE 유휴 시간 초과 시 최솟값으로 내린다. 마지막 감축 이후 수집 주기마다 전체 조절 폭의
  1/16씩 회복한다. 진행 중인 정체는 별도로 예산을 제한하며 자신의 제한 시간을 늘리지 않는다.
- 대기열은 예상 비용이 낮은 순서로 처리한다. 선두 요청이 남은 예산에 들어가지 않으면 최대 3건까지
  먼저 보낸다. `aging_seconds`가 지나면 도착 순서를 보장하고 추월을 중단한다.
  경로별로 예산 반환과 부하 변화 시 즉시 재평가하며 1초마다 다시 확인한다.
  초당 승인 건수는 `rate(continuum_adaptive_prefill_queue_seconds_count[5m])`로 확인한다.
- 선택 입력으로 기존 수집 대상에서 `continuum_backend_prefill_tokens_per_second`,
  `continuum_backend_prompt_tokens_per_byte`, `continuum_backend_kv_cache_hit_ratio` 게이지를 읽는다.
  세 값은 같은 `backend`와 `size` 라벨을 사용한다. `small`은 `step_bytes` 이하,
  `medium`은 그 초과부터 4배 이하, `large`는 나머지다. 예상 시간은 요청 바이트 수에
  바이트당 토큰 수와 미적중 비율을 곱한 뒤 초당 처리 토큰 수로 나눈다. 적중률 범위는 0~1이다.
  세 값이 없거나 유효하지 않으면 같은 크기 구간의 P50을 사용한다. 표본이 4건 미만이면
  요청 바이트 수로 정렬한다. 예상 시간은 유예 시간당 한 단계로 환산하며 예산 점유량은 바이트로 계산한다.
- 메트릭은 루프백 9090에서 수집 후 10초 간격으로 갱신한다. 제한은 2초와 2 MiB다.
  30초가 지난 표본은 무시하고 로컬 요청 수와 본문 크기를 쓴다. TTFT 표본은 `ttft_expiry_seconds`(120초),
  청크 간격 표본은 `gap_expiry_seconds`(예시 600초) 동안 새 관측이 없으면 폐기한다.

### 백엔드 헬스 체크, 재시도, 모델 집계와 응답 캐시 (Valkey)

런처는 `adaptive.conf`의 선택 항목으로 아래 정책을 실행용 YAML에 검증 후 주입한다.

- **백엔드별 `health_check`와 `replay`**: `health.<백엔드> = <경로> <타임아웃> <주기> <워밍업주기>`
  형식으로 `/v1/models` 직접 프로브를 지정해 내장 404 폴백(5분 캐시)을 피한다.
  과금되는 외부 공급자에는 `replay.<백엔드> = disabled`를 지정해 중복 재전송을 막는다.
- **전역 `retry`와 `model_aggregation`**: 단일 백엔드 재시도 폭주를 막기 위해
  `retry_max_attempts = 1`, `retry_status_codes = 502,503`, `retry_errors = connection_error`를
  권장한다. 정적 카탈로그 환경에서는 `model_cache_ttl_seconds = 300`, `model_allow_force_refresh = false`로
  백그라운드 팬아웃을 줄인다.
- **응답 캐시(`response_cache`)와 Valkey**: `response_cache_backend`는 `off`, `memory`, `redis`를
  지원한다. `memory` 모드는 `temperature == 0` 또는 미지정 요청을 라우터 메모리(기본 128건, 5분 TTL,
  최대 256 KiB 응답 / 1 MiB 스트림 버퍼)에 캐시한다. `redis` 모드는 선택형
  [compose.valkey.yaml](compose.valkey.yaml)과 [valkey.conf](valkey.conf)를 함께 사용하며,
  루프백 전용 TLS 1.3(`127.0.0.1:6380`, `rediss://`)과 `fallback_to_memory: true`(fail-open)로 동작한다.
  비밀번호는 UID `41983`(`ROUTER_VALKEY_PASSWORD_FILE`)과 UID `999`(`VALKEY_PASSWORD_FILE`) 각각의
  `0600` 전용 파일로 마운트하며, YAML이나 `.env`에는 비밀번호 원문을 기록하지 않는다.
  공개 Caddy 수신기는 `X-Cache` 헤더를 제거해 외부에 캐시 적중 여부를 노출하지 않는다.

### 빌드와 복귀

기본 AI:GO 이미지를 먼저 검증한다. 컨테이너와 호환되는 libc 또는 정적 musl을 사용해 대상 아키텍처의 호스트에서 이 디렉터리를 기준으로 실행한다.

```sh
set -eu
image=$(python3 ../../scripts/images.py continuum-adaptive --revision "${REVISION:?Set a new positive revision}")
existing=$(docker image ls -q "$image")
if [ -n "$existing" ]; then
    echo "Image tag already exists: $image" >&2
    exit 1
fi
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
for package in launcher adaptive; do
    (cd "$package" && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings &&
        cargo test --locked && cargo build --locked --release)
    cp "$package/target/release/continuum-$package" "$stage/"
done
docker build --network=none --pull=false -f adaptive/Dockerfile -t "$image" --iidfile "$stage/iid" "$stage"
id=$(docker image inspect -f '{{.Id}}' "$image")
test "$id" = "$(cat "$stage/iid")"
printf '%s %s\n' "$image" "$id"
```

빌드 전에 같은 버전에서 아직 쓰지 않은 양의 정수를 `REVISION`으로 내보낸다.
태그는 Cargo 버전에 따라 `localhost/tomori/continuum-adaptive:<버전>-rust-r<번호>`로 생성한다.
비공개 환경 파일의 `ADAPTIVE_IMAGE_ID`에 검증된 이미지 ID를 넣는다.
오버레이를 기존 COMPOSE_FILE 목록 끝에 추가한다. 메트릭 키만 읽기 전용으로 공유한다.
운영 전 격리망에서 65초 청크 공백을 넣어 짧은 요청의 제한과 128 KiB 이상 요청의
두 번째 데이터 및 정상 종료를 확인한다. 오류 응답에도 [DONE]이 올 수 있으므로
error 이벤트를 함께 검사한다. 복귀 시에는 기존 오버레이 목록으로 스택을 내린 뒤
adaptive 항목을 빼고 기본 이미지로 시작한다. PR 검토와 복귀 시험이 배포보다 먼저다.

### 격리 시험에서 메트릭 효과 구분하기

같은 ARM64 이미지와 합성 OpenAI 백엔드를 외부 연결 없는 네트워크에서 실행한다.
운영 키와 모델 응답은 사용하지 않는다. 각 대조군에서 라우터를 새로 시작한다.

1. 기본 60초 정책에서 첫 data 이후 65초를 기다렸다가 다음 data를 보낸다.
   응답 본문의 `chunk_interval` 오류와 `timeout_ms=60000`을 확인한다.
2. 적응형 정책을 켜고 128 KiB 이상의 요청으로 같은 간격을 시험한다.
   첫 토큰 표본 없이도 두 번째 data와 정상 종료가 와야 한다.
3. 128 KiB 미만 요청 하나를 즉시 끝내고 첫 수집을 기다린다. 다음 요청은
   응답 헤더 직후 22초를 기다린 뒤 첫 data를 보낸다. 수집 후 TTFT 합계가
   약 22초 증가해야 한다. 15초로 측정되면 프록시가 첫 토큰 전에 주석을 보냈는지 확인한다.
4. 다른 요청이 없는 상태에서 128 KiB 미만 요청에 65초 공백을 넣는다.
   이때는 최근 TTFT 가산으로 완료돼야 한다. 표본이 만료된 뒤에는 동일한 짧은 요청이
   60초에 `timeout_error`로 끝나야 한다.

### 동시 연결과 지연 측정

`worker_threads = auto`는 프로세스에 할당된 병렬도에 맞춰 Tokio 작업 스레드를
최대 8개 사용한다. 기존 설정에서 이 항목을 생략해도 같다. 1~64 사이의 정수로
직접 지정할 수 있다. `connections_per_route`는 백엔드별 동시 연결 수와 수신 대기열
크기를 설정한다. 대기열에는 커널 상한도 적용된다. 기본값은 256이다.
연결당 클라이언트 소켓과 업스트림 소켓을 각각 사용할 수 있으므로 한도를 높일 때는
파일 디스크립터와 컨테이너 메모리 사용량을 함께 확인한다.

같은 HTTP/1 연결에서 이전 응답 처리가 끝난 경우에만 업스트림 연결을 재사용한다.
Hyper가 전송 전 실패한 요청을 돌려준 경우에만 새 연결로 보낸다.
SSE 프레임이 오면 마지막 수신 시각을 기록하고, 타이머가 깨어날 때 부하와
무응답 시간을 다시 계산한다. 두 소켓 모두 TCP_NODELAY를 사용한다.

다음 예제는 운영 경로와 분리된 루프백에서 실행한다. `adaptive` 디렉터리에서
Bash로 실행하며 입력은 1 KiB 문자열을 포함하는 합성 채팅이다.

```bash
set -eu
cargo build --locked --release --bins --examples
work=$(mktemp -d)
export ADAPTIVE_CONFIG="$work/fixture.conf" METRICS_TOKEN_FILE="$work/token"
unset ADAPTIVE_EXPORTER_PORT
printf '%064d' 1 > "$METRICS_TOKEN_FILE"
sed -e '/^route.baze-example/d' -e 's/39091 39081/24401 24402/' \
    -e 's/metrics_port = 9090/metrics_port = 24403/' \
    -e 's/connections_per_route = 256/connections_per_route = 1024/' \
    ../adaptive.conf.example > "$ADAPTIVE_CONFIG"
target/release/continuum-adaptive &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; unlink "$ADAPTIVE_CONFIG"; unlink "$METRICS_TOKEN_FILE"; rmdir "$work"' EXIT
sleep 1
kill -0 "$pid"
target/release/examples/latency 24401 24402 1024 20 2
```

인자는 처리기 포트, 모의 백엔드 포트, 동시 연결 수, 연결당 요청 수, 청크 간격(ms) 순이다.
각 연결에서 한 응답을 끝까지 읽은 뒤 다음 요청을 보낸다. `first_us`와 `total_us`는
각각 요청 시작부터 첫 본문과 응답 완료까지의 P50·P95·P99(µs)다.
최초 클라이언트 연결 시간은 제외한다. 처리량이 변하면 다음 요청의 도착률도 바뀐다.
모델 추론, Caddy, 외부 네트워크가 포함된 운영 지연은 별도로 측정한다.
