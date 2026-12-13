# 공공누리 건물 높이 비교

강남역·역삼동 일대에서 동일한 OSM 외곽선을 두 번 그린다. 기존 높이판은 경량판의 OSM 및 추정 규칙을 사용한다. 공공누리판은 국토교통부 GIS건물통합정보의 양수 `hg` 값으로 건물 바닥과 지붕을 다시 계산한다. 지상층수로 추정한 값과 원본 대조표에서 개별 형상에만 연결된 분할 ID는 제외한다. 두 판 모두 높이 대조표에 있는 OSM 객체만 표시한다.

GIS 높이는 공공누리 제1유형이며, 로컬 비교판에는 제공기관과 공개 대조표 링크를 함께 표시한다. 외곽선과 배경은 OpenStreetMap을 사용한다. 대조표는 2026-11-08에 만든 강남역 주변 표본이며 제공자가 OSM에 높이 태그가 있던 건물의 일부를 대조표에서 제외했다. 등록 높이가 전체 화면에서 채워지는 비율을 추정하거나 OSM 실측 높이 전체의 정확도를 비교하기에는 범위가 다르다. [국토교통부 GIS건물통합정보](https://www.data.go.kr/data/15083092/fileData.do) · [대조표 생성 기록](https://github.com/dohoon84/bumpinto-world/blob/2dd0f61a228186887f147a2ff371969fc9851db5/docs/gangnam-heights.md)

기존 경량판을 `out/`에 두고 같은 스냅샷의 SQLite를 지정한다. 결과는 별도 로컬 폴더에 생성된다.

```sh
preview=.local-data/kogl-height-preview
mkdir -p "$preview"
curl -fL -o "$preview/gangnam-vworld.json" \
  https://raw.githubusercontent.com/dohoon84/bumpinto-world/2dd0f61a228186887f147a2ff371969fc9851db5/data/gangnam_vworld_heights.json
python3 scripts/preview-kogl-heights.py --heights "$preview/gangnam-vworld.json" \
  --index .local-data/osm-refresh-2026-12-13/index.sqlite --output "$preview/site"
python3 -m http.server 8102 --bind 127.0.0.1 --directory "$preview/site"
```

[로컬 비교판](http://127.0.0.1:8102/)에서 지역을 고르거나 각 화면을 새 탭에서 크게 열 수 있다.
