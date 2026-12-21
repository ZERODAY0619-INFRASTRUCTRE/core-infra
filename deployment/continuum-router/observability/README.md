# Continuum Router 메트릭

기존 Prometheus에서 15초마다 수집하고 Grafana의 `AI Telemetry` 폴더에 표시한다.
수집 경로는 Tailscale Serve의 TCP 전달, 기존 Caddy 수신기의 상호 TLS, 라우터의 전용
Bearer 인증을 차례로 거친다. 공개 PCPM 호스트의 `/metrics`는 404를 유지한다.

## 설정이 적용되는 시점

AI:GO는 시작할 때 `router_config.yaml`을 다시 만든다. 관리 API의
`[metrics]` 설정과 Continuum Router의 Prometheus 인증 설정은 별개다.
`launcher`는 AI:GO가 생성한 원본을 보존하고 `/run/aigo`의 전용 tmpfs에 적용본을
만든 뒤 번들 라우터로 프로세스를 교체한다. 적용본에는 환경 변수 참조만 쓴다.
이미지 버전을 바꿀 때는 실행 인자와 YAML 구성이 여전히 맞는지 재기동 시험으로 확인한다.

## 전용 경로 준비

1. Git 밖에서 `umask 077`을 적용하고 `openssl rand -hex 32`로 토큰을 생성한다.
   같은 값을 라우터의 `METRICS_TOKEN_FILE`과 Prometheus의 `token`에 저장한다.
   추론 키, 관리자 키, 토큰 원문은 환경 파일이나 명령행 인자로 전달하지 않는다.
2. 서버와 클라이언트에 전용 인증서를 각각 발급한다. 서버 인증서의 DNS SAN은
   Prometheus에서 조회하는 대상의 MagicDNS 전체 이름과 일치해야 한다.
   서버용 신뢰 체인과 클라이언트용 신뢰 체인을 분리한다. 인증서와 키는 PEM 형식을 쓴다.
   CA 개인 키를 수신기나 Prometheus에 배포하지 않는다.
3. 수신기에는 `server.crt`, `server.key`, `client-ca.crt`만 마운트한다.
   Prometheus에는 `/etc/prometheus/targets/continuum/` 아래에
   `server-ca.crt`, `client.crt`, `client.key`, `token`, `endpoints.yml`을 둔다.
   각 디렉터리는 해당 프로세스만 읽도록 제한한다.
4. Tailscale 컨테이너에서 다른 서비스가 사용하지 않는 포트를 선택한다.
   아래 명령은 `SCRAPE_PORT`를 설정한 뒤 실행한다. 기존 전달 규칙을 보존한다.

```sh
tailscale serve status
tailscale serve --bg --tcp="${SCRAPE_PORT}" tcp://127.0.0.1:39082
tailscale serve status
```

5. `endpoints.yml`에는 실제 대상 하나를 `- targets: ["<MagicDNS 이름>:<포트>"]`
   형식으로 넣는다. [수집 작업](prometheus-job.yml)을 기존 `scrape_configs` 목록에
   추가하고 `promtool check config`로 검증한 다음 Prometheus 설정을 다시 읽는다.
   한 작업에 여러 서버를 등록하려면 고정된 `instance` 레이블부터 변경한다.
6. `up{job="continuum_router"}`가 1인지 확인하고 [라우터 상태](continuum-router.json)와
   [키별 토큰 사용량](continuum-usage.json)을 같은
   Grafana 파일 프로비저닝 디렉터리에 설치한다. 데이터 소스 UID는 `prometheus`다.
   Grafana에서 다른 UID를 쓰면 설치본의 참조를 함께 바꾼다.

## 키별 사용량과 개인정보

Continuum Router 2.4.0에서 검증했다. 일반 응답과 스트리밍의 입력·출력은
`llm_tokens_total`로 집계한다. 기존 `model_tokens_processed`는 일부 스트리밍을
반영하지 않아 대조용으로만 남긴다. 두 값을 더하거나 차이를 스트리밍 사용량으로
간주하지 않는다. 응답 형식 자체는 토큰 카운터의 레이블이 아니다.

