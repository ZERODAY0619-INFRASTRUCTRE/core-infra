# Keycloak과 메일 중계기

공개 파일은 이미지 빌드 방법과 서비스 간 연결 규칙을 담는다. 실제 호스트, 주소, 인증서, 사용자 매핑과
복구 자료는 별도로 관리한다. 아래 명령은 저장소 루트에서 실행한다.

## 인증 서버

1. `deployment/keycloak/.env.example`을 저장소 밖에 복사한다. `SSO_STATE_DIR`에
   `front`, `keycloak`, `postgres`, `postgres-data`와 `policies` 디렉터리를 준비한다.
   각 서비스 계정에 필요한 파일만 읽을 수 있게 한다. DB 데이터는 기존 볼륨과 버전을 확인한 뒤 연결한다.
2. `templates/policies/*.tmpl`과 `templates/pg_hba.conf.tmpl`에 검증한 주소를 채운다.
   결과는 상태 디렉터리 아래 같은 경로에 `.tmpl` 확장자 없이 둔다. 내부 전용 네트워크 두 개는
   서로 다른 대역을 쓴다. `SSO_DB_NAME`과 `SSO_SERVER_NAME`은 인증서의 DNS 이름과 일치해야 한다.
3. `front`와 `keycloak`에 `leaf.crt`, `leaf.key`, `upstream-ca.crt`를 둔다.
   `postgres`에는 서버 인증서와 키, `postgres.password`, `db.password`가 필요하다.
   `keycloak/db.password`는 같은 애플리케이션 비밀번호를 사용한다. 초기화 SQL은 빈 DB에서만 실행된다.
4. `templates/front.Caddyfile.tmpl`에는 Worker와 공유하는 무작위 전송 키를 넣는다.
   전송 키는 `SSO_TRANSPORT_FILE`에서 읽고 64자리 소문자 16진수인지 확인한다. 빈 값은 허용하지 않는다.
   신뢰하는 호스트 이름만 사용한다. 다음 명령은 별도 셸에서 검증한 `SSO_*` 변수를 내보낸 뒤 실행한다.
   기존 설정을 덮어쓰지 않도록 새 디렉터리에 출력한다.

```sh
set -eu
umask 077
candidate="$(mktemp -d)"
export SSO_TRANSPORT="$(cat "$SSO_TRANSPORT_FILE")"
test "${#SSO_TRANSPORT}" -eq 64
printf '%s\n' "$SSO_TRANSPORT" | grep -Eq '^[0-9a-f]{64}$'
test -n "$SSO_HOST" && test -n "$SSO_SERVER_NAME" || exit 1
envsubst '$SSO_TRANSPORT $SSO_HOST $SSO_SERVER_NAME' \
  < deployment/keycloak/templates/front.Caddyfile.tmpl > "$candidate/Caddyfile"
unset SSO_TRANSPORT
caddy adapt --config "$candidate/Caddyfile" --adapter caddyfile > "$candidate/front.json"
```

렌더링한 파일은 모두 비밀이다. 격리 환경에서 실제 마운트 경로로 `caddy validate`를 실행한 뒤
`front.json`만 `SSO_STATE_DIR`로 복사한다. Caddy 사용자가 읽을 수 있는 권한을 부여한다.
관리자 계정 생성과 realm 복원은 별도 운영 절차다. 부트스트랩 비밀번호를 이미지에 넣지 않는다.

```sh
docker build -t localhost/tomori/netguard:0.2.0-sso deployment/keycloak/guard
docker build --platform linux/arm64 -t localhost/tomori/keycloak:26.8.2-jdk25-uds deployment/keycloak/server
docker compose --env-file "$SSO_ENV" -f deployment/keycloak/compose.yaml \
  -f deployment/keycloak/compose.names.yaml config --quiet
```

## 메일 발송 범위

`mail-relay`는 Keycloak 이메일 주소 확인 요청만 받는다. SMTP 연결에서 허용한 발신 서버와
인증 정보를 검사한다. 확인 링크의 발급자, 대상, 동작 종류, 시각과 사용자·수신자 해시를 대조한다.
중계기는 토큰의 서명을 검증하지 않는다. 최종 확인은 Keycloak이 처리한다.
임의의 본문, 첨부 파일과 원본 SMTP 헤더를 Cloudflare로 전달하지 않는다.
MonitoRSS 알림과 비밀번호 재설정 메일은 이 정책의 허용 대상에 포함되지 않는다.

```sh
docker build -t localhost/tomori/mail-relay:2026.12.7-cloudflare-rust-r1 deployment/keycloak/mail-relay
docker compose --env-file "$RELAY_ENV" -f deployment/keycloak/mail-relay/compose.yaml config --quiet
cargo test --locked --manifest-path deployment/keycloak/mail-relay/Cargo.toml
```

- `mail-relay/.env.example`에 맞춰 별도 파일을 만든다. `RELAY_NETWORK`는 Keycloak이 연결된
  내부 네트워크다. `RELAY_PEER`는 허용할 SMTP 클라이언트 하나다. 외부로 포트를 게시하지 않는다.
- `RELAY_ISSUER`는 공개 realm URL이다. `RELAY_RECIPIENT_SHA256`과 `RELAY_SUBJECT_SHA256`은
  수신 주소와 사용자 식별자를 줄바꿈 없이 SHA-256으로 계산한 소문자 16진수다.
  `RELAY_PASSWORD_FILE`과 `RELAY_API_TOKEN_FILE`은 읽기 전용 비밀 파일의 경로다.
- `RELAY_CERT_DIR/relay.pem`에는 인증서 체인과 키를 넣는다.
  `RELAY_CA_BUNDLE`은 신뢰할 CA 묶음이다. `sso-mail-egress.socket`과 같은 이름의 서비스로
  `RELAY_EGRESS_DIR/cloudflare.sock`을 준비한다. TLS는 중계기에서 직접 검증한다.
- `RELAY_STATE_DIR`의 발송 기록을 유지한다. 최초 발송은 운영자가 승인할 때만 수신 주소의 해시를
  `one-send.permit`에 쓴다. 첫 성공 기록을 확인한 뒤 반복 발송을 허용하려면 승인된 해시를
  `RELAY_POLICY_DIR/transactional`에 둔다. 결과가 불확실할 때 기록을 지우거나 재발송하지 않는다.
- `health`는 발송하지 않는다. `challenge`와 `renew`는 별도 실행 모드다.
  `RELAY_ACME_DIR` 아래 `challenges`와 `issued`를 두고 `RELAY_CHALLENGE_SOCKET`을
  HTTP-01 검증 경로에 연결한다. `ACME_REGISTRATION`과 `ACME_ACCOUNT_KEY`는 갱신 작업에만 제공한다.
  발송 컨테이너는 `issued`만 읽는다. 갱신 작업에는 기존 등록 계정과 CA로 가는 HTTPS 연결이 필요하다.
