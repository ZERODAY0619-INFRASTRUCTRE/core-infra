# Keycloak SSO Worker

Cloudflare 프록시를 사용하는 한 호스트에서 로그인 화면, 서비스 포털과 Keycloak 관리 콘솔을 제공한다. Rust Worker가 요청을 분류하고 브라우저에서 실행할 포털 파일을 제공한다. 관리 콘솔의 JavaScript, 번역과 테마 파일은 Keycloak이 제공하는 경로 그대로 전달한다.

## 로그인과 계정 관리

- `/`에서 TOMORI ID 로그인을 시작한다. `/portal/`은 공개 OIDC 클라이언트로 표준 인증 코드 흐름과 PKCE S256을 사용한다. ID 토큰의 `acr`이 2 이상이고 ID 토큰, 현재 세션과 UserInfo의 `sub`가 모두 일치해야 계정 메뉴와 서비스 목록을 연다.
- `Welcome {username}`은 UserInfo의 `preferred_username`을 텍스트로 표시한다. 값이 없으면 인사말을 숨긴다. 로그아웃, 토큰 만료, 페이지 이탈 시 계정 정보와 서비스 목록을 지운다.
- **계정 설정**은 현재 서비스 realm의 `/realms/{realm}/account/`를 새 탭에서 연다. 사용자는 Keycloak이 허용한 프로필 항목을 수정할 수 있다. 서비스가 배정되지 않은 계정도 설정과 로그아웃을 사용할 수 있다.
- UserInfo의 `sso_applications`는 그룹별로 `id`, `name`, `url`을 가진 항목을 담는다. 권한에 맞는 항목만 Keycloak에서 전달한다. 선택 사항인 `sso_launch_paths`는 서비스 ID별로 같은 호스트에서 열 경로를 지정한다. 각 앱은 접근 권한을 독립적으로 검사한다.
- 포털은 전체 목록을 검증한 뒤 화면에 온전히 들어가는 행만 표시한다. 검색 결과와 창 크기에 맞춰 페이지를 다시 나눈다. 넓은 창에서는 계정 메뉴와 서비스 목록을 나란히 배치한다.
- 탭을 숨기면 목록과 검색 결과를 비운다. 돌아오면 UserInfo를 다시 요청해 그 시점에 허용된 서비스만 표시한다. 조회가 실패하면 이전 목록을 재사용하지 않는다.
- 관리 콘솔 버튼은 `/admin/`을 새 탭에서 연다. `master`에서 관리자를 별도로 인증한다. **Manage account**가 여는 `/realms/master/account`에 슬래시가 없으면 브라우저가 이 주소를 인증 복귀 주소로 사용해 403이 발생한다. Worker는 인증 헤더가 없는 HTML 문서 요청(GET·HEAD)에만 슬래시를 붙이고 쿼리를 보존한다. JSON API와 인증 복귀 주소 검증은 그대로 유지한다.

## 코드 구조

`src/lib.rs`는 공개 호스트를 확인하고 포털 요청과 Keycloak 요청을 구분한다.

| 변경 범위 | 파일 |
| --- | --- |
| 계정 화면 경로와 로그인 복귀 주소 | `src/domains/account.rs`, `src/domains/authentication.rs` |
| 관리 콘솔의 주소 변환과 API 인증 헤더 | `src/domains/admin.rs` |
| 요청 경로, 번역, 테마와 포털 파일 | `src/domains/routing.rs`, `src/domains/portal.rs` |
| Cloudflare 바인딩, 요청 전송과 응답 처리 | `src/infrastructure/` |
| 브라우저 세션 수명, 사용자 확인과 계정 메뉴 | `portal/portal.js`, `portal/account.js` |
| 서비스 링크 검증, 검색과 페이지 이동 | `portal/directory.js` |

## 배포별 설정

괄호 안은 로컬 빌드의 기본값이다. 빌드 변수는 브라우저에 보일 수 있다. 비밀번호, 토큰과 내부 주소를 넣지 않는다.

