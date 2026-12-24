import { useFormats, useText } from '../i18n';
import { problemText } from '../lib/errors';
import type { OpenDraft } from '../state/openDraft';
import { IconButton, LinkButton } from './Button';
import { Icon } from './Icon';

export function Uploads({ draft }: { draft: OpenDraft }) {
  const texts = useText();
  const { composer } = texts;
  const { bytes, percent } = useFormats();
  const files = draft.files.filter((file) => !file.contentId || file.error !== undefined);
  if (!files.length) return null;
  return (
    <div class="uploads">
      {files.map((file) => {
        const isUploading = file.progress !== null;
        const hasFailed = file.error !== undefined;
        const state = isUploading ? composer.uploading(percent(file.progress ?? 0)) : bytes(file.size);
        return (
          <div class={`upload${hasFailed ? ' is-failed' : ''}`} key={file.key}>
            <Icon name={hasFailed ? 'alert' : 'file'} />
            <span class="upload-text">
              <span class="upload-name" title={file.name}>
                {file.name}
              </span>
              <span class="upload-state" title={hasFailed ? problemText(file.error, texts) : undefined}>
                {hasFailed ? `${composer.uploadFailed} · ` : state}
                {hasFailed && <LinkButton onClick={() => draft.retryUpload(file.key)}>{texts.tryAgain}</LinkButton>}
              </span>
            </span>
            <IconButton
              isSmall
              icon="close"
              label={isUploading ? composer.cancelUpload : composer.removeFile}
              onClick={() => draft.removeFile(file.key)}
            />
            {isUploading && (
              <progress class="progress progress-thin" value={file.progress ?? 0} max={1} aria-label={composer.uploadProgress} />
            )}
          </div>
        );
      })}
    </div>
  );
}