| 지표 | 조회 범위 |
| --- | --- |
| `llm_tokens_total` | 키 별칭, 모델, 백엔드, 입력·출력, 처리 결과 |
| `request_rejected_total` | 백엔드 선택 전 거부 단계와 키 별칭. 인증 전 요청과 상태 점검도 포함 |
| `model_usage_total` | 모델·백엔드별 사용 건수. 키별 호출 수로 환산하지 않음 |
| HTTP, 첫 응답, 캐시, 대기열 | 패널에 표시한 백엔드 또는 전체 라우터 범위 |

Prometheus는 수집 중 `api_key_id`와 `key_id`를 같은 규칙으로 가명 처리한다.
`hashmod` 결과를 `key_alias`에 기록하고 원본·임시 레이블, 이메일, URL은 저장 전에
제거한다. `api_key_info`는 수집하지 않는다. `unattributed`, `invalid`, `other` 등은
라우터가 만든 집계 버킷이다. 키 수에서 제외하며 별칭이 없는 값은 `missing`으로 표시한다.

고정된 64비트 가명은 키가 바뀌지 않는 한 재시작 후에도 같다. 비밀키를 사용하는 방식이
아니므로 원본 식별자를 아는 사람이 대조할 수 있고 충돌 가능성도 있다. 추측하기 어려운
무작위 식별자만 사용한다. 수집 전 원본에는 식별자가 있으므로 전용 경로 접근을 제한한다.
대시보드 필터는 접근 제어 수단이 아니다. 키와 모델이 늘면 샘플 한도 사용률을 확인한다.

## 누적값과 선택 기간

- 누적값은 선택 종료 시각에 라우터가 보고한 값이다. 라우터를 재시작하면 초기화된다.
- 기간 사용량은 매 15초마다 직전 관측값을 빼서 합산한다. 새 키·모델이 처음 나타나거나
  카운터가 감소하면 새 값을 더한다. 첫 수집 시점에 이미 있던 누적값은 제외한다.
  배포와 함께 수집하기 시작한 상시 지표 `model_cache_size`의 존재 여부로 직전 수집을
  판단한다. 값 자체는 계산에 사용하지 않는다. 이 지표가 없는 버전에서는 기간 패널을
  그대로 사용할 수 없다.
- 직전 값은 최대 5분까지 찾는다. 긴 수집 중단 직후의 첫 값, 수집 사이에 사라진 카운터,
  두 수집 사이의 재시작은 정확히 복원할 수 없다. 최근 15초는 다음 갱신에서 보일 수 있다.
  수집 간격을 바꾸면 기간 패널의 `offset`과 서브쿼리 간격도 함께 맞춘다.
  초당 추이에는 `rate`를 사용하므로 두 점 이상 수집해야 한다.

이 디렉터리에서 `python3 test_usage.py`를 실행하면 외부 통신을 차단한 Docker 환경에서
실제 수집 규칙과 대시보드 기간 쿼리를 검증한다. 운영 확인 시에는 먼저 기준값을 기록하고
일반 요청과 `stream_options.include_usage=true` 요청의 사용량을 한 건씩 수집 직후
대조한다. 같은 키·모델에 다른 요청이 섞이지 않은 구간을 사용한다.

## 동작 확인과 복귀

- TLS 1.3에서 클라이언트 인증서가 없으면 연결이 거부되고 인증서만 있으면 401이 나와야 한다.
  토큰까지 맞으면 `GET /metrics`는 200이다. 수집 경로로 추론 요청을 보내면 404여야 한다.
- HTTP 요청 패널은 채팅 경로만 집계한다. 첫 응답 시간은 헤더와 스트리밍 첫 토큰으로
  구분한다. 트래픽이 없으면 지연 시간과 성공률이 비어 있을 수 있다.
