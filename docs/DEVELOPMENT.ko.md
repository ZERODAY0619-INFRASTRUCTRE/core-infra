# 개발 원칙

앞으로 새로 작성하는 서비스, 운영 도구, 자동화 스크립트와 Cloudflare Worker는 Rust로 작성한다.
기능을 다시 구현할 때도 같은 원칙을 따른다. 기존 프로젝트의 작은 수정은 그 프로젝트의 언어와 검증 절차를 따른다.
Compose, Caddyfile, SQL, systemd 단위 파일은 각 프로그램이 읽는 형식을 쓴다.
새 운영 의존성을 추가하기 전에 운영자의 승인을 받는다.

## 코드를 찾는 기준

[위키독스 6.2.2](https://wikidocs.net/275509)를 참고해 업무 규칙에 따라 디렉터리를 나눈다.
같은 이유로 바뀌는 규칙을 한곳에 두고 파일명과 함수명에 다루는 대상과 동작을 쓴다.

| 변경할 내용 | 먼저 읽을 곳 |
| --- | --- |
| 서비스 간 mTLS의 호출 권한, 인증서 신뢰, 연결과 복귀 판단 | `deployment/service-mtls/src/domains/` |
| mTLS 전환 절차와 실행 환경 연동 | 같은 패키지의 `src/application/`, `src/infrastructure/` |
| Continuum Router 키별 모델 허용 범위와 수집 토큰 규칙 | `deployment/continuum-router/launcher/src/domains/` |
| Continuum Router 기동 순서, 파일과 프로세스 연동 | 같은 패키지의 `src/application/launch.rs`, `src/infrastructure/` |
| Continuum Router 요청별 대기 시간과 메트릭 | `deployment/continuum-router/adaptive/src/domains/`의 계산 규칙, `application/`의 스트림 처리, `infrastructure/`의 HTTP와 메트릭 수집 |
| Continuum Router 메트릭 수집과 대시보드 | `deployment/continuum-router/observability/` |
| 이메일 확인과 비밀번호 복구 요청의 발신자·수신자와 유효 시간 | `deployment/keycloak/mail-relay/src/domains/verification.rs` |
| 발송 허용, 중복 방지와 복구 메일 발송 횟수 제한 | `domains/delivery.rs` |
| 인증서 발급·교체 기준 | `domains/certificates.rs` |
| SMTP 대화, HTTPS, Cloudflare 응답, 파일 저장 | 같은 서비스의 `src/infrastructure/` |
| SSO의 인증 조건, 계정 경로, 관리 콘솔과 포털 | `workers/keycloak-sso/src/domains/` |
| SSO 요청 전달, 응답 헤더와 Cloudflare 바인딩 | `workers/keycloak-sso/src/infrastructure/` |
| 로그인한 계정 표시와 서비스 목록 배치 | `workers/keycloak-sso/portal/account.js`, `directory.js` |
| 방문자 IP 선택과 외부 전달 헤더 제거 | `workers/client-ip/src/domain/` |
| Worker의 원본 요청과 Caddy의 인증·앱 전달 | `workers/client-ip/src/infrastructure/origin.rs`, `workers/client-ip/origin.caddy` |
| 이미지 식별, 소스 선택, 공개할 패키지 필드 | `tools/sbom/src/domains/` |
| Git, Docker, Syft 실행과 출력 파일 권한 | `tools/sbom/src/infrastructure/`와 각 수집 모듈 |

`main.rs`는 인자를 읽고 실행할 작업을 고른다. 환경 변수는 입력 경계에서 검증한다.
한 함수에서는 한 가지 결정을 내린다. 예를 들어 발송 기록이 불확실할 때 재시도를 막는 규칙은
`delivery`에서 검사한다. Cloudflare 응답을 해석하는 코드는 그 결정을 바꾸지 않는다.
주석에는 코드만 읽어서는 알기 어려운 이유를 쓴다.

서비스 간 mTLS는 도메인 규칙을 별도 Rust 크레이트에서 검사한다. 호스트 명령, 파일 읽기와 쓰기,
TLS 라이브러리 호출은 실행 환경에 두고 검증한 입력과 결과만 도메인에 전달한다.
전환과 복귀를 실행하는 코드는 `application`에서 이 판단을 따른다.
패키지 루트에서 `cargo test --workspace --locked`를 실행하면 도메인 규칙과 의존성 경계도 검사한다.

## 변경 검증

1. 기존 진입점에서 증상을 재현하고 실패 조건과 기대 결과를 테스트에 남긴다.
2. 각 패키지에서 `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`,
   `cargo test --locked`를 실행한다. 실행 파일의 `Cargo.lock`을 함께 관리한다.
3. `./scripts/validate.sh`와 `python3 scripts/scan-publish.py`를 실행한다.
   작업자 검토에서 실제 서비스의 주소, 사용자 식별자, 키, 배포 기록과 SBOM 원본도 확인한다.
4. 운영 변경은 PR에 반영한 뒤 격리 시험과 복귀 시험을 거친다.
   세션, 라우팅, 데이터와 재부팅 경로를 확인할 수 있어야 전환한다.
