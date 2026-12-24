#!/usr/bin/env node
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const NAMESPACES_AND_LIBRARY_HELP =
  /^https?:\/\/(www\.w3\.org|preactjs\.com|github\.com\/preactjs|react\.dev|reactjs\.org)/;

const HOST_KNOWN_ONLY_WHILE_RUNNING = /^https?:\/\/\$\{/;
const HOST_THAT_NEVER_EXISTS = /^https?:\/\/[a-z.-]+\.invalid(?=[/:?#]|$)/;
const HARMLESS_ADDRESSES = [NAMESPACES_AND_LIBRARY_HELP, HOST_KNOWN_ONLY_WHILE_RUNNING, HOST_THAT_NEVER_EXISTS];

export function checkHtml(name, html) {
  const problems = [];
  for (const m of html.matchAll(/<script\b([^>]*)>/gi)) {
    if (!/\bsrc\s*=/.test(m[1])) problems.push(`${name}: inline <script>`);
  }
  if (/<style\b/i.test(html)) problems.push(`${name}: inline <style> element`);
  if (/\sstyle\s*=/i.test(html)) problems.push(`${name}: style= attribute`);
  if (/\son[a-z]+\s*=/i.test(html)) problems.push(`${name}: inline event handler attribute`);
  if (/javascript:/i.test(html)) problems.push(`${name}: javascript: URL`);
  for (const m of html.matchAll(/\b(?:src|href)\s*=\s*["']?(https?:)?\/\/[^"'\s>]+/gi)) {
    problems.push(`${name}: external resource ${m[0]}`);
  }
  return problems;
}

export function checkJs(name, js) {
  const problems = [];
  if (/(^|[^.\w$])eval\s*\(/.test(js)) problems.push(`${name}: eval(`);
  if (/new\s+Function\s*\(/.test(js)) problems.push(`${name}: new Function(`);
  if (/setAttribute\(\s*["']style["']/.test(js)) problems.push(`${name}: setAttribute("style")`);
  for (const m of js.matchAll(/https?:\/\/[^\s"'`)]+/g)) {
    if (!HARMLESS_ADDRESSES.some((harmless) => harmless.test(m[0]))) problems.push(`${name}: external URL ${m[0]}`);
  }
  return problems;
}

export function checkCss(name, css) {
  const problems = [];
  if (/url\(\s*["']?data:/i.test(css)) problems.push(`${name}: data: URL in CSS`);
  if (/@import\s+(url\()?\s*["']?(https?:)?\/\//i.test(css)) problems.push(`${name}: external @import`);
  if (/url\(\s*["']?(https?:)?\/\//i.test(css)) problems.push(`${name}: external url()`);
  return problems;
}

function filesIn(dir) {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    return statSync(path).isDirectory() ? filesIn(path) : [path];
  });
}

export function checkDist(dir) {
  if (!existsSync(join(dir, 'index.html'))) return [`${dir}: no index.html (run npm run build first)`];
  return filesIn(dir).flatMap((file) => {
    const name = relative(dir, file).split(sep).join('/');
    const text = readFileSync(file, 'utf8');
    if (name.endsWith('.html')) return checkHtml(name, text);
    if (/\.m?js$/.test(name)) return checkJs(name, text);
    if (name.endsWith('.css')) return checkCss(name, text);
    if (name.endsWith('.svg') && /<script\b|\son[a-z]+\s*=/i.test(text)) return [`${name}: script in SVG`];
    return [];
  });
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const dist = resolve(process.argv[2] ?? 'dist');
  const problems = checkDist(dist);
  if (problems.length) {
    console.error(`check-csp: ${problems.length} problem(s)`);
    for (const problem of problems) console.error(`  ${problem}`);
    process.exit(1);
  }
  console.log(`check-csp: ${dist} is compatible with script-src 'self'; style-src 'self'`);
}
