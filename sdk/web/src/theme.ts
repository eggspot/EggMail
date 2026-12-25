export interface ThemeColors {
  accent: string;
  background: string;
  surface: string;
  text: string;
  onAccent?: string;
  muted?: string;
  border?: string;
  danger?: string;
}

export interface MailTheme {
  light: ThemeColors;
  dark?: ThemeColors;
  font?: string;
  corners?: 'none' | 'small' | 'medium' | 'large';
  density?: 'comfortable' | 'compact';
}

type Rgb = readonly [number, number, number];

const READABLE = 4.5;
const VISIBLE = 3;
const STEPS = 50;
const BLACK: Rgb = [0, 0, 0];
const WHITE: Rgb = [255, 255, 255];
const CORNERS = { none: [0, 0, 0], small: [3, 5, 7], medium: [6, 10, 14], large: [10, 16, 22] } as const;
const COMPACT = { '--control-h': '32px', '--touch-h': '40px', '--topbar-h': '48px' } as const;

export class NotAColor extends Error {
  constructor(name: string, value: string) {
    super(`The color ${name} must be written like #1a73e8, not ${value}.`);
    this.name = 'NotAColor';
  }
}

function read(name: string, value: string): Rgb {
  const parts = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(value);
  if (!parts) throw new NotAColor(name, value);
  const [, red = '', green = '', blue = ''] = parts;
  return [Number.parseInt(red, 16), Number.parseInt(green, 16), Number.parseInt(blue, 16)];
}

const written = (color: Rgb) => `#${color.map((part) => part.toString(16).padStart(2, '0')).join('')}`;

function mixed(one: Rgb, other: Rgb, percent: number): Rgb {
  const mix = (index: 0 | 1 | 2) => Math.floor((one[index] * (100 - percent) + other[index] * percent + 50) / 100);
  return [mix(0), mix(1), mix(2)];
}

