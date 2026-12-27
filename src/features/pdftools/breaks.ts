// File names on narrow paper: a line may end after "_" or a word's "-", never inside a date.
const JOIN = '\u2060'; // no break here
const MAY = '\u200B'; // a break may go here

export const breakable = (name: string) => name.replace(/(\d)-(?=\d)/g, `$1-${JOIN}`).replace(/_/g, `_${MAY}`);

/** The name as typed, without the marks. */
export const unbroken = (shown: string) => shown.replace(/[\u2060\u200B]/g, '');
