import { zipEntries } from './zip';
import type { ZipEntry } from './zip';

export interface MailFile {
  name: string;
  folder: string | undefined;
  size: number;
  part: (offset: number, length: number) => Promise<Blob>;
}

export type FileProblem = 'not_mail' | 'damaged' | 'empty';

export interface ReadFiles {
  files: MailFile[];
  refused: { name: string; problem: FileProblem }[];
}

const MAIL_FILE = /\.(?:mbox|mbx|eml)$/i;
const SINGLE_MESSAGE = /\.eml$/i;
const ARCHIVE = /\.zip$/i;

export class StreamedParts {
  private reader: ReadableStreamDefaultReader<Uint8Array> | null = null;
  private kept: Uint8Array[] = [];
  private keptFrom = 0;
  private position = 0;

  constructor(private readonly open: () => Promise<ReadableStream<Uint8Array>>) {}

  async part(offset: number, length: number): Promise<Blob> {
    if (!this.reader || offset < this.keptFrom) await this.restart();
    while (this.position < offset + length) {
      const { done, value } = await (this.reader as ReadableStreamDefaultReader<Uint8Array>).read();
      if (done) break;
      this.kept.push(value);
      this.position += value.length;
      this.forgetBefore(offset);
    }
    this.forgetBefore(offset);
    return new Blob(this.kept as BlobPart[]).slice(offset - this.keptFrom, offset - this.keptFrom + length);
  }

  private async restart(): Promise<void> {
    await this.reader?.cancel().catch(() => undefined);
    this.reader = (await this.open()).getReader();
    this.kept = [];
    this.keptFrom = 0;
    this.position = 0;
  }

  private forgetBefore(offset: number): void {
    let first = this.kept[0];
    while (first && this.keptFrom + first.length <= offset) {
      this.keptFrom += first.length;
      this.kept.shift();
      first = this.kept[0];
    }
  }
}

function fileInArchive(entry: ZipEntry): MailFile {
  const steps = entry.path.split('/').filter(Boolean);
  const name = steps.at(-1) ?? entry.path;
  const parts = new StreamedParts(entry.open);
  return {
    name,
    folder: SINGLE_MESSAGE.test(name) ? steps.at(-2) : undefined,
    size: entry.size,
    part: (offset, length) => parts.part(offset, length),
  };
}

export async function readMailFiles(chosen: File[]): Promise<ReadFiles> {
  const read: ReadFiles = { files: [], refused: [] };
  for (const file of chosen) {
    if (ARCHIVE.test(file.name)) {
      const entries = await zipEntries(file).catch(() => null);
      const inside = entries?.filter((entry) => MAIL_FILE.test(entry.path) && entry.size > 0) ?? [];
      if (!entries) read.refused.push({ name: file.name, problem: 'damaged' });
      else if (!inside.length) read.refused.push({ name: file.name, problem: 'empty' });
      read.files.push(...inside.map(fileInArchive));
    } else if (!MAIL_FILE.test(file.name)) {
      read.refused.push({ name: file.name, problem: 'not_mail' });
    } else if (!file.size) {
      read.refused.push({ name: file.name, problem: 'empty' });
    } else {
      const part = async (offset: number, length: number) => file.slice(offset, offset + length);
      read.files.push({ name: file.name, folder: undefined, size: file.size, part });
    }
  }
  return read;
}
