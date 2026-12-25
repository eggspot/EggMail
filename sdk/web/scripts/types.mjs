import { readFileSync, writeFileSync } from 'node:fs';

const read = (name) => readFileSync(new URL(`../src/${name}`, import.meta.url), 'utf8');
const themes = [...read('theme.ts').matchAll(/^export interface (?:ThemeColors|MailTheme) \{[\s\S]*?^\}/gm)].map(([text]) => text);
const entry = read('eggmail.ts');
const shapes = [...entry.matchAll(/^export (?:interface \w+ \{[\s\S]*?^\}|type \w+ =[\s\S]*?;$)/gm)].map(([text]) => text);
const signature = /^export function mountMail\((.*)\): MountedMail/m.exec(entry);
if (themes.length !== 2 || shapes.length < 6 || !signature) throw new Error('The public types of the package were not found.');
const text = [...themes, ...shapes, `export function mountMail(${signature[1]}): MountedMail;`].join('\n\n');
writeFileSync(new URL('../dist/eggmail.d.ts', import.meta.url), `${text.replaceAll('language?: Language', "language?: 'en' | 'vi'")}\n`);
