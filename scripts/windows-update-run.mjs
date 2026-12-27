// The pure parts of the update restart check in windows-app-check.mjs: what to
// run, and how to read what Windows then shows.
export const HIDDEN_ARG = '--ligpit-hidden';
export const SHOWN_ARG = '--ligpit-shown';
export const UPDATE_BUDGET_MS = 115_000;

// What tauri-plugin-updater 2.14.1 (updater_parameters) passes to our NSIS
// installer for a passive update of an app that was started hidden at login.
export const UPDATE_INSTALLER_ARGS = ['/P', '/UPDATE', '/R', '/ARGS', HIDDEN_ARG, SHOWN_ARG];

export function newLigpitProcess(processes, before) {
  return processes.find((item) => (item.name || '').toLowerCase() === 'ligpit.exe'
    && !before.has(item.pid)
    && !/--ligpit-(pdf|ocr)-helper/.test(item.command || '')) ?? null;
}

export function missingArgs(command, wanted) {
  const words = new Set((command || '').split(/\s+/).map((word) => word.replace(/^"|"$/g, '')));
  return wanted.filter((word) => !words.has(word));
}

/** The app's own window among all its top-level windows; a visible one wins. */
export function mainWindow(windows) {
  const named = windows.filter((item) => item.title === 'Ligpit');
  return named.find((item) => item.visible) ?? named[0] ?? null;
}

/** runas.exe takes the program and its switches as one argument. */
export function runasLine(program, args) {
  if (/\s/.test(program)) throw new Error(`cannot hand runas a program path with a space: ${program}`);
  return [program, ...args].join(' ');
}