function luminance([red, green, blue]: Rgb): number {
  const linear = (part: number) => {
    const share = part / 255;
    return share <= 0.04045 ? share / 12.92 : ((share + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue);
}

function contrast(one: Rgb, other: Rgb): number {
  const [first, second] = [luminance(one), luminance(other)];
  return (Math.max(first, second) + 0.05) / (Math.min(first, second) + 0.05);
}

function against(color: Rgb, grounds: Rgb[], wanted: number): Rgb {
  const isEnough = (candidate: Rgb) => grounds.every((ground) => contrast(candidate, ground) >= wanted);
  if (isEnough(color)) return color;
  const weakest = (end: Rgb) => Math.min(...grounds.map((ground) => contrast(end, ground)));
  const end = weakest(BLACK) >= weakest(WHITE) ? BLACK : WHITE;
  for (let step = 1; step <= STEPS; step += 1) {
    const candidate = mixed(color, end, Math.floor((step * 100) / STEPS));
    if (isEnough(candidate)) return candidate;
  }
  return end;
}

export interface CheckedPalette {
  palette: Record<string, string>;
  corrected: string[];
}

export function paletteOf(colors: ThemeColors): CheckedPalette {
  const corrected: string[] = [];
  const checked = (name: string, color: Rgb, grounds: Rgb[], wanted: number) => {
    const readable = against(color, grounds, wanted);
    if (written(readable) !== written(color)) corrected.push(name);
    return readable;
  };
  const optional = (name: 'onAccent' | 'muted' | 'border' | 'danger') => {
    const value = colors[name];
    return value === undefined ? undefined : read(name, value);
  };
  const [background, surface] = [read('background', colors.background), read('surface', colors.surface)];
  const grounds = [background, surface];
  const text = checked('text', read('text', colors.text), grounds, READABLE);
  const isDark = luminance(surface) < luminance(text);
  const muted = checked('muted', optional('muted') ?? mixed(text, surface, 35), grounds, READABLE);
  const accent = checked('accent', read('accent', colors.accent), grounds, VISIBLE);
  const bestOnAccent = contrast(WHITE, accent) >= contrast(BLACK, accent) ? WHITE : BLACK;
  const onAccent = checked('onAccent', optional('onAccent') ?? bestOnAccent, [accent], READABLE);
  const danger = checked('danger', optional('danger') ?? read('danger', isDark ? '#ff9d94' : '#a3231a'), grounds, READABLE);
  const soft = (color: Rgb) => mixed(surface, color, isDark ? 22 : 14);
  const onSoft = (color: Rgb) => against(color, [soft(color)], READABLE);
  const success = read('success', isDark ? '#7ee08f' : '#17692d');
  const warning = read('warning', isDark ? '#f5c75a' : '#7a4b00');
  const palette: Record<string, Rgb> = {
    background,
    surface,
    surfaceRaised: mixed(surface, text, 5),
    border: optional('border') ?? mixed(surface, text, 15),
    text,
    muted,
    accent,
    onAccent,
    accentSoft: soft(accent),
    onAccentSoft: onSoft(accent),
    selected: mixed(surface, accent, isDark ? 16 : 9),
    unread: accent,
    flag: against(warning, grounds, VISIBLE),
    danger,
    dangerSoft: soft(danger),
    onDangerSoft: onSoft(danger),
    successSoft: soft(success),
    onSuccessSoft: onSoft(success),
    warningSoft: soft(warning),
    onWarningSoft: onSoft(warning),
  };
  return { palette: Object.fromEntries(Object.entries(palette).map(([name, color]) => [name, written(color)])), corrected };
}

const VARIABLES: Record<string, string[]> = {
  background: ['--bg'],
  surface: ['--surface'],
  surfaceRaised: ['--surface-2', '--neutral-bg'],
  border: ['--border', '--border-soft'],
  text: ['--text', '--neutral-fg'],
  muted: ['--muted', '--border-strong'],
  accent: ['--accent', '--focus'],
  onAccent: ['--accent-contrast'],
  accentSoft: ['--accent-soft-bg', '--surface-3'],
  onAccentSoft: ['--accent-soft-fg', '--accent-hover'],
  selected: ['--selected-bg'],
  unread: ['--unread'],
  flag: ['--flag'],
  danger: ['--loud-bg'],
  dangerSoft: ['--bad-bg'],
  onDangerSoft: ['--bad-fg'],
  successSoft: ['--ok-bg'],
  onSuccessSoft: ['--ok-fg'],
  warningSoft: ['--warn-bg'],
  onWarningSoft: ['--warn-fg'],
};

function block(selector: string, colors: ThemeColors, scheme: string): string {
  const { palette, corrected } = paletteOf(colors);
  if (corrected.length) console.warn(`EggMail made these colors of your ${scheme} theme easier to read: ${corrected.join(', ')}.`);
  const lines = Object.entries(palette).flatMap(([name, value]) => (VARIABLES[name] ?? []).map((variable) => `${variable}:${value};`));
  return `${selector}{${lines.join('')}}`;
}

export function styleOf({ light, dark, font, corners = 'medium', density = 'comfortable' }: MailTheme): string {
  const [small, medium, large] = CORNERS[corners];
  const shape = [`--r-sm:${small}px;`, `--r-md:${medium}px;`, `--r-lg:${large}px;`];
  if (font) shape.push(`--font:${JSON.stringify(font)}, system-ui, sans-serif;`);
  if (density === 'compact') shape.push(...Object.entries(COMPACT).map(([name, value]) => `${name}:${value};`));
  const inTheDark = dark ?? light;
  return [
    `:host{${shape.join('')}}`,
    block(':host', light, 'light'),
    `@media (prefers-color-scheme: dark){${block(":host(:not([data-theme='light']))", inTheDark, 'dark')}}`,
    block(":host([data-theme='dark'])", inTheDark, 'dark'),
  ].join('\n');
}
