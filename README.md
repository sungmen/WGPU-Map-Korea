# 대한민국 입체지도 · Korea 3D Map

**A browser map that draws all of South Korea in 3D: about 1.4 million buildings and 30 m terrain, rendered by a custom Rust/wgpu engine compiled to WebAssembly.**
**OpenStreetMap and Copernicus open data are processed offline into static tiles, so the whole site runs on GitHub Pages with no backend.**
**MapLibre GL draws the basemap and owns the camera; the WebGPU layer streams only the tiles the camera needs and picks a level of detail per tile.**

![서울 도심 3D 회전 데모](docs/media/korea-3d-demo.gif)

| 바로 보기 | 주소 |
|---|---|
| 서울 도심 3D | `<배포 주소>/beta_3/?place=seoul` |
| 기준역 주변 | `<배포 주소>/beta_3/?place=local` |
| 전국 | `<배포 주소>/beta_3/` |
| WebGPU 미지원 안내 화면 | `<배포 주소>/beta_3/?webgpu=off` |
| 데모 영상(10초, MP4) | [dist/media/korea-3d-demo.mp4](dist/media/korea-3d-demo.mp4) |

`<배포 주소>`는 GitHub Pages 게시 후 `https://<계정>.github.io/<저장소>`로 바꾼다. 3D는 WebGPU를 지원하는 브라우저(Chrome·Edge 113 이상, Safari 26 이상, Windows Firefox 141 이상)에서 보인다. 지원하지 않는 브라우저에서는 배경지도, 위치 검색, 도시철도 호선을 그대로 쓰고 3D 대신 안내와 데모 영상 링크를 보여 준다.

만든 과정, 기술적 결정 3가지와 AI 도구를 쓴 방식은 [만든 과정](docs/making-of.md)에 정리했다.

## 무엇을 만들었나

- **전국 3D 건물과 지형:** OSM 건물 외곽선 약 140만 개를 높이 태그·층수로 세우고, Copernicus GLO-30 DSM에서 추정한 지면 위에 올린다.
- **화면 단위 스트리밍:** 카메라에 걸린 타일만 받아서, 멀리는 지붕만, 가까이는 입체 형상을 그린다. 선택·LOD·메모리 예산은 Rust가 결정한다.
- **지도 도구:** 장소·역·도로명 검색, 즐겨찾기, 레이어(지형·건물·경사), 전국 도시철도 36개 호선, 공유 링크, 거리·고도 측정.
- **정적 배포:** 자료 가공부터 무결성 검사까지 스크립트로 만들고, 결과물 `out/`(약 175 MB, 파일 1만 4천여 개)을 그대로 GitHub Pages에 올린다.

## 구조

```mermaid
flowchart LR
  subgraph offline["오프라인 자료 가공"]
    osm["OSM 대한민국 추출본<br/>(Geofabrik PBF)"] --> prep["tools/data-prep<br/>Rust CLI"]
    dem["Copernicus GLO-30 DSM"] --> prep
    prep --> tiles["건물 외곽선 청크 · 지형 격자<br/>manifest · 검색 색인"]
    tiles --> pkg["scripts/package-national.py<br/>크기·SHA-256·형상 수 검증"]
  end
  pkg --> out["out/ 정적 사이트"] --> pages["GitHub Pages"]
  subgraph browser["브라우저"]
    ml["MapLibre GL<br/>배경지도 · 카메라"] --> js["main.js · stream.js<br/>UI · 타일 요청 스케줄"]
    js --> wasm["Rust → WebAssembly<br/>LOD · 선택 · 자원 예산"]
    wasm --> gpu["wgpu → WebGPU<br/>건물·지형 렌더링"]
  end
  pages --> ml
  pages --> js
```

## 측정값

2026-12-19, Apple M4 · 16 GB, headless Chrome(WebGPU), 1280×800, 새 프로필(캐시 없음), 로컬 정적 서버(`out/`). 네트워크 지연이 없는 조건이라 실제 공개 주소에서는 시간과 전송 시간이 더 걸린다.

