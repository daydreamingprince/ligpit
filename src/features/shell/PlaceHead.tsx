// The one header Coming Up, Money and QR codes share, in the order an open drawer has it:
// the way back, the title, then what belongs to the place.
import type { ReactNode } from 'react';
import './places.css';

interface Props {
  title: string;
  onBack: () => void;
  /** Controls that change what the place shows, beside the title. */
  children?: ReactNode;
  /** Settings of the place, beside the way back. */
  actions?: ReactNode;
}

export function PlaceHead({ title, onBack, children, actions }: Props) {
  return (
    <div className="placehead">
      <button type="button" className="tb" onClick={onBack}>
        Back to desk <kbd>Esc</kbd>
      </button>
      <h1>{title}</h1>
      {children}
      <span className="grow" />
      {actions}
    </div>
  );
}
