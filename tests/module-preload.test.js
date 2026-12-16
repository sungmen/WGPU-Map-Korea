import test from 'node:test';
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';

// The page loads about 30 ES modules whose imports nest five levels deep. The
// browser finds each level only after the previous one arrives, so index.html
// preloads the whole static graph. These checks keep that list exact.
const page=new URL('../dist/beta_3/index.html',import.meta.url);
const html=readFileSync(page,'utf8');
const source=url=>readFileSync(new URL(url.pathname,url),'utf8');
const IMPORT=/^\s*(?:import|export)\b[^;'"]*?\bfrom\s*['"]([^'"]+)['"]|^\s*import\s*['"]([^'"]+)['"]/gm;

function staticGraph(entry) {
  const order=[],seen=new Set([entry.href]),queue=[entry];
  while(queue.length) {
    const url=queue.shift();
    order.push(url);
    for(const match of source(url).matchAll(IMPORT)) {
      const next=new URL(match[1]??match[2],url);
      if(!seen.has(next.href)){seen.add(next.href);queue.push(next);}
    }
  }
  return order;
}
function links(rel) {
  return [...html.matchAll(/<link\b[^>]*>/g)].map(([tag])=>tag)
    .filter(tag=>new RegExp(`\\brel="${rel}"`).test(tag))
    .map(tag=>({tag,url:new URL(tag.match(/\bhref="([^"]+)"/)[1],page)}));
}
const entry=new URL(html.match(/<script type="module" src="([^"]+)"><\/script>/)[1],page);
const graph=staticGraph(entry);
const mainSource=source(entry);
const glue=new URL(mainSource.match(/import\('(\.\.\/pkg\/korea_map\.js[^']*)'\)/)[1],entry);
const wasm=new URL(mainSource.match(/new URL\('(\.\.\/pkg\/korea_map_bg\.wasm[^']*)',import\.meta\.url\)/)[1],entry);

test('every module is imported through a single URL',()=>{
  const byFile=new Map();
  for(const url of graph){
    const variants=byFile.get(url.pathname)??new Set();
    variants.add(url.search);
    byFile.set(url.pathname,variants);
  }
  const duplicates=[...byFile].filter(([,variants])=>variants.size>1)
    .map(([path,variants])=>`${path}: ${[...variants].join(', ')}`);
  assert.deepEqual(duplicates,[],'a second URL loads and runs the module again');
});

test('index.html preloads exactly the startup modules and the WASM binary',()=>{
  // main.js itself comes first: its <script> tag is found only at the end of
  // the body, behind the preloads on an HTTP/1.1 server.
  const expected=[...graph,glue].map(url=>url.href);
  const preloaded=links('modulepreload').map(({url})=>url.href);
  assert.deepEqual(preloaded,expected,'modulepreload list differs from the import graph');
  const [binary,...others]=links('preload');
  assert.equal(others.length,0);
  assert.equal(binary.url.href,wasm.href);
  // Matches the CORS mode of wasm-bindgen's fetch, so the preload is reused.
  assert.match(binary.tag,/\bas="fetch"/);
  assert.match(binary.tag,/\bcrossorigin\b/);
});
