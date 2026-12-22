import { useState } from 'react';
import { createPortal } from 'react-dom';
import type { AboutLink } from '../../lib/ipc';
import { AboutScreen } from './AboutScreen';

/** The name in the top bar. It opens the About screen. */
export function AboutName({ onOpenLink = () => {} }: { onOpenLink?: (link: AboutLink) => void | Promise<void> }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" className="word about-name" aria-haspopup="dialog" aria-label="About Ligpit" onClick={(event) => {
        event.currentTarget.focus(); // WebKit does not focus a clicked button, and Escape returns here
        setOpen(true);
      }}>
        Ligpit
      </button>
      {open && createPortal(<AboutScreen onClose={() => setOpen(false)} onOpenLink={onOpenLink} />, document.body)}
    </>
  );
}
