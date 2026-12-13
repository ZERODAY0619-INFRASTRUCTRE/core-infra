# Continuum Router 메트릭

기존 Prometheus에서 15초마다 수집하고 Grafana의 `AI Telemetry` 폴더에 표시한다.
수집 경로는 Tailscale Serve의 TCP 전달, 기존 Caddy 수신기의 상호 TLS, 라우터의 전용
Bearer 인증을 차례로 거친다. 공개 PCPM 호스트의 `/metrics`는 404를 유지한다.

## 설정이 적용되는 시점

AI:GO 2.0.4는 시작할 때 `router_config.yaml`을 다시 만든다. 관리 API의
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
6. `up{job="continuum_router"}`가 1인지 확인하고 [대시보드](continuum-router.json)를
   Grafana 파일 프로비저닝 디렉터리에 설치한다. 데이터 소스 UID는 `prometheus`다.
   Grafana에서 다른 UID를 쓰면 설치본의 참조를 함께 바꾼다.

## 동작 확인과 복귀

- TLS 1.3에서 클라이언트 인증서가 없으면 연결이 거부되고 인증서만 있으면 401이 나와야 한다.
  토큰까지 맞으면 `GET /metrics`는 200이다. 수집 경로로 추론 요청을 보내면 404여야 한다.
- 조회 및 상태 점검을 제외한 채팅 요청만 집계한다. 첫 응답 시간은 라우터의
  측정 기준별로 표시한다. 사용자 및 API 키 식별자가 있는 토큰 지표는 저장하지 않는다.
- 카운터의 증분은 두 번 이상 수집한 뒤부터 계산한다. 트래픽이 없으면 지연 시간과
  성공률이 비어 있을 수 있다. 누적 토큰은 라우터 프로세스를 재시작하면 초기화된다.
- 재기동 후 기존 추론 키, 라우터의 인증 모드, 메트릭 인증과 전용 전달 규칙을 다시 확인한다.
  인증서와 토큰을 교체할 때는 양쪽 파일과 수신기, 라우터의 재기동을 함께 계획한다.
- 복귀할 때는 이 작업만 제거하고 Prometheus 설정을 다시 읽는다.
  `tailscale serve --tcp="${SCRAPE_PORT}" off`로 해당 포트만 해제한다.
  기존 이미지 ID, 서비스 파일, Compose 및 Caddy 설정을 복원한다.
  대시보드는 기존 프로비저닝 정책에 따라 정리하고 모델과 추론 키는 유지한다.

[Serve TCP](https://tailscale.com/docs/reference/tailscale-cli/serve),
[Prometheus 수집 설정](https://prometheus.io/docs/prometheus/latest/configuration/configuration/),
[Grafana 파일 프로비저닝](https://grafana.com/docs/grafana/latest/administration/provisioning/)을 참고한다.
