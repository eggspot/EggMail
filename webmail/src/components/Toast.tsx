import { useText } from '../i18n';
import { observed } from '../lib/observable';
import { useApp } from '../state/app';
import { IconButton } from './Button';

export function ToastView() {
  const { toasts } = useApp();
  const texts = useText();
  const current = observed(toasts, (state) => state.current);
  return (
    <div role="status" aria-live="polite">
      {() => {
        const toast = current();
        if (!toast) return null;
        return (
          <div class="toast">
            <span class="grow">{toast.text}</span>
            {toast.action && (
              <button class="toast-action" type="button" onClick={() => toasts.runAction()}>
                {toast.action.label}
              </button>
            )}
            <IconButton icon="close" label={texts.dismiss} onClick={() => toasts.dismiss()} />
          </div>
        );
      }}
    </div>
  );
}
