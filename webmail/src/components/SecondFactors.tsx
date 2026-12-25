import { Each, Show, action, derived, loaded, state } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { account } from '../../../web-shared/account';
import type { AddedSecondFactor, SecondFactor, SecondFactors as Known } from '../../../web-shared/account';
import { hasPasskeys, makePasskey } from '../../../web-shared/passkeys';
import { ApiError } from '../api/mail';
import { useFormats, useText } from '../i18n';
import { useApp } from '../state/app';
import { Banner } from './Banner';
import { Button } from './Button';
import { CopyButton, Secret } from './CopyButton';
import { DialogHead } from './DialogView';
import { Field, PasswordField } from './Field';
import { Icon } from './Icon';
import { QrCode } from './QrCode';
import { passkeyProblem } from './SecondStep';
import { WhenLoaded } from './WhenLoaded';

const FEW_CODES = 3;
const FACTOR_NAME_LENGTH = 100;

const fieldProblem = (error: unknown, field: string) =>
  error instanceof ApiError ? error.fieldErrors.find((each) => each.field === field)?.message : undefined;

interface QuestionProps {
  title: string;
  confirm: string;
  isDanger?: boolean;
  needsPassword: boolean;
  isReady?: Live<boolean>;
  problems?: string[];
  act: (password?: string) => Promise<void>;
  close: () => void;
  children: (problemOf: (field: string) => string | undefined) => Child;
}

function PasswordQuestion(props: QuestionProps) {
  const { title, confirm, isDanger, needsPassword, isReady, problems = [], act, close, children } = props;
  const texts = useText();
  const password = state('');
  const run = action(() => act(needsPassword ? password() : undefined));
  const problemOf = (field: string) => fieldProblem(run.error(), field);
  const other = derived(() => {
    const error = run.error();
    const isShown = ['password', ...problems].some((field) => problemOf(field));
    return error === undefined || isShown ? undefined : passkeyProblem(error, texts);
  });
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        void run.run();
      }}
    >
      <DialogHead title={title} onClose={close} />
      {children(problemOf)}
      {needsPassword && (
        <PasswordField
          label={texts.security.yourPassword}
          autocomplete="current-password"
          value={password}
          problem={() => (problemOf('password') ? texts.password.wrong : undefined)}
          onChangeText={password.set}
        />
      )}
      {() => other() && <Banner kind="bad">{other()}</Banner>}
      <div class="button-row button-row-end">
        <Button onClick={close}>{texts.cancel}</Button>
        <Button
          kind={isDanger ? 'danger' : 'primary'}
          type="submit"
          isBusy={run.isBusy}
          disabled={() => (needsPassword && !password()) || (isReady ? !isReady() : false)}
        >
          {confirm}
        </Button>
      </div>
    </form>
  );
}

interface AddProps {
  needsPassword: boolean;
  onAdded: (added: AddedSecondFactor) => void;
  close: () => void;
}

function AddApp({ needsPassword, onAdded, close }: AddProps) {
  const { security } = useText();
  const start = loaded(() => account.startAuthenticatorApp());
  const code = state('');
  const name = state('');
  const add = async (password?: string) => {
    const secret = start.data()?.secret;
    if (!secret) return;
    const typed = { secret, code: code().replace(/\s/g, ''), name: name().trim() || undefined };
    onAdded(await account.addAuthenticatorApp({ ...typed, password }));
  };
  return (
    <PasswordQuestion
      title={security.addApp}
      confirm={security.turnOn}
      needsPassword={needsPassword}
      isReady={() => code().trim() !== ''}
      problems={['code', 'name']}
      act={add}
      close={close}
    >
      {(problemOf) => (
        <WhenLoaded of={start}>
          {(started) => (
            <>
              <p>{security.scan}</p>
              <QrCode text={started().address} label={security.qrCode} />
              <p class="small muted">{security.orType}</p>
              <Secret text={started().secret} />
              <Field
                label={security.codeShown}
                inputMode="numeric"
                autocomplete="one-time-code"
                maxLength={9}
                value={code}
                problem={() => (problemOf('code') ? security.wrongCode : undefined)}
                onChangeText={code.set}
              />
              <FactorName name={name} example={security.appExample} problem={() => problemOf('name')} />
            </>
          )}
        </WhenLoaded>
      )}
    </PasswordQuestion>
  );
}

function FactorName({ name, example, problem }: {
  name: Live<string> & { set: (name: string) => void };
  example: string;
  problem: Live<string | undefined>;
}) {
  const { security } = useText();
  return (
    <Field label={security.name} placeholder={example} maxLength={FACTOR_NAME_LENGTH} value={name} problem={problem} onChangeText={name.set} />
  );
}

