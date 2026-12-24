import { lazy } from 'eggmail-ui';
import type { Child, Component } from 'eggmail-ui';
import { useText } from '../i18n';
import { Crash } from './Crash';

function NotLoaded() {
  return <Crash texts={useText()} />;
}

export function onDemand<P>(load: () => Promise<{ default: Component<P> }>, waiting: () => Child): Component<P> {
  return lazy(load, waiting, (error) => {
    console.error(error);
    return <NotLoaded />;
  });
}
