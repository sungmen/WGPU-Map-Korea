# 대한민국 입체지도 · beta_3

국내 지형·건물과 서울 지하철을 웹에서 탐색하는 지도다. 배경은 MapLibre, 입체 형상은 Rust/wgpu와 WebAssembly로 그린다. 루트 주소는 `/beta_3/`로 이동한다.

지형은 Copernicus GLO-30 DSM에서 추정한 지면이다. 건물 1,360,400개는 2026-10-09 OpenStreetMap 스냅샷의 외곽선·안뜰을 사용한다. 화면에 맞는 타일만 불러와 카메라에 따라 지붕과 입체 형상을 고른다. 높이는 OSM 태그, 층수×3m 추정, 높이 미상 표식으로 구분한다. 서울 지하철의 높이는 역 심도와 지면을 바탕으로 연결한 근사값이다.

- [전국 외곽선 및 데이터 계약](KOREA_FOOTPRINT_IMPLEMENTATION.md)
- [데이터 생성·검증](tools/data-prep/README.md)
- [전국 지도 검증과 측정 환경](KOREA_CODE_REVIEW.md)
- [기준 지역·서울 이전 버전 설명](BETA_2.md). 당시 배포 파일과 검사는 Git 이력의 `e33a38b`에서 열 수 있다.

## 로컬 실행

Node.js, Rust `wasm32-unknown-unknown` 대상, wasm-bindgen-cli 0.2.129가 필요하다.

```sh
npm ci
bash scripts/build.sh
cargo run --release --locked --manifest-path tools/data-prep/Cargo.toml -- \
  serve --dir dist --port 8091 \
  --data-root ../data/south-korea/derived/beta_3/korea-261009-footprint-v3
```

WebGPU 지원 브라우저에서 [전국 지도](http://127.0.0.1:8091/beta_3/)를 연다. 기준역은 `?place=local`, 서울 도심은 `?place=seoul`로 바로 열 수 있다.

오른쪽 **내 위치**를 누르고 브라우저에서 위치 접근을 허용하면 현재 위치로 이동하고 파란 점이 표시된다. 브라우저가 전달한 좌표와 정확도는 현재 화면에서 사용한다.

## 배포

`dist/`에 지도 화면과 렌더러가 있다. 브라우저는 사이트 경로 아래 `data/korea/<dataset>/manifest.json`에서 데이터 목록을 읽는다. 사이트를 도메인 루트 또는 GitHub Pages의 저장소 하위 경로에 올릴 때 같은 구조를 사용한다. 렌더링에는 HTTPS가 필요하다. 호스팅은 `.wasm`을 `application/wasm`으로, `.gz` 자료를 원본 압축 바이트로 전달해야 한다.

전국 데이터는 저장소 밖에 있다. 현재 전국 상세판에서 브라우저가 참조하는 자료의 파일 크기 합계는 약 7.12GB이며, 전처리용 파일은 여기서 제외했다. 전국 상세판을 제공하려면 별도 데이터 호스팅이 필요하다. GitHub Pages만 사용하려면 지역 또는 타일 상세 수준을 줄이고 그 범위에 맞게 데이터 목록과 지도 설정을 생성해야 한다.

## 검증

```sh
npm test
cargo test --locked --manifest-path tools/data-prep/Cargo.toml
node tests/korea-realdata-smoke.js
```

마지막 명령은 실제 전국 파일과 WASM으로 타일 검증·스트리밍을 실행한다. 물리 GPU 픽셀 검사는 Metal이 지원되는 환경에서 `cargo test --locked`로 실행한다.
