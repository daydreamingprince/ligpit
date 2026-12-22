export const isMac = () => /Mac|iPhone|iPad/.test(navigator.platform) || navigator.userAgent.includes('Mac OS');
export const shortcut = (key: string, mac = isMac()) => (mac ? `⌘${key}` : `Ctrl ${key}`);
