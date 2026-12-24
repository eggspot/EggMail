import { Each, Show, action, derived, loaded, state } from 'eggmail-ui';
import { account } from '../../../web-shared/account';
import type { AddedSecondFactor, SecondFactor } from '../../../web-shared/account';
import { hasPasskeys, makePasskey } from '../../../web-shared/passkeys';
import { fieldErrors } from '../api/errorMessages';
import { formatDateTime } from '../lib/format';
import { QrCode } from './QrCode';
import { passkeyMessage } from './SecondStep';
import { ACTIONS, Button, Card, Chip, CopyButton, Dialog, EmptyState, Listed, Notice, Problem, Table, TextField, WhenLoaded } from './ui';

const KINDS = { authenticator_app: 'Authenticator app', passkey: 'Passkey' };

export function RecoveryCodes({ codes, onDone }: { codes: string[]; onDone: () => void }) {
  return (
    <Dialog title="Your recovery codes" onClose={onDone}>
      <div class="stack">
        <p>
          <strong>Save them now.</strong> They are shown only once. Each opens your account once, when the phone or the key is not at hand.
        </p>
        <pre class="recovery-codes" data-testid="recovery-codes">
          {codes.join('\n')}
        </pre>
        <div class="row end">
          <CopyButton text={codes.join('\n')} what="recovery codes" />
          <Button variant="primary" onClick={onDone}>
            I have saved them
          </Button>
        </div>
      </div>
    </Dialog>
  );
}

interface AddProps {
  needsPassword: boolean;
  onAdded: (added: AddedSecondFactor) => void;
  onClose: () => void;
}

function AddApp({ needsPassword, onAdded, onClose }: AddProps) {
  const start = loaded(() => account.startAuthenticatorApp());
  const code = state('');
  const name = state('');
  const password = state('');
  const add = action(async () => {
    const secret = start.data()?.secret;
    if (!secret) return;
    onAdded(
      await account.addAuthenticatorApp({
        secret,
        code: code().replace(/\s/g, ''),
        ...(name().trim() ? { name: name().trim() } : {}),
        ...(needsPassword ? { password: password() } : {}),
      }),
    );
  });
  const refused = derived(() => fieldErrors(add.error()));
  return (
    <Dialog title="Set up an authenticator app" onClose={onClose}>
      <WhenLoaded of={start}>
        {(secret) => (
          <form
            class="stack"
            onSubmit={(e) => {
              e.preventDefault();
              void add.run();
            }}
            noValidate
          >
            <p>Scan this with an app such as Google Authenticator, Microsoft Authenticator, 1Password or the camera of an iPhone.</p>
            <QrCode text={secret().address} label="Code to scan with the authenticator app" />
            <p class="small">
              Or type this secret: <code>{secret().secret.replace(/(.{4})(?=.)/g, '$1 ')}</code> <CopyButton text={secret().secret} what="secret" />
            </p>
            <TextField label="Code the app shows" value={code} onInput={code.set} error={() => refused().code} inputMode="numeric" autocomplete="one-time-code" maxLength={9} />
            <TextField label="Name (optional)" value={name} onInput={name.set} error={() => refused().name} placeholder="My phone" maxLength={100} autocomplete="off" />
            {needsPassword && (
              <TextField label="Your password" type="password" value={password} onInput={password.set} error={() => refused().password} autocomplete="current-password" />
            )}
            <Problem of={() => (refused().code || refused().password || refused().name ? undefined : add.error())} />
            <div class="row end">
              <Button onClick={onClose}>Cancel</Button>
              <Button type="submit" variant="primary" busy={add.isBusy} disabled={() => !code().trim() || (needsPassword && !password())}>
                Turn on
              </Button>
            </div>
          </form>
        )}
      </WhenLoaded>
    </Dialog>
  );
}

function AddPasskey({ needsPassword, onAdded, onClose }: AddProps) {
  const name = state('');
  const password = state('');
  const add = action(async () => {
    const made = await makePasskey(await account.startPasskey(), 'EggMail');
    onAdded(
      await account.addPasskey({
        ...made,
        ...(name().trim() ? { name: name().trim() } : {}),
        ...(needsPassword ? { password: password() } : {}),
      }),
    );
  });
  const refused = derived(() => fieldErrors(add.error()));
  return (
    <Dialog title="Add a passkey" onClose={onClose}>
      <form
        class="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void add.run();
        }}
        noValidate
      >
        <p>A passkey is kept by this device, your password manager or a security key. It cannot be guessed or given away to a false page.</p>
        <TextField label="Name (optional)" value={name} onInput={name.set} error={() => refused().name} placeholder="Work laptop" maxLength={100} autocomplete="off" />
        {needsPassword && (
          <TextField label="Your password" type="password" value={password} onInput={password.set} error={() => refused().password} autocomplete="current-password" />
        )}
        {() => {
          const error = add.error();
          return error !== undefined && !refused().password && !refused().name && (
            <div class="notice notice-bad" role="alert">
              {passkeyMessage(error)}
            </div>
          );
        }}
        <div class="row end">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" busy={add.isBusy} disabled={() => needsPassword && !password()}>
            Go on
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function WithPassword({ title, confirmLabel, text, needsPassword, act, onClose }: {
  title: string;
  confirmLabel: string;
  text: string;
  needsPassword: boolean;
  act: (password?: string) => Promise<void>;
  onClose: () => void;
}) {
  const password = state('');
  const run = action(() => act(needsPassword ? password() : undefined));
  const refused = derived(() => fieldErrors(run.error()).password);
  return (
    <Dialog title={title} onClose={onClose}>
      <form
        class="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void run.run();
        }}
        noValidate
      >
        <p>{text}</p>
        {needsPassword && <TextField label="Your password" type="password" value={password} onInput={password.set} error={refused} autocomplete="current-password" />}
        <Problem of={() => (refused() ? undefined : run.error())} />
        <div class="row end">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="danger" busy={run.isBusy} disabled={() => needsPassword && !password()}>
            {confirmLabel}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

