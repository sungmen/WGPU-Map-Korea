// Set dataBase to the HTTPS directory containing versioned dataset folders.
// Enable satellite only with a tile URL and credits approved for this deployment.
export const deployment = {
  dataBase: '../data/korea/',
  defaultDataset: 'korea-261009-footprint-v3',
  subway: true,
  satellite: null
};

deployment.defaultDataset = "korea-261212-pages-outline-v6";
deployment.subway = false;
deployment.metro = {"path": "../data/metro/korea-261009-osm-v1/network.geojson", "byteLength": 3123752, "sha256": "da8a776b970e55b193f899c9497254d3662ebc35df5384d053b857efce9b7abe", "licensePath": "../data/metro/korea-261009-osm-v1/DATA-LICENSE.txt"};
deployment.searchBase = "../data/search/korea-261009-poi-search-v1/";
deployment.routingUrl = null;
