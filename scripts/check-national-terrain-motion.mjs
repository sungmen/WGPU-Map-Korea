// Local WebGPU regression for streaming while moving with terrain off and on.
// Pass one or more served beta_3/ URLs, including any Pages project path.
import {writeFile} from 'node:fs/promises';
import {createHash} from 'node:crypto';
import {pathToFileURL} from 'node:url';
import {requestIssue, withBenchmarkBrowser} from './lib/national-benchmark-support.mjs';

const route = process.env.BENCH_ROUTE ?? 'city';
const routes = {
  city: {zoom:12.6, stops:[[126.992,37.561], [127.047,37.58], [127.065,37.624],
    [127.113,37.637], [127.025,37.614], [126.992,37.561]]},
  nearby: {zoom:14.3, stops:[[126.976,37.586], [126.9777,37.585], [126.9789,37.5857],
    [126.9795,37.5863], [126.9773,37.5869], [126.976,37.586]]},
  busan: {zoom:12.6, stops:[[129.0592,35.1577], [129.0795,35.2048], [129.091,35.2315],
    [129.113,35.1668], [129.0402,35.1152], [129.0592,35.1577]]},
};
if (!Object.hasOwn(routes, route)) throw new Error('BENCH_ROUTE must be city, nearby or busan');
const {zoom, stops} = routes[route];
const viewport = {width: 1280, height: 720};
const cadenceMs = 600;
const quietMs = 1200;
const timeout = 20000;
const rounds = Number(process.env.BENCH_ROUNDS ?? 1);
const motion = process.env.BENCH_MOTION ?? 'animated';
if (!Number.isSafeInteger(rounds) || rounds < 1) throw new Error('BENCH_ROUNDS must be a positive safe integer');
if (!['animated', 'instant'].includes(motion)) throw new Error('BENCH_MOTION must be animated or instant');
const duration = motion === 'animated' ? 320 : 0;
const args = process.argv.slice(2);
if (!args.length) throw new Error('Pass one or more local beta_3/ URLs');
const targets = args.map(raw => {
  const url = new URL(raw);
  if (!['http:', 'https:'].includes(url.protocol) || !['127.0.0.1', '[::1]', 'localhost'].includes(url.hostname) ||
      url.username || url.password || url.search || url.hash || !url.pathname.endsWith('/beta_3/')) {
    throw new Error('Each target must be a local HTTP(S) beta_3/ URL without credentials, query or fragment');
  }
  return url;
});

