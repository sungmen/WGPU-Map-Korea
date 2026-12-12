// Local WebGPU regression for streaming while moving with terrain off and on.
// Pass one or more served beta_3/ URLs, including any Pages project path.
import {writeFile} from 'node:fs/promises';
import {pathToFileURL} from 'node:url';
import {requestIssue, withBenchmarkBrowser} from './lib/national-benchmark-support.mjs';

const route = process.env.BENCH_ROUTE ?? 'city';
if (!['city', 'nearby'].includes(route)) throw new Error('BENCH_ROUTE must be city or nearby');
const zoom = route === 'nearby' ? 14.3 : 12.6;
const stops = route === 'nearby' ? [[126.976, 37.586], [126.9777, 37.585], [126.9789, 37.5857],
  [126.9795, 37.5863], [126.9773, 37.5869], [126.976, 37.586]] :
  [[126.992, 37.561], [127.047, 37.58], [127.065, 37.624],
  [127.113, 37.637], [127.025, 37.614], [126.992, 37.561]];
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
window.__terrainMotion.snapshot = () => {
  const center = map.getCenter();
  const terrain = map.getTerrain()?.source;
  const stats = stream?.stats;
  return {dataset: manifest?.datasetId, rendererReady: ready(), center: center.toArray(), terrain,
    pending: stats?.pending, rendered: stats?.plan?.renderResources.length ?? 0,
    buildings: stats ? stats.detailCount + stats.overviewCount : 0,
    atlasHeight: atlas?.sample_ground(center.lng, center.lat), demHeight: terrain ? map.queryTerrainElevation(center) : null,
    blocked: stats?.plan?.blocked ?? {}, status: document.querySelector('#stream-state').textContent};
};
window.__terrainMotion.map = map;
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
    if (!original.includes(wasmReturn)) throw new Error('Terrain timing hook is missing');
    const body = original.replace(wasmReturn, wasmReturn.replace('return module;', 'countTerrainOperations();return module;'));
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
  });
  page.on('requestfailed', request => recordRequestIssue('requestfailed', request.url(), {error: request.failure()?.errorText}));
  let metrics, final, error;
  try {
    await page.goto(url.href, {waitUntil: 'domcontentloaded', timeout});
    await page.waitForFunction(terrain => {
      const state = window.__terrainMotion?.snapshot?.();
      return state?.rendererReady && state.rendered > 0 && state.pending === 0 && Boolean(state.terrain) === terrain &&
        (!terrain || Number.isFinite(state.atlasHeight));
    }, terrain, {timeout});
    metrics = await page.evaluate(async ({stops, duration, cadenceMs, quietMs}) => {
      const {map, operations, longTasksSince} = window.__terrainMotion;
      const initialOperations = {...operations};
      const fixed = stops.slice(0, -1).map(location => ({location, previous:null, samples:0, jumps:0, maxJump:0}));
      let movingElevation, maxMovingElevationStep = 0;
      const start = performance.now();
      const pause = ms => new Promise(resolve => setTimeout(resolve, ms));
      const demUrls = new Set();
      let demTileEvents = 0, demMissingSamples = 0, demSamples = 0;
      const onSource = event => {
        if (event.sourceId === map.getTerrain()?.source && event.tile) demTileEvents++;
      };
      const onRender = () => {
        const sourceId = map.getTerrain()?.source;
        if (!sourceId) return;
        for (const url of map.getSource(sourceId)?.tiles ?? []) demUrls.add(url);
        const height = map.queryTerrainElevation(map.getCenter());
        demSamples++;
        if (!Number.isFinite(height) || Math.abs(height) < .05) demMissingSamples++;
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
          const elevation = map.queryTerrainElevation(sample.location);
          if (!Number.isFinite(elevation)) {sample.previous = null;continue;}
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
        for (const center of stops) {
          map.easeTo({center, duration, essential: true});
          await pause(cadenceMs);
        }
        await pause(quietMs);
        return {elapsedMs: Math.round(performance.now() - start), demTileEvents, demSourceUrls: demUrls.size,
          demMissingSamples, demSamples, maxMovingElevationStep,
          operations: Object.fromEntries(Object.keys(operations).map(name => [name, operations[name] - initialOperations[name]])),
          fixedDemSamples: fixed.map(({location,samples,jumps,maxJump}) => ({location,samples,jumps,maxJump})),
          longTaskMs: longTasksSince(start)};
      } finally {
        map.off('sourcedata', onSource);
        map.off('render', onRender);
      }
    }, {stops, duration, cadenceMs, quietMs});
    await page.waitForFunction(() => {
      const probe = window.__terrainMotion, state = probe.snapshot();
      return state.pending === 0 && !probe.map.isMoving() && (!state.terrain || probe.map.isSourceLoaded(state.terrain));
    }, null, {timeout});
    final = await page.evaluate(() => window.__terrainMotion.snapshot());
    if (!final.rendererReady || final.rendered === 0 || !final.buildings || Boolean(final.terrain) !== terrain ||
        terrain && (!Number.isFinite(final.atlasHeight) || !Number.isFinite(final.demHeight) || Math.abs(final.demHeight) < .05)) {
      throw new Error('Expected settled terrain and buildings at the destination');
    }
    const destination = stops.at(-1);
    if (final.center.some((value, index) => Math.abs(value - destination[index]) > .00001)) {
      throw new Error('Camera missed the final stop');
    }
    if (Object.values(final.blocked).some(reason => String(reason).startsWith('failed'))) throw new Error('Resources failed after motion');
  } catch (failure) {
    error = failure.message;
    final ??= await page.evaluate(() => window.__terrainMotion?.snapshot?.()).catch(() => null);
  }
  return {passed: !error && issues.length === 0, metrics, final, error, issues};
}

const report = {viewport, route, zoom, motion, duration, cadenceMs, quietMs, rounds, stops, browser: null, passed: false, samples: []};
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
    report.passed = report.samples.every(sample => sample.passed);
  });
  if (!report.passed) throw new Error('Terrain motion replay failed');
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
