# 공개 GIS 데이터 전처리 — Rust

`wgpu-map-data`는 다운로드, TIFF/VRT 고도 처리, OSM PBF 건물·경계·선로 처리, 공식 역 CSV 결합, wgpu 정점 메시 및 RGB DEM 생성을 수행하는 **네이티브 Rust 도구**다. Python 스크립트 9개의 기능을 대체한다. 브라우저에서는 Rust/wgpu를 WASM으로 실행하며, 이 도구는 로컬에서 배포 자료를 미리 생성한다. Python·numpy·rasterio·shapely·osmium·GDAL 런타임은 필요하지 않다.

## 실행 순서

다음 명령은 `beta/`에서 실행한다. Rust 1.94로 검증했다. 의존성은 Cargo.lock에 고정한다.

```sh
cargo build --release --locked --manifest-path tools/data-prep/Cargo.toml
# 아래 명령의 실행 파일
# tools/data-prep/target/release/wgpu-map-data
```

이미 저장된 원본을 사용하면 다운로드와 전국 추출을 생략할 수 있다. 파일을 다시 만들기 전에 결과를 별도 `--out` 디렉터리로 생성하여 비교할 수 있다.

```sh
# 전국 공개 원본. 기본은 검증에 사용한 2026-10-09 OSM 스냅샷.
tools/data-prep/target/release/wgpu-map-data download --data ../data/south-korea --snapshot 261009 --workers 4
# 다른 스냅샷이면 prepare-country에 --pbf로 해당 파일을 지정한다.
tools/data-prep/target/release/wgpu-map-data prepare-country --data ../data/south-korea

# beta_1: 지형 → 도시 지면 → 건물 → 지하철
tools/data-prep/target/release/wgpu-map-data terrain
tools/data-prep/target/release/wgpu-map-data city
tools/data-prep/target/release/wgpu-map-data local
tools/data-prep/target/release/wgpu-map-data subway

# beta_2: 공통 지면 → 건물 → 지하철
tools/data-prep/target/release/wgpu-map-data seoul-terrain
tools/data-prep/target/release/wgpu-map-data seoul-buildings
tools/data-prep/target/release/wgpu-map-data seoul-subway

# 로컬 전용 정적 파일 서버. WebGPU는 localhost 또는 HTTPS에서 실행.
tools/data-prep/target/release/wgpu-map-data serve --dir dist --port 8091
```

`terrain`/`seoul-terrain`은 `--source` VRT와 `--out`, `--skip-dem`을 지원한다. VRT는 EPSG:4326의 전체 Copernicus 원본 셀 SimpleSource 조합을 지원하고 다른 리샘플링·좌표 변환은 오류로 거부한다. `seoul-buildings`는 `--source` 전국 GeoJSON, `--pbf` 경계 원본과 `--out`을 받는다. 지하철은 `--source` CSV 디렉터리, `--pbf`와 `--out`을 받는다. `--help`에서 전체 인수를 확인한다.

## 교체된 처리

| 이전 기능 | Rust 명령 / 코드 |
| --- | --- |
| 전국 공개 다운로드 | `download` / `country.rs` |
| 전국 TIFF 검증·VRT·건물 GeoJSON·품질 보고 | `prepare-country` / `country.rs`, `osm.rs` |
| 기준 지역 산·지형·산 이름·RGB DEM | `terrain` / `terrain.rs` |
| 도시 지면·등고선·DEM 연결 | `city` / `terrain.rs` |
| 기준 지역 건물·선택 메타데이터 | `local` / `buildings.rs` |
| 기준 지역 지하철·역 | `subway` / `subway.rs` |
| 서울 공통 지면·3 LOD 지형·DEM | `seoul-terrain` / `terrain.rs`, `common.rs` |
| 서울 행정 경계·건물·압축 타일 | `seoul-buildings` / `buildings.rs`, `osm.rs` |
| 서울 1~8호선·공식 역 심도 | `seoul-subway` / `subway.rs` |
| 서울 줌아웃용 입체 건물 | `seoul-overview` / `overview.rs` |

다운로드는 1~8개 작업, 3회 재시도, 임시 파일→검증→이름 변경을 사용한다. 제공자 MD5와 파일 SHA256, 크기·TIFF/PBF 서명을 검사한다. 기존 파일도 저장된 체크섬과 대조한다. 실패와 출처는 manifest에 기록한다. 공식 GIS 건물이나 공식 DTM을 다운로드한 것으로 표시하지 않는다.

좌표는 기존 Mercator 미터 좌표를 유지한다. TIFF의 GeoKeys·Float32·3600² 크기를 확인하고 RasterPixelIsPoint 반 픽셀 보정과 타일 사이 보간을 적용한다. 공통 지면은 5×5 opening 및 3×3 평활화로 추정한다. 건물 각 정점의 바닥은 표시용 fine 지형과 같은 대각선의 삼각형 보간을 사용한다. 안뜰은 외곽 합집합에서 내부 합집합을 빼고 Earcut으로 지붕을 만든다. 높이·층수 추정·높이 미상을 구분하고 잘못된 형상을 품질 보고에 남긴다. 역 심도는 호선별 별칭·선로 근접성을 검증하고 같은 호선의 두 역을 기준으로 보간한다.

