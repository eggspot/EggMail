type Fields = Record<string, unknown>;

function isPlain(value: unknown): value is Fields {
  if (typeof value !== 'object' || value === null) return false;
  const kind = Object.getPrototypeOf(value) as unknown;
  return kind === Object.prototype || kind === null;
}

const nameOf = (item: unknown) => (isPlain(item) ? (item.id ?? item.key ?? item.name) : undefined);

function keptList(before: unknown[], after: unknown[]): unknown[] {
  const named = new Map(before.map((item) => [nameOf(item), item]));
  const list = after.map((item, index) => {
    const name = nameOf(item);
    return kept(name === undefined ? before[index] : named.get(name), item);
  });
  return list.length === before.length && list.every((item, index) => item === before[index]) ? before : list;
}

function keptFields(before: Fields, after: Fields): Fields {
  const names = Object.keys(after);
  const fields = Object.fromEntries(names.map((name) => [name, kept(before[name], after[name])]));
  const isSame = names.length === Object.keys(before).length && names.every((name) => name in before && fields[name] === before[name]);
  return isSame ? before : fields;
}

export function kept<T>(before: unknown, after: T): T {
  if (Array.isArray(before) && Array.isArray(after)) return keptList(before, after) as T;
  if (isPlain(before) && isPlain(after)) return keptFields(before, after) as T;
  return after;
}