| 항목 | 전국 화면 | 서울 도심(`?place=seoul`) |
|---|---|---|
| 첫 화면 그리기(FCP) | 0.06초 | 0.07초 |
| 모든 타일 표시 완료 | 0.26초 | 0.77초 |
| 표시 건물 수 | 1,084개(지붕) | 5,506개(입체 5,503) |
| 같은 출처 전송량 | 6.4 MB(57개 요청) | 6.9 MB(104개 요청) |
| └ 그중 3D 자료 | 3.1 MB | 3.6 MB |
| 렌더 제출 CPU p95 | 0.7 ms | 0.3 ms |

- 서울 도심에서 8초 동안 360도 회전(새 타일을 받으면서 7,672개 건물 표시): `requestAnimationFrame` 60 fps, 앱이 잰 이동 중 프레임 간격 p95 29.8 ms(가장 느린 5% 프레임이 약 34 fps), 렌더 제출 CPU p95 0.2 ms, GPU 형상 43 MiB / 예산 96 MiB.
- 같은 출처 전송량에는 WASM(1.3 MB)과 MapLibre가 들어 있다. 배경지도 타일은 OpenStreetMap 타일 서버에서 받으므로 이 표에 들어 있지 않다.
- 수치는 앱의 **레이어 → 표시 설정** 패널에 표시되는 계측값(`dist/beta_3/performance.js`)과 브라우저 Resource Timing으로 얻었다.

## 개발 문서

국내 지형·건물을 웹에서 탐색하는 지도다. 전국 도시철도는 OSM 자료를 별도로 패키징해 함께 표시할 수 있다. 배경은 MapLibre, 입체 형상은 Rust/wgpu와 WebAssembly로 그린다. 루트 주소는 `/beta_3/`로 이동한다.

국내 지형·건물을 웹에서 탐색하는 지도다. 전국 도시철도는 OSM 자료를 별도로 패키징해 함께 표시할 수 있다. 배경은 MapLibre, 입체 형상은 Rust/wgpu와 WebAssembly로 그린다. 루트 주소는 `/beta_3/`로 이동한다.

지형은 Copernicus GLO-30 DSM에서 추정한 지면이다. 전국 상세판의 건물 1,360,400개는 2026-10-09 OpenStreetMap 스냅샷의 외곽선·안뜰을 사용한다. 화면에 맞는 타일만 불러와 카메라에 따라 지붕과 입체 형상을 고른다. 높이는 OSM 높이 태그와 층수×3m를 우선 사용한다. 두 정보가 모두 없으면 지도 외곽선을 유지하고 아파트는 50m, 빌라·연립과 일반 건물은 12m 높이의 모형으로 그린다. 선택창에는 실제 높이와 크기를 “데이터 없음”으로 표시하고 지도 외곽선 면적을 안내한다. 서울 지하철의 높이는 역 심도와 지면을 바탕으로 연결한 근사값이다.

- [전국 외곽선 및 데이터 계약](docs/notes/KOREA_FOOTPRINT_IMPLEMENTATION.md)
- [데이터 생성·검증](tools/data-prep/README.md)
- [전국 지도 검증과 측정 환경](docs/notes/KOREA_CODE_REVIEW.md)
- [기준 지역·서울 이전 버전 설명](docs/notes/BETA_2.md)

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

오른쪽 **내 위치**를 누르고 브라우저에서 위치 접근을 허용하면 현재 위치로 이동하고 파란 점이 표시된다. 앱은 좌표와 정확도를 브라우저 메모리에서 사용한다. 지도와 데이터 제공 서버에는 화면에 표시할 지역의 타일을 요청한다.

### 지도 검색