| 빌드 환경변수 | 용도 |
| --- | --- |
| `PORTAL_REALM` (`services`) | 포털과 Worker가 공유하는 서비스 realm. `master`는 관리용으로 남겨 둔다. |
| `PORTAL_CLIENT_ID` (`portal`) | 서비스 realm의 공개 클라이언트. 같은 origin의 `/portal/`과 `/portal/signed-out`을 각각 로그인과 로그아웃 복귀 주소로 등록한다. |
| `PORTAL_SITE_LABEL` (`TOMORI Infrastructure services`) | 첫 화면에 표시할 이름 |
| `PORTAL_FEED_CHECK_PATH`, `PORTAL_FEED_EDITOR_PATH` | MonitoRSS 편집 링크를 사용할 때만 두 경로를 함께 지정한다. `monitorss` 항목의 확인 경로가 일치하고 요청 경로가 `/feeds`일 때 편집 경로를 사용한다. |

[Keycloak 배포 안내](../../deployment/keycloak/README.md#서비스-포털)에 따라 서비스 realm의 표시 이름과 포털 전용 사용자 이름 매퍼를 설정한다.
Worker와 Caddy에 같은 `PORTAL_REALM`을 사용한다. Cloudflare 프록시 경로에는 `/`, `/favicon.ico`, `/portal/*`, 서비스 realm의 계정 경로와 `/resources/*`가 포함돼야 한다.
첫 화면과 서비스 목록, 로그아웃 화면에서 같은 파비콘을 쓴다. SSO 호스트의 `/favicon.ico`는 와일드카드 없이 Worker에 연결한다. 로고를 교체할 때는 `portal/tomori.png` 원본에서 `portal/favicon.ico`도 다시 만든다.

```sh
magick portal/tomori.png -define icon:auto-resize=64,48,32,24,16 portal/favicon.ico
```

배포 대상, 라우트와 실제 설정은 저장소 밖에서 관리한다. `wrangler.toml`에는 로컬 빌드 예시만 있다.
[MonitoRSS 연동 절차](../monitorss/README.md)에서 확인 경로와 편집 경로의 설정을 확인한다.

| Worker 바인딩 | 설정 |
| --- | --- |
| `CANONICAL_HOST` | 프록시를 거치는 SSO 호스트 이름 |
| `TRANSPORT_HOST` | Keycloak 요청을 전달할 별도 호스트 이름 |
| `ADMIN_ORIGIN` | Keycloak이 생성하는 관리 콘솔의 HTTPS origin. 공개 origin과 같으면 원본 HTML을 그대로 사용한다. |
| `PORTAL_ENABLED` | `1`일 때 첫 화면과 포털을 제공한다. |
| `ORIGIN_TOKEN` | 전송 경로에서 검증하는 Worker Secret. 빌드 환경과 설정 파일에 저장하지 않는다. |

전송 경로에서 Worker의 인증 헤더를 검증하고 미인증 요청을 거부해야 한다. 관리 콘솔 문서에는 Rocket Loader를 적용하지 않는다. Keycloak을 업데이트한 뒤 관리자 로그인, 새로고침, 번역, 동적 모듈과 계정 화면을 확인한다.

## 빌드와 검증

이 디렉터리에서 실행한다. Rust의 `wasm32-unknown-unknown` 대상과 `worker-build` 0.9.0을 사용한다. 빌드한 `build/index.js`와 `build/index_bg.wasm`은 함께 배포한다.

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked worker-build --version 0.9.0
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
node --test tests/portal.mjs
worker-build --release -- --locked
```

회귀 시험은 실제 Worker 모듈을 Miniflare에서 실행한다. 외부 전송은 시험용 응답으로 대체한다.

```sh
test_dir="$(mktemp -d)"
npm install --prefix "$test_dir" --no-save --no-package-lock miniflare@5.20261208.1
NODE_PATH="$test_dir/node_modules" node tests/account.mjs
```

브라우저용 [keycloak-js](https://www.npmjs.com/package/keycloak-js/v/26.2.5) 26.2.5의 ES 모듈과 [Apache 2.0 라이선스](portal/LICENSE-keycloak-js)를 함께 제공한다. SDK를 교체할 때는 같은 버전의 라이선스를 포함하고 외부 모듈 요청이 없는지 확인한다.
