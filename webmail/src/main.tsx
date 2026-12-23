import { render } from 'preact';
import { Webmail } from './app';
import { createApp } from './state/app';
import './styles/tokens.css';
import './styles/webmail.css';
import './styles/app.css';

for (const name of ['dragover', 'drop'] as const) {
  window.addEventListener(name, (event) => {
    if (event.dataTransfer?.types.includes('Files')) event.preventDefault();
  });
}

const root = document.getElementById('app');
if (root) {
  root.replaceChildren();
  render(<Webmail app={createApp()} />, root);
}