const modulePath = process.env.PLAYWRIGHT_MODULE ?? 'playwright-core';
const {chromium} = await import(modulePath.startsWith('/') ? pathToFileURL(modulePath).href : modulePath);
const raster = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGN48eHDfwAJVAPIhiQDWAAAAABJRU5ErkJggg==', 'base64');
const installCounters = `
const countTerrainOperations = () => {
  const probe = window.__terrainMotion;
  if (probe.counting) return;
  probe.counting = true;
  function track(owner, method, count) {
    const original = owner[method];
    owner[method] = function (...args) {
      const result = original.apply(this, args);
      count(result, args);
      return result;
    };
  }
  track(module.GroundAtlas.prototype, 'set_active', changed => {
    if (changed) probe.operations.activeGroundChanges++;
  });
  track(module.GroundAtlas.prototype, 'anchor_footprints', () => {
    probe.operations.footprintAnchors++;
  });
  track(module.MapRenderer.prototype, 'upload_cpu_layer', (_, [id]) => {
    if (id >= 100 && id < 1_000_000) probe.operations.terrainUploads++;
  });
  track(module.MapRenderer.prototype, 'set_layer_selected_features', () => {
    probe.operations.selectionUpdates++;
  });
  track(module.KoreaRuntime.prototype, 'evict_resource', (_, [key]) => {
    if (key.startsWith('overview:')) {
      const counts = probe.overviewEvictions;
      counts.set(key, (counts.get(key) ?? 0) + 1);
    }
  });
  for (const method of ['admit_overview_json', 'register_candidates_json']) {
    const original = module.KoreaRuntime.prototype[method];
    module.KoreaRuntime.prototype[method] = function (...args) {
      const start = performance.now();
      try {return original.apply(this, args);}
      finally {
        probe.operations[method + 'Ms'] += performance.now() - start;
        probe.operations[method + 'Calls']++;
      }
    };
  }
};
`;
const probe = `
let streamRevision = 0;
let submittedCamera, submittedStreamRevision;
// Pinned MapLibre's public query falls back to numeric zero without a DEM.
// Sample the drawn tile so valid sea level and absent data remain distinct.
const drawnElevation = location => map.terrain?.getDrawnElevationForLngLat(maplibre.LngLat.convert(location));
function confirmTerrainFrame() {
  const frame = camera.current();
  if (frame && !camera.needsPlan && renderer.has_submitted_work()) {
    submittedCamera = frame.cameraRevision;
    submittedStreamRevision = streamRevision;
  }
}
window.__terrainMotion.snapshot = () => {
  const center = map.getCenter();
  const terrain = map.getTerrain()?.source;
  const stats = stream?.stats;
  return {dataset: manifest?.datasetId, rendererReady: ready(), center: center.toArray(), terrain,
    pending: stats?.pending, rendered: stats?.plan?.renderResources.length ?? 0,
    buildings: stats ? stats.detailCount + stats.overviewCount : 0,
    cameraRevision: camera.current()?.cameraRevision, streamRevision,
    submittedCamera, submittedStreamRevision,
    atlasHeight: atlas?.sample_ground(center.lng, center.lat), demHeight: drawnElevation(center) ?? null,
    blocked: stats?.plan?.blocked ?? {}, status: document.querySelector('#stream-state').textContent};
};
window.__terrainMotion.map = map;
window.__terrainMotion.drawnElevation = drawnElevation;
window.__terrainMotion.waitForScene = async (terrain, quietMs, timeout) => {
  const started = performance.now();
  let ready, since, lastState;
  map.triggerRepaint();
  while (performance.now() - started < timeout) {
    const state = lastState = window.__terrainMotion.snapshot();
    const settled = state.rendererReady && state.buildings > 0 && state.pending === 0 &&
      state.cameraRevision !== undefined && state.submittedCamera === state.cameraRevision &&
      state.submittedStreamRevision === state.streamRevision && !map.isMoving() &&
      Boolean(state.terrain) === terrain && (!terrain || map.isSourceLoaded(state.terrain) &&
        Number.isFinite(state.atlasHeight) && Number.isFinite(state.demHeight));
    const key = settled ? state.cameraRevision + '/' + state.streamRevision : null;
    if (key !== ready) {
      ready = key;
      since = performance.now();
    }
    if (key !== null && performance.now() - since >= quietMs) return {state, readyAt:since};
    await new Promise(resolve => setTimeout(resolve, 25));
  }
  throw new Error('Timed out waiting for a stable WebGPU submission (' +
    'camera ' + lastState?.cameraRevision + ', pending ' + lastState?.pending + ')');
};
const refreshTerrain = map.refreshTiles.bind(map);
map.refreshTiles = (id, tiles) => {
  if (id === map.getTerrain()?.source) {
    window.__terrainMotion.operations.demRefreshCalls++;
    window.__terrainMotion.operations.demRefreshTiles += tiles?.length ?? 0;
  }
  return refreshTerrain(id, tiles);
};
`;

