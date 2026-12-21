# 대한민국 입체지도 · Korea 3D Map

**A browser map that draws all of South Korea in 3D: about 1.4 million buildings and 30 m terrain, rendered by a custom Rust/wgpu engine compiled to WebAssembly.**
**OpenStreetMap and Copernicus open data are processed offline into static tiles, so the whole site runs on GitHub Pages with no backend.**
**MapLibre GL draws the basemap and owns the camera; the WebGPU layer streams only the tiles the camera needs and picks a level of detail per tile.**

![서울 도심 3D 회전 데모](docs/media/korea-3d-demo.gif)

[서울 도심 3D](https://sungmen.github.io/WGPU-Map-Korea/map/?place=seoul) · [전국](https://sungmen.github.io/WGPU-Map-Korea/map/) · [데모 영상](dist/media/korea-3d-demo.mp4)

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

## 주요 개발 단계

전체 이력은 [커밋 목록](https://github.com/sungmen/WGPU-Map-Korea/commits/main/)에 있다.

1. **WebGPU 렌더러 (2026-10):** 카메라에 걸린 타일만 받아 그리는 wgpu 스트리밍을 만들고 [`8ef4c63`](https://github.com/sungmen/WGPU-Map-Korea/commit/8ef4c63ddbd96f71ff0fcf4e51c93cdd3315ea44), Python 자료 가공을 Rust로 옮겼다 [`7329fdf`](https://github.com/sungmen/WGPU-Map-Korea/commit/7329fdfc0fd8d88148f7e7b0219568e2cecc7653).
2. **서울에서 전국으로 (2026-10):** 전국 타일 원점과 압축 건물 렌더링 [`afb2ba0`](https://github.com/sungmen/WGPU-Map-Korea/commit/afb2ba0ae593a407b0be247b688ab53e3a5ebc21), 건물별 화면 오차 LOD [`a7fb00b`](https://github.com/sungmen/WGPU-Map-Korea/commit/a7fb00b56a211a7c832a1f2c4171ed70eed34b59).
3. **배포 안정화 (2026-11):** 멈춘 자료 요청의 시간 제한과 재시도 [`8f20381`](https://github.com/sungmen/WGPU-Map-Korea/commit/8f20381e95a72ba204a8df3a5aaa7704890bdf3b), GitHub Pages용 단독 패키징 [`877d80c`](https://github.com/sungmen/WGPU-Map-Korea/commit/877d80c4f99a102484df6a67500b32cea5cf6dbe).
4. **지도 도구 (2026-12):** 장소·역·도로명 검색 [`79ab9a0`](https://github.com/sungmen/WGPU-Map-Korea/commit/79ab9a0fb848b65155b59b103f03437b464f02fc), 자동차 길찾기와 즐겨찾기 [`46782db`](https://github.com/sungmen/WGPU-Map-Korea/commit/46782db47bd958f10ef2d9b0ed4be6a9895c31ab).
5. **전국판 경량화 (2026-12):** 건물 청크를 압축 외곽선 파일 하나로 묶고 [`447d1c7`](https://github.com/sungmen/WGPU-Map-Korea/commit/447d1c785962b41b4858ceb6e534f9e0eaa96b13) 전국판을 v6로 바꿨으며 [`f3bd1ec`](https://github.com/sungmen/WGPU-Map-Korea/commit/f3bd1ecd74225b849ba66c884cf01e0ba30a9ce7), 한 번 받은 자료는 브라우저 캐시에 둔다 [`30075a5`](https://github.com/sungmen/WGPU-Map-Korea/commit/30075a525b2fc72eff4c5585a4f9ddcb647ca57f).

## 로컬 실행

게시본이 들어 있는 `site` 브랜치를 받아 정적 서버로 연다.

```sh
git clone --depth 1 -b site https://github.com/sungmen/WGPU-Map-Korea.git korea-map-site
python3 -m http.server --bind 127.0.0.1 --directory korea-map-site 8094
```

브라우저에서 <http://127.0.0.1:8094/map/>를 연다.

소스를 빌드하고 테스트하려면 Node.js, Rust `wasm32-unknown-unknown` 대상, wasm-bindgen-cli 0.2.129가 필요하다. 지도 자료 가공은 [tools/data-prep](tools/data-prep/README.md)에 있다.

```sh
npm ci
bash scripts/build.sh
npm test
```

## 라이선스

- **코드:** [MIT](LICENSE)
- **지도 데이터:** 건물·도시철도·장소는 © OpenStreetMap(ODbL), 지형은 Copernicus GLO-30이다. [데이터 이용 조건](dist/map/DATA-LICENSE.txt) · [배경지도 타일 이용 정책](https://operations.osmfoundation.org/policies/tiles/)
- **제3자 구성 요소:** [MapLibre·JS](dist/vendor/MAPLIBRE-LICENSE.txt) · [WASM 의존성](dist/vendor/THIRD_PARTY_NOTICES.txt) · [Rust 표준 라이브러리](dist/vendor/RUST-LIBRARY-COPYRIGHT.html)
