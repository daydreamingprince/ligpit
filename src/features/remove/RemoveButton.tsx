import { askRemove } from './ask';
import { BasketIcon } from './BasketIcon';
import { canRemove } from './ready';
import { words } from './words';
import './remove.css';

/** Only asks. Nothing is removed from here, and it never takes the keyboard by itself. */
export function RemoveButton({ id, title }: { id: number; title: string }) {
  if (!canRemove()) return null;
  return (
    <button
      type="button"
      className="remove-ask"
      data-remove={id}
      data-keep-focus
      aria-label={words.buttonName(title)}
      onClick={(event) => {
        if (event.detail < 2) askRemove(id);
      }}
    >
      <BasketIcon />
      {words.button}
    </button>
  );
}
