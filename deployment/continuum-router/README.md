# PCPM에서 관리하는 Continuum Router

PCPM의 **Proxy Hosts**에서 공개 도메인, 인증서, 업스트림과 사용 여부를 관리한다.
PCPM은 Unix 소켓으로 요청을 보낸다. 소켓 수신기는 `GET /v1/models`와
`POST /v1/chat/completions`만 허용한다. 두 경로 모두 쿼리 문자열을 받지 않는다.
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
