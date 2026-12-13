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
   신뢰하는 호스트 이름만 사용한다. 별도 셸에서 검증한 `SSO_*` 변수와 Worker 빌드에 쓰는
   `PORTAL_REALM`, `PORTAL_CLIENT_ID`를 내보낸 뒤 실행한다.
   기존 설정을 덮어쓰지 않도록 새 디렉터리에 출력한다.

```sh
set -eu
umask 077
export LC_ALL=C
case "$PORTAL_REALM" in
  ''|.|..|[Mm][Aa][Ss][Tt][Ee][Rr]|*[!A-Za-z0-9._-]*) exit 1 ;;
esac
test "${#PORTAL_REALM}" -le 128
candidate="$(mktemp -d)"
export SSO_TRANSPORT="$(cat "$SSO_TRANSPORT_FILE")"
test "${#SSO_TRANSPORT}" -eq 64
printf '%s\n' "$SSO_TRANSPORT" | grep -Eq '^[0-9a-f]{64}$'
test -n "$SSO_HOST" && test -n "$SSO_SERVER_NAME" || exit 1
envsubst '$SSO_TRANSPORT $SSO_HOST $SSO_SERVER_NAME $PORTAL_REALM' \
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

## 서비스 포털

기존 서비스 realm의 표시 이름을 **TOMORI ID**로 바꾼다. realm 식별자, OIDC 발급자 주소,
관리용 `master`와 관리자 클라이언트는 유지한다. [포털 Worker](../../workers/keycloak-sso/README.md)의
**계정 설정**은 이 realm의 기본 `account-console`을 사용한다. 계정 콘솔이 활성화돼 있고
사용자에게 필요한 계정 관리 권한이 있는지 확인한다.

### 서비스별 접근 권한

포털의 `Full Scope Allowed`를 끄고 서비스별로 전용 클라이언트 범위를 만든다.
각 범위의 역할 매핑에 해당 서비스의 기존 접근 역할과 아무에게도 부여하지 않는 보호용 역할을
연결한다. 서비스 역할을 삭제해도 보호용 역할이 남아 범위가 모든 사용자에게 열리지 않는다.
보호용 역할은 사용자, 그룹, 기본 역할, 복합 역할에 부여하지 않는다.

해당 범위의 UserInfo 매퍼에만 `sso_applications.{group}` 배열을 설정한다. 같은 접근 역할을
쓰는 서비스만 묶는다. 서비스 주소와 역할 매핑은 저장소 밖에서 관리한다. 전체 목록을 포털
클라이언트에 직접 등록하거나 realm 공통 범위에 넣지 않는다. MonitoRSS 읽기 역할은 서비스
항목을 제공하고 편집 역할은 `sso_launch_paths.monitorss`만 제공한다. 앱 자체의 접근 검사도 유지한다.
배포 전에 권한이 없는 계정, 일부 권한을 가진 계정과 권한을 회수한 계정의 UserInfo와 화면을 대조한다.

### 표시 이름과 사용자 이름

위에서 검증한 변수와 이미 인증한 Keycloak 관리 CLI를 사용한다. 먼저 기존 표시 이름 두 개를
저장소 밖에 기록한다. 조회 결과에서 `PORTAL_CLIENT_ID`가 일치하는 공개 클라이언트 한 개의
내부 ID를 `PORTAL_CLIENT_UUID`로 지정한다.

```sh
kcadm.sh get "realms/$PORTAL_REALM" --fields realm,displayName,displayNameHtml
kcadm.sh get clients -r "$PORTAL_REALM" -q "clientId=$PORTAL_CLIENT_ID" --fields id,clientId,publicClient
```

클라이언트의 전용 매퍼와 기본 클라이언트 범위에서 `preferred_username`의 출처를 확인한다.
UserInfo에 이미 사용자 이름이 있으면 매퍼 생성은 건너뛴다. 다른 값이 매핑돼 있으면 먼저
충돌을 해소한다. 새 매퍼는 포털 클라이언트의 UserInfo에만 사용자 이름을 추가한다.

```sh
kcadm.sh create "clients/${PORTAL_CLIENT_UUID:?}/protocol-mappers/models" -r "$PORTAL_REALM" \
  -f deployment/keycloak/portal/username-mapper.json -i
