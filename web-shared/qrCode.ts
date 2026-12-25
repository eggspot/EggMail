type Grid = (boolean | null)[][];

interface Version {
  number: number;
  blocks: number[];
  checkBytes: number;
}

const VERSIONS: Version[] = [
  { number: 1, blocks: [16], checkBytes: 10 },
  { number: 2, blocks: [28], checkBytes: 16 },
  { number: 3, blocks: [44], checkBytes: 26 },
  { number: 4, blocks: [32, 32], checkBytes: 18 },
  { number: 5, blocks: [43, 43], checkBytes: 24 },
  { number: 6, blocks: [27, 27, 27, 27], checkBytes: 16 },
  { number: 7, blocks: [31, 31, 31, 31], checkBytes: 18 },
  { number: 8, blocks: [38, 38, 39, 39], checkBytes: 22 },
  { number: 9, blocks: [36, 36, 36, 37, 37], checkBytes: 22 },
  { number: 10, blocks: [43, 43, 43, 43, 44], checkBytes: 26 },
  { number: 11, blocks: [50, 51, 51, 51, 51], checkBytes: 30 },
  { number: 12, blocks: [36, 36, 36, 36, 36, 36, 37, 37], checkBytes: 22 },
  { number: 13, blocks: [37, 37, 37, 37, 37, 37, 37, 37, 38], checkBytes: 22 },
  { number: 14, blocks: [40, 40, 40, 40, 41, 41, 41, 41, 41], checkBytes: 24 },
];
const ALIGNMENT: number[][] = [
  [],
  [6, 18],
  [6, 22],
  [6, 26],
  [6, 30],
  [6, 34],
  [6, 22, 38],
  [6, 24, 42],
  [6, 26, 46],
  [6, 28, 50],
  [6, 30, 54],
  [6, 32, 58],
  [6, 34, 62],
  [6, 26, 46, 66],
];
const BYTE_MODE = 0b0100;
const PADDING = [0xec, 0x11];
const FIELD_POLYNOMIAL = 0x11d;
const FORMAT_POLYNOMIAL = 0b10100110111;
const FORMAT_MASK = 0b101010000010010;
const VERSION_POLYNOMIAL = 0b1111100100101;

const exponents: number[] = [];
const logarithms: number[] = [];
for (let power = 0, value = 1; power < 255; power += 1) {
  exponents[power] = value;
  logarithms[value] = power;
  value = value & 0x80 ? (value << 1) ^ FIELD_POLYNOMIAL : value << 1;
}

const times = (a: number, b: number) =>
  a === 0 || b === 0 ? 0 : (exponents[((logarithms[a] ?? 0) + (logarithms[b] ?? 0)) % 255] ?? 0);

function checkBytesOf(data: number[], count: number): number[] {
  let generator = [1];
  for (let power = 0; power < count; power += 1) {
    const next = new Array<number>(generator.length + 1).fill(0);
    generator.forEach((factor, index) => {
      next[index] = (next[index] ?? 0) ^ factor;
      next[index + 1] = (next[index + 1] ?? 0) ^ times(factor, exponents[power] ?? 0);
    });
    generator = next;
  }
  const rest = [...data, ...new Array<number>(count).fill(0)];
  for (let index = 0; index < data.length; index += 1) {
    const factor = rest[index] ?? 0;
    generator.forEach((value, offset) => {
      rest[index + offset] = (rest[index + offset] ?? 0) ^ times(value, factor);
    });
  }
  return rest.slice(data.length);
}

const total = (numbers: number[]) => numbers.reduce((sum, number) => sum + number, 0);

