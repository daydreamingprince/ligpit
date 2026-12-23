// The one header Coming Up, Money and QR codes share: title, what belongs to the place, the way back.
import type { ReactNode, Ref } from 'react';
import './places.css';

interface Props {
  title: string;
  onBack: () => void;
  backRef?: Ref<HTMLButtonElement>;
  /** Controls that change what the place shows, beside the title. */
  children?: ReactNode;
  /** Settings of the place, beside the way back. */
  actions?: ReactNode;
}

export function PlaceHead({ title, onBack, backRef, children, actions }: Props) {
  return (
    <div className="placehead">
      <h1>{title}</h1>
      {children}
      <span className="grow" />
      {actions}
      <button ref={backRef} type="button" className="tb" onClick={onBack}>
        Back to desk <kbd>Esc</kbd>
      </button>
    </div>
  );
}
