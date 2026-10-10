# 기준역 지도 베타

일반 지도·위성지도 위에 Rust/wgpu가 그린 입체 건물을 겹쳐 표시하는 웹 지도다. 드래그는 지도 이동이며, 건물 높이는 입체 형상을 만드는 입력 데이터다.

## 사용

- 일반 지도 / 위성지도: 배경 타일을 전환한다.
- 입체 건물: 배경을 유지하면서 건물 레이어만 켜거나 끈다.
- 왼쪽 드래그: 이동. 휠 또는 +/− 버튼: 확대·축소.
- 2D / 3D: 정면 / 기울어진 시점.
- 오른쪽 드래그: 방향·기울기 조절. N 버튼: 북쪽으로 초기화.
- 기준역 카드의 화살표: 역 중심과 초기 시점으로 돌아간다.
- 지도 표시 설정: 기울기 0°–80°(0°는 위에서, 80°는 낮은 시점으로 보기), 건물 투명도, 제공 범위 테두리.
- 하늘은 한국 시간(UTC+9)에 따라 낮의 푸른색, 아침·저녁의 노을색, 밤의 짙은 남색으로 변경한다. 1분마다 갱신하고 탭으로 돌아올 때 즉시 현재 시간을 반영한다. 고정 시간대 사이를 부드럽게 보간하며 실제 일출·일몰 시각을 계산하지 않는다.
- 지도 안내: 조작·데이터 범위 설명.

높이 통계, 건물 높이순 목록, 영역 선택, 높이 조회 패널은 제공하지 않는다.

## 구조

배경은 MapLibre GL JS 6.13.0의 일반 지도·위성 래스터 타일로 그린다. 건물은 별도의 투명 캔버스에 **Rust + wgpu 30 + WebAssembly + WGSL**로 렌더링한다. 건물 렌더링은 MapLibre의 fill-extrusion 기능으로 대체하지 않는다.

MapLibre의 커스텀 레이어에서 전달받는 공개 카메라 행렬 `defaultProjectionData.mainMatrix`를 건물 렌더러에 적용한다. 지도 이동·확대·회전·기울기를 공유한다. WebGL 클립 깊이 범위를 WebGPU 깊이 범위로 바꾸고, 지역 원점을 뺀 미터 좌표를 사용해 정밀도를 유지한다. 투명 캔버스는 입력을 가로채지 않는다.

지형은 평면이다. DSM을 건물 바닥에 더하지 않는다.

## 데이터와 배경

- 건물: 2026-10-09 Geofabrik 대한민국 OSM에서 기준역 중심 약 2.2 × 2.2km 추출.
- 중심: 경도 126.9779692 / 위도 37.5662952, OSM 역 노드 0.
- 건물 574개: OSM 높이 326 / 층수 × 3m 추정 88 / 높이 없음 160.
- 새 전처리는 정규화된 Web Mercator를 사용한다. 이전 근사 좌표보다 경계가 조금 달라져 낮은 외곽선 1개가 추가됐다.
- 메시: 62,913개 정점 / 2,516,520바이트. 도로·공원·격자는 건물 메시에서 제외했다.
- 원본: `../data/south-korea/raw/osm/south-korea-261009.osm.pbf`, `../data/south-korea/processed/buildings.geojson`.
- 건물 속성: `dist/data/local.json`, 메시: `dist/data/scene.bin`.
- 일반 지도: [OpenStreetMap 표준 타일](https://www.openstreetmap.org/copyright).
- 위성지도: [Esri World Imagery](https://www.arcgis.com/home/item.html?id=10df2279f9684e4a9f6a7f08febac2a9), Esri, Vantor, Earthstar Geographics, GIS User Community.
- 건물: © OpenStreetMap contributors / Geofabrik, [ODbL 1.0](https://www.openstreetmap.org/copyright).
- 화면에 배경·건물 출처를 유지한다. 표시 중인 타일만 브라우저에서 요청하며 일괄 다운로드·오프라인 저장을 구현하지 않는다.

공개 배경을 사용한 소규모 베타다. 카카오 지도 API 또는 카카오 지도 영상은 사용하지 않는다. 운영 확대 시 배경 제공자 계약·키·쿼터에 맞는 공급자로 교체한다. OSM 공개 타일은 [타일 이용 정책](https://operations.osmfoundation.org/policies/tiles/)을 따라 브라우저 기본 캐시·Referer를 유지한다.

## 빌드·실행

Rust `wasm32-unknown-unknown` 대상, wasm-bindgen-cli 0.2.129, Node.js가 필요하다.

```sh
npm ci
bash scripts/build.sh
python3 -m http.server 8091 --bind 127.0.0.1 --directory dist
```

WebGPU 지원 브라우저로 http://127.0.0.1:8091/ 를 연다. HTTPS 또는 localhost가 필요하다. 배경지도는 WebGL2를 사용한다. WebGPU가 없거나 건물 로딩이 실패하면 안내를 표시하고 배경지도 조작은 유지한다.

`scripts/build.sh`는 잠금 파일로 Rust/WASM을 빌드하고 설치된 MapLibre 배포 파일·라이선스를 `dist/vendor/`에 복사한다. `dist/`가 배포 산출물이다.

Python `shapely`가 설치된 환경에서 `python3 scripts/prepare_local.py`로 건물을 다시 전처리한다.

## 검증

```sh
npm test
```

자동 검사 3개가 통과했다. MapLibre의 좌표·미터 스케일 일치, 원점·축 변환, GL → WebGPU 깊이 변환을 확인했다. 실제 브라우저에서 일반·위성 배경과 wgpu 건물의 합성, 드래그 이동·확대, 2D·3D 전환, 건물 레이어 끄기·다시 켜기, 60° 기울기·지도 회전, 투명도 70%와 제공 범위 표시를 확인했다. 최종 화면에서 브라우저 오류·경고 기록은 없었다. Rust/WASM 빌드와 JavaScript 구문 검사를 통과했고 의존성 검사에서 알려진 취약점은 0건이었다.

## 후속 범위

전국 건물 타일 스트리밍, 한국에 최적화된 상용 배경 공급자 연결, 순수 지면 DEM 결합, 건물 부분 세분화, 지형·도로 입체화는 후속 개발 범위다. 현재 전국으로 배경을 이동할 수 있지만 입체 건물은 기준역 주변에만 제공한다.

80° 제한·시간별 하늘 변경 후 좌표 검사 3개와 하늘 검사 3개(한국 시간 변환, 하루 전체 스타일 유효성, 시간대·자정 색상 연속성)가 통과했다. 브라우저에서 정오·저녁·실제 밤 시간의 하늘, 일반·위성지도, 80° 제한, 0° 복귀를 확인했으며 오류·경고는 없었다.
