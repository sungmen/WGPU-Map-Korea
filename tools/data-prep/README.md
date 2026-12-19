# 공개 GIS 데이터 전처리 — Rust

`wgpu-map-data`는 다운로드, TIFF/VRT 고도 처리, OSM PBF 건물·경계·선로 처리, 공식 역 CSV 결합, wgpu 정점 메시 및 RGB DEM 생성을 수행하는 **네이티브 Rust 도구**다. Python 스크립트 9개의 기능을 대체한다. 브라우저에서는 Rust/wgpu를 WASM으로 실행하며, 이 도구는 로컬에서 배포 자료를 미리 생성한다. Python·numpy·rasterio·shapely·osmium·GDAL 런타임은 필요하지 않다.

## 실행 순서

다음 명령은 `beta/`에서 실행한다. Rust 1.94로 검증했다. 의존성은 Cargo.lock에 고정한다.

```sh
cargo build --release --locked --manifest-path tools/data-prep/Cargo.toml
# 아래 명령의 실행 파일
# tools/data-prep/target/release/wgpu-map-data
```

이미 저장된 원본을 사용하면 다운로드와 전국 추출을 생략할 수 있다. 기준 지역·서울 이전 버전의 전처리 명령은 자료 재현용이며, 생성 파일은 기본적으로 배포 폴더 밖의 `.local-data/`에 둔다. 파일을 다시 만들기 전에 결과를 별도 `--out` 디렉터리로 생성하여 비교할 수 있다.

```sh
# 전국 공개 원본. 기본은 검증에 사용한 2026-10-09 OSM 스냅샷.
tools/data-prep/target/release/wgpu-map-data download --data ../data/south-korea --snapshot 261009 --workers 4
# 다른 스냅샷이면 prepare-country에 --pbf로 해당 파일을 지정한다.
tools/data-prep/target/release/wgpu-map-data prepare-country --data ../data/south-korea

# 기준 지역 이전 자료 재생성 (.local-data/local)
tools/data-prep/target/release/wgpu-map-data terrain
tools/data-prep/target/release/wgpu-map-data city
tools/data-prep/target/release/wgpu-map-data local
tools/data-prep/target/release/wgpu-map-data subway

# 서울 이전 자료 재생성 (.local-data/seoul)
tools/data-prep/target/release/wgpu-map-data seoul-terrain
tools/data-prep/target/release/wgpu-map-data seoul-buildings
tools/data-prep/target/release/wgpu-map-data seoul-subway

# 전국 지도 로컬 확인. WebGPU는 localhost 또는 HTTPS에서 실행.
tools/data-prep/target/release/wgpu-map-data serve --dir dist --port 8091 \
  --data-root ../data/south-korea/derived/beta_3/korea-261009-footprint-v3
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

전국 PBF 의존 객체를 네이티브 메모리에 보관하므로 전처리 작업은 브라우저 메모리 상한과 별개이며 충분한 로컬 메모리가 필요하다. TIFF는 필요한 원본 셀을 읽지만 셀 하나의 Float32 샘플만 약 49.4MiB다. 건물 GeoJSON은 한 Feature씩 읽고 타일로 나눈다. 서울 건물 타일은 최대 900개, 해제 정점 메시 최대 4MiB를 지킨다. 브라우저의 실제 측정은 [PERFORMANCE.md](../../docs/notes/PERFORMANCE.md)에 기록한다.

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
# 렌더러의 카메라 단위 검사 및 실제 Metal GPU 픽셀 검사 (macOS GPU 접근 필요)
cargo test --lib
cargo test --test gpu_occlusion
```

외부 배경 지도 타일·위성 영상은 이 도구의 다운로드 범위가 아니다. 원자료의 DSM·OSM·공식 CSV 출처와 높이 추정의 한계는 출력 메타데이터와 화면에 유지한다.

## 줌아웃 건물 생성 · 2026-10-12

