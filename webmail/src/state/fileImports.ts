import { ApiError, isAbort, isNetworkError, mail } from '../api/mail';
import type { MailImport } from '../api/types';
import { hasReason } from '../lib/errors';
import type { MailFile, ReadFiles } from '../lib/mailFiles';
import { readMailFiles } from '../lib/mailFiles';
import { Observable } from '../lib/observable';

const SMALLEST_PAUSE_MS = 2_000;
const LONGEST_PAUSE_MS = 60_000;

export interface FileImport {
  mailboxId: string;
  importId: string;
  current: { name: string; share: number } | null;
  skipped: string[];
  error: unknown;
}

interface Running extends FileImport {
  files: MailFile[];
  stop: AbortController;
}

export class FileImports extends Observable {
  running: FileImport | null = null;
  onProgress: (mailboxId: string) => void = () => undefined;
  private work: Running | null = null;

  constructor(private readonly pause: (ms: number) => Promise<void> = (ms) => new Promise((done) => setTimeout(done, ms))) {
    super();
  }

  get isSending(): boolean {
    return this.work !== null && this.work.error === undefined;
  }

  async start(mailboxId: string, chosen: File[], partBytes: number): Promise<ReadFiles['refused']> {
    const { files, refused } = await readMailFiles(chosen);
    if (files.length) {
      const name = chosen.map((file) => file.name).join(', ').slice(0, 100);
      const { id } = await mail.startFileImport(mailboxId, name);
      this.send(mailboxId, id, files, partBytes);
    }
    return refused;
  }

  async continue(mailboxId: string, started: MailImport, chosen: File[], partBytes: number): Promise<ReadFiles['refused']> {
    const { files, refused } = await readMailFiles(chosen);
    const position = files.findIndex((file) => file.name === started.upload?.file && file.size === started.upload.size);
    const left = position < 0 ? files : files.slice(position);
    if (left.length) this.send(mailboxId, started.id, left, partBytes, position < 0 ? 0 : (started.upload?.nextOffset ?? 0));
    return refused;
  }

  private send(mailboxId: string, importId: string, files: MailFile[], partBytes: number, firstOffset = 0): void {
    this.work?.stop.abort();
    this.work = { mailboxId, importId, files, current: null, skipped: [], error: undefined, stop: new AbortController() };
    void this.sendAll(this.work, partBytes, firstOffset);
  }

  private show(work: Running, change: Partial<FileImport>): void {
    Object.assign(work, change);
    if (this.work !== work) return;
    const { mailboxId, importId, current, skipped, error } = work;
    this.running = { mailboxId, importId, current, skipped, error };
    this.changed();
  }

  private async sendAll(work: Running, partBytes: number, firstOffset: number): Promise<void> {
    let offset = firstOffset;
    try {
      for (const file of work.files) {
        const isMail = await this.sendFile(work, file, partBytes, offset);
        if (!isMail) this.show(work, { skipped: [...work.skipped, file.name] });
        offset = 0;
      }
      await this.again(work, () => mail.changeImport(work.mailboxId, work.importId, 'finish'));
      this.end(work);
    } catch (error) {
      if (!isAbort(error)) this.show(work, { error, current: null });
    }
    this.onProgress(work.mailboxId);
  }

  private async sendFile(work: Running, file: MailFile, partBytes: number, firstOffset: number): Promise<boolean> {
    let offset = firstOffset;
    while (offset < file.size) {
      this.show(work, { current: { name: file.name, share: offset / file.size } });
      const content = await file.part(offset, Math.min(partBytes, file.size - offset));
      if (!content.size) return false;
      const part = { file: file.name, folder: file.folder, size: file.size, offset };
      const onProgress = (sent: number) => this.show(work, { current: { name: file.name, share: (part.offset + sent) / file.size } });
      try {
        const { signal } = work.stop;
        const send = () => mail.sendImportPart(work.mailboxId, work.importId, part, content, { signal, onProgress });
        const answer = await this.again(work, send);
        offset = answer.upload?.nextOffset ?? file.size;
      } catch (error) {
        if (hasReason(error, 'no_mail_in_file')) return false;
        if (!hasReason(error, 'wrong_offset') && !hasReason(error, 'import_changed')) throw error;
        const known = await this.again(work, () => mail.importOf(work.mailboxId, work.importId));
        const isSameFile = known.upload?.file === file.name && known.upload.size === file.size;
        offset = isSameFile ? (known.upload?.nextOffset ?? 0) : 0;
      }
      this.onProgress(work.mailboxId);
    }
    return true;
  }

  private async again<T>(work: Running, call: () => Promise<T>): Promise<T> {
    for (let pause = SMALLEST_PAUSE_MS; ; pause = Math.min(pause * 2, LONGEST_PAUSE_MS)) {
      try {
        return await call();
      } catch (error) {
        const isPassing = isNetworkError(error) || (error instanceof ApiError && [429, 502, 503, 504].includes(error.status));
        if (!isPassing || work.stop.signal.aborted) throw error;
        await this.pause(pause);
        if (work.stop.signal.aborted) throw error;
      }
    }
  }

  private end(work: Running): void {
    if (this.work !== work) return;
    this.work = null;
    this.running = work.skipped.length ? { ...work, current: null } : null;
    this.changed();
  }

  stop(importId: string): void {
    if (this.running?.importId !== importId) return;
    this.work?.stop.abort();
    this.work = null;
    this.running = null;
    this.changed();
  }
}
