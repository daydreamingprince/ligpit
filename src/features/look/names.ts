// The names of papers already listed, so a file that has since vanished can still be named.
const names = new Map<number, string>();

export const rememberName = (id: number, filename: string) => void names.set(id, filename);
export const nameFor = (id: number) => names.get(id);
