import type { ReactNode } from 'react';

/** A path that may wrap after a slash or backslash, with no extra characters to copy. */
export function pathParts(path: string): ReactNode[] {
  const segments = path.match(/[^\\/]*[\\/]|[^\\/]+/g) ?? [path];
  return segments.flatMap((segment, index) => {
    const name = <span className="path-name" key={`n${index}`}>{segment}</span>;
    if (index === segments.length - 1) return [name];
    return [name, <wbr key={`w${index}`} />];
  });
}

export function PathText({ path }: { path: string }) {
  return <span className="path-text">{pathParts(path)}</span>;
}