function bytesFor(text: Uint8Array, version: Version): number[] {
  const room = total(version.blocks);
  const bits: number[] = [];
  const push = (value: number, length: number) => {
    for (let bit = length - 1; bit >= 0; bit -= 1) bits.push((value >> bit) & 1);
  };
  push(BYTE_MODE, 4);
  push(text.length, version.number < 10 ? 8 : 16);
  text.forEach((byte) => push(byte, 8));
  push(0, Math.min(4, room * 8 - bits.length));
  while (bits.length % 8) bits.push(0);
  const bytes: number[] = [];
  for (let start = 0; start < bits.length; start += 8) {
    bytes.push(bits.slice(start, start + 8).reduce((byte, bit) => (byte << 1) | bit, 0));
  }
  for (let index = 0; bytes.length < room; index += 1) bytes.push(PADDING[index % 2] ?? 0);
  return bytes;
}

function interleaved(bytes: number[], version: Version): number[] {
  let start = 0;
  const blocks = version.blocks.map((length) => {
    const block = bytes.slice(start, start + length);
    start += length;
    return block;
  });
  const checks = blocks.map((block) => checkBytesOf(block, version.checkBytes));
  const mixed: number[] = [];
  const mix = (parts: number[][]) => {
    const longest = Math.max(...parts.map((part) => part.length));
    for (let index = 0; index < longest; index += 1) {
      for (const part of parts) if (index < part.length) mixed.push(part[index] ?? 0);
    }
  };
  mix(blocks);
  mix(checks);
  return mixed;
}

function set(grid: Grid, row: number, column: number, isDark: boolean): void {
  const cells = grid[row];
  if (cells && column >= 0 && column < cells.length) cells[column] = isDark;
}

function drawPatterns(grid: Grid, version: Version): void {
  const size = grid.length;
  for (const [top, left] of [[0, 0], [0, size - 7], [size - 7, 0]] as const) {
    for (let row = -1; row <= 7; row += 1) {
      for (let column = -1; column <= 7; column += 1) {
        const isInside = row >= 0 && row <= 6 && column >= 0 && column <= 6;
        const distance = Math.max(Math.abs(row - 3), Math.abs(column - 3));
        set(grid, top + row, left + column, isInside && distance !== 2);
      }
    }
  }
  for (let index = 8; index < size - 8; index += 1) {
    set(grid, 6, index, index % 2 === 0);
    set(grid, index, 6, index % 2 === 0);
  }
  const places = ALIGNMENT[version.number - 1] ?? [];
  const last = size - 7;
  for (const row of places) {
    for (const column of places) {
      const isCorner = (row === 6 && (column === 6 || column === last)) || (row === last && column === 6);
      if (isCorner) continue;
      for (let down = -2; down <= 2; down += 1) {
        for (let right = -2; right <= 2; right += 1) {
          set(grid, row + down, column + right, Math.max(Math.abs(down), Math.abs(right)) !== 1);
        }
      }
    }
  }
  set(grid, size - 8, 8, true);
}

function remainder(value: number, polynomial: number): number {
  const length = polynomial.toString(2).length;
  let rest = value << (length - 1);
  while (rest.toString(2).length >= length && rest) {
    rest ^= polynomial << (rest.toString(2).length - length);
  }
  return rest;
}

function drawFormat(grid: Grid, mask: number): void {
  const size = grid.length;
  const bits = ((mask << 10) | remainder(mask, FORMAT_POLYNOMIAL)) ^ FORMAT_MASK;
  for (let index = 0; index < 15; index += 1) {
    const isDark = ((bits >> index) & 1) === 1;
    const near = index < 6 ? index : index < 8 ? index + 1 : size - 15 + index;
    set(grid, near, 8, isDark);
    const far = index < 8 ? size - 1 - index : index < 9 ? 7 : 14 - index;
    set(grid, 8, far, isDark);
  }
}

function drawVersion(grid: Grid, version: number): void {
  if (version < 7) return;
  const bits = (version << 12) | remainder(version, VERSION_POLYNOMIAL);
  for (let index = 0; index < 18; index += 1) {
    const isDark = ((bits >> index) & 1) === 1;
    const [long, short] = [Math.floor(index / 3), (index % 3) + grid.length - 11];
    set(grid, long, short, isDark);
    set(grid, short, long, isDark);
  }
}

