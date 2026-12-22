declare module 'node:os' {
  const os: { tmpdir(): string };
  export default os;
}

declare module 'node:path' {
  const path: { join(...parts: string[]): string };
  export default path;
}

declare const process: {
  platform: string;
  env: Record<string, string | undefined>;
};
