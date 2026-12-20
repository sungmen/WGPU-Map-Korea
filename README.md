# 대한민국 입체지도 · Korea 3D Map

**A browser map that draws all of South Korea in 3D: about 1.4 million buildings and 30 m terrain, rendered by a custom Rust/wgpu engine compiled to WebAssembly.**
**OpenStreetMap and Copernicus open data are processed offline into static tiles, so the whole site runs on GitHub Pages with no backend.**
**MapLibre GL draws the basemap and owns the camera; the WebGPU layer streams only the tiles the camera needs and picks a level of detail per tile.**

![서울 도심 3D 회전 데모](docs/media/korea-3d-demo.gif)

[서울 도심 3D](https://sungmen.github.io/WGPU-Map-Korea/beta_3/?place=seoul) · [전국](https://sungmen.github.io/WGPU-Map-Korea/beta_3/) · [데모 영상](dist/media/korea-3d-demo.mp4)

3D는 WebGPU를 지원하는 브라우저(Chrome·Edge 113 이상, Safari 26 이상, Windows Firefox 141 이상)에서 보인다. 그 밖의 브라우저에서는 배경지도, 검색, 도시철도만 쓸 수 있다.

## 무엇을 만들었나

- **전국 3D 건물과 지형:** OSM 건물 외곽선 약 140만 개를 높이 태그·층수로 세우고, Copernicus GLO-30 DSM에서 추정한 지면 위에 올린다.
- **화면 단위 스트리밍:** 카메라에 걸린 타일만 받아서, 멀리는 지붕만, 가까이는 입체 형상을 그린다. 선택·LOD·메모리 예산은 Rust가 결정한다.
- **지도 도구:** 장소·역·도로명 검색, 즐겨찾기, 레이어(지형·건물·경사), 전국 도시철도 36개 호선, 공유 링크, 거리·고도 측정.
- **정적 배포:** 자료 가공부터 무결성 검사까지 스크립트로 만들고, 결과물 `out/`(약 150 MB, 파일 1만 4천여 개)을 그대로 GitHub Pages에 올린다.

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

## 로컬 실행

게시본이 들어 있는 `site` 브랜치를 받아 정적 서버로 연다.

```sh
git clone --depth 1 -b site https://github.com/sungmen/WGPU-Map-Korea.git korea-map-site
python3 -m http.server --bind 127.0.0.1 --directory korea-map-site 8094
```

브라우저에서 <http://127.0.0.1:8094/beta_3/>를 연다.

소스를 빌드하고 테스트하려면 Node.js, Rust `wasm32-unknown-unknown` 대상, wasm-bindgen-cli 0.2.129가 필요하다. 지도 자료 가공은 [tools/data-prep](tools/data-prep/README.md)에 있다.

```sh
npm ci
bash scripts/build.sh
npm test
```

## 라이선스

- **코드:** [MIT](LICENSE)
- **지도 데이터:** 건물·도시철도·장소는 © OpenStreetMap(ODbL), 지형은 Copernicus GLO-30이다. [데이터 이용 조건](dist/beta_3/DATA-LICENSE.txt) · [배경지도 타일 이용 정책](https://operations.osmfoundation.org/policies/tiles/)
- **제3자 구성 요소:** [MapLibre·JS](dist/vendor/MAPLIBRE-LICENSE.txt) · [WASM 의존성](dist/vendor/THIRD_PARTY_NOTICES.txt) · [Rust 표준 라이브러리](dist/vendor/RUST-LIBRARY-COPYRIGHT.html)
