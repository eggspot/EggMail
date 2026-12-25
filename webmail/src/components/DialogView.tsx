import { createRef, onEnd, onShown, untracked } from 'eggmail-ui';
import type { Child } from 'eggmail-ui';
import { focused } from '../../../web-shared/surroundings';
import { useText } from '../i18n';
import { observed } from '../lib/observable';
import { useApp } from '../state/app';
import type { Question } from '../state/dialogs';
import { Button, IconButton } from './Button';

interface ModalProps {
  label: string;
  onClose: () => void;
  isWide?: boolean;
  isAlert?: boolean;
  children: Child;
}

export function Modal({ label, onClose, isWide, isAlert, children }: ModalProps) {
  const dialog = createRef<HTMLDialogElement>();
  onShown(() => {
    const shown = dialog.current;
    const before = focused();
    if (shown?.showModal) shown.showModal();
    else shown?.setAttribute('open', '');
    onEnd(() => {
      shown?.close?.();
      if (before instanceof HTMLElement && before.isConnected) before.focus();
    });
  });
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
        if (event.target === event.currentTarget) onClose();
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
  const current = observed(dialogs, (state) => state.current);
  const question = observed(dialogs, (state) => state.question);
  const close = () => dialogs.close();
  return (
    <>
      {() => {
        const open = current();
        return (
          open && (
            <Modal label={open.label} onClose={close} isWide={open.isWide}>
              {untracked(() => open.content(close))}
            </Modal>
          )
        );
      }}
      {() => {
        const asked = question();
        return asked && <QuestionDialog question={asked} onAnswer={asked.answer} />;
      }}
    </>
  );
}

function QuestionDialog({ question, onAnswer }: { question: Question; onAnswer: (isYes: boolean) => void }) {
  const texts = useText();
  return (
    <Modal label={question.title} onClose={() => onAnswer(false)} isAlert>
      <h2>{question.title}</h2>
      <p>{question.text}</p>
      <div class="button-row button-row-end">
        <Button onClick={() => onAnswer(false)}>{texts.cancel}</Button>
        <Button kind={question.isDanger ? 'danger' : 'primary'} autofocus onClick={() => onAnswer(true)}>
          {question.action}
        </Button>
      </div>
    </Modal>
  );
}