const MASKS: ((row: number, column: number) => boolean)[] = [
  (row, column) => (row + column) % 2 === 0,
  (row) => row % 2 === 0,
  (_row, column) => column % 3 === 0,
  (row, column) => (row + column) % 3 === 0,
  (row, column) => (Math.floor(row / 2) + Math.floor(column / 3)) % 2 === 0,
  (row, column) => ((row * column) % 2) + ((row * column) % 3) === 0,
  (row, column) => (((row * column) % 2) + ((row * column) % 3)) % 2 === 0,
  (row, column) => (((row + column) % 2) + ((row * column) % 3)) % 2 === 0,
];

function drawData(grid: Grid, bytes: number[], mask: (row: number, column: number) => boolean): void {
  const size = grid.length;
  let bit = 0;
  let isUpward = true;
  for (let right = size - 1; right > 0; right -= 2) {
    if (right === 6) right -= 1;
    for (let step = 0; step < size; step += 1) {
      const row = isUpward ? size - 1 - step : step;
      for (const column of [right, right - 1]) {
        if (grid[row]?.[column] !== null) continue;
        const value = ((bytes[bit >> 3] ?? 0) >> (7 - (bit & 7))) & 1;
        set(grid, row, column, (value === 1) !== mask(row, column));
        bit += 1;
      }
    }
    isUpward = !isUpward;
  }
}

function penaltyOf(cells: boolean[][]): number {
  const size = cells.length;
  const at = (row: number, column: number) => cells[row]?.[column] === true;
  let penalty = 0;
  let dark = 0;
  const lines: string[] = [];
  for (let first = 0; first < size; first += 1) {
    let [across, down] = ['', ''];
    for (let second = 0; second < size; second += 1) {
      across += at(first, second) ? '1' : '0';
      down += at(second, first) ? '1' : '0';
      if (at(first, second)) dark += 1;
      const corner = at(first, second);
      const isBlock = first + 1 < size && second + 1 < size
        && corner === at(first, second + 1) && corner === at(first + 1, second) && corner === at(first + 1, second + 1);
      if (isBlock) penalty += 3;
    }
    lines.push(across, down);
  }
  for (const line of lines) {
    for (const run of line.match(/0{5,}|1{5,}/g) ?? []) penalty += run.length - 2;
    for (const pattern of ['10111010000', '00001011101']) {
      for (let from = line.indexOf(pattern); from >= 0; from = line.indexOf(pattern, from + 1)) penalty += 40;
    }
  }
  return penalty + Math.floor(Math.abs((dark * 100) / (size * size) - 50) / 5) * 10;
}

export function qrCode(text: string): boolean[][] | null {
  const bytes = new TextEncoder().encode(text);
  const version = VERSIONS.find(({ number, blocks }) => bytes.length + (number < 10 ? 2 : 3) <= total(blocks));
  if (!version) return null;
  const size = version.number * 4 + 17;
  const data = interleaved(bytesFor(bytes, version), version);
  const drawings = MASKS.map((mask, index) => {
    const grid: Grid = Array.from({ length: size }, () => new Array<boolean | null>(size).fill(null));
    drawPatterns(grid, version);
    drawFormat(grid, index);
    drawVersion(grid, version.number);
    drawData(grid, data, mask);
    return grid.map((row) => row.map((cell) => cell === true));
  });
  const [first, ...others] = drawings;
  if (!first) return null;
  let best = { cells: first, penalty: penaltyOf(first) };
  for (const cells of others) {
    const penalty = penaltyOf(cells);
    if (penalty < best.penalty) best = { cells, penalty };
  }
  return best.cells;
}

const MARGIN = 4;

export function qrCodePath(text: string): { path: string; size: number } | null {
  const cells = qrCode(text);
  if (!cells) return null;
  const parts: string[] = [];
  cells.forEach((row, y) =>
    row.forEach((isDark, x) => {
      if (isDark) parts.push(`M${x + MARGIN} ${y + MARGIN}h1v1h-1z`);
    }),
  );
  return { path: parts.join(''), size: cells.length + 2 * MARGIN };
}
