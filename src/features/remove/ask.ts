// How a Remove button reaches the one question, wherever the button is.
let listener: ((id: number) => void) | null = null;

export const askRemove = (id: number) => listener?.(id);

export function onAskRemove(next: (id: number) => void) {
  listener = next;
  return () => {
    if (listener === next) listener = null;
  };
}