async function replay(page, target, terrain) {
  const url = new URL(target);
  url.searchParams.set('view', [...stops[0], zoom, -22, 57].join(','));
  url.searchParams.set('layers', terrain ? '110' : '010');
  const main = new URL('main.js', target);
  const issues = [];
  const geometryResponses = new Map();
  let manifestHash;

  await page.addInitScript(() => {
    const tasks = [];
    const add = entries => entries.forEach(({startTime, duration}) => tasks.push({startTime, duration}));
    const observer = new PerformanceObserver(list => add(list.getEntries()));
    observer.observe({type: 'longtask'});
    const operations = {activeGroundChanges:0, footprintAnchors:0, terrainUploads:0, demRefreshCalls:0, demRefreshTiles:0,
      selectionUpdates:0, admit_overview_jsonMs:0, admit_overview_jsonCalls:0,
      register_candidates_jsonMs:0, register_candidates_jsonCalls:0, rasterJobs:0, gridBytes:0};
    const postMessage = Worker.prototype.postMessage;
    Worker.prototype.postMessage = function (message, ...rest) {
      if (Array.isArray(message?.tiles) && Array.isArray(message.coords) && typeof message.key === 'string') {
        operations.rasterJobs++;
        for (const grid of message.tiles) {
          if (grid) operations.gridBytes += grid.heights.byteLength + grid.validity.byteLength;
        }
      }
      return postMessage.call(this, message, ...rest);
    };
    window.__terrainMotion = {
      operations,
      overviewEvictions: new Map(),
      longTasksSince(start) {
        add(observer.takeRecords());
        return tasks.filter(task => task.startTime >= start).map(task => Math.round(task.duration));
      }
    };
  });
  await page.route(url => url.origin !== target.origin, route =>
    new URL(route.request().url()).hostname === 'tile.openstreetmap.org'
      ? route.fulfill({body: raster, contentType: 'image/png'}) : route.abort('blockedbyclient'));
  await page.route(url => url.origin === main.origin && url.pathname === main.pathname, async route => {
    const response = await route.fetch({maxRedirects: 0});
    const original = await response.text();
    const wasmReturn = 'await wasmReady;scope.signal.throwIfAborted();return module;';
    const draw = 'renderMisses=0;lifecycle.confirmFrame();';
    const refresh = 'function refreshStreamDisplay(){\n  if(closed)return;';
    for (const hook of [wasmReturn, draw, refresh]) {
      if (original.split(hook).length !== 2) throw new Error('Missing or ambiguous terrain benchmark hook ' + hook);
    }
    const body = original
      .replace(wasmReturn, wasmReturn.replace('return module;', 'countTerrainOperations();return module;'))
      .replace(draw, draw + 'confirmTerrainFrame();')
      .replace(refresh, refresh + '\n  streamRevision++;');
    await route.fulfill({response, body: body + installCounters + probe});
  });
  const recordRequestIssue = (kind, url, reason) => {
    if (new URL(url).pathname.endsWith('/favicon.ico')) return;
    const issue = requestIssue({kind, url, ...reason}, target.origin);
    if (issue.fatal) issues.push(issue);
  };
  page.on('pageerror', error => issues.push({kind: 'pageerror', message: error.message}));
  page.on('console', event => {
    if (event.type() === 'error' && /^(Korea 3D|Korea map:|Korea startup:|Korea terrain background:)/.test(event.text())) {
      issues.push({kind: 'app-error', message: event.text()});
    }
  });
  page.on('response', response => {
    if (response.status() >= 400) recordRequestIssue('http', response.url(), {status: response.status()});
    const url = new URL(response.url());
    if (url.origin === target.origin && response.ok() && url.pathname.endsWith('/manifest.json')) {
      // A busy run can exhaust Chrome's response-body buffer before it ends.
      manifestHash = response.body().then(bytes => createHash('sha256').update(bytes).digest('hex'), () => undefined);
    }
    if (url.origin === target.origin && response.ok() && /\/overview\/.*\.gz$/.test(url.pathname)) {
      geometryResponses.set(url.pathname, (geometryResponses.get(url.pathname) ?? 0) + 1);
    }
  });
  page.on('requestfailed', request => recordRequestIssue('requestfailed', request.url(), {error: request.failure()?.errorText}));
  let metrics, final, manifestSha256, error;
  try {
    await page.goto(url.href, {waitUntil: 'domcontentloaded', timeout});
    await page.waitForFunction(() => !!window.__terrainMotion?.waitForScene, null, {timeout});
    ({metrics, final} = await page.evaluate(async ({stops, duration, cadenceMs, quietMs, timeout, terrain}) => {
      const {map, operations, longTasksSince, waitForScene, drawnElevation} = window.__terrainMotion;
      await waitForScene(terrain, 250, timeout);
      const initialOperations = {...operations};
      const fixed = stops.slice(0, -1).map(location => ({location, previous:null, samples:0, missing:0, jumps:0, maxJump:0}));
      let movingElevation, maxMovingElevationStep = 0;
      const start = performance.now();
      const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
      const arrivals = [];
      let demTileEvents = 0, demMissingSamples = 0, demSamples = 0;
      const onSource = event => {
        if (event.sourceId === map.getTerrain()?.source && event.tile) demTileEvents++;
      };
      const onRender = () => {
        const sourceId = map.getTerrain()?.source;
        if (!sourceId) return;
        const height = drawnElevation(map.getCenter());
        demSamples++;
        if (!Number.isFinite(height)) demMissingSamples++;
        if (map.isMoving()) {
          const elevation = map.getCenterElevation();
          if (Number.isFinite(movingElevation) && Number.isFinite(elevation)) {
            maxMovingElevationStep = Math.max(maxMovingElevationStep, Math.abs(elevation - movingElevation));
          }
          movingElevation = elevation;
        } else movingElevation = undefined;
        const canvas = map.getCanvas();
        for (const sample of fixed) {
          const {x, y} = map.project(sample.location);
          if (x < 0 || y < 0 || x >= canvas.clientWidth || y >= canvas.clientHeight) {
            sample.previous = null;
            continue;
          }
          const elevation = drawnElevation(sample.location);
          if (!Number.isFinite(elevation)) {sample.previous = null;sample.missing++;continue;}
          if (sample.previous !== null) {
            const difference = Math.abs(elevation - sample.previous);
            sample.maxJump = Math.max(sample.maxJump, difference);
            if (difference >= 2) sample.jumps++;
          }
          sample.previous = elevation;
          sample.samples++;
        }
      };
      map.on('sourcedata', onSource);
      map.on('render', onRender);
      try {
        let lastLegStarted;
        for (const [index, center] of stops.entries()) {
          lastLegStarted = performance.now();
          map.easeTo({center, duration, essential: true});
          if (index < stops.length - 1) {
            await pause(cadenceMs);
            arrivals.push(map.getCenter().toArray());
          }
        }
        const {state, readyAt} = await waitForScene(terrain, quietMs, timeout);
        arrivals.push(state.center);
        return {final:state, metrics:{elapsedMs: Math.round(performance.now() - start),
          lastLegReadyMs: Math.round(readyAt - lastLegStarted), arrivals, demTileEvents,
          demMissingSamples, demSamples, maxMovingElevationStep,
          operations: Object.fromEntries(Object.keys(operations).map(name => [name, operations[name] - initialOperations[name]])),
          fixedDemSamples: fixed.map(({location,samples,missing,jumps,maxJump}) => ({location,samples,missing,jumps,maxJump})),
          longTaskMs: longTasksSince(start)}};
      } finally {
        map.off('sourcedata', onSource);
        map.off('render', onRender);
      }
    }, {stops, duration, cadenceMs, quietMs, timeout, terrain}));
    const missed = metrics.arrivals.findIndex((center, i) =>
      center.some((value, axis) => Math.abs(value - stops[i][axis]) > .00001));
    if (missed !== -1) {
      throw new Error(`Camera missed route stop ${missed + 1}`);
    }
    if (Object.values(final.blocked).some(reason => String(reason).startsWith('failed'))) throw new Error('Resources failed after motion');
    if (!final.dataset) throw new Error('Dataset was not initialized');
  } catch (failure) {
    error = failure.message;
    final ??= await page.evaluate(() => window.__terrainMotion?.snapshot?.()).catch(() => null);
  }
  manifestSha256 = await manifestHash;
  if (!manifestSha256) error ??= 'Dataset manifest could not be verified';
  const repeatedGeometryResponses = [...geometryResponses].filter(([, count]) => count > 1)
    .sort((a, b) => b[1] - a[1]).slice(0, 8);
  const repeatedOverviewEvictions = await page.evaluate(() => [...window.__terrainMotion.overviewEvictions]
    .filter(([, count]) => count > 1).sort((a, b) => b[1] - a[1]).slice(0, 8)).catch(() => []);
  return {passed: !error && issues.length === 0, metrics, final, manifestSha256,
    repeatedGeometryResponses, repeatedOverviewEvictions, error, issues};
}

