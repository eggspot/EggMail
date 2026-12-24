import { Each, Show, classes, derived } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { useFormats, useText } from '../i18n';
import { problemText } from '../lib/errors';
import { observed } from '../lib/observable';
import type { DraftFile, OpenDraft } from '../state/openDraft';
import { IconButton, LinkButton } from './Button';
import { Icon } from './Icon';

export function Uploads({ draft }: { draft: OpenDraft }) {
  const files = observed(draft, ({ files }) => files.filter((file) => !file.contentId || file.error !== undefined));
  const hasFiles = derived(() => files().length > 0);
  return (
    <Show when={hasFiles}>
      {() => (
        <div class="uploads">
          <Each of={files} by={(file) => file.key}>
            {(file) => <Upload draft={draft} file={file} />}
          </Each>
        </div>
      )}
    </Show>
  );
}

function Upload({ draft, file }: { draft: OpenDraft; file: Live<DraftFile> }) {
  const texts = useText();
  const { composer } = texts;
  const { bytes, percent } = useFormats();
  const { key, name, size } = file();
  const progress = observed(draft, () => file().progress);
  const error = observed(draft, () => file().error);
  const isUploading = derived(() => progress() !== null);
  const hasFailed = derived(() => error() !== undefined);
  return (
    <div class={classes('upload', () => hasFailed() && 'is-failed')}>
      <Icon name={() => (hasFailed() ? 'alert' : 'file')} />
      <span class="upload-text">
        <span class="upload-name" title={name}>
          {name}
        </span>
        <span class="upload-state" title={() => (hasFailed() ? problemText(error(), texts) : undefined)}>
          {() => {
            if (!hasFailed()) return isUploading() ? composer.uploading(percent(progress() ?? 0)) : bytes(size);
            return [`${composer.uploadFailed} · `, <LinkButton onClick={() => draft.retryUpload(key)}>{texts.tryAgain}</LinkButton>];
          }}
        </span>
      </span>
      <IconButton
        isSmall
        icon="close"
        label={() => (isUploading() ? composer.cancelUpload : composer.removeFile)}
        onClick={() => draft.removeFile(key)}
      />
      <Show when={isUploading}>
        {() => <progress class="progress progress-thin" value={() => progress() ?? 0} max={1} aria-label={composer.uploadProgress} />}
      </Show>
    </div>
  );
}
