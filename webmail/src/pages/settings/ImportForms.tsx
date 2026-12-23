import { useRef, useState } from 'preact/hooks';
import { mail } from '../../api/mail';
import type { Mailbox, MailImport } from '../../api/types';
import { Banner } from '../../components/Banner';
import { Button } from '../../components/Button';
import { DialogHead } from '../../components/DialogView';
import { Field, PasswordField } from '../../components/Field';
import { useText } from '../../i18n';
import type { Texts } from '../../i18n';
import { problemText } from '../../lib/errors';
import { useAction } from '../../lib/hooks';
import type { ReadFiles } from '../../lib/mailFiles';
import { useApp } from '../../state/app';
import { Choice } from './GeneralSettings';

const GMAIL_SERVER = 'imap.gmail.com';
const PORTS = { tls: '993', starttls: '143' };
const PICKED = '.mbox,.mbx,.eml,.zip';

type Security = keyof typeof PORTS;
type Refused = ReadFiles['refused'];

interface FormProps {
  mailbox: Mailbox;
  close: () => void;
  onStarted: () => void;
}

export function useRefusedFiles() {
  const [refused, setRefused] = useState<Refused>([]);
  return { refused, setRefused };
}

function refusalText({ name, problem }: Refused[number], { imports }: Texts): string {
  const explain = { not_mail: imports.notMail, damaged: imports.zipDamaged, empty: imports.noMailInside };
  return explain[problem](name);
}

export function RefusedFiles({ refused }: { refused: Refused }) {
  const texts = useText();
  if (!refused.length) return null;
  return (
    <Banner kind="bad">
      {refused.map((file) => (
        <div key={file.name}>{refusalText(file, texts)}</div>
      ))}
    </Banner>
  );
}

export function FilePicker({ text, isBusy, onPick }: { text: string; isBusy?: boolean; onPick: (files: File[]) => void }) {
  const { imports } = useText();
  const picker = useRef<HTMLInputElement>(null);
  const [isDropping, setIsDropping] = useState(false);
  return (
    <>
      <p>{text}</p>
      <div
        class={`drop-area${isDropping ? ' is-dropping' : ''}`}
        onDragOver={(event) => {
          event.preventDefault();
          setIsDropping(true);
        }}
        onDragLeave={() => setIsDropping(false)}
        onDrop={(event) => {
          event.preventDefault();
          setIsDropping(false);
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

export function FilesForm({ mailbox, partBytes, close, onStarted }: FormProps & { partBytes: number }) {
  const { fileImports, toasts } = useApp();
  const texts = useText();
  const { imports } = texts;
  const { refused, setRefused } = useRefusedFiles();
  const start = useAction(async (files: File[]) => {
    const notTaken = await fileImports.start(mailbox.id, files, partBytes);
    setRefused(notTaken);
    if (!fileImports.isSending) return;
    if (notTaken.length) toasts.show(notTaken.map((file) => refusalText(file, texts)).join(' '));
    onStarted();
  });
  return (
    <>
      <DialogHead title={imports.filesTitle} onClose={close} />
      {!!start.error && <Banner kind="bad">{problemText(start.error, texts)}</Banner>}
      <RefusedFiles refused={refused} />
      <FilePicker text={imports.filesText} isBusy={start.isBusy} onPick={(files) => void start.run(files)} />
    </>
  );
}

export function AccountForm({ mailbox, isGmail, close, onStarted }: FormProps & { isGmail: boolean }) {
  const texts = useText();
  const { imports } = texts;
  const [userName, setUserName] = useState('');
  const [password, setPassword] = useState('');
  const [host, setHost] = useState(isGmail ? GMAIL_SERVER : '');
  const [security, setSecurity] = useState<Security>('tls');
  const [port, setPort] = useState(PORTS.tls);
  const start = useAction(async () => {
    const account = { host: host.trim(), port: Number(port), security, userName: userName.trim(), password };
    await mail.startImapImport(mailbox.id, account);
    onStarted();
  });
  const isComplete = !!userName.trim() && !!password && !!host.trim() && Number(port) > 0;
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (isComplete) void start.run();
      }}
    >
      <DialogHead title={isGmail ? imports.gmailTitle : imports.imapTitle} onClose={close} />
      <p>{isGmail ? imports.gmailText : imports.imapText}</p>
      {!!start.error && <Banner kind="bad">{problemText(start.error, texts)}</Banner>}
      <Field
        label={imports.address}
        inputMode="email"
        autocomplete="off"
        autocapitalize="none"
        spellcheck={false}
        autofocus
        value={userName}
        onChangeText={setUserName}
      />
      <PasswordField
        label={isGmail ? imports.appPassword : texts.signIn.password}
        autocomplete="off"
        value={password}
        onChangeText={setPassword}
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
            onChangeText={setHost}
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
                setSecurity(chosen);
                if (port === PORTS[security]) setPort(PORTS[chosen]);
              }}
            />
            <Field label={imports.port} type="number" min={1} max={65535} value={port} onChangeText={setPort} />
          </div>
        </>
      )}
      {isGmail && <p class="hint">{imports.gmailFile}</p>}
      {start.isBusy && (
        <p class="hint" role="status">
          {imports.connecting}
        </p>
      )}
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" disabled={!isComplete} isBusy={start.isBusy}>
          {imports.begin}
        </Button>
      </div>
    </form>
  );
}

export function PasswordAgainForm({ mailbox, started, close, onStarted }: FormProps & { started: MailImport }) {
  const texts = useText();
  const { imports } = texts;
  const [password, setPassword] = useState('');
  const start = useAction(async () => {
    await mail.runImportAgain(mailbox.id, started.id, password);
    onStarted();
  });
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (password) void start.run();
      }}
    >
      <DialogHead title={imports.runAgain} onClose={close} />
      <p>{imports.passwordAgain}</p>
      <PasswordField
        label={started.name}
        autocomplete="off"
        autofocus
        value={password}
        problem={start.error ? problemText(start.error, texts) : undefined}
        onChangeText={setPassword}
      />
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button kind="primary" type="submit" disabled={!password} isBusy={start.isBusy}>
          {imports.begin}
        </Button>
      </div>
    </form>
  );
}
