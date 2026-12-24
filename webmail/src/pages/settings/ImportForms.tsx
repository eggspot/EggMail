import { action, classes, createRef, state } from 'eggmail-ui';
import type { Live, May } from 'eggmail-ui';
import { mail } from '../../api/mail';
import type { MailImport } from '../../api/types';
import { Banner, ProblemBanner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { DialogHead } from '../../components/DialogView';
import { Field, PasswordField } from '../../components/Field';
import { useText } from '../../i18n';
import type { Texts } from '../../i18n';
import { problemText } from '../../lib/errors';
import type { ReadFiles } from '../../lib/mailFiles';
import { useApp } from '../../state/app';
import { Choice } from './GeneralSettings';

const GMAIL_SERVER = 'imap.gmail.com';
const PORTS = { tls: '993', starttls: '143' };
const PICKED = '.mbox,.mbx,.eml,.zip';

type Security = keyof typeof PORTS;
export type Refused = ReadFiles['refused'];

interface FormProps {
  mailboxId: string;
  close: () => void;
  onStarted: () => void;
}

function refusalText({ name, problem }: Refused[number], { imports }: Texts): string {
  const explain = { not_mail: imports.notMail, damaged: imports.zipDamaged, empty: imports.noMailInside };
  return explain[problem](name);
}

export function RefusedFiles({ refused }: { refused: Live<Refused> }) {
  const texts = useText();
  return () =>
    refused().length > 0 && (
      <Banner kind="bad">
        {refused().map((file) => (
          <div>{refusalText(file, texts)}</div>
        ))}
      </Banner>
    );
}

export function FilePicker({ text, isBusy, onPick }: { text: string; isBusy?: May<boolean>; onPick: (files: File[]) => void }) {
  const { imports } = useText();
  const picker = createRef<HTMLInputElement>();
  const isDropping = state(false);
  return (
    <>
      <p>{text}</p>
      <div
        class={classes('drop-area', () => isDropping() && 'is-dropping')}
        onDragOver={(event) => {
          event.preventDefault();
          isDropping.set(true);
        }}
        onDragLeave={() => isDropping.set(false)}
        onDrop={(event) => {
          event.preventDefault();
          isDropping.set(false);
          const files = [...(event.dataTransfer?.files ?? [])];
          if (files.length) onPick(files);
        }}
      >
        <Button kind="primary" icon="upload" isBusy={isBusy} onClick={() => picker.current?.click()}>
          {imports.chooseFiles}
        </Button>
        <span class="only-desktop">{imports.dropFiles}</span>
        <input
          ref={picker}
          type="file"
          accept={PICKED}
          multiple
          hidden
          aria-label={imports.chooseFiles}
          onChange={(event) => {
            const files = [...(event.currentTarget.files ?? [])];
            event.currentTarget.value = '';
            if (files.length) onPick(files);
          }}
        />
      </div>
    </>
  );
}

export function FilesForm({ mailboxId, partBytes, close, onStarted }: FormProps & { partBytes: number }) {
  const { fileImports, toasts } = useApp();
  const texts = useText();
  const { imports } = texts;
  const refused = state<Refused>([]);
  const start = action(async (files: File[]) => {
    const notTaken = await fileImports.start(mailboxId, files, partBytes);
    refused.set(notTaken);
    if (!fileImports.isSending) return;
    if (notTaken.length) toasts.show(notTaken.map((file) => refusalText(file, texts)).join(' '));
    onStarted();
  });
  return (
    <>
      <DialogHead title={imports.filesTitle} onClose={close} />
      <ProblemBanner error={start.error} />
      <RefusedFiles refused={refused} />
      <FilePicker text={imports.filesText} isBusy={start.isBusy} onPick={(files) => void start.run(files)} />
    </>
  );
}

export function AccountForm({ mailboxId, isGmail, close, onStarted }: FormProps & { isGmail: boolean }) {
  const texts = useText();
  const { imports } = texts;
  const userName = state('');
  const password = state('');
  const host = state(isGmail ? GMAIL_SERVER : '');
  const security = state<Security>('tls');
  const port = state(PORTS.tls);
  const account = () => ({
    host: host().trim(),
    port: Number(port()),
    security: security(),
    userName: userName().trim(),
    password: password(),
  });
  const start = action(async () => {
    await mail.startImapImport(mailboxId, account());
    onStarted();
  });
  const isComplete = () => {
    const typed = account();
    return !!typed.userName && !!typed.password && !!typed.host && typed.port > 0;
  };
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (isComplete()) void start.run();
      }}
    >
      <DialogHead title={isGmail ? imports.gmailTitle : imports.imapTitle} onClose={close} />
      <p>{isGmail ? imports.gmailText : imports.imapText}</p>
      <ProblemBanner error={start.error} />
      <Field
        label={imports.address}
        inputMode="email"
        autocomplete="off"
        autocapitalize="none"
        spellcheck={false}
        autofocus
        value={userName}
        onChangeText={userName.set}
      />
      <PasswordField
        label={isGmail ? imports.appPassword : texts.signIn.password}
        autocomplete="off"
        value={password}
        onChangeText={password.set}
      />
      {!isGmail && (
        <>
          <Field
            label={imports.server}
            autocomplete="off"
            autocapitalize="none"
            spellcheck={false}
            placeholder="imap.example.com"
            value={host}
            onChangeText={host.set}
          />
          <div class="settings-controls">
            <Choice<Security>
              label={imports.security}
              value={security}
              options={[
                ['tls', imports.tls],
                ['starttls', imports.startTls],
              ]}
              onChoose={(chosen) => {
                if (port() === PORTS[security()]) port.set(PORTS[chosen]);
                security.set(chosen);
              }}
            />
            <Field label={imports.port} type="number" min={1} max={65535} value={port} onChangeText={port.set} />
          </div>
        </>
      )}
      {isGmail && <p class="hint">{imports.gmailFile}</p>}
      {() =>
        start.isBusy() && (
          <p class="hint" role="status">
            {imports.connecting}
          </p>
        )
      }
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" disabled={() => !isComplete()} isBusy={start.isBusy}>
          {imports.begin}
        </Button>
      </div>
    </form>
  );
}

export function PasswordAgainForm({ mailboxId, started, close, onStarted }: FormProps & { started: MailImport }) {
  const texts = useText();
  const { imports } = texts;
  const password = state('');
  const start = action(async () => {
    await mail.runImportAgain(mailboxId, started.id, password());
    onStarted();
  });
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (password()) void start.run();
      }}
    >
      <DialogHead title={imports.runAgain} onClose={close} />
      <p>{imports.passwordAgain}</p>
      <PasswordField
        label={started.name}
        autocomplete="off"
        autofocus
        value={password}
        problem={() => (start.error() ? problemText(start.error(), texts) : undefined)}
        onChangeText={password.set}
      />
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" disabled={() => !password()} isBusy={start.isBusy}>
          {imports.begin}
        </Button>
      </div>
    </form>
  );
}
