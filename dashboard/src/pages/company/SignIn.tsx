import { action, derived, loaded, state } from 'eggmail-ui';
import type { Live, Loaded } from 'eggmail-ui';
import { company } from '../../api/company';
import type { CompanyPolicy, IdentityProviderInfo } from '../../api/companyTypes';
import { fieldErrors } from '../../api/errorMessages';
import { Button, CheckField, CodeValue, ConfirmDialog, DoneNote, Notice, PageHeader, Problem, TextField, WhenLoaded } from '../../components/ui';
import { NumberRow, SettingsForm, SettingsSection, SwitchRow } from '../../components/settings';
import { draftOf } from '../../lib/draft';
import { pageTitle } from '../../lib/hooks';

function RulesForm({ policy, known, hasProvider, onSaved }: { policy: Loaded<CompanyPolicy>; known: Live<CompanyPolicy>; hasProvider: Live<boolean>; onSaved: () => void }) {
  const rules = draftOf(known);
  const save = action(async () => {
    policy.setData(await company.changePolicy(rules.changes()));
    rules.discard();
    onSaved();
  });
  const shortest = derived(() => fieldErrors(save.error()).shortestPassword);
  return (
    <SettingsForm
      title="Rules"
      about="They hold for everybody in the company, administrators too."
      save={save}
      changeCount={rules.count}
      onDiscard={rules.discard}
      isExplained={() => !!shortest()}
    >
      <SwitchRow
        label="Everybody needs a second step"
        hint="A code from an authenticator app, or a passkey. People without one set it up at their next sign-in before they get to their mail."
        checked={rules.get('requiresSecondFactor')}
        onChange={rules.set('requiresSecondFactor')}
      />
      <SwitchRow
        label="People sign in only with the service of the company"
        hint={() => (hasProvider() ? 'The password of this server no longer works for anybody in the company.' : 'Connect the service below first.')}
        checked={rules.get('onlyCompanySignIn')}
        onChange={rules.set('onlyCompanySignIn')}
      />
      <SwitchRow
        label="Mail apps may sign in with app passwords"
        hint="Outlook, Apple Mail, Thunderbird and phones need them. Without them only the webmail works; app passwords people already have stop working."
        checked={rules.get('allowsAppPasswords')}
        onChange={rules.set('allowsAppPasswords')}
      />
      <NumberRow
        label="Shortest password"
        unit="characters"
        min={10}
        max={128}
        value={() => String(rules.get('shortestPassword')())}
        onInput={(text) => rules.set('shortestPassword')(Number(text))}
        error={shortest}
      />
    </SettingsForm>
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
      class="card-body stack"
      aria-label="Sign-in service of the company"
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
        <div class="stack-tight">
          <span class="label">Address to allow in the service (redirect URI)</span>
          <CodeValue text={info.callbackUrl} what="redirect address" />
        </div>
      )}
      <div class="form-grid">
        <TextField label="Name people see" value={name} onInput={name.set} error={() => refused().name} placeholder="Example Ltd" maxLength={60} autocomplete="off" />
        <TextField
          label="Issuer"
          type="url"
          value={issuer}
          onInput={issuer.set}
          error={() => refused().issuer}
          hint="The https address of the service: Microsoft Entra ID, Google Workspace, Okta, Keycloak or any other OpenID Connect service."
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
      <div class="row end">
        {provider && (
          <Button variant="danger" onClick={() => isRemoving.set(true)}>
            Disconnect
          </Button>
        )}
        <Button type="submit" variant="primary" busy={save.isBusy} disabled={!info.callbackUrl}>
          {provider ? 'Save' : 'Connect'}
        </Button>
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
        {(known) => <RulesForm policy={policy} known={known} hasProvider={() => !!provider.data()?.provider?.enabled} onSaved={() => message.set('Saved.')} />}
      </WhenLoaded>
      <WhenLoaded of={provider}>
        {(info) => () => (
          <>
            <SettingsSection
              title="Sign-in service of the company"
              about="People sign in with the account they already have. It never creates an account here."
            >
              <ProviderForm info={info()} onChanged={changed} />
            </SettingsSection>
            {info().scimUrl && (
              <SettingsSection
                title="Directory of the company (SCIM)"
                about={
                  <>
                    The directory can add, change and disable people and groups here by itself. Give it this address and an <a href="/credentials">API key</a> with
                    the right "people".
                  </>
                }
              >
                <div class="card-body stack-tight">
                  <span class="label">Address of the directory</span>
                  <CodeValue text={info().scimUrl ?? ''} what="directory address" />
                </div>
              </SettingsSection>
            )}
          </>
        )}
      </WhenLoaded>
    </>
  );
}
