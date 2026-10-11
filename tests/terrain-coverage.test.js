import test from 'node:test';
import assert from 'node:assert/strict';
import {hasTerrainCoverage} from '../dist/beta_2/terrain-coverage.js';
test('buildings crossing a terrain seam wait for both resident tiles',()=>{
  const a={bounds:[0,0,10,10]},b={bounds:[10,0,20,10]};
  assert.equal(hasTerrainCoverage([5,1,15,9],[a]),false);
  assert.equal(hasTerrainCoverage([5,1,15,9],[a,b]),true);
  assert.equal(hasTerrainCoverage([1,1,10,9],[a]),true);
});
test('a gap and partial extent coverage cannot become a terrain occluder',()=>{
  assert.equal(hasTerrainCoverage([0,0,30,10],[{bounds:[0,0,10,10]},{bounds:[20,0,30,10]}]),false);
  assert.equal(hasTerrainCoverage([-1,0,10,10],[{bounds:[0,0,10,10]}]),false);
  assert.equal(hasTerrainCoverage([0,0,NaN,1],[]),false);
});