- 키별 수집만 원복하려면 이전 작업 설정과 기존 대시보드를 함께 복원하고 상세 대시보드를
  프로비저닝 정책에 따라 정리한다. 기존 시계열은 저장소 보존 기간까지 남는다.
- 재기동 후 기존 추론 키, 라우터의 인증 모드, 메트릭 인증과 전용 전달 규칙을 다시 확인한다.
  인증서와 토큰을 교체할 때는 양쪽 파일과 수신기, 라우터의 재기동을 함께 계획한다.
- 복귀할 때는 이 작업만 제거하고 Prometheus 설정을 다시 읽는다.
  `tailscale serve --tcp="${SCRAPE_PORT}" off`로 해당 포트만 해제한다.
  기존 이미지 ID, 서비스 파일, Compose 및 Caddy 설정을 복원한다.
  대시보드는 기존 프로비저닝 정책에 따라 정리하고 모델과 추론 키는 유지한다.

[Serve TCP](https://tailscale.com/docs/reference/tailscale-cli/serve),
[Prometheus 수집 설정](https://prometheus.io/docs/prometheus/latest/configuration/configuration/),
[Grafana 파일 프로비저닝](https://grafana.com/docs/grafana/latest/administration/provisioning/)을 참고한다.

## Adaptive SSE 익스포터

선택형 [adaptive 오버레이](../compose.adaptive.yaml)를 사용할 때만 설치한다.
라우터 수집 작업과 익스포터 수집 작업은 같은 mTLS 인증서와 전용 Bearer 토큰을 사용한다.
기존 라우터 작업은 그대로 둔다. 외부 추론 API에는 메트릭 경로를 추가하지 않는다.

1. [설정 예시](../.env.example)의 `ADAPTIVE_EXPORTER_PORT`를 비공개 환경 파일에 지정한다.
   예시 값은 39100이다. 이 포트는 네트워크 네임스페이스의 IPv4 루프백에만 바인딩한다.
   라우터 메트릭 포트, 추론 수신 포트, Caddy 대상 포트와 겹치면 기동이 중단된다.
   처리기를 단독 실행할 때 이 변수가 없으면 익스포터는 열리지 않는다.
2. [수신 규칙](adaptive.caddy)을 오버레이와 함께 배치한다. Caddy는 전용 mTLS 수신기에서
   `GET /adaptive/metrics`만 익스포터의 `/metrics`로 전달한다. 기존 Tailscale Serve 포트를 재사용한다.
3. [Prometheus 작업](prometheus-adaptive-job.yml)을 기존 `scrape_configs`에 추가하고
   `promtool check config`를 통과한 후 다시 읽는다. 대상은 인증서의 DNS SAN과 일치하는
   MagicDNS 이름을 쓴다. IP 주소로 접속하면 SNI가 없어 421이 반환될 수 있다.
4. `up{job="continuum_adaptive"}`가 1인지 확인한다. [Adaptive SSE](continuum-adaptive.json)와
   링크를 추가한 [Router](continuum-router.json)를 기존 Grafana의 AI Telemetry 파일
   프로비저닝 디렉터리에 설치한다. UID가 prometheus인 데이터 소스를 사용한다.
   대시보드 상단에서 백엔드와 기간을 선택한다. 같은 기간의 모델별 사용량은
   [토큰 대시보드](continuum-usage.json)에서 확인한다.
5. 복귀할 때는 새 작업과 대시보드 파일을 먼저 제거하고 이전 Router 대시보드를 복원한다.
   오버레이를 제거하면 Caddy의 추가 경로도 사라진다. 기존 인증서와 라우터 작업은 유지한다.

### 지표 해석

모든 이름 앞에 `continuum_adaptive_`가 붙는다. 시간 분포는 초, 입력 크기는 바이트 단위다.
히스토그램은 버킷 경계로 분위수를 추정한다. 표본이 없는 구간은 빈 값으로 표시한다.

| 지표 | 관측 범위 |
| --- | --- |
| `requests_total`, `in_flight`, `streams` | 채팅 시작 누계, 현재 채팅 수, 현재 SSE 본문 수 |
| `responses_total{class}` | 헤더를 받은 채팅의 상태 코드 그룹. 429는 4xx에서 제외 |
| `response_timeouts_total`, `gateway_errors_total` | 헤더 전 대기 초과와 연결·프로토콜 오류. 모델 조회 포함 |
| `input_bytes`, `headers_seconds`, `first_data_seconds` | 전달한 본문 크기, 요청 시작부터 헤더와 첫 data 필드까지의 시간 |
| `budget_seconds`, `chunk_budget_seconds`, `budget_component_seconds_total{component}` | 시작 시 첫 바이트 제한, 첫 SSE 데이터 이후 청크 간격 제한, 상한 적용 전 base, input, peers, ttft 가산 시간 |
| `prefill_active_bytes`, `prefill_queued`, `prefill_effective_budget_bytes` | 현재 프리필 중인 입력 바이트, SJF 대기열 요청 수, TTFT에 따라 조절되는 동적 프리필 예산 |
| `prefill_queue_seconds`, `prefill_queue_timeouts_total` | 프리필 입장 대기 시간 분포와 대기 시간 초과 건수 |
| `gap_ewma_seconds`, `gap_penalty_seconds` | 처리기가 관측한 프레임 간격 이동평균과 현재 청크 간격 가산 시간 |
| `budget_capped_total`, `fallback_total` | 시작 시 상한 적용 건수와 유효한 라우터 부하 표본 없이 시작한 건수 |
| `gap_seconds`, `longest_gap_seconds` | 데이터 프레임 사이 간격, 초기 대기와 시간 초과를 포함한 스트림별 최대 공백 |
| `duration_seconds`, `timeout_idle_seconds` | 요청 시작부터 SSE 본문 해제까지의 시간, 대기 초과 시 실제 공백 |
| `response_bytes_total`, `preamble_bytes_total`, `data_frames_total` | 전달한 SSE 바이트, 제거한 선행 주석과 빈 줄 바이트, data 필드가 관측된 HTTP 프레임 수 |
| `router_fresh`, `router_age_seconds`, `router_in_flight` | 표본 유효 여부, 마지막 유효 표본의 경과 시간, 유효할 때의 라우터 동시 요청 수 |
| `router_samples_total`, `router_misses_total` | 백엔드별 유효 표본 수와 수집 실패·필수 지표 누락 횟수 |
| `ttft_ewma_seconds`, `ttft_penalty_seconds` | 라우터의 첫 토큰 지연 이동평균과 현재 적용 가능한 가산 시간 |
| `stream_ends_total{outcome}` | done, eof_without_done, first_data_timeout, gap_timeout, read_error, dropped |

`done`은 [DONE] 필드 수신을 뜻한다. 모델 오류 뒤에도 이 필드가 올 수 있다.
`dropped`는 명시적인 종료를 관측하기 전에 본문이 해제된 경우다. 클라이언트 취소로 단정할 수 없다.
첫 SSE 데이터는 도구 호출이나 역할 정보일 수 있고 한 프레임에 여러 이벤트가 올 수 있다.
라우터의 첫 토큰 시간, 데이터 프레임 수, 실제 토큰 수를 서로 구분한다.
`budget_seconds`는 초기값이다. 이후 부하가 변하면 실제 만료 시점도 달라질 수 있다.

기본 구성은 백엔드당 272개 시계열을 만든다. 5000개 표본 제한을 유지할 때는 한 작업의
대상 하나당 백엔드 18개까지 수용한다. 요청 ID, 사용자, 키, 메시지, 원본 URL은 레이블에 넣지 않는다.
설정한 백엔드 이름은 그대로 노출되므로 개인 식별 정보가 없는 이름을 사용한다.
