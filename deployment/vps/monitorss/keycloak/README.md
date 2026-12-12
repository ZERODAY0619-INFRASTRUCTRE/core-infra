# MonitoRSS 로그인과 피드 편집 API

[로그인 Worker](../../../../workers/monitorss/README.md) 뒤의 비공개 API에 사용한다. 기존 [이미지 목록](../compose.images.yml)의 애플리케이션, 데이터베이스와 세션 형식을 유지한다. 이 디렉터리에는 실행 코드와 테스트만 들어 있다. 도메인, 접속 정보, 개인키, 소유자 매핑, 운영 배포 파일은 별도로 관리한다.

## 실행 단위

각 프로세스는 해당 이미지에서 실행한다. 프로세스마다 별도의 유닉스 소켓 디렉터리와 읽기 전용 `/settings/app.json`을 연결한다. 외부에 API 포트를 게시하지 않는다.

| 이미지 | 명령 | 역할 |
| --- | --- | --- |
| monolith | `node api.cjs login` | 기존 계정의 Discord 인가 시작과 콜백만 처리한다. 사용자 생성과 DB 쓰기는 허용하지 않는다. |
| monolith | `node api.cjs editor` | 소유자, 편집 그룹, Discord 세션과 세션 만료 여부를 다시 검사한 뒤 기존 Fastify 라우터로 전달한다. |
| user-feeds | `node editor-backend.cjs user` | 피드 필터와 게시물 등 사용자 피드 API를 처리한다. |
| feed-requests | `node editor-backend.cjs fetch` | 피드 요청과 캐시를 처리한다. |

`python3 prepare-user-router.py`는 로컬의 고정 user-feeds 이미지에서 HTTP 라우터를 꺼내 원본 해시를 검사하고 유닉스 소켓만 여는 모듈을 표준 출력으로 보낸다. 결과 파일은 저장소 밖에서 생성한다. 추가 API 컨테이너에만 `/usr/src/app/dist/src/http/server.js`로 읽기 전용 마운트한다. 기존 수집기와 스케줄러의 파일은 교체하지 않는다.

## 게이트 연동

게이트는 외부에서 들어온 사용자·권한 헤더를 폐기한 뒤 OAuth2 Proxy가 확인한 주체와 그룹만 전달한다. Worker가 보낸 주체가 실제 세션과 일치하는지 확인한다. 게이트와 API 사이의 원격 구간은 상호 TLS로 보호한다.

| 게이트 요청 | 비공개 API 경로 |
| --- | --- |
| `discord-owner-start` | 로그인 프로세스의 `/migration/discord/owner-start` |
| Discord 콜백의 `state`와 `code` 또는 거절 결과 | 같은 로그인 프로세스의 `/migration/discord/callback` |
| `editor-request`, `editor-asset` | 편집 프로세스의 `/migration/editor`. 원래 경로와 쿼리는 `X-MonitoRSS-Target`으로 전달한다. |

두 monolith 프로세스는 각각 `/incoming/api.sock`을 사용한다. 로그인 상태는 해당 프로세스의 메모리에 최대 10분간 유지된다. 콜백을 다른 인스턴스로 보내거나 로그인 중 프로세스를 재시작하면 새 인가가 필요하다. 편집 API는 `X-MonitoRSS-Subject`와 `X-MonitoRSS-Group`을 확인한다. 피드 변경 전 브로커 연결을 점검한다. MongoDB 저장과 메시지 발행은 별도 작업이므로 발행 오류가 나면 재시도 전에 피드의 실제 값을 확인한다.

## 비공개 설정

- monolith에는 `origin`, `database`, `session_secret`, `session_salt`, `discord_client_id`, `discord_client_secret`, `owner_binding`이 필요하다. `owner_binding`의 `subject`, `native`, `discord`는 소유가 확인된 한 사람의 Keycloak 주체, 기존 앱 사용자 ID, Discord 사용자 ID를 각각 SHA-256으로 변환한 소문자 16진수 값이다. 매핑도 비공개로 취급한다. DB 소켓은 `/database/mongo.sock`에 연결한다.
- 편집 프로세스에는 `broker_url`과 `editor_settings`를 추가한다. 후자는 `BACKEND_API_DISCORD_BOT_TOKEN`, `BACKEND_API_USER_FEEDS_API_KEY`, `BACKEND_API_FEED_REQUESTS_API_KEY`를 담는다. `MONITORSS_EDITOR_GROUP`은 Worker와 일치해야 한다. Discord API는 `/discord/discord.sock`을 통해 TLS로 연결한다.
- 하위 API는 공통으로 `role`, `apiKey`, `postgres`, `redis`를 읽는다. `user`는 `fetchApiKey`, `broker`, `discordClientId`, `discordBotToken`을 사용한다. `fetch`는 `userAgent`, `timeout`과 선택 사항인 `objectStorage`를 사용한다. 각 수신 소켓을 호출 측의 `/upstream/user/user.sock`과 `/upstream/fetch/fetch.sock`에 연결한다. PostgreSQL 소켓은 `/pg`에 둔다.
- RabbitMQ와 Redis는 `MONITORSS_BROKER_NAME`과 `MONITORSS_CACHE_NAME`으로 TLS 상대를 검증한다. `/identity/broker`와 `/identity/cache`에 각각 `ca.pem`, `client.pem`, `client.key`를 읽기 전용으로 연결한다. 전송 소켓은 `/broker/broker.sock`과 `/egress/cache.sock`을 쓴다. TLS 1.3에서 `X25519MLKEM768`과 `secp521r1`만 허용한다.

`node --test access.test.cjs`로 사용자 바인딩, 재사용 거부, 세션 만료와 브로커 오류 시 쓰기 차단을 검사한다. 테스트는 합성 계정과 로컬 응답을 사용한다.
