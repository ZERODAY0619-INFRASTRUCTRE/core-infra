# Mindlogic BAZE 연결

기존 PCPM 호스트와 사용자 추론 키를 유지한 채 [BAZE Gateway](https://docs.mindlogic.ai/docs/general/api-gateway/integrations/openai-sdk)를 추가한다.
AI:GO 2.0.4는 사용자 지정 주소에 `/v1`을 붙인다. BAZE의 주소를 그대로 등록하면
`/v1/gateway/v1/models`에서 404가 발생한다. 선택형 Compose 파일을 적용하면
기존 Caddy가 루프백에서 모델 목록을 제공하고 채팅 요청만 BAZE로 전달한다.

- 기존 추론 키 소유자도 BAZE 모델을 호출할 수 있다. 메시지는 외부 공급자로 전송되며
  요금은 BAZE 계정에 청구된다. 사용 한도는 공급자 계정에서 확인한다.
- 공급자 키는 AI:GO에 등록한다. Compose 환경 변수, 명령 인자, 모델 목록에 넣지 않는다.
  토큰을 설정한 CLI에서 `--help`를 실행하면 환경 변수 값이 표시될 수 있다.
- AI:GO의 기능 탐색 요청은 모델별로 추론을 실행한다. Caddy는 라우터가 붙인
  `X-Continuum-Router-Hops`가 있는 채팅만 중계한다. 사용자 인증은 기존 라우터가 맡는다.
  버전을 올릴 때 탐색 요청과 실제 추론에서 이 헤더의 차이를 다시 확인한다.

## 모델 목록 만들기

운영 PC의 저장소 밖 비공개 디렉터리에서 Bash, curl, jq로 실행한다.
[모델 목록](https://docs.mindlogic.ai/docs/general/api-gateway/getting-started/models)에서
채팅을 지원하는 현재 모델과 기존 호환 모델만 고른다. 모델을 자동으로 추가하지 않는다.

```bash
set -euo pipefail
set +x
umask 077
read -rsp 'BAZE API key: ' provider_key
printf '\n'
[[ "$provider_key" =~ ^baze_[a-zA-Z0-9_-]+$ ]]
printf 'Authorization: Bearer %s\n' "$provider_key" |
  curl -qfsS -H @- 'https://factchat-cloud.mindlogic.ai/v1/gateway/models/?type=llm' |
  jq -ce '
    [.data[]
      | select(.type == "llm" and (.lifecycle == "current" or .lifecycle == "legacy"))
      | select((.endpoints // []) | index("/v1/gateway/chat/completions/"))
      | {id, object:"model", created, owned_by:"mindlogic"}] | sort_by(.id)
    | if length > 0 and (unique_by(.id) | length) == length
         and all(.[]; (.id | test("^[A-Za-z0-9./:_@+-]+$")) and (.created | type == "number"))
      then {object:"list", data:.} else error("Invalid model catalog") end
  ' >baze-models.json.new
unset provider_key
jq -r '.data[].id' baze-models.json.new
```

기존 모델 ID와 중복이 없는지 확인한다. 중복되면 같은 이름의 요청이 외부 공급자로
갈 수 있다. 확인한 파일을 배포 디렉터리에 `baze-models.json`으로 설치한다.
`baze.caddy`와 목록은 수신기 UID가 읽을 수 있어야 한다. 상위 디렉터리는 0700으로 유지한다.

## 적용과 확인

1. 기존 두 컨테이너의 이미지 ID를 대조하고 [기본 배포](README.md)의 인증 검사와 모델 목록을 기록한다.
   `Caddyfile`, `baze.caddy`, `compose.baze.yaml`을 설치한다.
2. 배포용 `.env`에 `COMPOSE_FILE=compose.yaml:compose.baze.yaml`을 추가한다.
   `docker compose config --quiet`로 검사한 뒤 `docker compose up -d --no-deps --no-build --pull never --force-recreate --wait ingress`로 수신기만 교체한다.
3. 배포 디렉터리에서 다음 명령을 한 번 실행한다. 사용자 API에 공급자 키를 전달하지 않는다.

```bash
set -euo pipefail
set +x
read -rsp 'BAZE API key: ' provider_key
printf '\n'
[[ "$provider_key" =~ ^baze_[a-zA-Z0-9_-]+$ ]]
{ cat credentials/admin; printf '%s\n' "$provider_key"; } |
  docker compose exec -T router sh -ec '
    read -r BACKEND_AI_GO_TOKEN
    read -r AIGO_PROVIDER_API_KEY
    export BACKEND_AI_GO_TOKEN AIGO_PROVIDER_API_KEY
    exec aigo -e http://127.0.0.1:8001 -o json provider add custom \
      --name "Mindlogic BAZE" --base-url http://127.0.0.1:39086/v1 --allow-private-network
  ' >/dev/null
unset provider_key
```

기존 추론 키로 `GET /v1/models`를 호출해 변경 전 목록과 새 목록의 합집합인지 확인한다.
키를 생략하면 401이어야 한다. 기존 모델과 새 모델에 짧은 채팅을 각각 보내고
스트리밍 종료와 메트릭 수집도 확인한다. 새 모델 호출에는 요금이 발생한다.
목록을 바꾸면 수신기를 다시 생성하고 `router_cli provider models fetch "$provider_id"`로 갱신한다.

## 복귀

[기본 배포의 router_cli](README.md#공급자와-사용자-키)로 공급자 이름과 ID를 대조한다.
`router_cli provider remove --yes "$provider_id"`로 BAZE만 삭제한 뒤
`router_cli router restart`를 실행한다. AI:GO 2.0.4에서는 공급자를 삭제해도 실행 중인
라우터가 이전 모델 요청을 처리할 수 있다. 재시작 중 추론 연결이 잠시 끊긴다.
기존 모델만 남고 삭제한 모델에 404가 반환되는지 확인한다.
`.env`에서 추가한 `COMPOSE_FILE` 행을 지우고 2단계 명령으로 수신기를 다시 생성한다.
공개 경로의 인증 검사와 메트릭 수집을 다시 확인한다.
