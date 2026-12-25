import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const NAME = 'virtual:eggmail-looks';
const RESOLVED = `\0${NAME}`;
const place = (path) => fileURLToPath(new URL(`../../../${path}`, import.meta.url));
const SHEETS = ['web-shared/styles/tokens.css', 'webmail/src/styles/webmail.css', 'webmail/src/styles/app.css'];
const FRAME = `
:host { display: block; height: 100%; min-height: 320px; font-size: 16px; color-scheme: light dark; }
.eggmail { position: relative; height: 100%; overflow: hidden; container: eggmail / size; contain: layout; }
:host(:not([data-parts~='mail'])) .app-switch-item:nth-child(1),
:host(:not([data-parts~='calendar'])) .app-switch-item:nth-child(2),
:host(:not([data-parts~='contacts'])) .app-switch-item:nth-child(3) { display: none; }
:host([data-parts='mail']) .app-switch, :host([data-parts='calendar']) .app-switch, :host([data-parts='contacts']) .app-switch { display: none; }
`;
const EDITOR = '[data-eggmail-editor]';
const OUTSIDE = `
${EDITOR} { min-height: 120px; outline: none; color: var(--text); font: 15px/1.6 var(--font); overflow-wrap: anywhere; }
${EDITOR} img { max-width: 100%; height: auto; }
${EDITOR} a { color: var(--accent); text-decoration: underline; }
${EDITOR} blockquote { margin: 0 0 12px; padding-left: 12px; border-left: 3px solid var(--border); }
${EDITOR} :is(ul, ol) { margin: 0 0 12px; padding-left: 28px; list-style: revert; }
`;

export function insideShadow(css) {
  return css
    .replaceAll(":root:not([data-theme='light'])", ":host(:not([data-theme='light']))")
    .replaceAll(":root[data-theme='dark']", ":host([data-theme='dark'])")
    .replaceAll(':root', ':host')
    .replace(/^html(?= \{)/gm, '.eggmail-page')
    .replace(/^( *)body(?= \{)/gm, '$1.eggmail')
    .replace(/@media \((min|max)-width/g, '@container eggmail ($1-width')
    .replace(/100d?vh/g, '100cqh')
    .replace(/100vw/g, '100cqw')
    .replace(/(\d*\.?\d+)rem\b/g, (_, size) => `${Number(size) * 16}px`);
}

export function looks() {
  return {
    name: 'eggmail-looks',
    resolveId: (id) => (id === NAME ? RESOLVED : undefined),
    load(id) {
      if (id !== RESOLVED) return undefined;
      const paths = SHEETS.map(place);
      const icons = place('web-shared/icons.svg');
      for (const path of [...paths, icons]) this.addWatchFile(path);
      const styles = FRAME + paths.map((path) => insideShadow(readFileSync(path, 'utf8'))).join('\n');
      const values = { styles, lightStyles: OUTSIDE, icons: readFileSync(icons, 'utf8') };
      return Object.entries(values).map(([name, value]) => `export const ${name} = ${JSON.stringify(value)};`).join('\n');
    },
  };
}
