import { classes } from 'eggmail-ui';
import type { Child, Live } from 'eggmail-ui';
import { useText } from '../i18n';
import { problemText } from '../lib/errors';
import { LinkButton } from './Button';
import { Icon } from './Icon';
import type { IconName } from './Icon';

type Kind = 'info' | 'warn' | 'bad' | 'ok' | 'ai';

const ICONS: Record<Kind, IconName> = { info: 'info', warn: 'alert', bad: 'alert', ok: 'check', ai: 'spark' };

interface BannerProps {
  kind: Kind;
  icon?: IconName;
  title?: Child;
  actions?: Child;
  class?: string;
  children?: Child;
}

export function Banner({ kind, icon, title, actions, class: extra, children }: BannerProps) {
  return (
    <div class={classes('banner', `banner-${kind}`, extra)} role={kind === 'bad' ? 'alert' : 'status'}>
      <Icon name={icon ?? ICONS[kind]} />
      <div class="banner-body">
        {title && <div class="banner-title">{title}</div>}
        {children && <div>{children}</div>}
        {actions && <div class="banner-actions">{actions}</div>}
      </div>
    </div>
  );
}

export function ProblemBanner({ error, onRetry, class: extra }: { error: Live<unknown>; onRetry?: () => void; class?: string }) {
  const texts = useText();
  return () => {
    const problem = error();
    if (problem === undefined || problem === null) return null;
    return (
      <Banner kind="bad" class={extra} actions={onRetry && <LinkButton onClick={onRetry}>{texts.tryAgain}</LinkButton>}>
        {problemText(problem, texts)}
      </Banner>
    );
  };
}
