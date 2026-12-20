# 키별 모델 접근 범위

기존 AI:GO 키의 권한과 수명은 AI:GO가 계속 관리한다. 특정 모델만 허용할 때는
별도 키를 만들고 `compose.scoped.yaml`을 추가한다. 이 키는 AI:GO의 키 목록에
등록하지 않는다. 같은 비밀값을 제한 없는 키로도 등록하면 권한이 모호해진다.

## 정책 작성

배포 디렉터리의 비공개 `credentials/scoped/grants` 파일에 한 줄씩 지정한다.
[기본 배포의 관리 CLI](README.md#공급자와-사용자-키)에서 다음 명령으로 공급자와
백엔드 이름을 대조한다. 실제 식별자와 정책 파일은 Git에 넣지 않는다.

```sh
router_cli provider list | jq -r '.data[] | select(.enabled) | [.name, .backendName] | @tsv'
```

예시의 백엔드 이름은 실제 `backendName`으로 바꾼다.

```text
# 키 이름   허용 백엔드      모델 ID 또는 *
local      local-example   *
cloud      cloud-example   *
limited    local-example   example/model-1 example/model-2
```

- 한 키에는 백엔드 하나만 지정한다. `*`는 그 백엔드에서 제공하는 모든 모델을 뜻한다.
  공급자 목록이 갱신되면 새 모델도 허용된다. 개별 모델을 지정하면 해당 백엔드와 모델
  목록의 교집합만 허용한다. 별칭과 기본 ID는 대소문자를 구분해 각각 지정한다.
- 빈 모델 목록, 다른 이름과 섞인 `*`, 중복된 키 이름·ID·비밀값은 거부한다.
  키 이름은 영문, 숫자, 밑줄로 구성된 1~32자다. 최대 128개를 등록할 수 있다.
- 모델 목록과 실제 채팅을 모두 [라우터의 키 정책](https://docs.continuum.lablup.ai/en/configuration/security/)으로
  검사한다. 공급자를 삭제하거나 다시 등록하면 백엔드 이름과 실제 연결 대상을 다시 확인한다.

## 키 발급과 보관

키마다 `credentials/scoped/<이름>.key`를 만든다. 첫 줄은 `ck_`와 무작위 12바이트의
16진수 표현, 둘째 줄은 `sk-`와 별도로 생성한 무작위 32바이트의 16진수 표현이다.
둘째 줄만 해당 클라이언트에 비공개로 전달한다. 다음은 배포 호스트의 새 디렉터리에서
관리자가 키 한 개를 발급하는 예다.

```sh
set -eu
set +x
umask 077
set -C
install -d -m 0700 -o 41983 -g 41983 credentials/scoped
{
    printf 'ck_'
    openssl rand -hex 12
    printf 'sk-'
    openssl rand -hex 32
} >credentials/scoped/local.key
chown 41983:41983 credentials/scoped/local.key
chmod 0400 credentials/scoped/local.key
```

`grants`와 모든 키 파일은 UID 41983이 읽을 수 있는 일반 파일로 두고 0400을 적용한다.
키 디렉터리를 읽기 전용으로 마운트한다. 실행기는 키를 자식 프로세스에만 전달하고
tmpfs의 라우터 설정에는 환경 변수 참조를 기록한다. 프로세스 환경과 코어 덤프,
진단 로그는 비공개로 관리한다. 클라이언트가 받는 키에는 추론 읽기와 쓰기만 허용한다.

## 적용과 원복

1. 기존 이미지 ID와 설정, 키 파일을 보호된 저장소에 백업한다. PR 검토 후 격리된
   네트워크와 가상 키로 두 백엔드의 목록, 허용 요청, 교차 요청 차단, 재시작과 원복을 시험한다.
2. [이미지 준비](README.md#이미지-준비)에 따라 새 이미지를 빌드한다. 배포용 Compose와
   systemd 단위 파일의 태그를 일치시키고 `.env`에 해당 이미지 ID를 지정한다.
   기존 `COMPOSE_FILE` 끝에 `:compose.scoped.yaml`을 추가한다.
3. `docker compose config --quiet`로 검증한다. 처리 중인 추론이 없을 때
   `docker compose up -d --no-deps --no-build --pull never --wait router`로 라우터만 교체한다.
   이후 정책이나 키 파일만 바꾸면 `router_cli router restart`로 다시 읽는다.
4. 키 없이 401, 기존 키로 이전 목록 전체, 제한 키로 지정 목록과 허용 모델 응답을
   확인한다. 다른 백엔드와 제외된 별칭은 일반·스트리밍 요청 모두 거부돼야 한다.
   권한 거부와 공급자 할당량 오류는 별도로 확인한다. 기존 메트릭 인증도 점검한다.
5. 키를 폐기할 때는 먼저 해당 행을 제거하고 라우터를 재시작해 기존 토큰이 401인지
   확인한다. 그 뒤 별도 키 파일을 폐기한다. 빈 정책은 추가 키를 모두 해제한다.
6. 원복 시 이전 Compose 파일, 이미지 ID와 systemd 단위 파일을 복원하고
   `systemctl daemon-reload` 후 라우터만 교체한다. 제한 키가 401을 반환하고 기존 키의
   모델 목록과 메트릭 수집이 복구됐는지 확인한다.
