import { action, derived, loaded, state } from 'eggmail-ui';
import { company } from '../../api/company';
import type { CompanyPolicy, IdentityProviderInfo } from '../../api/companyTypes';
import { fieldErrors } from '../../api/errorMessages';
import { Button, Card, CheckField, ConfirmDialog, CopyButton, DoneNote, KeyValue, Notice, PageHeader, Problem, TextField, WhenLoaded } from '../../components/ui';
import { pageTitle } from '../../lib/hooks';

function RulesForm({ policy, hasProvider, onSaved }: { policy: CompanyPolicy; hasProvider: boolean; onSaved: () => void }) {
  const secondFactor = state(policy.requiresSecondFactor);
  const onlyCompany = state(policy.onlyCompanySignIn);
  const apps = state(policy.allowsAppPasswords);
  const shortest = state(String(policy.shortestPassword));
  const save = action(async () => {
    await company.changePolicy({
      requiresSecondFactor: secondFactor(),
      onlyCompanySignIn: onlyCompany(),
      allowsAppPasswords: apps(),
      shortestPassword: Number(shortest()),
    });
    onSaved();
  });
  const refused = derived(() => fieldErrors(save.error()));
  return (
    <form
      class="stack"
      onSubmit={(e) => {
        e.preventDefault();
        void save.run();
      }}
      noValidate
    >
      <CheckField
        label="Everybody needs a second step"
        hint="A code from an authenticator app, or a passkey. People without one set it up at their next sign-in before they get to their mail."
        checked={secondFactor}
        onChange={secondFactor.set}
      />
      <CheckField
        label="People sign in only with the service of the company"
        hint={hasProvider ? 'The password of this server no longer works for anybody in the company.' : 'Connect the service below first.'}
        checked={onlyCompany}
        onChange={onlyCompany.set}
      />
      <CheckField
        label="Mail apps may sign in with app passwords"
        hint="Outlook, Apple Mail, Thunderbird and phones need them. Without them only the webmail works; app passwords people already have stop working."
        checked={apps}
        onChange={apps.set}
      />
      <TextField label="Shortest password" type="number" min={10} max={128} value={shortest} onInput={shortest.set} error={() => refused().shortestPassword} />
      <Problem of={() => (refused().shortestPassword ? undefined : save.error())} />
      <div>
        <Button type="submit" variant="primary" busy={save.isBusy}>
          Save
        </Button>
      </div>
    </form>
  );
}

function ProviderForm({ info, onChanged }: { info: IdentityProviderInfo; onChanged: (text: string) => void }) {
  const { provider } = info;
  const name = state(provider?.name ?? '');
  const issuer = state(provider?.issuer ?? '');
  const clientId = state(provider?.clientId ?? '');
  const secret = state('');
  const links = state(provider?.linksByAddress ?? true);
  const enabled = state(provider?.enabled ?? true);
  const isRemoving = state(false);
  const save = action(async () => {
    await company.setIdentityProvider({
      name: name().trim(),
      issuer: issuer().trim(),
      clientId: clientId().trim(),
      ...(secret() ? { clientSecret: secret() } : {}),
      linksByAddress: links(),
      enabled: enabled(),
    });
    onChanged('The service is connected.');
  });
  const remove = action(async () => {
    await company.removeIdentityProvider();
    isRemoving.set(false);
    onChanged('The service is no longer connected.');
  });
  const refused = derived(() => fieldErrors(save.error()));
  const isExplained = derived(() => ['name', 'issuer', 'clientId', 'clientSecret'].some((field) => refused()[field]));
  return (
    <form
      class="stack"
      onSubmit={(e) => {
        e.preventDefault();
        void save.run();
      }}
      noValidate
    >
      {!info.callbackUrl && (
        <Notice tone="warn" title="The server has no public address yet">
          The operator has to set <code>Dashboard:PublicUrl</code> first: the service sends people back to it.
        </Notice>
      )}
      {info.callbackUrl && (
        <KeyValue
          items={[
            [
              'Address to allow in the service (redirect URI)',
              <span>
                <code>{info.callbackUrl}</code> <CopyButton text={info.callbackUrl} what="redirect address" />
              </span>,
            ],
          ]}
        />
      )}
      <div class="form-grid">
        <TextField label="Name people see" value={name} onInput={name.set} error={() => refused().name} placeholder="Example Ltd" maxLength={60} autocomplete="off" />
        <TextField
          label="Issuer"
          type="url"
          value={issuer}
          onInput={issuer.set}
          error={() => refused().issuer}
          placeholder="https://login.microsoftonline.com/…/v2.0"
          hint="Microsoft Entra ID, Google Workspace, Okta, Keycloak and every other OpenID Connect service."
          autocomplete="off"
        />
        <TextField label="Client id" value={clientId} onInput={clientId.set} error={() => refused().clientId} autocomplete="off" spellcheck={false} />
        <TextField
          label="Client secret"
          type="password"
          value={secret}
          onInput={secret.set}
          error={() => refused().clientSecret}
          hint={provider?.hasClientSecret ? 'Empty: the one that is stored.' : 'Empty when the service gave none.'}
          autocomplete="new-password"
        />
      </div>
      <CheckField
        label="Find people by their mail address at their first sign-in"
        hint="Only people who are in the list already, with an address the service has checked. Nobody gets an account by signing in."
        checked={links}
        onChange={links.set}
      />
      <CheckField label="The service is on" checked={enabled} onChange={enabled.set} />
      <Problem of={() => (isExplained() ? undefined : save.error())} />
      <div class="row">
        <Button type="submit" variant="primary" busy={save.isBusy} disabled={!info.callbackUrl}>
          {provider ? 'Save' : 'Connect'}
        </Button>
        {provider && (
          <Button variant="danger" onClick={() => isRemoving.set(true)}>
            Disconnect
          </Button>
        )}
      </div>
      {() =>
        isRemoving() && (
          <ConfirmDialog
            title="Disconnect the service?"
            confirmLabel="Disconnect"
            busy={remove.isBusy}
            error={remove.error}
            onConfirm={() => void remove.run()}
            onCancel={() => isRemoving.set(false)}
          >
            <p>People sign in with the password of this server again. Those who never had one need a new one from you.</p>
          </ConfirmDialog>
        )
      }
    </form>
  );
}

export default function SignIn() {
  pageTitle('Sign-in');
  const policy = loaded(() => company.policy());
  const provider = loaded(() => company.identityProvider());
  const message = state('');
  const changed = (text: string) => {
    message.set(text);
    provider.reload();
    policy.reload();
  };
  return (
    <>
      <PageHeader title="Sign-in" subtitle="How the people of the company prove who they are." />
      <DoneNote of={message} />
      <WhenLoaded of={policy}>
        {(known) => () => (
          <Card title="Rules">
            <RulesForm policy={known()} hasProvider={!!provider.data()?.provider?.enabled} onSaved={() => message.set('Saved.')} />
          </Card>
        )}
      </WhenLoaded>
      <WhenLoaded of={provider}>
        {(info) => () => (
          <>
            <Card title="Sign-in service of the company">
              <ProviderForm info={info()} onChanged={changed} />
            </Card>
            {info().scimUrl && (
              <Card title="Directory of the company (SCIM)">
                <p>
                  The directory can add, change and disable people and groups here by itself. Give it this address and an{' '}
                  <a href="/credentials">API key</a> with the right "people".
                </p>
                <p>
                  <code>{info().scimUrl}</code> <CopyButton text={info().scimUrl ?? ''} what="directory address" />
                </p>
              </Card>
            )}
          </>
        )}
      </WhenLoaded>
    </>
  );
}