상단 **위치 검색**에서 건물 이름, 도로명 주소와 공원·병원·박물관 등 OSM에 등록된 장소를 찾을 수 있다. 도시철도가 포함된 배포에서는 역 이름도 검색된다. 결과를 선택하면 해당 위치로 이동하고 핀을 놓는다. **즐겨찾기**에는 핀 또는 지도 중심을 저장할 수 있다. 저장한 위치는 같은 브라우저와 사이트에서 다시 열 수 있다.

공용 검색 인덱스의 건물 이름과 주소는 2026-10-09 OSM 스냅샷에 등록된 범위에서 제공한다. 2026-12-12 건물 외곽선 경량판에도 이 검색을 연결할 수 있다. 각 데이터 폴더에 인덱스를 생성하려면 다음 명령의 `--dataset`에 해당 폴더를 지정한다. 필요한 경우 `--dataset`을 반복해서 지정할 수 있다.

```sh
python3 scripts/export-place-search.py \
  --index ../data/south-korea/derived/beta_3/korea-261009-v2/index.sqlite \
  --dataset ../data/south-korea/derived/beta_3/korea-261009-footprint-v3
```

### 지도 핀과 화면 공유

상단 **핀**을 누른 다음 지도를 누르면 핀을 놓거나 기존 핀을 옮긴다. 검색 결과도 같은 핀을 사용한다. **핀**을 다시 누르거나 Esc를 눌러 놓기 모드를 취소하고, 핀 옆 **×**로 지운다.

**공유**를 누르면 현재 지도 중심, 확대, 방향, 기울기, 지형·건물·경사 표시와 핀을 담은 링크를 복사한다. 브라우저에서 자동 복사가 안 되면 링크를 선택할 수 있는 창이 열린다. 내 위치 표시와 정확도는 링크에 포함되지 않는다. 내 위치로 이동한 화면을 복사하면 현재 지도 중심은 포함된다. localhost에서 만든 링크는 해당 미리보기 서버에서 열리며, 다른 사람과 공유하려면 공개 배포 주소에서 링크를 만든다.

### 자동차 길찾기

길찾기 서버가 연결되면 상단 **길찾기**에서 출발지와 도착지를 지정할 수 있다. 위치는 지도 클릭, 지도 중심, 핀 중에서 고른다. 서버가 반환한 도로 경로와 예상 거리·시간을 표시한다.

