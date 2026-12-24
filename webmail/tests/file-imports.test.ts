import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiError, mail } from '../src/api/mail';
import type { MailImport } from '../src/api/types';
import { FileImports } from '../src/state/fileImports';

afterEach(() => vi.restoreAllMocks());

const started = { id: 'import' } as MailImport;

describe('sending mail files', () => {
  it('is over when the last file was sent, although one was left out', async () => {
    const noMail = new ApiError({ status: 400, code: 'invalid_request', reason: 'no_mail_in_file' });
    vi.spyOn(mail, 'startFileImport').mockResolvedValue(started);
    vi.spyOn(mail, 'changeImport').mockResolvedValue(started);
    vi.spyOn(mail, 'sendImportPart').mockRejectedValueOnce(noMail).mockResolvedValue(started);
    const imports = new FileImports();
    await imports.start('box', [new File(['x'], 'notes.eml'), new File(['From: a@example.com'], 'letter.eml')], 1_000);
    expect(imports.isSending).toBe(true);
    await vi.waitFor(() => expect(imports.isSending).toBe(false));
    expect(imports.running?.skipped).toEqual(['notes.eml']);
  });
});
