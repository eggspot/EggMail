import type { ComponentChildren } from 'preact';
import { useLayoutEffect, useRef } from 'preact/hooks';
import { useText } from '../i18n';
import { useObserved } from '../lib/observable';
import { useApp } from '../state/app';
import { Button, IconButton } from './Button';

interface ModalProps {
  label: string;
  onClose: () => void;
  isWide?: boolean;
  isAlert?: boolean;
  children: ComponentChildren;
}

export function Modal({ label, onClose, isWide, isAlert, children }: ModalProps) {
  const dialog = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const shown = dialog.current;
    const before = document.activeElement;
    if (shown?.showModal) shown.showModal();
    else shown?.setAttribute('open', '');
    return () => {
      shown?.close?.();
      if (before instanceof HTMLElement && before.isConnected) before.focus();
    };
  }, []);
  return (
    <dialog
      ref={dialog}
      class={`dialog${isWide ? ' dialog-wide' : ''}`}
      role={isAlert ? 'alertdialog' : undefined}
      aria-label={label}
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
      onPointerDown={(event) => {
        if (event.target === dialog.current) onClose();
      }}
    >
      <div class="dialog-content">{children}</div>
    </dialog>
  );
}

export function DialogHead({ title, onClose }: { title: string; onClose: () => void }) {
  const texts = useText();
  return (
    <header class="dialog-head">
      <h2>{title}</h2>
      <IconButton icon="close" label={texts.close} onClick={onClose} />
    </header>
  );
}

export function DialogView() {
  const { dialogs } = useApp();
  const texts = useText();
  const current = useObserved(dialogs, (state) => state.current);
  const question = useObserved(dialogs, (state) => state.question);
  return (
    <>
      {current && (
        <Modal key={current.key} label={current.label} onClose={() => dialogs.close()}>
          {current.content(() => dialogs.close())}
        </Modal>
      )}
      {question && (
        <Modal key={question.title + question.text} label={question.title} onClose={() => question.answer(false)} isAlert>
          <h2>{question.title}</h2>
          <p>{question.text}</p>
          <div class="button-row button-row-end">
            <Button onClick={() => question.answer(false)}>{texts.cancel}</Button>
            <Button kind={question.isDanger ? 'danger' : 'primary'} autofocus onClick={() => question.answer(true)}>
              {question.action}
            </Button>
          </div>
        </Modal>
      )}
    </>
  );
}
