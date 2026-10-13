import React from 'react';
import ReactDOM from 'react-dom/client';
import { BrowserRouter } from 'react-router-dom';
import { AppShell } from './AppShell';
import { getMotion, setMotion } from './lib/motion';
import { getDensity, setDensity } from './lib/density';
import { getTheme, setTheme } from './lib/theme';
import './styles.css';
import './nova-look.css'; // after styles.css: it overrides it

setMotion(getMotion());
setDensity(getDensity());
setTheme(getTheme());

const root = document.getElementById('root');
if (!root) throw new Error('#root missing from index.html');

ReactDOM.createRoot(root).render(
  <React.StrictMode>
    <BrowserRouter>
      <AppShell />
    </BrowserRouter>
  </React.StrictMode>,
);