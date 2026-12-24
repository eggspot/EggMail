import { mount } from 'eggmail-ui';
import { App } from './app';
import { applyTheme, getTheme } from './state/theme';
import './styles/app.css';

applyTheme(getTheme());
const root = document.getElementById('app');
if (root) {
  root.replaceChildren();
  mount(root, () => <App />);
}
