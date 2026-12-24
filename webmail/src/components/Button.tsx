import { classes, read } from 'eggmail-ui';
import type { Child, HtmlAttributes, May } from 'eggmail-ui';
import { Icon } from './Icon';
import type { IconName } from './Icon';

type Native = Omit<HtmlAttributes<HTMLButtonElement>, 'label' | 'size' | 'disabled'> & { disabled?: May<boolean | undefined> };

interface ButtonProps extends Native {
  kind?: 'primary' | 'secondary' | 'ghost' | 'danger';
  size?: 'sm' | 'lg';
  icon?: May<IconName>;
  isBusy?: May<boolean | undefined>;
}

export function Button({ kind = 'secondary', size, icon, isBusy, class: extra, disabled, children, ...rest }: ButtonProps) {
  const iconSize = size === 'sm' ? 'sm' : undefined;
  const picture = (): Child => {
    if (read(isBusy)) return <Icon name="spinner" size={iconSize} />;
    return icon && <Icon name={icon} size={iconSize} />;
  };
  return (
    <button
      type="button"
      {...rest}
      class={classes('btn', `btn-${kind}`, size && `btn-${size}`, () => !!read(isBusy) && 'is-busy', extra)}
      disabled={() => !!(read(disabled) || read(isBusy))}
    >
      {picture}
      {children}
    </button>
  );
}

interface IconButtonProps extends Native {
  icon: May<IconName>;
  label: May<string>;
  isSmall?: boolean;
  isFilled?: May<boolean | undefined>;
}

export function IconButton({ icon, label, isSmall, isFilled, class: extra, disabled, ...rest }: IconButtonProps) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      {...rest}
      class={classes('icon-btn', isSmall && 'icon-btn-sm', extra)}
      disabled={() => !!read(disabled)}
    >
      <Icon name={icon} isFilled={isFilled} />
    </button>
  );
}

export function LinkButton({ class: extra, disabled, children, ...rest }: Native) {
  return (
    <button type="button" {...rest} class={classes('btn-link', extra)} disabled={() => !!read(disabled)}>
      {children}
    </button>
  );
}
