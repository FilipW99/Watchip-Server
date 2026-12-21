import { render } from 'preact';

import { App } from './app';
import { initNavigation } from './nav';
import './styles.css';

initNavigation();
render(<App />, document.getElementById('app')!);
