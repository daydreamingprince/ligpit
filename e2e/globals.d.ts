declare module 'node:os' {
  const os: { tmpdir(): string };
  export default os;
}

declare module 'node:path' {
  const path: { join(...parts: string[]): string; resolve(...parts: string[]): string };
  export default path;
}

declare module 'node:child_process' {
  export function execFileSync(
    file: string,
    args: string[],
    options?: { cwd?: string; env?: Record<string, string | undefined>; encoding?: 'utf8'; timeout?: number },
  ): string;
}

declare const process: {
  platform: string;
  cwd(): string;
  env: Record<string, string | undefined>;
};

declare module 'node:zlib' {
  export function inflateSync(data: Uint8Array): Buffer;
}

declare class Buffer extends Uint8Array {
  static concat(list: readonly Uint8Array[]): Buffer;
  static from(input: Uint8Array | ArrayLike<number>): Buffer;
  readUInt32BE(offset?: number): number;
  toString(encoding?: string, start?: number, end?: number): string;
  subarray(start?: number, end?: number): Buffer;
}