로컬 미리보기는 Docker로 같은 OSM 스냅샷에서 자동차용 OSRM 그래프를 만든다. 준비가 끝나면 `127.0.0.1:15000`에서만 서비스를 실행한다. [OSRM 경로 API](https://github.com/Project-OSRM/osrm-backend/blob/master/docs/http.md)

```sh
bash scripts/run-local-routing.sh prepare
bash scripts/run-local-routing.sh serve
bash scripts/run-local-routing.sh status
```

로컬 지도 실행 명령에 `--routing-url http://127.0.0.1:15000/`을 추가한다. 공개판에서는 HTTPS 자동차 경로 서버의 기본 URL을 `python3 scripts/package-national.py --routing-url <HTTPS-주소>/`로 설정한다. 브라우저가 경로 요청을 보내려면 서버가 지도 출처에 CORS GET을 허용해야 한다.

### 전국 도시철도 미리보기

`out/`을 만든 뒤 전국 상세 건물 데이터와 로컬 도시철도 GeoJSON을 지정한다. GeoJSON의 선로·역에는 `properties.routes` 배열이 필요하다. 각 항목은 호선 ID, 이름, OSM 색상을 담는 `id`, `name`, `color`를 사용한다.

```sh
cargo run --release --locked --manifest-path tools/data-prep/Cargo.toml -- \
  korea-metro --pbf ../data/south-korea/raw/osm/south-korea-261009.osm.pbf \
  --out .local-data/korea-261009-osm-v1/network.geojson

python3 scripts/preview-national.py --out out \
  --dataset ../data/south-korea/derived/beta_3/korea-261009-footprint-v3 \
  --metro .local-data/korea-261009-osm-v1/network.geojson \
  --routing-url http://127.0.0.1:15000/
```

[로컬 도시철도 미리보기](http://127.0.0.1:8099/beta_3/)의 기본 화면은 전체 호선을 표시한다. 상단의 **호선**을 열면 권역을 골라 호선을 개별로 켜거나 끌 수 있고, **단독**을 누르면 해당 호선만 표시된다. 선택은 지도 주소에 저장된다. 여러 호선이 공유하는 선로는 색이 나란히 표시되며, 역을 누르면 표시 중인 호선을 볼 수 있다. 이 화면은 선로와 역의 평면 위치를 사용한다.

## 배포

경량판 `korea-261212-pages-outline-v6`는 Geofabrik의 2026-12-12 UTC OSM 스냅샷에서 전국 건물 외곽선을 가져온다. 건물 청크는 메시 대신 압축 외곽선 파일(`.outlines.bin.gz`) 하나로 저장하고 브라우저의 WASM이 지붕·벽·인스턴스를 다시 만든다. 같은 원본의 메시 형식 v5와 건물 1,400,549개가 같으며, 데이터는 677.7MB에서 122.3MB로, 도시철도·검색을 포함한 게시 사이트는 704.5MB에서 145.5MB로 줄었다. 건물의 이름·높이·층수 태그와 아파트 분류를 같은 원본에서 읽는다. 도시철도·검색은 별도로 검증한 2026-10-09 공개 자료를 함께 게시할 수 있고 각 자료의 출처 메뉴에 날짜를 표시한다. [원본 파일과 체크섬](scripts/korea-building-release.json)

경량판을 재생성하려면 공개 PBF를 받아 저장소의 SHA-256으로 검사하고, 별도 폴더에 보관한 v4 경량판의 지형 격자를 사용한다. 아래 예시는 이전 판을 `.local-data/osm-refresh-2026-12-13/korea-261009-pages-shared-v4/`에 보관한 경우다. SQLite 인덱스와 PBF는 로컬에서 빌드에 사용한다. 저장소의 원본 기록이 외곽선 청크를 요구하므로 `--outline-chunks`를 함께 지정한다. 이미 v6 데이터 폴더가 있으면 화면 재패키징은 `bash scripts/build.sh`부터 시작한다. 이전 v5 데이터 폴더도 같은 패키징 명령의 `--source`로 계속 사용할 수 있다.

```sh
refresh=.local-data/osm-refresh-2026-12-13
dataset="$refresh/korea-261212-pages-outline-v6"
mkdir -p "$refresh"
curl -fL -o "$refresh/south-korea-261212.osm.pbf" \
  https://download.geofabrik.de/asia/south-korea/south-korea-261212.osm.pbf
cargo build --release --locked --manifest-path tools/data-prep/Cargo.toml
tools/data-prep/target/release/wgpu-map-data korea-building-index \
  --pbf "$refresh/south-korea-261212.osm.pbf" \
  --sha256 14787bf4cb1450b0f53ba2a56e310a5f336a39068d64878c8239866a8a766a12 \
  --index "$refresh/index.sqlite"
tools/data-prep/target/release/wgpu-map-data korea-refresh-buildings \
  --terrain-source "$refresh/korea-261009-pages-shared-v4" \
  --index "$refresh/index.sqlite" --receipt scripts/korea-building-release.json --out "$dataset" \
  --outline-chunks
tools/data-prep/target/release/wgpu-map-data verify-footprints --dataset "$dataset"

bash scripts/build.sh
python3 scripts/package-national.py --source "$dataset" \
  --metro .local-data/korea-261009-osm-v1/network.geojson \
  --search-source .local-data/korea-261009-poi-search-v1
python3 -m http.server --bind 127.0.0.1 --directory out 8094
```

[배포본 미리보기](http://127.0.0.1:8094/beta_3/)를 연다. 패키저는 매니페스트가 참조하는 노드와 압축 타일의 크기·SHA-256, 전국 상세 건물 ID의 중복과 수량, 지형 격자로부터 복원한 정점·인덱스를 검사한다. 외곽선 청크는 게시할 WASM으로 모두 다시 만들어 정점·인덱스·인스턴스 수를 청크 설명과 대조하고 건물 ID를 센다. 전체 게시 파일이 950,000,000바이트를 초과하면 설치 전에 중단한다. GitHub Pages에는 `out/`의 내용을 게시 브랜치의 루트에 두거나, Actions의 Pages 게시 아티팩트로 `out/`을 지정한다.

2026-10-09의 v4 경량 지형 자료를 다시 만들 때는 `python3 scripts/package-national.py --compact-terrain`을 사용한다. 이 명령에 `--source <v3 경량판 폴더>`를 지정하거나 기본 v1 경량 자료와 같은 시점의 전국 상세 자료를 준비한다. macOS 또는 Linux의 Python 3.9 이상, Node.js, Rust 표준 라이브러리 고지(`rustup component add rust-docs`)가 필요하다.

아파트 유형 파일(`apartment-ids.json.gz`)은 데이터 폴더에 있을 때 함께 게시된다. 해당 OSM 원본으로 생성한 SQLite와 같은 스냅샷의 데이터 폴더를 지정하면 유형 파일이 생성되고 로컬 매니페스트에도 연결된다. 유형을 확인할 수 없는 건물에는 일반 건물 높이를 적용한다.

```sh
python3 scripts/export-apartment-ids.py --index <V2-index.sqlite> --dataset <데이터-폴더>
```

로컬 개발용 서울 지하철 심도·위치 근사에는 서울교통공사 자료, OSM, Copernicus 지형을 사용한다. [서울교통공사 역사 심도](https://www.data.go.kr/data/15071319/fileData.do) · [서울교통공사 역사 좌표](https://www.data.go.kr/data/15099316/fileData.do)

공개 패키지는 역 심도 기반 서울 지하철 파일을 제외한다. OSM 평면 도시철도는 `--metro`로 추가한다. 이 경우 지도에서 36개 호선을 기본 표시하며 출처 메뉴에서 GeoJSON 원본과 ODbL 고지를 열 수 있다. 자료는 2026-10-09 OSM 스냅샷 기준이며 운행 정보와 역 표기는 수록 범위에 따른다. [OpenStreetMap 이용 조건](https://www.openstreetmap.org/copyright) · [ODbL 1.0](https://opendatacommons.org/licenses/odbl/1-0/)

```sh
python3 scripts/package-national.py --metro .local-data/korea-261009-osm-v1/network.geojson \
  --search-source .local-data/korea-261009-poi-search-v1
```

장소 검색을 추가하려면 같은 OSM 원본의 장소 목록을 만든 뒤 기존 건물·주소 인덱스와 합친다. 경량판과 전국 상세판은 같은 검색 인덱스를 사용한다.

```sh
cargo run --release --locked --manifest-path tools/data-prep/Cargo.toml -- \
  korea-poi --pbf ../data/south-korea/raw/osm/south-korea-261009.osm.pbf \
  --out .local-data/korea-261009-poi-raw-v1/pois.json

python3 scripts/export-place-search.py \
  --base-search ../data/south-korea/derived/beta_3/korea-261009-footprint-v3 \
  --poi .local-data/korea-261009-poi-raw-v1/pois.json \
  --out .local-data/korea-261009-poi-search-v1
```

전국 상세판을 같은 서버에서 운영할 때는 `python3 scripts/package-national.py --full`을 사용한다. 상세 자료는 약 7.13GB다. GitHub Pages의 게시 한도는 1GB이므로 전국 상세판을 Pages에서 사용할 때는 데이터를 분리한다. 운영 설정을 `.local-data/national-release.args`에 보관하면 최초 패키징과 화면 재패키징에서 같은 설정을 사용할 수 있다. 옵션과 값은 각각 한 줄에 적고 운영 HTTPS 주소로 바꾼다. `--full`은 전국 상세판에 사용한다. 도시철도, 통합 검색, 길찾기의 옵션은 운영에 포함하는 기능에 맞춰 적는다. [GitHub Pages 용량 한도](https://docs.github.com/en/pages/getting-started-with-github-pages/github-pages-limits)

```sh
mkdir -p .local-data
cat > .local-data/national-release.args <<'EOF'
--full
--data-base
https://maps.example.org/data/korea/
--metro
.local-data/korea-261009-osm-v1/network.geojson
--search-source
.local-data/korea-261009-poi-search-v1
--routing-url
https://route.example.org/
EOF
python3 scripts/package-national.py @.local-data/national-release.args
```

이 모드에서는 `out/`를 Pages에, `release-data/`의 **내용**을 지정한 HTTPS 디렉터리에 업로드한다. 데이터 호스트는 지도 사이트 출처의 CORS GET을 허용하고, 목록과 타일 요청에 지정된 URL에서 직접 응답해야 한다. `.gz`는 HTTP `Content-Encoding: gzip` 없이 원본 압축 바이트를 보내야 한다. 앱 호스트는 `.wasm`을 `application/wasm`으로 보낸다. 배포 후 지도 출처 메뉴에서 전체 파일 목록과 데이터 이용 조건을 열 수 있다. `files.json`의 각 `url`은 그 파일 목록 기준 상대 주소다.

데이터가 이미 호스팅되어 있고 화면 코드만 바뀌었다면 같은 운영 설정 파일과 `--site-only`를 함께 전달해 `out/`을 다시 만든다. 이 모드는 전국 지도 타일의 패키징을 건너뛰며, 도시철도와 통합 검색을 함께 배포할 때는 설정에 지정한 원본 파일을 읽는다. 이전에 개별 옵션을 사용했다면 처음 사용한 `--data-base`, `--full`, `--metro`, `--search-source`, `--routing-url`의 옵션과 값을 재패키징에도 전달한다. 특히 통합 검색을 사용해 최초 패키징할 때 지도 데이터 안의 검색 인덱스는 생략되므로 재패키징에도 `--search-source`가 필요하다.

v6 데이터를 이미 호스팅하는 경량판은 `--site-only --dataset korea-261212-pages-outline-v6`로 앱을 다시 패키징한다. 기존 자료를 호스팅하는 경우에는 해당 데이터 폴더의 버전을 `--dataset`으로 지정한다.

```sh
python3 scripts/package-national.py @.local-data/national-release.args --site-only
```

데이터 호스트에는 지하철 제외 후 생성한 공개 패키지의 `manifest.json`, `files.json`과 데이터만 올린다. 이전 데이터를 이미 올렸다면 지하철 파일이 계속 다운로드되지 않도록 공개 폴더 전체를 교체하거나 새 HTTPS 디렉터리를 사용한다. 처음 게시할 때 실제 사이트에서 manifest, 노드 JSON, 압축 타일, 파일 목록에 접근할 수 있는지 확인한다. Pages 게시에는 저장소 쓰기 권한과 Pages 게시 소스를 설정할 권한이 필요하다. [GitHub Pages 게시 소스 설정](https://docs.github.com/en/pages/getting-started-with-github-pages/configuring-a-publishing-source-for-your-github-pages-site)

### 서울 GIS 건물 비교판

`scripts/preview-vworld-gis.py`는 국토교통부 GIS건물통합정보(브이월드에서 내려받은 `AL_D010_11_<날짜>.zip`)의 서울 건물로 비교판을 만든다. `--site`(기본 `out/`)에는 `package-national.py`로 만든 사이트를 지정한다. 스크립트는 그 사이트의 도시철도·장소 검색 자료와 `deployment.js` 설정을 유지하고, 앱과 WASM은 현재 `dist/`의 추적 파일 전체로 바꾼다. 사이트의 `deployment.js`가 현재 `dist/beta_3/deployment.js`로 시작하지 않으면 중단한다. 이미 같은 원본으로 만든 건물 자료가 있으면 `--dataset`으로 다시 쓰고, 없으면 `--terrain`과 `--outline-chunks`로 새로 만든다. 어느 쪽이든 `verify-footprints`로 다시 검사한다.

```sh
.local-data/vworld-national/venv/bin/python3 scripts/preview-vworld-gis.py \
  --archive .local-data/vworld-national/shp/AL_D010_11_20261209.zip \
  --dataset .local-data/regen-2026-12-17/seoul-261209-vworld-gis \
  --site <패키징한-사이트> --output <새-폴더> --report <보고서.json>
```

- 출처: 국토교통부 GIS건물통합정보. [공공데이터포털](https://www.data.go.kr/data/15083092/fileData.do)은 공공누리 제1유형(출처표시), [브이월드 내려받기](https://www.vworld.kr/dtmk/dtmk_ntads_s002.do?svcCde=NA&dsId=18) 화면은 저작자표시(CC BY 2.0 KR)로 안내한다. 이 건물 자료에는 OSM 외곽선·높이와 ODbL이 적용되지 않는다.
- 높이: 등록 높이(A16), 없으면 지상층수(A26) × 3m. 둘 다 없으면 자료에는 높이가 없고(1.5m 표시값), 지도에는 이름이 아파트인 건물을 50m, 그 밖의 건물을 12m로 추정해 그리며, 건물 정보의 높이와 실제 크기는 "데이터 없음"이다. 화면 고지, 데이터 폴더의 `DATA-LICENSE.txt`, `manifest.json`의 `heightPolicy`, `sources.json`의 `buildings`에 같은 규칙을 적는다.
- 배경지도·장소 검색·도시철도는 OpenStreetMap(ODbL), 지형은 Copernicus GLO-30 고지를 그대로 둔다.

위성지도는 기본 설정에서 꺼져 있다. 운영 계약에서 허용하는 지도 서비스·공개 사용 범위·필수 크레디트를 확인한 뒤 `dist/beta_3/deployment.js`의 `satellite`에 `{tileUrl, attribution}`을 설정하고 다시 패키징한다. `tileUrl`은 Web Mercator XYZ 템플릿이고 `attribution`은 제공자가 요구하는 표시 문구 및 링크다. 브라우저에 공개할 수 있는 정보만 넣는다.

## 공개용 소스

개발 저장소의 과거 커밋에는 이전 베타 가공 데이터, 초기 빌드 파일과 개인 작성자 정보가 남아 있다. 소스를 공개할 때는 이력을 옮기지 않고 아래 스크립트로 새 저장소를 만든다.

```sh
bash scripts/export-public.sh ../WGpuMap-public-new "<이름>" "<ID>+<계정>@users.noreply.github.com"
```

- `main`: 현재 HEAD를 `git archive`로 내보낸 소스다. `.gitattributes`의 export-ignore에 따라 로컬 데이터, 운영 연결 설정, 원시 성능 보고서가 빠진다.
- `site`: 위 배포 명령으로 만든 `out/`이다. 지도 자료는 로컬 원본에서만 만들 수 있어 Actions가 다시 빌드하지 않는다.
- 두 브랜치의 커밋은 지정한 이름과 GitHub noreply 주소만 쓴다. 홈 디렉터리 경로나 이 저장소의 git 이메일이 나오면 중단한다.

GitHub에 빈 저장소를 만들고 `main`과 `site`를 push한 뒤 **Settings → Pages → Source**를 **GitHub Actions**로 바꾼다. [Pages 워크플로](.github/workflows/pages.yml)는 `main`에 push하거나 직접 실행하면 `npm test`를 통과한 뒤 `site` 브랜치를 게시한다. 사이트만 바꿀 때는 `site`를 push하고 워크플로를 직접 실행한다. 게시 주소가 정해지면 README 첫 화면 표의 `<배포 주소>`를 바꾼다.

개발 기록 문서는 [docs/notes](docs/notes)에 있다.

## 라이선스

- 프로젝트 자체 코드(`src/`, `dist/`의 앱 코드, `scripts/`, `tools/`, `tests/`, `examples/`)는 MIT 라이선스로 배포한다. 제3자 구성 요소와 지도 데이터에는 아래 각 조건이 적용된다. [LICENSE](LICENSE)
- MapLibre GL JS와 함께 배포하는 구성 요소의 BSD·MIT·ISC·Apache 고지, Rust/WASM 의존성과 표준 라이브러리 고지를 배포본에 포함한다. [MapLibre 및 JS 의존성](dist/vendor/MAPLIBRE-LICENSE.txt) · [WASM 의존성](dist/vendor/THIRD_PARTY_NOTICES.txt) · [Rust 표준 라이브러리](dist/vendor/RUST-LIBRARY-COPYRIGHT.html)
- 로컬 데이터 전처리 도구를 바이너리로 별도 배포하는 경우 해당 도구의 의존성 조건도 적용된다. `smartstring`에 포함된 MPL 적용 소스는 수신자가 확보할 수 있도록 안내해야 한다. [MPL 배포 안내](https://www.mozilla.org/en-US/MPL/2.0/FAQ/#q8)
- 지도 데이터는 출처별 조건을 따른다. OSM 가공 데이터는 ODbL, Copernicus 지형은 출처와 면책 고지가 적용된다. 서울 GIS 비교판의 건물은 국토교통부 GIS건물통합정보(공공누리 제1유형, 브이월드 CC BY)로 출처를 표시한다. 기본 배경 지도 타일의 이용 조건도 별도로 적용된다. [데이터 이용 조건](dist/beta_3/DATA-LICENSE.txt) · [OpenStreetMap 타일 이용 정책](https://operations.osmfoundation.org/policies/tiles/)

## 검증

```sh
npm test
python3 tests/package_national_test.py
python3 tests/preview_national_test.py
cargo test --locked --manifest-path tools/data-prep/Cargo.toml
node tests/korea-realdata-smoke.js
```

마지막 명령은 실제 전국 파일과 WASM으로 타일 검증·스트리밍을 실행한다. 물리 GPU 픽셀 검사는 Metal이 지원되는 환경에서 `cargo test --locked`로 실행한다.

같은 지도 데이터를 제공하는 두 배포판을 로컬에서 실행한 뒤 아래 명령으로 서울 이동 경로를 비교할 수 있다. 검사는 데이터 매니페스트의 해시와 목적지 카메라의 WebGPU 프레임 제출을 확인한다. 지형을 켠 경우와 끈 경우의 건물 처리 시간, 지형 워커에 복사한 격자 용량, 타일 로딩 실패를 각각 기록한다. `BENCH_ROUTE=nearby`는 서울 근거리 이동, `BENCH_ROUTE=busan`은 부산 시내 이동을 검사한다. Chrome과 별도로 설치한 `playwright-core`를 사용하며 OSM 배경 타일은 테스트 이미지로 대체한다.

```sh
BENCH_HEADLESS=1 node scripts/check-national-terrain-motion.mjs \
  http://127.0.0.1:8099/beta_3/ http://127.0.0.1:8094/beta_3/
```

DEM 경계 갱신은 아래 명령으로 검증한다. 한쪽 타일의 고도만 바꾼 뒤 Chrome에서 이웃 경계의 높이와 타일 요청 횟수를 비교하고 화면을 저장한다. 두 번째 URL에는 DEM 경계 수정 전 버전을 사용할 수 있다.

```sh
BENCH_HEADLESS=1 BENCH_OUTPUT=reports/dem-border node scripts/check-national-dem-border.mjs \
  http://127.0.0.1:8099/beta_3/
```
