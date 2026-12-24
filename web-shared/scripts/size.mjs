#!/usr/bin/env node
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative, resolve, sep } from 'node:path';
import { gzipSync } from 'node:zlib';

const dist = resolve(process.argv[2] ?? 'dist');

function filesIn(dir) {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    return statSync(path).isDirectory() ? filesIn(path) : [path];
  });
}

const rows = filesIn(dist).map((path) => {
  const content = readFileSync(path);
  const file = relative(dist, path).split(sep).join('/');
  return { file, raw: content.length, gzip: gzipSync(content, { level: 9 }).length };
});
rows.sort((a, b) => b.gzip - a.gzip);
const kib = (bytes) => `${(bytes / 1024).toFixed(1).padStart(8)} KiB`;
const totals = new Map();
const add = (name, row) => {
  const sum = totals.get(name) ?? { raw: 0, gzip: 0 };
  totals.set(name, { raw: sum.raw + row.raw, gzip: sum.gzip + row.gzip });
};
for (const row of rows) {
  console.log(`${kib(row.gzip)} gzip ${kib(row.raw)} raw  ${row.file}`);
  add(row.file.split('.').pop(), row);
  add('all', row);
}
console.log('');
for (const [name, sum] of totals) console.log(`${name.padEnd(5)} total ${kib(sum.gzip)} gzip ${kib(sum.raw)} raw`);
const page = readFileSync(join(dist, 'index.html'), 'utf8');
const isLoadedFirst = (row) => /\.(js|css)$/.test(row.file) && page.includes(row.file);
const first = rows.filter(isLoadedFirst).reduce((sum, row) => sum + row.gzip, 0);
console.log(`first load (JS and CSS the page names): ${(first / 1024).toFixed(1)} KiB gzip`);
