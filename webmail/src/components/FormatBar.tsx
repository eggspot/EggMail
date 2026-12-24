import { classes, createRef, derived, effect, onEnd, state } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import type Squire from 'squire-rte';
import { useText } from '../i18n';
import { linkAddress } from '../lib/links';
import { escaped } from '../lib/quote';
import { Button, IconButton } from './Button';
import type { EditorHandle } from './Editor';
import type { IconName } from './Icon';
import { Menu } from './Menu';

type Format = 'bold' | 'italic' | 'underline' | 'bullets' | 'numbers' | 'quote' | 'link';

type Step = (squire: Squire) => unknown;

const TOGGLES: Record<Exclude<Format, 'link'>, { on: Step; off: Step }> = {
  bold: { on: (squire) => squire.bold(), off: (squire) => squire.removeBold() },
  italic: { on: (squire) => squire.italic(), off: (squire) => squire.removeItalic() },
  underline: { on: (squire) => squire.underline(), off: (squire) => squire.removeUnderline() },
  bullets: { on: (squire) => squire.makeUnorderedList(), off: (squire) => squire.removeList() },
  numbers: { on: (squire) => squire.makeOrderedList(), off: (squire) => squire.removeList() },
  quote: { on: (squire) => squire.increaseQuoteLevel(), off: (squire) => squire.decreaseQuoteLevel() },
};

const NOTHING_ON: Record<Format, boolean> = {
  bold: false,
  italic: false,
  underline: false,
  bullets: false,
  numbers: false,
  quote: false,
  link: false,
};

function formatsAt({ squire }: EditorHandle): Record<Format, boolean> {
  return {
    bold: squire.hasFormat('B'),
    italic: squire.hasFormat('I'),
    underline: squire.hasFormat('U'),
    bullets: squire.hasFormat('UL'),
    numbers: squire.hasFormat('OL'),
    quote: squire.hasFormat('BLOCKQUOTE'),
    link: squire.hasFormat('A'),
  };
}

const CHANGES = ['pathChange', 'select', 'input'];

export function FormatBar({ editor, onAddImage }: { editor: Live<EditorHandle | null>; onAddImage?: (file: File) => void }) {
  const { composer } = useText();
  const on = state(NOTHING_ON);
  const picker = createRef<HTMLInputElement>();
  const isWaiting = derived(() => editor() === null);
  const isInLink = derived(() => on().link);

  effect(() => {
    const ready = editor();
    if (!ready) return;
    const update = () => on.set(formatsAt(ready));
    for (const change of CHANGES) ready.squire.addEventListener(change, update);
    onEnd(() => {
      for (const change of CHANGES) ready.squire.removeEventListener(change, update);
    });
  });

  const toggle = (format: Exclude<Format, 'link'>) => {
    const ready = editor();
    if (!ready) return;
    const { squire } = ready;
    TOGGLES[format][on()[format] ? 'off' : 'on'](squire);
    squire.focus();
    on.set(formatsAt(ready));
  };
  const button = (format: Exclude<Format, 'link'>, icon: IconName) => (
    <IconButton
      isSmall
      icon={icon}
      label={composer[format]}
      class={classes(() => on()[format] && 'is-on')}
      aria-pressed={() => on()[format]}
      disabled={isWaiting}
      onPointerDown={(event) => event.preventDefault()}
      onClick={() => toggle(format)}
    />
  );

  return (
    <div class="format-bar" role="toolbar" aria-label={composer.formatting}>
      {button('bold', 'bold')}
      {button('italic', 'italic')}
      {button('underline', 'underline')}
      <span class="divider-v" />
      {button('bullets', 'list')}
      {button('numbers', 'list-numbered')}
      {button('quote', 'quote')}
      <span class="divider-v" />
      {() =>
        isInLink() ? (
          <IconButton
            isSmall
            icon="link"
            class="is-on"
            label={composer.unlink}
            onClick={() => editor()?.squire.focus().removeLink()}
          />
        ) : (
          <Menu
            label={composer.link}
            role="dialog"
            trigger={(props) => <IconButton isSmall icon="link" label={composer.link} disabled={isWaiting} {...props} />}
          >
            {(close) => {
              const ready = editor();
              return ready && <LinkForm editor={ready} close={close} />;
            }}
          </Menu>
        )
      }
      {onAddImage && (
        <>
          <IconButton isSmall icon="image" label={composer.image} disabled={isWaiting} onClick={() => picker.current?.click()} />
          <input
            ref={picker}
            type="file"
            accept="image/png,image/jpeg,image/gif,image/webp"
            hidden
            multiple
            onChange={(event) => {
              for (const file of event.currentTarget.files ?? []) onAddImage(file);
              event.currentTarget.value = '';
            }}
          />
        </>
      )}
    </div>
  );
}

function LinkForm({ editor, close }: { editor: EditorHandle; close: () => void }) {
  const texts = useText();
  const { composer } = texts;
  const selected = editor.squire.getSelectedText();
  const text = state(selected);
  const typed = state('');
  const address = derived(() => linkAddress(typed()));
  return (
    <form
      class="menu-form"
      onSubmit={(event) => {
        event.preventDefault();
        event.stopPropagation();
        const target = address();
        if (!target) return;
        close();
        const { squire } = editor;
        squire.focus();
        if (selected && text() === selected) squire.makeLink(target);
        else squire.insertHTML(`<a href="${escaped(target)}">${escaped(text().trim() || typed().trim())}</a>`);
      }}
    >
      <input
        class="input"
        type="text"
        inputMode="url"
        aria-label={composer.linkAddress}
        placeholder="https://"
        value={typed}
        autofocus
        onInput={(event) => typed.set(event.currentTarget.value)}
      />
      <input
        class="input"
        type="text"
        aria-label={composer.linkText}
        placeholder={composer.linkText}
        value={text}
        onInput={(event) => text.set(event.currentTarget.value)}
      />
      <Button kind="primary" size="sm" type="submit" disabled={() => !address()}>
        {texts.save}
      </Button>
    </form>
  );
}