`seoul-terrain`과 `seoul-buildings` 실행 뒤 `wgpu-map-data seoul-overview`를 실행한다. 기본 출력은 `.local-data/seoul`이며 `--out`으로 기존 서울 자료가 있는 폴더를 지정한다. 재다운로드 없이 원본 건물 카탈로그, 압축 메타데이터 777개와 공통 지면 격자를 읽는다. 원본·지면·메타데이터 SHA와 globalId 중복을 검사하고 원본 높이·높이 미상 1.5m를 보존한다.

166,110개를 4km 공간 chunk 57개로 묶고 coarse/medium/fine 지형에 맞는 48B 인스턴스 파일 171개를 만든다. 각 LOD는 7,973,280B(7.60MiB)로 8MiB 생성 상한 안에 있다. 실제 압축 파일 합계는 14,975,580B다. 각 상자의 네 모서리는 해당 LOD의 동일 격자 노드·삼각형 높이를 사용한다. 외곽 경계 상자로 간략화하므로 회전·안뜰·복합 외곽은 상세 메시와 다르다.

Rust 데이터 검사 20개와 `tests/overview-data.test.js` 실제 자료 검사 4개를 통과했다. 실제 검사는 파일 171개의 압축/원문 SHA, 원본과의 높이·경계 멀티셋, 중복·누락, GPU ID 충돌과 1,993,320개 모서리의 LOD별 지면 접촉을 확인한다. 접촉 오차 최대 0.030mm다.

## 전국 beta_3 · formatVersion 2

전국 지도용 신규 명령은 `korea`다. 원본 PBF/TIFF와 이전 GeoJSON을 수정하지 않고 `dist` 밖의 버전별 디렉터리에 만든다. 원자료는 저장된 다운로드 영수증의 SHA256·파일 크기와 대조한다. 이전 `prepare-country`의 전국 메모리 의존 객체 수집 대신 PBF를 세 번 순차적으로 읽고 SQLite에 선택 객체·필요 way/node ID를 보관한다. SQLite 임시 정렬은 디스크를 사용하고 캐시 32MiB, DSM 디코드 셀은 최대 4개다. 개별 건물 의존 객체는 64MiB/200,000개에서 거부하고 이유를 품질 보고에 기록한다.

```sh
cargo build --release --locked --manifest-path tools/data-prep/Cargo.toml
# 소규모 지역을 먼저 검증한다. bounds는 공백 없는 W,S,E,N 한 인수다.
tools/data-prep/target/release/wgpu-map-data korea --data ../data/south-korea \
  --out ../data/south-korea/derived/beta_3/korea-261009-smoke \
  --bounds 126.95,37.55,127.00,37.59
# 새로운 버전 디렉터리에 전국 생성. --resume은 같은 PBF 해시의 완료된
# SQLite 추출을 재사용하되, 다른 bounds면 건물 정규화를 다시 수행한다.
tools/data-prep/target/release/wgpu-map-data korea --data ../data/south-korea \
  --out ../data/south-korea/derived/beta_3/korea-261009-v2 --resume
tools/data-prep/target/release/wgpu-map-data serve --dir dist --port 8091 \
  --data-root ../data/south-korea/derived/beta_3/korea-261009-v2
```

서버는 `/data/korea/<디렉터리명>/manifest.json`부터 같은 출처로 제공한다. 작업자 8개·대기 소켓 32개로 연결을 제한하고 경로는 웹 루트와 지정 데이터 루트 안으로 각각 제한한다. 전국 데이터는 Git·배포 소스 묶음에 넣지 않는다.

`manifest.json`은 z7 루트 목록만 담고 `nodes/z/x/y.json`은 해당 노드의 지형·건물 chunk 및 4개 자식 stub을 담는다. stub은 실제 JSON 바이트 수·SHA와 메모리/작업 예약량을 포함한다. `sources.json`은 원본 32개 출처·체크섬, `quality.json`은 실제 개수와 누락 이유를 담는다. `manifest.json`은 모든 생성이 성공한 마지막 단계에서 이름을 바꾸어 공개하므로 중간 자료가 완료본으로 나타나지 않는다.