const report = {probeVersion:2, viewport, route, zoom, motion, duration, cadenceMs, quietMs, rounds, stops,
  browser: null, passed: false, samples: []};
const output = process.env.BENCH_OUTPUT;
const macChrome = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
try {
  await withBenchmarkBrowser({report,
    async save() {
      const json = JSON.stringify(report, null, 2) + '\n';
      if (output) await writeFile(output, json, {flag: 'wx'});
      else process.stdout.write(json);
    },
    launch: () => chromium.launch({headless: process.env.BENCH_HEADLESS === '1',
      executablePath: process.env.CHROME_PATH ?? (process.platform === 'darwin' ? macChrome : undefined),
      args: ['--enable-unsafe-webgpu']})
  }, async browser => {
    report.browser = browser.version();
    for (let round = 1; round <= rounds; round++) for (const target of round % 2 ? targets : [...targets].reverse()) {
      for (const terrain of [false, true]) {
        const page = await browser.newPage({viewport, reducedMotion: 'no-preference', serviceWorkers: 'block'});
        try {
          report.samples.push({url: target.href, round, terrain, ...await replay(page, target, terrain)});
        } finally {await page.close();}
      }
    }
    const hashes = report.samples.map(sample => sample.manifestSha256);
    report.sameManifest = hashes.every(Boolean) && new Set(hashes).size === 1;
    report.passed = report.sameManifest && report.samples.every(sample => sample.passed);
  });
  if (!report.passed) throw new Error('Terrain motion replay or dataset comparison failed');
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
