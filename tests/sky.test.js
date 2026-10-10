import test from 'node:test';
import assert from 'node:assert/strict';
import {validateStyleMin} from '@maplibre/maplibre-gl-style-spec';
import {koreaHour,skyAt} from '../dist/sky.js';
const koreanTime=hour=>new Date(Date.UTC(2026,9,10,-9)+hour*3600000);
function channels(hex) {return [1,3,5].map(i=>parseInt(hex.slice(i,i+2),16));}
test('Korean time uses UTC+9 and wraps across midnight',()=>{
  assert.equal(koreaHour(new Date('2026-10-10T03:30:00Z')),12.5);
  assert.equal(koreaHour(new Date('2026-10-10T15:00:00Z')),0);
  assert.equal(koreaHour(new Date('2026-10-10T20:00:00Z')),5);
});
test('the whole day produces valid MapLibre skies with a bright day and dark night',()=>{
  for(let minute=0;minute<1440;minute+=15) {
    const sky=skyAt(koreanTime(minute/60));
    assert.deepEqual(validateStyleMin({version:8,sources:{},layers:[],sky}),[]);
  }
  const day=channels(skyAt(koreanTime(12))['sky-color']);
  const night=channels(skyAt(koreanTime(23))['sky-color']);
  assert.ok(day.every((channel,i)=>channel>night[i]));
  assert.deepEqual(skyAt(koreanTime(0)),skyAt(koreanTime(24)));
});
test('sky and horizon remain continuous through palette boundaries and midnight',()=>{
  for(let minute=0;minute<1440;minute++) {
    const from=skyAt(koreanTime(minute/60)),to=skyAt(koreanTime((minute+1)/60));
    for(const key of ['sky-color','horizon-color']) {
      const a=channels(from[key]),b=channels(to[key]);
      assert.ok(a.every((channel,i)=>Math.abs(channel-b[i])<=5));
    }
  }
});