좌표는 Float64 `[MercatorX,0,MercatorY]` 원점과 타일 상대 Float32다. 높이는 정점 위도별 Mercator 미터 스케일을 적용한다. z13 지형은 공유 `2^-20` 간격 129×129 격자·halo 8로 필터링하고 상위 LOD는 같은 점을 간격을 늘려 재사용한다. NoData 유효성 마스크는 없는 삼각형을 생략하며 0m 지면을 만들어 넣지 않는다. 균열용 스커트는 깊이를 기록하고 지면 보간에서 제외한다. 삼각형 대각선은 **SW–NE**다.

지형 및 상세 건물 메시 정점은 little-endian `position f32[3],color f32[3],featureId u32` 28B다. 지형에는 별도 u32 인덱스가 있다. 건물 인스턴스는 `bounds f32[4],floor f32[4],roof f32[4],RGBA u8[4],sourceSlot u32` 56B이며 모서리 순서는 NW/SW/NE/SE다. 파일마다 압축·원문 SHA와 바이트 수를 기록한다. 상세 메시·메타데이터·개별 overview 파일은 각각 4MiB 이하이고 상세 shard는 최대 900개 원래 객체다. 초과 건물의 삼각형 분할에도 원래 globalId와 전체 `detailPieceKeys`·`terrainKeys` 완료 그룹을 유지한다. sourceSlot은 chunk 안의 1..1023 번호이며 전국 공통 카탈로그 번호가 아니다.

상위 노드 대표 건물은 8×8 공간 구간의 안정적 높이·면적·globalId 순위로 고른다. 실제 건물의 위치·높이는 유지하고 밀집 도심이 외곽 건물 후보를 모두 대체하지 않도록 한다. 높이 미상은 전처리에서 1.5m로 저장된다. 작은 형상이 Float32로 소실되거나 높이가 overflow되면 해당 객체만 거부한다. 바닥은 이미 위도 변환된 표시 지형 삼각형 Y를 보간한 후 물리적 minHeight를 더한다. 전국 `footprint-v3` 화면에서는 높이 미상 건물의 외곽선에 [유형별 추정 높이](../../README.md)를 적용한다.

기본 `korea` 명령은 건물과 지형을 생성한다. 서울 지하철을 로컬에서 재현하려면 `seoul-subway`로 생성했거나 별도로 보관한 `subway.json`과 `subway.bin.gz`를 같은 폴더에 두고 `korea --subway-source .local-data/seoul-subway`처럼 해당 폴더를 명시한다. 이 옵션은 40B 메시를 28B·4MiB 이하 파일로 변환해 루트 manifest의 `subway` 목록에 추가하며, 추정 선로 높이와 서울 투영 스케일을 유지한다. 지하철이 포함된 기존 결과 폴더에서 지하철 없는 결과를 만들 때는 별도 `--out` 경로를 사용한다. 공개 패키징은 지하철 파일을 제외한다.

전국 생성 뒤 `wgpu-map-data verify-korea --dataset ../data/south-korea/derived/beta_3/korea-261009-v2 --sources ../data/south-korea`로 실제 전체 자료를 다시 검사한다. 원본 32개 SHA·크기, 모든 노드의 페이지 해시와 datasetId, 모든 gzip 파일의 압축/원문 해시·크기, 메시 인덱스와 선택 ID·색상·유한 좌표를 확인한다. 원래 SQLite의 건물 높이·source·detailPieceKeys·terrainKeys와 상세 메타데이터를 대조하고, 모든 상세 정점과 overview 모서리의 지형 접촉을 5mm 기준으로 검사한다. 국가 전체 ID는 디스크 임시 SQLite에 기록하고, 버퍼 4MiB·지면 캐시 4개·SQLite 캐시 32MiB로 제한한다. 결과 `validation-report.json`은 실제 확인한 개수·바이트 합계, 도시/도서 범위별 건물 개수, 접촉 오차와 검증 시간/RSS를 포함한다. 검증은 원본과 생성 메시를 수정하지 않는다.

