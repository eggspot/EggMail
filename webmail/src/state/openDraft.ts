import { ApiError, download, isAbort, isNetworkError, mail } from '../api/mail';
import type { Attachment, AttachmentSource, Original, OutgoingMessage, SavedDraft } from '../api/types';
import { newContentId, takeDataImages, usesImage, withContentIds, withShownImages } from '../lib/inlineImages';
import { Observable } from '../lib/observable';
import { written } from '../lib/people';
import type { Recipient } from '../lib/people';
import { withQuote } from '../lib/quote';
import { randomId } from '../lib/shapes';

const SAVE_AFTER_MS = 2_000;
const SAVE_AGAIN_AFTER_MS = 15_000;

export type SaveState = 'untouched' | 'unsaved' | 'saving' | 'saved' | 'failed';
export type RecipientField = 'to' | 'cc' | 'bcc';

export interface DraftFields {
  from: string;
  to: Recipient[];
  cc: Recipient[];
  bcc: Recipient[];
  subject: string;
}

export interface DraftFile {
  key: string;
  name: string;
  size: number;
  contentType: string;
  contentId: string | null;
  progress: number | null;
  error: unknown;
  source: AttachmentSource | null;
  content: Blob | null;
  shownAt: string | null;
}

export interface DraftStart {
  mailboxId: string;
  fields: DraftFields;
  html: string;
  quote?: string | null;
  original?: Original | null;
  draftId?: string | null;
  approvalId?: string | null;
  attachments?: { attachment: Attachment; messageId: string }[];
  isAnswer?: boolean;
  asksForReceipt?: boolean;
}

export class OpenDraft extends Observable {
  readonly key = randomId();
  readonly isAnswer: boolean;
  mailboxId: string;
  fields: DraftFields;
  quote: string | null;
  files: DraftFile[] = [];
  draftId: string | null;
  saveState: SaveState = 'untouched';
  saveError: unknown = undefined;
  savedAt: Date | null = null;
  asksForReceipt: boolean;
  readonly original: Original | null;
  readonly approvalId: string | null;
  readHtml: (() => string) | null = null;

  private html: string;
  private revision = 0;
  private savedRevision = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private saving: Promise<void> | null = null;
  private isClosed = false;
  private readonly uploads = new Map<string, { stop: AbortController; done: Promise<void> }>();

  constructor(start: DraftStart) {
    super();
    this.mailboxId = start.mailboxId;
    this.fields = start.fields;
    this.quote = start.quote ?? null;
    this.original = start.original ?? null;
    this.draftId = start.draftId ?? null;
    this.approvalId = start.approvalId ?? null;
    this.isAnswer = start.isAnswer ?? false;
    this.asksForReceipt = start.asksForReceipt ?? false;
    const { html, images } = takeDataImages(start.html);
    this.html = html;
    for (const { attachment, messageId } of start.attachments ?? []) this.keepAttachment(attachment, messageId);
    for (const image of images) this.addContent(image.file, image.name, image.contentId);
  }

  private keepAttachment(attachment: Attachment, messageId: string): void {
    const isShown = attachment.contentId !== null && usesImage(this.html + (this.quote ?? ''), attachment.contentId);
    const contentId = isShown ? attachment.contentId : null;
    this.files.push({
      key: randomId(),
      name: attachment.fileName ?? attachment.contentType,
      size: attachment.size,
      contentType: attachment.contentType,
      contentId,
      progress: null,
      error: undefined,
      source: { messageId, section: attachment.section, ...idOf(contentId) },
      content: null,
      shownAt: null,
    });
  }

  get currentHtml(): string {
    if (this.readHtml) this.html = withContentIds(this.readHtml());
    return this.html;
  }

  get isUploading(): boolean {
    return this.uploads.size > 0;
  }

  get hasUnsavedWork(): boolean {
    return this.revision > this.savedRevision;
  }

  get isWorthKeeping(): boolean {
    const { to, cc, bcc, subject } = this.fields;
    return this.revision > 0 || this.draftId !== null || to.length + cc.length + bcc.length > 0 || subject !== '';
  }

  attached(): DraftFile[] {
    return this.files.filter((file) => !file.contentId);
  }

  async inlineImage(contentId: string): Promise<Blob | null> {
    const file = this.files.find((file) => file.contentId === contentId);
    return file ? (file.content ?? this.fetchContent(file)) : null;
  }

  async shownHtml(): Promise<string> {
    const html = this.currentHtml;
    const inline = this.files.filter((file) => file.contentId && usesImage(html, file.contentId));
    await Promise.all(inline.map((file) => this.showImage(file).catch(() => undefined)));
    return withShownImages(html, (id) => this.files.find((file) => file.contentId === id)?.shownAt ?? undefined);
  }

