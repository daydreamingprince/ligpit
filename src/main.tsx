import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import App from './App';
// Keep the bundled changelog data in the app bundle for the What's new screen.
import './lib/changelog';

const root = document.getElementById('root');

if (!root) {
  throw new Error('Missing root element');
}

createRoot(root).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
