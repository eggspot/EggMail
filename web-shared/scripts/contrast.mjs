export function tokensOf(css, start) {
  const found = start.exec(css);
  if (!found) throw new Error(`There is no block ${start}.`);
  const from = css.indexOf('{', found.index) + 1;
  let depth = 1;
  let end = from;
  for (; depth && end < css.length; end += 1) {
    if (css[end] === '{') depth += 1;
    if (css[end] === '}') depth -= 1;
  }
  const declarations = css.slice(from, end - 1).matchAll(/(--[a-z0-9-]+):\s*([^;]+);/g);
  return Object.fromEntries([...declarations].map(([, name, value]) => [name, value.trim()]));
}

function luminance(hex) {
  const value = Number.parseInt(hex.slice(1), 16);
  const [red, green, blue] = [value >> 16, value >> 8, value].map((shifted) => {
    const share = (shifted & 255) / 255;
    return share <= 0.03928 ? share / 12.92 : ((share + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * red + 0.7152 * green + 0.0722 * blue;
}

export function contrastOf(first, second) {
  const [lighter, darker] = [luminance(first), luminance(second)].sort((a, b) => b - a);
  return (lighter + 0.05) / (darker + 0.05);
}

export function themesOf(css) {
  const light = tokensOf(css, /^:root\s*\{/m);
  const systemDark = tokensOf(css, /:root:not\(\[data-theme='light'\]\)\s*\{/);
  const chosenDark = tokensOf(css, /:root\[data-theme='dark'\]\s*\{/);
  return { light, systemDark, chosenDark };
}
