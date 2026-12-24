import { state, useLocation } from 'eggmail-ui';
import { Button } from '../../components/Button';
import { useText } from '../../i18n';
import { CONNECT_SERVER_PATH } from '../../lib/places';

export function LinkCodeForm({ problem }: { problem?: string }) {
  const { servers } = useText();
  const { route } = useLocation();
  const code = state('');
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        const typed = code().trim();
        if (typed) route(`${CONNECT_SERVER_PATH}?${new URLSearchParams({ code: typed })}`);
      }}
    >
      <label class={`field${problem ? ' is-invalid' : ''}`}>
        <span class="label">{servers.codeText}</span>
        <span class="address-row">
          <input
            class="input link-code"
            aria-label={servers.code}
            placeholder="BCDF-GHJK"
            autocomplete="off"
            spellcheck={false}
            maxLength={12}
            value={code}
            onInput={(event) => code.set(event.currentTarget.value)}
          />
          <Button type="submit" disabled={() => !code().trim()}>
            {servers.look}
          </Button>
        </span>
        {problem && (
          <span class="error-text" role="alert">
            {problem}
          </span>
        )}
      </label>
    </form>
  );
}
