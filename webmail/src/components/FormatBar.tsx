import { useEffect, useRef, useState } from 'preact/hooks';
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

export function FormatBar({ editor, onAddImage }: { editor: EditorHandle | null; onAddImage?: (file: File) => void }) {
  const { composer } = useText();
  const [on, setOn] = useState(NOTHING_ON);
  const picker = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!editor) return;
    const update = () => setOn(formatsAt(editor));
    const { squire } = editor;
    for (const event of ['pathChange', 'select', 'input']) squire.addEventListener(event, update);
    return () => {
      for (const event of ['pathChange', 'select', 'input']) squire.removeEventListener(event, update);
    };
  }, [editor]);

  const toggle = (format: Exclude<Format, 'link'>) => {
    if (!editor) return;
    const { squire } = editor;
    TOGGLES[format][on[format] ? 'off' : 'on'](squire);
    squire.focus();
    setOn(formatsAt(editor));
  };
  const button = (format: Exclude<Format, 'link'>, icon: IconName) => (
    <IconButton
      isSmall
      icon={icon}
      label={composer[format]}
      class={on[format] ? 'is-on' : undefined}
      aria-pressed={on[format]}
      disabled={!editor}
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
      {on.link ? (
        <IconButton isSmall icon="link" class="is-on" label={composer.unlink} onClick={() => editor?.squire.focus().removeLink()} />
      ) : (
        <Menu
          label={composer.link}
          role="dialog"
          trigger={(props) => <IconButton isSmall icon="link" label={composer.link} disabled={!editor} {...props} />}
        >
          {(close) => editor && <LinkForm editor={editor} close={close} />}
        </Menu>
      )}
      {onAddImage && (
        <>
          <IconButton isSmall icon="image" label={composer.image} disabled={!editor} onClick={() => picker.current?.click()} />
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
  const [selected] = useState(() => editor.squire.getSelectedText());
  const [text, setText] = useState(selected);
  const [typed, setTyped] = useState('');
  const address = linkAddress(typed);
  return (
    <form
      class="menu-form"
      onSubmit={(event) => {
        event.preventDefault();
        event.stopPropagation();
        if (!address) return;
        close();
        const { squire } = editor;
        squire.focus();
        if (selected && text === selected) squire.makeLink(address);
        else squire.insertHTML(`<a href="${escaped(address)}">${escaped(text.trim() || typed.trim())}</a>`);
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
        onInput={(event) => setTyped(event.currentTarget.value)}
      />
      <input
        class="input"
        type="text"
        aria-label={composer.linkText}
        placeholder={composer.linkText}
        value={text}
        onInput={(event) => setText(event.currentTarget.value)}
      />
      <Button kind="primary" size="sm" type="submit" disabled={!address}>
        {texts.save}
      </Button>
    </form>
  );
}
