export interface ListedPerson {
  line: number;
  text: string;
  name: string;
  address: string;
  problem?: string;
}

const ADDRESS = /^[^\s@<>"]+@[^\s@<>"]+\.[^\s@<>"]+$/;
const NAMED_ADDRESS = /^(.*)<([^<>]*)>$/;
const LONGEST_NAME = 200;
export const MOST_PEOPLE = 500;

function cellsOf(line: string): string[] {
  const separator = ['\t', ';', ','].find((each) => line.includes(each)) ?? ',';
  const cells = [''];
  let isQuoted = false;
  for (const letter of line) {
    if (letter === '"') isQuoted = !isQuoted;
    else if (letter === separator && !isQuoted) cells.push('');
    else cells[cells.length - 1] += letter;
  }
  return cells.map((cell) => cell.trim());
}

function personIn(cells: string[]): { name: string; address: string } | undefined {
  const at = cells.findIndex((cell) => cell.includes('@'));
  if (at < 0) return undefined;
  const before = cells.slice(0, at).filter(Boolean).join(' ');
  const [, inside = '', address = cells[at]] = NAMED_ADDRESS.exec(cells[at]) ?? [];
  const name = [before, inside.trim()].filter(Boolean).join(' ') || (cells[at + 1] ?? '');
  return { name, address: address.trim().toLowerCase() };
}

export function peopleIn(text: string): ListedPerson[] {
  const lines = text.replace(/^\uFEFF/, '').split(/\r\n|\r|\n/);
  const filled = lines.map((line, index) => ({ line: index + 1, text: line })).filter(({ text }) => text.replace(/[\s,;"]/g, ''));
  const seen = new Set<string>();
  return filled.flatMap(({ line, text }, index): ListedPerson[] => {
    const cells = cellsOf(text);
    const found = personIn(cells);
    if (!found) {
      const isHeading = index === 0 && cells.length > 1;
      return isHeading ? [] : [{ line, text, name: '', address: '', problem: 'There is no address in this line.' }];
    }
    const { name, address } = found;
    const person = { line, text, name, address };
    if (!ADDRESS.test(address)) return [{ ...person, problem: `“${address}” is not an address.` }];
    if (name.length > LONGEST_NAME) return [{ ...person, problem: `The name is longer than ${LONGEST_NAME} characters.` }];
    if (seen.has(address)) return [{ ...person, problem: `${address} is in the list twice.` }];
    seen.add(address);
    return [person];
  });
}

const quoted = (text: string) => `"${text.replace(/"/g, '""')}"`;
const harmless = (text: string) => (/^[=+\-@\t]/.test(text) ? `'${text}` : text);

export function passwordFile(people: { name: string; userName: string; password: string }[]): string {
  const rows = people.map(({ name, userName, password }) => [harmless(name), harmless(userName), password].map(quoted).join(','));
  return `\uFEFF${['Name,Sign-in name,First password', ...rows].join('\r\n')}\r\n`;
}