`korea-261009-v2` 실제 전체 검증(2026-10-12)은 원본 32개, 페이지 29,869개, 압축 payload 137,798개를 통과했다. 원래 건물 1,360,400개 중 보유 DSM 밖의 `way/488802862` 한 개는 상세 형상을 만들지 않고 NoData 이유를 기록했다. 완료된 상세 객체 1,360,399개·정점 61,724,772개, 전체 LOD overview 인스턴스 3,267,088개다. 지형 인덱스 2,685,183,114개와 지면 접촉 74,793,124건을 확인했고 최대 오차는 2.455mm, 5mm 초과는 0건이었다.

실제 압축 payload 합계는 7,162,768,426B, 디코딩 합계는 31,001,054,561B다. 원본에서 파생된 작업용 SQLite·공유 지면 파일을 포함한 디렉터리는 검증 보고 작성 직전 12,307,963,597B였다. 이는 다운로드 시작 시 브라우저에 전부 들어가는 양이 아니다. 검증 실행 225.58초·최대 RSS 89.69MiB, 데이터 생성 최대 RSS 249.30MiB를 실제 계측했다. 생성 실행 시간은 당시 저장하지 않았으므로 검증 보고에서 미확인(null)으로 표시한다. 서울·부산·대전·광주·제주·울릉도·독도·백령도 검사 범위에는 모두 상세 객체가 존재하며, 보고된 지역 개수는 지정한 사각 범위 기준으로 행정구역 통계와 구분한다.

## 원본 외곽 indexed 건물 파생 자료

```sh
tools/data-prep/target/release/wgpu-map-data korea-footprints \
  --source ../data/south-korea/derived/beta_3/korea-261009-v2 \
  --out ../data/south-korea/derived/beta_3/korea-261009-footprint-v3
tools/data-prep/target/release/wgpu-map-data verify-footprints \
  --dataset ../data/south-korea/derived/beta_3/korea-261009-footprint-v3
```

`korea/footprints.rs`는 완료된 V2 SQLite를 읽기 전용으로 열고 정규화된 원래 MultiPolygon 좌표를 그대로 삼각분할한다. 추가 union·외곽 단순화·경계 상자 대체를 수행하지 않는다. 안뜰의 지붕 빈 공간과 내부 벽, 여러 동을 보존한다. 전국 원본을 다시 다운로드하거나 2.4GB SQLite를 복제하지 않는다. 지형·지면·지하철의 변경하지 않는 payload는 hardlink로 재사용하고, 지원되지 않는 파일 시스템에서만 복사한다. 기존 자료에 쓰지 않으며 새 overview·노드·quality를 완성한 후 새 manifest를 원자적으로 게시한다.

노드와 manifest는 기존 `formatVersion:2`를 유지하고 `buildingRepresentation:"footprint-v3"`로 새 계약을 구분한다. overview descriptor에 28B 정점 `mesh`와 u32 `indices`, `vertexCount`, `indexCount`를 추가한다. 56B `instances`는 위치·높이·선택 후보 순위 계산용이며 GPU 상자 도형을 그리는 자료가 아니다. 건물 Y는 위도 보정된 상대 높이로 저장하고, Rust 런타임에서 활성 지형의 실제 삼각형 지면을 더한다.

각 건물 메타데이터에는 `vertexRange`, `indexRange`, `roofIndexCount`, `fullWork`, `roofWork`, `geometricErrorMeters`, 원래 `globalId`와 정규화 외곽 원문의 SHA256을 기록한다. 전체 인덱스 범위의 앞부분이 해당 건물 모든 동의 지붕이며, 나머지가 외곽·안뜰의 벽이다. 지붕과 전체 형상은 정점 저장소를 공유한다. SSE 값은 외곽 단순화 오차가 아니라 지붕만 표시할 때 생략되는 물리적 extrusion 높이다. 경계는 두 LOD에서 동일하다. 이전 shard 전체의 `detailPieceKeys`·`terrainKeys` 의존성은 비운다.

