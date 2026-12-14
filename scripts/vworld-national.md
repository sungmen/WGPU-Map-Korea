# 브이월드 전국 건물 높이 시험판

[브이월드 GIS건물통합정보](https://www.vworld.kr/dtmk/dtmk_ntads_s002.do?svcCde=NA&dsId=18)에서 같은 기준일의 모든 시·도 `전체데이터 / SHP`를 준비한다. 시·도별 ZIP을 풀거나 그대로 한 폴더에 둘 수 있다. 같은 지역·기준일 자료를 ZIP과 해제본 양쪽에 두면 중복 후보가 되어 매칭에서 제외된다. 원본·가공 결과는 로컬에서 보관한다. 공공데이터포털의 [자료 출처와 이용 조건](https://www.data.go.kr/data/15083092/fileData.do) 및 브이월드 개별 파일의 이용 조건을 함께 확인한다.

작업 파일은 프로젝트의 `.local-data/vworld-national/` 아래에 둔다. 검증된 동일 기준일의 원본 ZIP은 `shp/`에 지역별로 한 개씩 보관한다. 중복 사본과 정상적으로 열리지 않는 ZIP은 매칭 입력에서 제외한다. 이 경로는 Git에서 제외된다.

웹 서버의 문서 루트는 생성된 `site/`로 지정한다. 원본 ZIP, SHP 속성 테이블, 매칭 보고서는 작업 폴더에 보관하며, 배포판은 기존 OSM 외곽선과 필요한 등록 높이 및 출처만 사용한다. 950,000,000바이트 한도는 배포판 전체 파일 크기에 적용한다.

공식 전체분 `AL_D010`의 `A16` 높이(m)를 사용한다. 파일에 포함된 좌표계로 투영을 맞추고 외곽선 교집합÷합집합 비율이 0.60 이상인 도형을 찾는다. 양쪽에서 후보가 하나일 때 양수 높이를 적용하며, 중복 후보와 0·누락은 기존 높이 규칙을 사용한다. 높이와 지상층수가 양쪽 모두에 있고 같은 방향으로 각각 2배 이상 차이 나며 높이 차가 10m 이상이고 지상층수 차가 3개 층 이상이면, 같은 외곽선에 다른 건물이나 부분이 연결됐을 가능성이 있어 기존 높이를 유지한다. 보고서는 높이 변경 후보 전체 중 OSM 높이 태그가 있는 건물의 차이와 실제 적용 건물에서의 최대 차이를 제공한다.

```sh
work=.local-data/vworld-national
python3 -m venv "$work/venv"
"$work/venv/bin/pip" install 'shapely>=2.1,<3' 'pyproj>=3.7,<4' 'pyshp>=3,<4'
"$work/venv/bin/python" scripts/match-vworld-heights.py \
  --shp-directory "$work/shp" --index .local-data/osm-refresh-2026-12-13/index.sqlite \
  --report "$work/vworld-matches.json"
python3 scripts/preview-vworld-national.py --site out --matches "$work/vworld-matches.json" \
  --output "$work/site"
python3 -m http.server 8103 --bind 127.0.0.1 --directory "$work/site"
```

시험판은 기존 타일의 수평 외곽선, 인덱스, 건물 ID를 사용한다. 매칭 높이를 적용한 페이로드와 상위 노드의 SHA-256을 갱신하고 실제 게시 파일을 합산해 950,000,000바이트 이내일 때만 출력한다. `vworld-matches.json`에는 입력 파일별 검사 건수, 중복 후보, 양수 높이 적용률과 직접 높이 차이 통계가 담긴다. 전국 수치를 인용하려면 보고서에 표시된 입력 파일을 브이월드 전체분 목록과 대조한다.
