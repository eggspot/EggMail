import { derived, state } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { useFormats, useText } from '../i18n';
import { laterTimes, localTimeText } from '../lib/laterTimes';
import { Button } from './Button';
import { Menu, MenuItem, MenuLine } from './Menu';
import type { TriggerProps } from './Menu';

const HOUR_MS = 3_600_000;

interface LaterMenuProps {
  label: string;
  trigger: (props: TriggerProps) => Child;
  align?: 'start' | 'end';
  openRequest?: Live<number>;
  onChoose: (at: Date) => void;
}

export function LaterMenu({ label, trigger, align, openRequest, onChoose }: LaterMenuProps) {
  return (
    <Menu label={label} role="dialog" align={align} openRequest={openRequest} trigger={trigger}>
      {(close) => (
        <LaterChoices
          onChoose={(at) => {
            close();
            onChoose(at);
          }}
        />
      )}
    </Menu>
  );
}

function LaterChoices({ onChoose }: { onChoose: (at: Date) => void }): Child {
  const { later } = useText();
  const { moment } = useFormats();
  const isPicking = state(false);
  const choices = () => (
    <>
      {laterTimes(new Date()).map(({ choice, at }) => (
        <MenuItem icon="clock" label={later.choices[choice]} hint={moment(at.toISOString())} onChoose={() => onChoose(at)} />
      ))}
      <MenuLine />
      <MenuItem icon="calendar" label={later.pick} onChoose={() => isPicking.set(true)} />
    </>
  );
  return () => (isPicking() ? <TimeForm onChoose={onChoose} /> : choices());
}

function TimeForm({ onChoose }: { onChoose: (at: Date) => void }) {
  const { later } = useText();
  const typed = state(localTimeText(new Date(Date.now() + HOUR_MS)));
  const chosen = derived(() => new Date(typed()));
  const isPossible = derived(() => chosen().getTime() > Date.now());
  return (
    <form
      class="menu-form"
      onSubmit={(event) => {
        event.preventDefault();
        event.stopPropagation();
        if (isPossible()) onChoose(chosen());
      }}
    >
      <input
        class="input"
        type="datetime-local"
        aria-label={later.at}
        value={typed}
        autofocus
        onInput={(event) => typed.set(event.currentTarget.value)}
      />
      {() => !isPossible() && <span class="error-text">{later.past}</span>}
      <Button kind="primary" size="sm" type="submit" disabled={() => !isPossible()}>
        {later.set}
      </Button>
    </form>
  );
}
