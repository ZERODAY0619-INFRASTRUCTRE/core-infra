# MonitoRSS Keycloak Worker

Cloudflare 프록시를 거치는 MonitoRSS 호스트에서 Keycloak 로그인과 Discord 계정 확인을 연결한다. [서비스 포털](../keycloak-sso/README.md)은 링크를 표시한다. Worker와 [MonitoRSS API](../../deployment/vps/monitorss/keycloak/README.md)는 요청마다 세션과 권한을 확인한다.

## 요청 흐름

1. `/feeds`에 처음 방문하면 Keycloak 로그인 버튼을 표시한다. 로그인 선택 쿠키는 이동 경로만 정한다. 예전 Authentik 쿠키로는 접근 권한을 얻을 수 없다.
2. OAuth2 Proxy가 로그인한 사용자를 확인한다. Discord 계정 확인을 시작할 때 일회용 상태와 세션을 발급한다. Discord 콜백에서 원래 사용자와 기존 피드 소유자가 일치해야 앱 세션을 발급한다.
3. 조회 권한과 편집 권한을 구분한다. 편집 요청은 Keycloak 편집 그룹, 기존 Discord 세션, 사용자 매핑과 요청 출처를 확인한다. 피드 수집과 예약 발송은 기존 MonitoRSS 서비스가 계속 담당한다.
4. 정적 파일도 게이트가 사용자 접근을 승인한 뒤에만 번들에서 제공한다. 본문이 없는 HEAD 요청과 범위 요청을 지원한다.

## 구성

| 위치 | 이름 | 용도 |
| --- | --- | --- |
| 빌드 | `PORTAL_REALM` | 포털과 같은 서비스 realm. 기본값은 `services` |
| 빌드 | `MONITORSS_GATE_VERSION` | 게이트가 응답에 넣는 `X-MonitoRSS-Gate` 값. 기본값은 `keycloak-v1` |
| 빌드와 편집 API | `MONITORSS_EDITOR_GROUP` | 편집 권한에 필요한 그룹. 기본값은 `role:feeds:edit` |
| Worker 바인딩 | `PUBLIC_ORIGIN` | MonitoRSS의 HTTPS origin |
| Worker 바인딩 | `ISSUER_ORIGIN` | Keycloak의 HTTPS origin. realm 경로는 제외한다. |
| Worker 바인딩 | `TRANSPORT_HOST` | 공개 Host를 유지하면서 기존 게이트로 전달할 때 쓰는 같은 존의 프록시 대상 |

빌드 변수에는 공개 가능한 값만 사용한다. Worker 이름, 실제 바인딩, 원본 접속 설정과 비밀값은 공개 저장소 밖에서 관리한다. 버전 헤더는 호환성 확인에만 사용한다. 원본은 별도로 접근을 제한해야 한다.

서비스 포털에서 `monitorss`의 확인 경로는 `PORTAL_FEED_CHECK_PATH=/_sso/keycloak/check`로, 편집 경로는 `PORTAL_FEED_EDITOR_PATH=/_sso/keycloak/app/feeds`로 지정한다. 편집 사용자에게만 UserInfo의 `sso_launch_paths.monitorss`로 `/feeds`를 전달한다.

## 빌드와 검증

이 디렉터리에서 실행한다. [고정 이미지 목록](../../deployment/vps/monitorss/compose.images.yml)의 monolith 이미지가 로컬에 있어야 한다. `prepare-assets.py`는 네트워크를 차단한 컨테이너에서 MonitoRSS 7.5.1의 원본 파일 22개를 읽고 SHA-256 목록을 대조한다. 이미지 변경 시 파일 목록과 문서 CSP를 함께 검토한다.

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked worker-build --version 0.9.0
python3 prepare-assets.py
cargo fmt --check
cargo clippy --locked -- -D warnings
worker-build --release -- --locked
test_dir="$(mktemp -d)"
npm install --prefix "$test_dir" --no-save --no-package-lock miniflare@5.20261208.1
NODE_PATH="$test_dir/node_modules" node tests/worker.mjs
```

`tests/worker.mjs`는 빌드한 모듈과 가상 게이트를 사용한다. 로그인, Discord 콜백과 재시도, 편집 권한, 정적 파일을 검사한다. `build/index.js`와 `build/index_bg.wasm`은 한 버전으로 배포한다.

## 라우팅

`PUBLIC_ORIGIN`을 설정하고 `python3 redirects.py`를 실행하면 이 호스트에 필요한 리디렉션 규칙을 JSON으로 출력한다. Cloudflare API를 호출하지 않는다. 기존 규칙과 중복되는 조건은 병합하고 다른 호스트의 규칙은 보존한다. 전체 호스트에 Worker를 연결하고 실패 시 원본으로 우회하는 옵션은 끈다.

- `/`과 `/feeds/`는 `/feeds`로 이동한다. 로그인 선택을 마친 요청은 `/_sso/keycloak/app` 아래의 대응 경로로 이동한다. 편집 요청은 307로 메서드와 쿼리를 유지한다.
- Discord에 등록할 콜백 경로는 `/api/v1/discord/callback-v2`다. 대기 중인 로그인 표시가 있는 콜백만 `/_sso/keycloak/check`로 전달한다. 인가 코드를 포함한 쿼리와 쿠키를 로그에 남기지 않는다.
- 게이트는 `/_sso/keycloak/oauth2/`의 인증 요청과 `/_sso/keycloak/check`의 사용자 조회를 처리한다. `discord-identity`와 `editor-identity`의 응답은 로그인 주체인 `user`와 권한 목록인 `groups`를 담는다. 사용자와 권한은 반드시 검증한 인증 세션에서 가져온다.
