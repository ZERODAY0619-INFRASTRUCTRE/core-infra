# 소스와 실행 이미지의 SBOM

저장소 루트에서 Rust와 [Syft](https://oss.anchore.com/docs/reference/syft/cli/)를 사용한다.
시험한 Syft는 1.57.2이며 출력 형식은 CycloneDX JSON 1.6이다.
이미지 작업에는 Docker 접근 권한과 이미지 하나를 저장할 임시 디스크 공간이 필요하다.

```sh
umask 077
python3 scripts/app-source.py prepare
cargo build --locked --manifest-path tools/sbom/Cargo.toml
out="$(mktemp -d)"
cargo run --locked --manifest-path tools/sbom/Cargo.toml -- --out "$out/source" source
cargo run --locked --manifest-path tools/sbom/Cargo.toml -- --out "$out/images" running
(cd "$out/source" && sha256sum --check SHA256SUMS)
(cd "$out/images" && sha256sum --check SHA256SUMS)
```

- `source`는 커밋된 HEAD와 패치 적용 후 트리의 해시를 확인한 앱에서 의존성 파일만 읽는다.
  작업 트리의 미커밋 변경은 제외한다. Rust, Go, Bun 의존성에 개발용 패키지도 포함될 수 있다.
- `running`은 시작과 종료 때 컨테이너와 이미지 ID를 대조한다. 같은 이미지는 한 번만 스캔한다.
  실행 목록이 바뀌면 결과 디렉터리를 만들지 않는다. 마운트된 데이터와 실행 중 변경한 파일은 범위 밖이다.
- `image REF...`는 로컬 이미지 참조를 불변 ID로 변환한다. 이미지를 내려받거나 실행하지 않는다.
- `import FILE ID PLATFORM [TAG...]`는 격리된 스캐너가 만든 CycloneDX 파일 하나를 정리한다.
  이때 이미지 ID와 파일의 대응은 호출자가 검증해야 한다. 입력에는 신뢰할 수 있는 스캔 결과만 쓴다.

출력은 저장소 밖의 새 디렉터리에만 쓴다. 성공하면 결과 파일과 `SHA256SUMS`가 함께 나타난다.
이미지와 소스의 패키지를 합산하면 중복이 생긴다. 두 결과는 따로 비교한다.
개별 파일 경로와 원본 이미지 설정을 제거해도 패키지와 버전으로 운영 구성을 유추할 수 있다.
결과는 비공개로 보관하고 Git, PR 본문, 공개 CI 아티팩트에 올리지 않는다.