  private async showImage(file: DraftFile): Promise<void> {
    if (file.shownAt) return;
    file.content ??= await this.fetchContent(file);
    file.shownAt = URL.createObjectURL(file.content);
  }

  private async fetchContent(file: DraftFile): Promise<Blob> {
    if (!file.source || !('section' in file.source)) throw new Error('The file is not on the server.');
    const bytes = await download(mail.attachmentAddress(this.mailboxId, file.source.messageId, file.source.section));
    return new Blob([bytes], { type: file.contentType });
  }

  touch(): void {
    this.revision += 1;
    this.saveState = this.saveState === 'saving' ? 'saving' : 'unsaved';
    clearTimeout(this.timer);
    if (!this.isClosed) this.timer = setTimeout(() => void this.save(), SAVE_AFTER_MS);
    this.changed();
  }

  setFields(fields: Partial<DraftFields>): void {
    this.fields = { ...this.fields, ...fields };
    this.touch();
  }

  askForReceipt(asks: boolean): void {
    this.asksForReceipt = asks;
    this.touch();
  }

  setQuote(quote: string | null): void {
    this.quote = quote;
    this.touch();
  }

  async mergeQuote(): Promise<string> {
    const readHtml = this.readHtml;
    this.leaveEditor();
    this.html += `<div><br></div>${this.quote ?? ''}`;
    this.quote = null;
    const shown = await this.shownHtml();
    this.readHtml = readHtml;
    this.touch();
    return shown;
  }

  addFile(file: File): DraftFile {
    return this.addContent(file, file.name, null);
  }

  addInlineImage(file: Blob, name: string): { file: DraftFile; address: string; contentId: string } {
    const contentId = newContentId();
    const added = this.addContent(file, name, contentId);
    added.shownAt = URL.createObjectURL(file);
    return { file: added, address: added.shownAt, contentId };
  }

  private addContent(content: Blob, name: string, contentId: string | null): DraftFile {
    const file: DraftFile = {
      key: randomId(),
      name: name || 'file',
      size: content.size,
      contentType: content.type || 'application/octet-stream',
      contentId,
      progress: 0,
      error: undefined,
      source: null,
      content,
      shownAt: null,
    };
    this.files = [...this.files, file];
    this.startUpload(file);
    return file;
  }

  retryUpload(key: string): void {
    const file = this.files.find((file) => file.key === key);
    if (file?.content) this.startUpload(file);
  }

  private startUpload(file: DraftFile): void {
    const stop = new AbortController();
    this.replaceFile(file.key, { progress: 0, error: undefined, source: null });
    const done = this.upload(file, stop.signal).finally(() => {
      if (this.uploads.get(file.key)?.stop === stop) this.uploads.delete(file.key);
      this.changed();
    });
    this.uploads.set(file.key, { stop, done });
    this.changed();
  }

  private async upload(file: DraftFile, signal: AbortSignal): Promise<void> {
    if (!file.content) return;
    try {
      const uploaded = await mail.addUpload(this.mailboxId, file.content, file.name, {
        contentType: file.contentType,
        signal,
        onProgress: (sent, total) => this.replaceFile(file.key, { progress: total ? sent / total : 0 }),
      });
      this.replaceFile(file.key, { progress: null, source: { uploadId: uploaded.id, ...idOf(file.contentId) } });
      this.touch();
    } catch (error) {
      if (!isAbort(error)) this.replaceFile(file.key, { progress: null, error });
    }
  }

  private replaceFile(key: string, change: Partial<DraftFile>): void {
    this.files = this.files.map((file) => (file.key === key ? Object.assign(file, change) : file));
    this.changed();
  }

  removeFile(key: string): void {
    this.uploads.get(key)?.stop.abort();
    this.files = this.files.filter((file) => file.key !== key);
    this.touch();
  }

  async moveTo(mailboxId: string, from: string): Promise<void> {
    if (mailboxId === this.mailboxId) return this.setFields({ from });
    await this.settled();
    const previous = { mailboxId: this.mailboxId, draftId: this.draftId };
    const contents = await Promise.all(this.files.map((file) => file.content ?? this.fetchContent(file)));
    this.files.forEach((file, index) => (file.content = contents[index] ?? null));
    this.mailboxId = mailboxId;
    this.draftId = null;
    for (const file of this.files) this.startUpload(file);
    this.setFields({ from });
    if (previous.draftId) await mail.remove(previous.mailboxId, { messageIds: [previous.draftId] }).catch(() => undefined);
  }

  private get wholeHtml(): string {
    return withQuote(this.currentHtml, this.quote);
  }

