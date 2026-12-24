import type { ButtonHTMLAttributes, Ref } from 'preact';
import { Icon } from './Icon';
import type { IconName } from './Icon';

type Native = Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'icon' | 'label' | 'size'>;

interface ButtonProps extends Native {
  kind?: 'primary' | 'secondary' | 'ghost' | 'danger';
  size?: 'sm' | 'lg';
  icon?: IconName;
  isBusy?: boolean;
  buttonRef?: Ref<HTMLButtonElement>;
}

export function Button({ kind = 'secondary', size, icon, isBusy, buttonRef, class: extra, children, ...rest }: ButtonProps) {
  const classes = ['btn', `btn-${kind}`, size && `btn-${size}`, isBusy && 'is-busy', extra];
  return (
    <button type="button" ref={buttonRef} {...rest} class={classes.filter(Boolean).join(' ')} disabled={rest.disabled || isBusy}>
      {isBusy ? <Icon name="spinner" size={size === 'sm' ? 'sm' : undefined} /> : icon && <Icon name={icon} size={size === 'sm' ? 'sm' : undefined} />}
      {children}
    </button>
  );
}

interface IconButtonProps extends Native {
  icon: IconName;
  label: string;
  isSmall?: boolean;
  isFilled?: boolean;
  buttonRef?: Ref<HTMLButtonElement>;
}

export function IconButton({ icon, label, isSmall, isFilled, buttonRef, class: extra, ...rest }: IconButtonProps) {
  const classes = ['icon-btn', isSmall && 'icon-btn-sm', extra];
  return (
    <button type="button" ref={buttonRef} aria-label={label} title={label} {...rest} class={classes.filter(Boolean).join(' ')}>
      <Icon name={icon} isFilled={isFilled} />
    </button>
  );
}

export function LinkButton({ class: extra, children, ...rest }: Native) {
  return (
    <button type="button" {...rest} class={['btn-link', extra].filter(Boolean).join(' ')}>
      {children}
    </button>
  );
}
