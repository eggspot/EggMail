// @vitest-environment node
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { contrastOf, themesOf } from '../../web-shared/scripts/contrast.mjs';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');
const [tokens, webmail, app] = ['../../web-shared/styles/tokens.css', '../src/styles/webmail.css', '../src/styles/app.css'].map(read);
const { light, systemDark, chosenDark } = themesOf(tokens);

const TONES = ['ok', 'warn', 'bad', 'info', 'neutral', 'ai', 'loud', 'mark', 'toast', 'accent-soft', 'orange', 'teal', 'pink'];
const READABLE = [
  ...['--text', '--muted'].flatMap((text) => ['--bg', '--surface', '--surface-2', '--selected-bg'].map((ground) => [text, ground])),
  ...['--bg', '--surface', '--selected-bg'].map((ground) => ['--accent', ground]),
  ...TONES.map((tone) => [`--${tone}-fg`, `--${tone}-bg`]),
  ...[1, 2, 3, 4, 5, 6].map((tint) => [`--av${tint}-fg`, `--av${tint}-bg`]),
  ['--accent-contrast', '--accent'],
  ['--accent-contrast', '--accent-hover'],
  ['--bad-fg', '--surface'],
  ['--toast-action', '--toast-bg'],
];
const VISIBLE = [
  ['--focus', '--surface'],
  ['--focus', '--bg'],
  ['--unread', '--surface'],
  ['--flag', '--surface'],
  ['--border-strong', '--surface'],
];

describe.each([
  ['light', light],
  ['dark (chosen by the system)', { ...light, ...systemDark }],
  ['dark (chosen by the person)', { ...light, ...chosenDark }],
])('colors: %s', (_, theme) => {
  it.each(READABLE)('%s can be read on %s', (text, ground) => {
    expect(contrastOf(theme[text], theme[ground])).toBeGreaterThanOrEqual(4.5);
  });
  it.each(VISIBLE)('%s can be seen on %s', (mark, ground) => {
    expect(contrastOf(theme[mark], theme[ground])).toBeGreaterThanOrEqual(3);
  });
});

it('gives both dark themes the same colors', () => {
  expect(systemDark).toEqual(chosenDark);
});

describe('the stylesheets', () => {
  const css = [tokens, webmail, app].join('\n');

  it('load nothing', () => {
    expect(css).not.toMatch(/url\(|@import/);
  });

  it('use only colors that exist', () => {
    const used = new Set([...css.matchAll(/var\((--[a-z0-9-]+)\)/g)].map(([, name]) => name));
    const set = new Set([...css.matchAll(/(--[a-z0-9-]+)\s*:/g)].map(([, name]) => name));
    expect([...used].filter((name) => !set.has(name))).toEqual([]);
  });

  it('respect reduced motion', () => {
    expect(css).toContain('prefers-reduced-motion: reduce');
  });
});
