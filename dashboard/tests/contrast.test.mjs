// @vitest-environment node
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { contrastOf, themesOf } from '../../web-shared/scripts/contrast.mjs';

const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');
const colors = read('../../web-shared/styles/tokens.css');
const css = `${colors}\n${read('../src/styles/app.css')}`;

const { light, systemDark, chosenDark } = themesOf(colors);

const TEXT_PAIRS = [
  ['--text', '--bg', 4.5],
  ['--text', '--surface', 4.5],
  ['--text', '--surface-2', 4.5],
  ['--muted', '--bg', 4.5],
  ['--muted', '--surface', 4.5],
  ['--muted', '--surface-2', 4.5],
  ['--accent', '--surface', 4.5],
  ['--accent', '--bg', 4.5],
  ['--accent-contrast', '--accent', 4.5],
  ['--ok-fg', '--ok-bg', 4.5],
  ['--warn-fg', '--warn-bg', 4.5],
  ['--bad-fg', '--bad-bg', 4.5],
  ['--info-fg', '--info-bg', 4.5],
  ['--neutral-fg', '--neutral-bg', 4.5],
  ['--loud-fg', '--loud-bg', 4.5],
  ['--bad-fg', '--surface', 4.5],
  ['--focus', '--surface', 3],
  ['--focus', '--bg', 3],
  ['--series-delivered', '--surface', 3],
  ['--series-deferred', '--surface', 3],
  ['--series-bounced', '--surface', 3],
  ['--series-other', '--surface', 3],
];

describe.each([
  ['light', light],
  ['dark (prefers-color-scheme)', { ...light, ...systemDark }],
  ['dark (manual toggle)', { ...light, ...chosenDark }],
])('contrast: %s theme', (_name, tokens) => {
  it.each(TEXT_PAIRS)('%s on %s is at least %s:1', (fg, bg, min) => {
    expect(tokens[fg], `${fg} defined`).toMatch(/^#[0-9a-f]{6}$/i);
    expect(tokens[bg], `${bg} defined`).toMatch(/^#[0-9a-f]{6}$/i);
    expect(contrastOf(tokens[fg], tokens[bg])).toBeGreaterThanOrEqual(min);
  });
});

describe('theme blocks stay in sync', () => {
  it('the two dark blocks define the same tokens with the same values', () => {
    const a = { ...systemDark };
    const b = { ...chosenDark };
    delete a['--shadow'];
    delete b['--shadow'];
    expect(a).toEqual(b);
  });
  it('every light token has a dark counterpart', () => {
    const colors = Object.keys(light).filter((key) => /^(?:#|rgb)/.test(light[key]));
    expect(colors.filter((key) => !(key in chosenDark))).toEqual([]);
  });
});

describe('stylesheet hygiene', () => {
  it('has no external URLs, data URLs or imports', () => {
    expect(css).not.toMatch(/url\(/);
    expect(css).not.toMatch(/@import/);
  });
  it('respects reduced motion and provides a visible focus style', () => {
    expect(css).toContain('prefers-reduced-motion');
    expect(css).toContain(':focus-visible');
  });
});