전국 PBF 의존 객체를 네이티브 메모리에 보관하므로 전처리 작업은 브라우저 메모리 상한과 별개이며 충분한 로컬 메모리가 필요하다. TIFF는 필요한 원본 셀을 읽지만 셀 하나의 Float32 샘플만 약 49.4MiB다. 건물 GeoJSON은 한 Feature씩 읽고 타일로 나눈다. 서울 건물 타일은 최대 900개, 해제 정점 메시 최대 4MiB를 지킨다. 브라우저의 실제 측정은 [PERFORMANCE.md](../../PERFORMANCE.md)에 기록한다.

## 검증 결과 · 2026-10-12

- Rust 단위 검사 17개: 지면 삼각형 보간, 급격한 DSM 완화, 안뜰·경계 접촉, OSM 노드 연결·열린 링 거부, 높이 정책, 타일 상한, 공식 역 별칭·보간·경계 절단, 체크섬·HTTP 재시도·오염 캐시 복구·로컬 서버 경로 범위를 검사했다.
- 엄격한 clippy 및 release 빌드를 통과했다.
- 기존 저장 원본을 별도 임시 출력으로 실제 처리했다. 서울 지형 432타일·RGB DEM 240개, 건물 166,110개·777타일, 지하철 310구간·276역이다. 실제 자료 검사 8개가 전 타일 메타데이터 해시·개수·정점 용량·선택 ID, 대표 지면/LOD/건물 바닥/DEM/역 심도를 검증했다. 대표 16,914개 바닥 정점의 지면 오차는 최대 약 0.027mm였다.
- 공통 지면 2,362,369개 샘플 중 47개의 Float32 반올림이 기존 파일과 달랐으며 최대 차이는 약 0.0153mm였다. 지붕 삼각 분할과 PNG/gzip 인코더가 바뀌므로 파일 바이트가 동일할 필요는 없다.
- 기준 지역 지형·도시 지면·건물·지하철도 실제로 생성했다. 전국 31개 TIFF 검증·VRT·PBF 추출도 실행했다. 전국 Rust 추출 결과는 1,367,757개 Feature, 형상 실패 44개이며 ID와 이유를 `quality_report.json`에 기록한다. 기존 도구와의 차이는 원본 way/relation 조립 및 형상 복원 규칙에서 발생한다. 전국 재추출 자료를 사용하는 경우 건물 개수도 바뀔 수 있다.
- 이번 배포는 카메라 가림 수정과 도구 이관을 포함하며, 이미 검증해 배포하던 정적 데이터는 유지한다. 재생성은 위 명령으로 명시적으로 수행한다.

```sh
cargo test --locked --manifest-path tools/data-prep/Cargo.toml
cargo clippy --manifest-path tools/data-prep/Cargo.toml --all-targets -- -D warnings
npm test
# 별도 생성 결과를 브라우저와 같은 검증기에 넣기
WGPU_SEOUL_DATA=/absolute/path/to/generated-data node --test tests/seoul-data.test.js
# 렌더러의 카메라 단위 검사 및 실제 Metal GPU 픽셀 검사 (macOS GPU 접근 필요)
cargo test --lib
cargo test --test gpu_occlusion
```

외부 배경 지도 타일·위성 영상은 이 도구의 다운로드 범위가 아니다. 원자료의 DSM·OSM·공식 CSV 출처와 높이 추정의 한계는 출력 메타데이터와 화면에 유지한다.

## 줌아웃 건물 생성 · 2026-10-12

`seoul-terrain`과 `seoul-buildings` 실행 뒤 `wgpu-map-data seoul-overview`를 실행한다. 기본 출력은 `dist/beta_2/data`이며 `--out`으로 기존 서울 자료가 있는 폴더를 지정한다. 재다운로드 없이 원본 건물 카탈로그, 압축 메타데이터 777개와 공통 지면 격자를 읽는다. 원본·지면·메타데이터 SHA와 globalId 중복을 검사하고 원본 높이·높이 미상 1.5m를 보존한다.

166,110개를 4km 공간 chunk 57개로 묶고 coarse/medium/fine 지형에 맞는 48B 인스턴스 파일 171개를 만든다. 각 LOD는 7,973,280B(7.60MiB)로 8MiB 생성 상한 안에 있다. 실제 압축 파일 합계는 14,975,580B다. 각 상자의 네 모서리는 해당 LOD의 동일 격자 노드·삼각형 높이를 사용한다. 외곽 경계 상자로 간략화하므로 회전·안뜰·복합 외곽은 상세 메시와 다르다.

Rust 데이터 검사 20개와 `tests/overview-data.test.js` 실제 자료 검사 4개를 통과했다. 실제 검사는 파일 171개의 압축/원문 SHA, 원본과의 높이·경계 멀티셋, 중복·누락, GPU ID 충돌과 1,993,320개 모서리의 LOD별 지면 접촉을 확인한다. 접촉 오차 최대 0.030mm다.
