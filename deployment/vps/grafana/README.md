# Grafana와 Railwait 메트릭

## 데이터 소스

Grafana와 Prometheus가 같은 Docker 네트워크에서 서로를 찾을 수 있어야 한다.
[Compose 서비스 이름](https://docs.docker.com/compose/how-tos/networking/)인
`prometheus`를 사용하면 이미지 버전이나 컨테이너 표시 이름을 변경해도 주소를 유지할 수 있다.
Grafana가 다른 컨테이너의 네트워크를 공유한다면 그 컨테이너에서 이름을 확인한다.

- [기본 설정](datasources/prometheus.yml)은 기존 `prometheus` UID를 유지한다.
- [Railwait 설정](datasources/korail.yml)은 같은 Prometheus에서 Railwait 지표를
  수집할 때만 사용한다. 기존 대시보드가 참조하는 `korail-prometheus` UID를 유지한다.
  두 데이터 소스는 같은 조회 권한을 공유한다. 별도 조회 권한이 필요하면 분리해서 운영한다.

기존 설정을 백업하고 각 UID를 정의한 프로비저닝 파일을 한 번씩만 교체한다.
[Grafana 데이터 소스 다시 읽기](https://grafana.com/docs/grafana/latest/developer-resources/api-reference/http-api/api-legacy/admin/#reload-provisioning-configurations)를
실행한다. 플러그인이 새 주소를 사용할 때까지 `GET /api/datasources/uid/<uid>/health`를 확인한다.
각 대시보드의 패널 쿼리를 Grafana의 `POST /api/ds/query`로 실행해 HTTP 응답과
각 결과의 오류를 확인한다. Prometheus에서 직접 조회하면 Grafana의 DNS 오류를 놓칠 수 있다.

## Railwait 수집 경로

1. 기존 앱 네트워크에서 `api:8000/metrics`를 확인한다. PC의 루트리스 Docker에서
   [사용자 단위 파일](../../systemd/rail-metrics.service)에 고정한 Caddy 이미지를 준비한다.
   이 단위는 Tailscale 주소를 확인한 뒤 해당 이미지에 로컬 태그를 붙인다.
2. PC의 `~/.config/rail-metrics/`에 [Compose 파일](../../caddy/compose.rail-metrics.yaml)과
   [Caddy 설정](../../caddy/observability/rail-metrics.Caddyfile)을 복사한다.
   Caddy 파일의 하위 경로 `observability/`를 유지한다. [변수 양식](../../caddy/rail-metrics.env.example)을
   `.env`로 복사해 기존 앱 네트워크, Tailscale IPv4 주소, 전용 포트와 인증서 디렉터리를 지정한다.
3. 서버와 클라이언트는 별도 CA에서 인증서를 발급한다. 서버 인증서의 DNS SAN에
   PC의 MagicDNS 전체 이름을 사용한다. 서버 디렉터리에는 `server.crt`, `server.key`,
   `client-ca.crt`만 두고 컨테이너의 UID 101에 읽기 권한을 부여한다.
   사용자 단위 파일을 `~/.config/systemd/user/`에 설치한 뒤
   `systemctl --user daemon-reload`와 `systemctl --user enable --now rail-metrics.service`를 실행한다.
4. Prometheus의 비공개 `/etc/prometheus/targets/rail/`에 `server-ca.crt`,
   `client.crt`, `client.key`와 `endpoints.yml`을 둔다. 대상은
   `- targets: ["<MagicDNS 이름>:<포트>"]` 한 개만 사용한다. IP 주소를 직접 쓰면
   TLS 서버 이름이 빠져 Caddy가 421을 반환할 수 있다.
5. [수집 작업](prometheus-rail.yml)을 기존 `scrape_configs`에 추가한다.
   `promtool check config`를 통과하면 설정을 다시 읽고
   `up{job="rail-waitlist-api"}`와 `rail_waitlist_outbox_pending`을 확인한다.
   작업자 전용 카운터는 API에서 해당 시계열을 내보내야 표시된다.
   클라이언트 인증서 없는 요청과 다른 경로가 거부되는지 확인한다.
6. 복귀할 때는 백업한 데이터 소스와 Prometheus 설정을 복원한 뒤 각각 다시 읽는다.
   `systemctl --user disable --now rail-metrics.service`로 수신기만 중지한다.
   앱 컨테이너와 기존 데이터 볼륨은 그대로 둔다.
