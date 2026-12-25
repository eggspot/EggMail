import { describe, expect, it } from 'vitest';
import ownLook from '../../theme/eggmail.json';
import { insideShadow } from '../scripts/looks.mjs';
import { NotAColor, paletteOf, styleOf } from '../src/theme';

describe('the theme of a product', () => {
  it('leaves our own look as it is', () => {
    expect(paletteOf(ownLook.light).corrected).toEqual([]);
    expect(paletteOf(ownLook.dark).corrected).toEqual([]);
  });

  it('makes a text that cannot be read darker, and says so', () => {
    const { palette, corrected } = paletteOf({ accent: '#1a73e8', background: '#ffffff', surface: '#ffffff', text: '#dddddd' });
    expect(corrected).toEqual(['text']);
    expect(palette.text).not.toBe('#dddddd');
  });

  it('refuses what is no color', () => {
    expect(() => paletteOf({ accent: 'red', background: '#ffffff', surface: '#ffffff', text: '#000000' })).toThrow(NotAColor);
  });

  it('cannot carry other styles in', () => {
    const style = styleOf({ light: ownLook.light, font: 'x"; } * { display: none; } a { b: "' });
    expect(style).toContain('\\"; } * { display: none; } a { b: \\"');
  });
});

describe('our styles inside the page of a product', () => {
  it('follow the box they are in, not the page', () => {
    const css = insideShadow(':root { --a: 1.5rem; }\nbody {\n  height: 100dvh;\n}\n@media (max-width: 760px) {\n  body { width: 100vw; }\n}');
    expect(css).toBe(':host { --a: 24px; }\n.eggmail {\n  height: 100cqh;\n}\n@container eggmail (max-width: 760px) {\n  .eggmail { width: 100cqw; }\n}');
  });
});
