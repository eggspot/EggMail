import { useText } from '../i18n';
import { useObserved } from '../lib/observable';
import { useApp } from '../state/app';
import { IconButton } from './Button';

export function ToastView() {
  const { toasts } = useApp();
  const texts = useText();
  const toast = useObserved(toasts, (state) => state.current);
  return (
    <div role="status" aria-live="polite">
      {toast && (
        <div class="toast" key={toast.id}>
          <span class="grow">{toast.text}</span>
          {toast.action && (
            <button class="toast-action" type="button" onClick={() => toasts.runAction()}>
              {toast.action.label}
            </button>
          )}
          <IconButton icon="close" label={texts.dismiss} onClick={() => toasts.dismiss()} />
        </div>
      )}
    </div>
  );
}
