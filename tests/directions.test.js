import assert from 'node:assert/strict';
import test from 'node:test';
import {requestDrivingRoute,routingBase} from '../dist/beta_3/directions.js';

const a = {lng:126.978, lat:37.5665};
const b = {lng:126.9883, lat:37.5511};
const base = routingBase('https://routing.example.test/osrm');
const realRoute = {code:'Ok', routes:[{distance:2870, duration:413, geometry:{type:'LineString',
  coordinates:[[126.978,37.5665],[126.981,37.558],[126.9883,37.5511]]}}]};

test('requests an OSRM automobile route and keeps intermediate geometry', async () => {
  const controller = new AbortController();
  const result = await requestDrivingRoute(base, a, b, controller.signal, async (target, options) => {
    const url = new URL(target);
    assert.equal(url.pathname, '/osrm/route/v1/driving/126.978000,37.566500;126.988300,37.551100');
    assert.equal(url.searchParams.get('geometries'), 'geojson');
    assert.equal(options.signal, controller.signal);
    assert.equal(options.redirect, 'error');
    assert.equal(options.credentials, 'omit');
    return Response.json(realRoute);
  });
  assert.deepEqual(result, {coordinates:realRoute.routes[0].geometry.coordinates, metres:2870, seconds:413});
});

test('rejects out-of-range points, untrusted endpoint settings and missing routes', async () => {
  assert.throws(() => routingBase('http://routing.example.test'), /서버 주소/);
  assert.throws(() => routingBase('https://a@routing.example.test/'), /서버 주소/);
  assert.equal(routingBase('http://127.0.0.1:15000').href, 'http://127.0.0.1:15000/');
  await assert.rejects(requestDrivingRoute(base, {lng:0,lat:0}, b), /지도 범위/);
  const missing = code => async () => Response.json({code}, {status:400});
  await assert.rejects(requestDrivingRoute(base, a, b, undefined, missing('NoSegment')), /도로가 없습니다/);
  await assert.rejects(requestDrivingRoute(base, a, b, undefined, missing('NoRoute')), /경로가 없습니다/);
  await assert.rejects(requestDrivingRoute(base, a, b, undefined, missing('Ok')), /유효한 경로/);
  await assert.rejects(requestDrivingRoute(base, a, b, undefined, async () => Response.json(null)), /유효한 경로/);
  await assert.rejects(requestDrivingRoute(base, a, b, undefined, async () => new Response('Invalid response')), /유효한 경로/);
});
