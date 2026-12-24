import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative, resolve, sep } from 'node:path';

const SHARED = resolve(import.meta.dirname, '..');
const CODE = /\.tsx?$/;

const LINE_RULES = {
  rawHtml: {
    found: /dangerouslySetInnerHTML|\.(?:inner|outer)HTML\s*=(?!=)|insertAdjacentHTML|document\.write/,
    says: 'raw HTML goes only into the sandboxed frame',
  },
  eval: { found: /\beval\s*\(|new Function\s*\(/, says: 'eval and new Function are forbidden (CSP)' },
  inlineStyle: {
    found: /\bstyle\s*=\s*[{"']|\.setAttribute\(\s*['"]style['"]/,
    says: 'inline styles are forbidden (CSP style-src self): use a class',
  },
  inlineHandler: { found: /\son[a-z]+\s*=\s*["']/, says: 'event handlers as text are forbidden (CSP)' },
  externalAddress: { found: /https?:\/\/(?!mail\.invalid['/]|www\.w3\.org\/|["'`$])/, says: 'the pages load nothing from other sites' },
  fetch: { found: /\bfetch\s*\(|\bnew XMLHttpRequest\b/, says: 'use the API client' },
  console: { found: /\bconsole\.(?:log|debug|info)\b/, says: 'leftover console output' },
  debugger: { found: /\bdebugger\b/, says: 'leftover debugger statement' },
  storedSecret: {
    found: /(?:localStorage|sessionStorage)\.setItem\([^)]*(?:token|secret|password|csrf|apikey)/i,
    says: 'never store secrets in the browser',
  },
};
const COMMENT = /^\s*(?:\/\/|\/\*|\*\s)|\{\/\*|\s\/\/\s/;
const FRAME_RIGHTS = new Set(['allow-same-origin', 'allow-popups', 'allow-popups-to-escape-sandbox']);

function codeIn(folder) {
  return readdirSync(folder).flatMap((name) => {
    const path = join(folder, name);
    if (statSync(path).isDirectory()) return name === 'scripts' ? [] : codeIn(path);
    return CODE.test(name) ? [path] : [];
  });
}

function withoutComments(text) {
  const blank = (comment) => comment.replace(/[^\n]/g, ' ');
  return text.replace(/\/\*[\s\S]*?\*\//g, blank).replace(/(^|\s)\/\/.*$/gm, '$1');
}

function* lineProblems(name, text, { exceptions, forbidsComments }) {
  const lines = (forbidsComments ? text : withoutComments(text)).split('\n');
  for (const [index, line] of lines.entries()) {
    const at = `${name}:${index + 1}`;
    if (forbidsComments && COMMENT.test(line)) yield `${at}: code explains itself, without comments`;
    for (const [rule, { found, says }] of Object.entries(LINE_RULES)) {
      if (found.test(line) && !exceptions[rule]?.includes(name)) yield `${at}: ${says}`;
    }
    if (/target\s*=\s*["']_blank["']/.test(line) && !/noopener/.test(text)) yield `${at}: _blank needs rel="noopener noreferrer"`;
  }
}

function* frameProblems(name, text, frameRights) {
  for (const [tag] of text.matchAll(/<iframe\b[^>]*>/g)) {
    const rights = /\bsandbox="([^"]*)"/.exec(tag)?.[1];
    if (rights === undefined) yield `${name}: an iframe without a sandbox`;
    for (const right of rights?.split(' ').filter(Boolean) ?? []) {
      if (!frameRights.includes(right) || !FRAME_RIGHTS.has(right)) yield `${name}: an iframe may not have ${right}`;
    }
  }
}

export function lint(root, { exceptions = {}, frameRights = [], forbidsComments = false } = {}) {
  const options = { exceptions: { ...exceptions, fetch: ['web-shared/client.ts'] }, forbidsComments };
  const files = [
    ...codeIn(join(root, 'src')).map((path) => [path, relative(root, path)]),
    ...codeIn(SHARED).map((path) => [path, join('web-shared', relative(SHARED, path))]),
  ];
  const problems = files.flatMap(([path, shown]) => {
    const name = shown.split(sep).join('/');
    const text = readFileSync(path, 'utf8');
    return [...lineProblems(name, text, options), ...frameProblems(name, text, frameRights)];
  });
  if (problems.length) {
    console.error(`lint: ${problems.length} problem(s)`);
    for (const problem of problems) console.error(`  ${problem}`);
    process.exit(1);
  }
  console.log(`lint: ${files.length} source files are fine`);
}