```

생성한 매퍼의 ID를 복귀용으로 보관한다. 다음 명령은 서비스 realm의 표시 이름 두 필드만 보낸다.

```sh
kcadm.sh update "realms/$PORTAL_REALM" --no-merge -f deployment/keycloak/portal/service-brand.json
```

Caddy에 서비스 계정 경로를 반영한 뒤 Worker를 교체한다. 격리 환경에서 MFA 로그인,
사용자 이름, 계정 수정과 새로고침, 별도 관리자 로그인, 로그아웃을 확인한다.
복귀할 때는 이전 Worker와 Caddy 설정을 복원하고 기존 표시 이름을 다시 적용한다.
이번에 만든 매퍼만 기록한 ID로 삭제한다. 기존 매퍼와 사용자 데이터는 보존한다.

## 메일 발송 범위

`mail-relay`는 Keycloak의 이메일 주소 확인과 비밀번호 재설정 요청을 받는다. SMTP 연결에서 허용한 발신 서버와
인증 정보를 검사한다. 확인 링크의 발급자, 대상, 동작 종류, 시각과 사용자·수신자 해시를 대조한다.
중계기는 토큰의 서명을 검증하지 않는다. 최종 확인은 Keycloak이 처리한다.
임의의 본문, 첨부 파일과 원본 SMTP 헤더를 Cloudflare로 전달하지 않는다.
발송 링크에는 공개 발급자 주소와 동작 토큰만 넣는다. 관리자 일괄 작업과 앱 알림은 거부한다.

```sh
docker build -t localhost/tomori/mail-relay:2026.12.13-cloudflare-rust-r1 deployment/keycloak/mail-relay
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

## 서비스 계정의 비밀번호 복구

서비스용 realm에서만 설정한다. 관리자 realm과 기본 인증 절차는 그대로 둔다.

1. 수신 주소의 소유 확인 기록과 사용자 식별자를 대조하고 `transactional` 정책과 최초 발송 성공 기록을 확인한다.
   중계기 하나는 허용한 사용자와 주소 한 쌍만 처리한다. 최초 발송 허가로는 복구 메일을 보낼 수 없다.
2. Keycloak의 **Authentication → Flows**에서 기본 `reset credentials` 절차를 복제한다.
   복제본에서 사용자 선택, 재설정 이메일 발송, 비밀번호 재설정은 필수로 두고
   **Reset - Conditional OTP** 하위 절차를 비활성화한다.
   **Send Reset Email** 설정에서 **Force login after reset**을 `true`로 지정한다.
3. 사용자 요청으로 발급하는 재설정 토큰의 수명을 5분으로 설정한다.
   복제본을 **Reset credentials flow**에 연결한 다음 **Realm settings → Login**에서
   **Forgot password**를 켠다. 로그인 화면에서 복구 양식이 열리는지 확인한다.
4. 격리 환경에서 메일 링크를 같은 브라우저와 새 브라우저로 각각 열어 검증한다.
   비밀번호 변경 후에는 다시 로그인해야 하며 기존 MFA가 유지돼야 한다. 사용한 링크는 다시 열 수 없어야 한다.
5. 복구 발송 간격은 최소 60초다. 최근 1시간 동안 발송을 5회 시도하면 추가 요청을 보내지 않는다.
   재시작 시에도 `RELAY_STATE_DIR/recovery-window.json`과 발송 기록을 보존한다.

되돌릴 때는 먼저 **Forgot password**를 끄고 원래 인증 절차를 연결한다.
이후 이전 중계기 이미지와 설정을 복원하고 SMTP 상태와 기존 로그인 경로를 확인한다.
