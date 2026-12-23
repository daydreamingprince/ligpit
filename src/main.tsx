import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import App from './App';
import { startTextSize } from './features/shell/textSize';

const root = document.getElementById('root');

if (!root) {
  throw new Error('Missing root element');
}

// The saved text size is in place before the first screen, so nothing jumps.
void startTextSize().then(() => {
  createRoot(root).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
});
