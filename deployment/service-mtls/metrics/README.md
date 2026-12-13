# Prometheus 수집 경로

[서비스 간 TLS](../README.md)를 쓰는 앱과 별도로 Prometheus가 직접 인증서를 제시하는 수신기다.
수신기와 같은 네임스페이스의 루프백에는 내보내기 도구나 인증된 TCP 프록시만 둔다.
[클라이언트 인증](https://caddyserver.com/docs/caddyfile/directives/tls)을 통과한 `GET /metrics` 요청만 지정한 포트로 보낸다.

1. 수집기와 수신기에서 서로 다른 P-521 키를 발급한다. 개인 키는 발급한 쪽에만 둔다.
   수신기 인증서의 DNS SAN과 Prometheus의 대상 호스트 이름을 일치시킨다.
   클라이언트 인증서에는 clientAuth, 서버 인증서에는 serverAuth 용도를 지정한다.
   각 상대의 공개 인증서만 교환하고 지문을 대조한다.
2. 수신기의 비공개 디렉터리에 `server.crt`, `server.key`, `client.crt`와
   [수신 경로 설정](listeners.example.caddy)을 복사한 `listeners.caddy`를 둔다.
   각 행은 사설 바인딩 주소, TLS 포트와 루프백 포트를 지정한다.
   실행 계정이 마운트한 디렉터리에서만 키를 읽도록 권한을 정한다.
3. `METRICS_NAMESPACE`에 `container:<소유자>`를 지정한다. 호스트 프로세스는 호스트 네임스페이스에서
   사설 인터페이스에만 바인딩한다. 브리지나 터널에서 실제로 사용하는 주소를 지정하고 공용 주소와 와일드카드는 피한다.
   같은 호스트에서 여러 수신기를 쓸 때는 서로 다른 `COMPOSE_PROJECT_NAME`을 지정한다.
   `METRICS_IDENTITY_DIR`은 2단계의 디렉터리다. 이미지 ID를 검증하고 `docker compose config --quiet`를 실행한다.
4. 기존 수집과 나란히 실행한다. Tailscale Serve를 사용할 때는 [TCP 전달](https://tailscale.com/docs/reference/tailscale-cli/serve)을 사용해 수신기까지 TLS가 유지되도록 한다.
   [수집 설정](prometheus.example.yaml)처럼 키 파일을 연결한다. 기존 대시보드가 조회하는 레이블을 보존한다.
5. `promtool check config` 후에 설정을 다시 읽는다. 수집 성공 시각과 샘플 수가 갱신되는지 확인한다.
   잘못된 인증서, 인증서 없는 요청과 다른 경로를 거부하는지 확인하고 이전 평문 경로를 닫는다.
   네트워크 소유자를 교체할 때는 수신기도 같은 네임스페이스로 다시 연결한다.

복귀 시 기존 경로를 먼저 복구하고 Prometheus에 이전 설정을 적용한다.
수집이 재개된 뒤 해당 수신기와 해당 TCP 전달 규칙만 제거한다.
인증서는 만료 전에 교체한다. 수집기와 수신기가 새 인증서를 모두 신뢰하는지 확인한 뒤 이전 인증서를 폐기한다.
