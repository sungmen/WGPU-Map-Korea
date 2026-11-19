import {readFile,writeFile} from 'node:fs/promises';
import {basename,dirname,resolve} from 'node:path';
import {summarizeBenchmark,summaryCsv} from './lib/national-benchmark-support.mjs';

const input=process.argv[2];
if(!input)throw new Error('Usage: node scripts/summarize-national-movement.mjs <results.json>');
const report=JSON.parse(await readFile(input,'utf8'));
const output=summarizeBenchmark(report,basename(input));
await writeFile(resolve(dirname(input),'summary.json'),JSON.stringify(output,null,2)+'\n');
await writeFile(resolve(dirname(input),'summary.csv'),summaryCsv(output));
console.log(JSON.stringify({input,runStatus:output.runStatus,completed:output.completed,attempted:output.attempted,
  failed:output.failed,consoleAndPageErrors:output.consoleAndPageErrors,requestFailures:output.requestFailures}));
