# 지도 자료 가공 — Rust

`wgpu-map-data`는 공개 OSM·Copernicus 원본을 지도용 정적 타일로 가공하는 네이티브 Rust 도구다. Python·GDAL 없이 실행한다. 명령은 저장소 루트에서 실행하고, 원본과 결과는 Git에 넣지 않는다. 전체 인수는 `--help`에서 확인한다.

## 명령

| 명령 | 하는 일 |
|---|---|
| `download` | Geofabrik OSM 추출본과 Copernicus GLO-30 DSM을 받고 체크섬을 기록 |
| `korea` · `verify-korea` | 전국 지형·건물 타일 생성과 전체 검사 |
| `korea-footprints` | 건물을 원본 외곽선 형상으로 변환 |
| `korea-building-index` · `korea-refresh-buildings` | 새 OSM 추출본으로 경량판의 건물만 교체 |
| `verify-footprints` | 건물 파일의 해시·범위·개수 검사 |
| `korea-metro` · `korea-poi` | 전국 도시철도 GeoJSON과 장소 목록 추출 |
| `serve` | 앱과 자료 폴더를 로컬에서 함께 제공 |

## 전국 자료 생성

```sh
cargo build --release --locked --manifest-path tools/data-prep/Cargo.toml
tool=tools/data-prep/target/release/wgpu-map-data
data=../data/south-korea
$tool download --data $data --snapshot 261009
$tool korea --data $data --out $data/derived/beta_3/korea-261009-v2
$tool verify-korea --dataset $data/derived/beta_3/korea-261009-v2 --sources $data
$tool korea-footprints --source $data/derived/beta_3/korea-261009-v2 \
  --out $data/derived/beta_3/korea-261009-footprint-v3
$tool verify-footprints --dataset $data/derived/beta_3/korea-261009-footprint-v3
```

`korea`에 `--bounds W,S,E,N`을 주면 일부 지역만 먼저 만들어 볼 수 있다.

## 처리 기준

- **지면:** 30m DSM에 5×5 opening과 3×3 평활화를 적용한 추정값이다. 측량한 지면 고도가 아니다.
- **건물 높이:** OSM 높이 태그, 없으면 층수 × 3m를 쓴다. 둘 다 없으면 높이 미상으로 표시한다.
- **형상:** 외곽선을 단순화하지 않고 안뜰과 여러 동을 보존한다. 복원하지 못한 건물은 이유와 함께 품질 보고에 남긴다.
- **무결성:** 원본과 결과 파일마다 크기와 SHA-256을 기록하고 검사한다.

## 검사

```sh
cargo test --locked --manifest-path tools/data-prep/Cargo.toml
cargo clippy --locked --all-targets --manifest-path tools/data-prep/Cargo.toml -- -D warnings
```