function AddPasskey({ needsPassword, onAdded, close }: AddProps) {
  const { security } = useText();
  const name = state('');
  const add = async (password?: string) => {
    const made = await makePasskey(await account.startPasskey(), 'EggMail');
    onAdded(await account.addPasskey({ ...made, name: name().trim() || undefined, password }));
  };
  return (
    <PasswordQuestion
      title={security.addPasskey}
      confirm={security.goOn}
      needsPassword={needsPassword}
      problems={['name']}
      act={add}
      close={close}
    >
      {(problemOf) => (
        <>
          <p>{security.passkeyText}</p>
          <FactorName name={name} example={security.passkeyExample} problem={() => problemOf('name')} />
        </>
      )}
    </PasswordQuestion>
  );
}

function RecoveryCodes({ codes, close }: { codes: string[]; close: () => void }) {
  const { security } = useText();
  const text = codes.join('\n');
  return (
    <>
      <DialogHead title={security.recoveryCodes} onClose={close} />
      <p>{security.recoveryText}</p>
      <pre class="recovery-codes">{text}</pre>
      <div class="button-row button-row-end">
        <CopyButton text={text} />
        <Button kind="primary" onClick={close}>
          {security.savedCodes}
        </Button>
      </div>
    </>
  );
}

export function SecondFactors({ onChanged = () => undefined }: { onChanged?: () => void }) {
  const { security } = useText();
  const { dialogs } = useApp();
  const list = loaded(() => account.secondFactors());
  const changed = () => {
    list.reload();
    onChanged();
  };
  const showCodes = (codes: string[]) =>
    dialogs.show(security.recoveryCodes, (close) => <RecoveryCodes codes={codes} close={close} />, changed);
  const added = ({ recoveryCodes }: AddedSecondFactor) => {
    if (recoveryCodes) return showCodes(recoveryCodes);
    dialogs.close();
    changed();
  };
  const add = (Form: typeof AddApp, title: string, needsPassword: boolean) =>
    dialogs.show(title, (close) => <Form needsPassword={needsPassword} onAdded={added} close={close} />);
  const renew = (needsPassword: boolean) =>
    dialogs.show(security.newCodes, (close) => (
      <PasswordQuestion
        title={security.newCodes}
        confirm={security.newCodes}
        needsPassword={needsPassword}
        act={async (password) => showCodes((await account.renewRecoveryCodes(password)).recoveryCodes)}
        close={close}
      >
        {() => <p>{security.newCodesText}</p>}
      </PasswordQuestion>
    ));
  const remove = ({ id, name }: SecondFactor, needsPassword: boolean) =>
    dialogs.show(security.removeTitle(name), (close) => (
      <PasswordQuestion
        title={security.removeTitle(name)}
        confirm={security.remove}
        isDanger
        needsPassword={needsPassword}
        act={async (password) => {
          await account.removeSecondFactor(id, password);
          close();
          changed();
        }}
        close={close}
      >
        {() => <p>{security.removeText}</p>}
      </PasswordQuestion>
    ));

  return (
    <WhenLoaded of={list} class="card-body">
      {(known) => (
        <>
          <FactorList known={known} onRemove={(factor) => remove(factor, known().needsPassword)} />
          <div class="card-body">
            <Show when={() => known().items.length > 0 && known().recoveryCodesLeft < FEW_CODES}>
              {() => <Banner kind="warn">{() => security.fewCodes(known().recoveryCodesLeft)}</Banner>}
            </Show>
            <div class="button-row">
              <Button icon="device" onClick={() => add(AddApp, security.addApp, known().needsPassword)}>
                {security.addApp}
              </Button>
              <Show when={() => known().hasPasskeys && hasPasskeys()}>
                {() => (
                  <Button icon="key" onClick={() => add(AddPasskey, security.addPasskey, known().needsPassword)}>
                    {security.addPasskey}
                  </Button>
                )}
              </Show>
              <Show when={() => known().items.length > 0}>
                {() => (
                  <Button icon="refresh" onClick={() => renew(known().needsPassword)}>
                    {security.newCodes}
                  </Button>
                )}
              </Show>
            </div>
          </div>
        </>
      )}
    </WhenLoaded>
  );
}

function FactorList({ known, onRemove }: { known: Live<Known>; onRemove: (factor: SecondFactor) => void }) {
  const { security, apps } = useText();
  const { day, ago } = useFormats();
  return (
    <ul class="item-list">
      <Each of={() => known().items} by={(factor) => factor.id}>
        {(factor) => (
          <li class="item">
            <span class="item-icon">
              <Icon name={() => (factor().kind === 'passkey' ? 'key' : 'device')} />
            </span>
            <span class="item-text">
              <span class="item-title">{() => factor().name}</span>
              <span class="item-sub">
                {() => {
                  const { createdAt, lastUsedAt } = factor();
                  return `${apps.created(day(createdAt))} · ${lastUsedAt ? apps.lastUsed(ago(lastUsedAt)) : apps.neverUsed}`;
                }}
              </span>
            </span>
            <Button kind="danger" size="sm" onClick={() => onRemove(factor())} aria-label={() => security.removeTitle(factor().name)}>
              {security.remove}
            </Button>
          </li>
        )}
      </Each>
    </ul>
  );
}