type Open = 'app' | 'passkey' | 'codes' | SecondFactor | null;

export function SecondFactorsCard({ onChanged }: { onChanged: () => void }) {
  const list = loaded(() => account.secondFactors());
  const open = state<Open>(null);
  const codes = state<string[] | null>(null);
  const close = () => open.set(null);
  const changed = () => {
    list.reload();
    onChanged();
  };
  const added = ({ recoveryCodes }: AddedSecondFactor) => {
    close();
    codes.set(recoveryCodes);
    list.reload();
    if (!recoveryCodes) onChanged();
  };
  const row = (factor: SecondFactor) => (
    <tr>
      <th scope="row">{factor.name}</th>
      <td>
        <Chip>{KINDS[factor.kind]}</Chip>
      </td>
      <td>{formatDateTime(factor.createdAt)}</td>
      <td>{factor.lastUsedAt ? formatDateTime(factor.lastUsedAt) : 'Never'}</td>
      <td>
        <Button class="btn-small" variant="danger" onClick={() => open.set(factor)} aria-label={`Remove ${factor.name}`}>
          Remove
        </Button>
      </td>
    </tr>
  );
  const dialog = () => {
    const [what, known] = [open(), list.data()];
    if (!what || !known) return null;
    const { needsPassword } = known;
    if (what === 'app') return <AddApp needsPassword={needsPassword} onAdded={added} onClose={close} />;
    if (what === 'passkey') return <AddPasskey needsPassword={needsPassword} onAdded={added} onClose={close} />;
    if (what === 'codes') {
      const renew = async (password?: string) => {
        const { recoveryCodes } = await account.renewRecoveryCodes(password);
        close();
        codes.set(recoveryCodes);
        list.reload();
      };
      return (
        <WithPassword title="Make new recovery codes?" confirmLabel="Make new codes" text="The codes you have now stop working." needsPassword={needsPassword} act={renew} onClose={close} />
      );
    }
    const remove = async (password?: string) => {
      await account.removeSecondFactor(what.id, password);
      close();
      changed();
    };
    return (
      <WithPassword title={`Remove ${what.name}?`} confirmLabel="Remove" text="It no longer opens your account." needsPassword={needsPassword} act={remove} onClose={close} />
    );
  };
  return (
    <Card title="Second step at sign-in">
      <p class="muted">With a second step a stolen password alone does not open your account.</p>
      <WhenLoaded of={list}>
        {(known) => (
          <>
            <Listed items={() => known().items} empty={() => <EmptyState title="Not set up">Add an app or a passkey.</EmptyState>}>
              {() => (
                <Table caption="Second steps" columns={['Name', 'Kind', 'Added', 'Last used', ACTIONS]}>
                  <Each of={() => known().items} by={(factor) => factor.id}>
                    {(factor) => () => row(factor())}
                  </Each>
                </Table>
              )}
            </Listed>
            <Show when={() => known().items.length > 0 && known().recoveryCodesLeft < 3}>
              {() => <Notice tone="warn">{() => `${known().recoveryCodesLeft} recovery codes are left. Make new ones soon.`}</Notice>}
            </Show>
            <div class="row">
              <Button onClick={() => open.set('app')}>Add an authenticator app</Button>
              <Show when={() => known().hasPasskeys && hasPasskeys()}>{() => <Button onClick={() => open.set('passkey')}>Add a passkey</Button>}</Show>
              <Show when={() => known().items.length > 0}>{() => <Button onClick={() => open.set('codes')}>New recovery codes</Button>}</Show>
            </div>
          </>
        )}
      </WhenLoaded>
      {dialog}
      {() => {
        const shown = codes();
        const saved = () => {
          codes.set(null);
          onChanged();
        };
        return shown && <RecoveryCodes codes={shown} onDone={saved} />;
      }}
    </Card>
  );
}
