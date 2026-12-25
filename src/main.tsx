import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import App from './App';
import { startTextSize } from './features/shell/textSize';
import { createRealUpdateSource } from './features/update/real';

const root = document.getElementById('root');
const updates = createRealUpdateSource();
void updates.start();

if (!root) {
  throw new Error('Missing root element');
}

// The saved text size is in place before the first screen, so nothing jumps.
void startTextSize().then(() => {
  createRoot(root).render(
    <StrictMode>
      <App updates={updates} />
    </StrictMode>,
  );
});