한 canonical 건물의 모든 component·hole은 한 chunk 안에서 완료된다. 보통 정점·인덱스 합계를 2MiB, 건물 수를 900개로 제한하고, 단일 건물의 절대 한도는 4MiB다. 초과하면 box나 부분 건물로 바꾸지 않고 생성 오류로 보고한다. z13에서는 모든 원래 건물을 보관하고 위치순으로 chunk를 구성하며, chunk bounds는 그 안에 포함된 실제 건물 bounds의 합집합이다. z7~12에서는 공간 구간 대표를 최대512개로 줄여 전국 화면과 지형·자식 전환의 메모리 여유를 확보한다.

CPU 예약은 원래 자료·연결된 메시·교체 scratch, 메타데이터와 선택 구조를 보수적으로 포함한다. 새 지형 descriptor에는 런타임 SSE에 사용하는 두 번째 지면 샘플 캐시도 포함한다. transient 예약은32MiB 이하인지 생성 시 검사한다. 이 값은 실제 브라우저 RSS 측정과 구분되는 소유량 상한이다. `verify-footprints`는 모든 정점·인덱스·후보·메타데이터의 압축/원문 SHA, 건물별 완전한 범위, 실제 작업량, 상대 높이, 지붕 prefix와 선택 ID를 검사한다. 건물 chunk의 `cpuBytes`는 현재 생성기의 상한(`footprint_codec::resident_cpu_bytes`) 이상이어야 하고, 현재 공식이나 이전 생성기가 쓴 두 공식(0ca8408의 땅에 맞춘 형상 포함 상한, 그 이전의 형상·메타데이터 4배 공식) 중 하나와 정확히 같아야 한다. 이전 공식의 과다 예약은 그대로 통과하고, 상한보다 작거나 어느 공식과도 다른 값은 실패한다. 보고서의 `cpuReservationChunks`에 공식별 chunk 수를, `totalResourceCpuBytes`와 `totalResidentCpuBytes`에 실제 예약과 현재 공식 기준의 합계를 남긴다. 전국 중복 ID는 디스크 임시 SQLite로 확인하고 canonical leaf 개수를 manifest와 대조한다. 결과는 `footprint-validation-report.json`에 저장한다. 실제 활성 지형 연결·카메라·GPU 깊이와 선택은 렌더러 통합 시험에서 검증한다.

실제 `korea-261009-footprint-v3` 전국 생성은140.88초, 최대RSS101.20MiB였다. 원래1,360,400개 모든 건물과 LOD 전체1,707,988개 표현을8527개 chunk에 저장했다. 지형·지면·지하철170,209개 파일을 재사용했고, 추가 footprint payload 압축 합계는640,196,003B, 정점·인덱스 원문 합계는2,057,538,408B였다. 이는 상주시킬 메모리가 아니라 전국 저장 자료 합계다. 최대 chunk 정점·인덱스는2,096,760B, 최대 transient 예약은18,406,503B이며, 가장 복잡한 한 건물은3578정점이다. 2026-10-13 전체 footprint 검증은 모든 payload와 canonical 중복·범위를 통과했다.

manifest의 `footprintWorkspaceBytes:8388608`은 여러 chunk의 지면 연결·법선 재생성을 순차적으로 수행하는 공용8MiB CPU 여유다. descriptor의 큰 decode CPU 상한과 구분하여, 가져온 뒤에는 실제 원본·한 개의 compact 선택 캐시 소유량과 공용 workspace를 런타임에서 기록한다. 전국 저장 자료나 node 전체를 한꺼번에 올리지 않고 지형과 건물 chunk를 독립적으로 준비한다. 가장 밀집한 leaf의 모든 descriptor CPU 상한 합계만127.40MiB이므로 node의 모든 건물을 원자적 다운로드 완료 조건으로 삼으면128MiB 예산에서 진행이 막힐 수 있다.