  private usedFiles(html: string): DraftFile[] {
    return this.files.filter((file) => !file.contentId || usesImage(html, file.contentId));
  }

  message(): OutgoingMessage {
    const { from, to, cc, bcc, subject } = this.fields;
    const html = this.wholeHtml;
    const sources = this.usedFiles(html).map((file) => file.source);
    return {
      from,
      to: to.map(written),
      cc: cc.map(written),
      bcc: bcc.map(written),
      subject,
      html,
      attachments: sources.filter((source) => source !== null),
      ...(this.original ? { original: this.original } : {}),
      ...(this.asksForReceipt ? { asksForReceipt: true } : {}),
    };
  }

  async save(): Promise<void> {
    clearTimeout(this.timer);
    while (this.saving) await this.saving;
    if (!this.hasUnsavedWork) return;
    this.saving = this.saveOnce().finally(() => (this.saving = null));
    await this.saving;
  }

  private uploadReturnedImages(): void {
    const isMissing = (file: DraftFile) => !file.source && file.error === undefined && !this.uploads.has(file.key);
    for (const file of this.usedFiles(this.wholeHtml)) if (file.content && isMissing(file)) this.startUpload(file);
  }

  private async saveOnce(): Promise<void> {
    this.uploadReturnedImages();
    const revision = this.revision;
    this.saveState = 'saving';
    this.changed();
    try {
      const message = this.message();
      const sent = this.usedFiles(message.html).filter((file) => file.source);
      const previousId = this.draftId;
      const saved = this.draftId
        ? await mail.replaceDraft(this.mailboxId, this.draftId, message)
        : await mail.createDraft(this.mailboxId, message);
      this.draftId = saved.id;
      this.takeSourcesFrom(saved, sent);
      if (previousId) this.forgetSources(previousId);
      this.savedRevision = revision;
      this.savedAt = new Date();
      this.saveError = undefined;
      this.saveState = this.hasUnsavedWork ? 'unsaved' : 'saved';
    } catch (error) {
      if (error instanceof ApiError && error.status === 404 && this.draftId) this.startNewDraft();
      this.saveState = 'failed';
      this.saveError = error;
      if (!this.isClosed) this.timer = setTimeout(() => void this.save(), SAVE_AGAIN_AFTER_MS);
    }
    this.changed();
  }

  private startNewDraft(): void {
    this.draftId = null;
    for (const file of this.files) if (file.content && !this.uploads.has(file.key)) this.startUpload(file);
  }

  private takeSourcesFrom(saved: SavedDraft, sent: DraftFile[]): void {
    const inline = new Map(saved.attachments.filter((part) => part.contentId).map((part) => [part.contentId, part]));
    const others = saved.attachments.filter((part) => !part.contentId);
    const attached = sent.filter((file) => !file.contentId);
    for (const file of sent) {
      const part = file.contentId ? inline.get(file.contentId) : others[attached.indexOf(file)];
      if (part) file.source = { messageId: saved.id, section: part.section, ...idOf(file.contentId) };
    }
  }

  private forgetSources(replacedDraftId: string): void {
    for (const file of this.files) {
      const { source } = file;
      const isReplaced = source !== null && 'messageId' in source && source.messageId === replacedDraftId;
      if (isReplaced && file.content) file.source = null;
    }
  }

  async settled(): Promise<void> {
    this.uploadReturnedImages();
    while (this.uploads.size) await Promise.all([...this.uploads.values()].map((upload) => upload.done));
    await this.save();
  }

  failedFile(): DraftFile | undefined {
    return this.files.find((file) => file.error !== undefined);
  }

  retrySaving(): void {
    if (this.saveState === 'failed' && isNetworkError(this.saveError)) void this.save();
  }

  leaveEditor(): void {
    this.html = this.currentHtml;
    this.readHtml = null;
  }

  async close(): Promise<void> {
    this.leaveEditor();
    this.isClosed = true;
    clearTimeout(this.timer);
    if (this.isWorthKeeping) await this.settled();
  }

  reopen(): void {
    this.isClosed = false;
  }

  async discard(): Promise<void> {
    this.isClosed = true;
    clearTimeout(this.timer);
    for (const upload of this.uploads.values()) upload.stop.abort();
    while (this.saving) await this.saving;
    this.savedRevision = this.revision;
    if (this.approvalId) await mail.discardApproval(this.mailboxId, this.approvalId);
    else if (this.draftId) await mail.remove(this.mailboxId, { messageIds: [this.draftId] });
    this.release();
  }

  release(): void {
    for (const file of this.files) if (file.shownAt) URL.revokeObjectURL(file.shownAt);
  }
}

function idOf(contentId: string | null): { contentId?: string } {
  return contentId ? { contentId } : {};
}
