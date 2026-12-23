// Builds the fixed argv and JSON request environment used to call the Windows
// PowerShell helper scripts. User values never travel on the command line:
// PowerShell treats an argument starting with "--" as a parameter name.
export const HELPER_REQUEST_ENV = 'LIGPIT_HELPER_REQUEST';
export const DESKTOP_REQUEST_ENV = 'LIGPIT_DESKTOP_REQUEST';
export const REQUEST_LIMIT_CHARS = 30_000;

function checkRequestSize(what, json) {
  if (json.length > REQUEST_LIMIT_CHARS) {
    throw new Error(`${what} request is ${json.length} characters, over the ${REQUEST_LIMIT_CHARS} character safe environment limit`);
  }
  return json;
}

/** Fixed PowerShell flags plus the script path; no action, path or value on argv. */
export function helperArgv(scriptPath) {
  if (typeof scriptPath !== 'string' || scriptPath.length === 0) {
    throw new Error('helper script path is required');
  }
  return ['-NoLogo', '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', scriptPath];
}

/** JSON request for windows-app-helper.ps1: { action, arg1, arg2, ... }. */
export function helperRequest(action, args = []) {
  if (typeof action !== 'string' || action.length === 0) {
    throw new Error('helper action must be a non-empty string');
  }
  const payload = { action };
  args.forEach((value, index) => {
    if (index >= 8) throw new Error('too many helper arguments');
    payload[`arg${index + 1}`] = value === undefined || value === null ? '' : String(value);
  });
  return checkRequestSize(`helper ${action}`, JSON.stringify(payload));
}

export function withRequestEnv(baseEnv, name, request) {
  return { ...(baseEnv || {}), [name]: request };
}

export function helperEnv(baseEnv, action, args = []) {
  return withRequestEnv(baseEnv, HELPER_REQUEST_ENV, helperRequest(action, args));
}

/** JSON request for windows-desktop-shot.ps1: both picture paths and the app pid. */
export function desktopRequest({ desktopPath, windowPath, processId = 0 } = {}) {
  const pid = Number(processId);
  const safePid = Number.isInteger(pid) && pid > 0 ? pid : 0;
  const payload = {
    desktopPath: desktopPath === undefined || desktopPath === null ? '' : String(desktopPath),
    windowPath: windowPath === undefined || windowPath === null ? '' : String(windowPath),
    processId: safePid,
  };
  return checkRequestSize('desktop picture', JSON.stringify(payload));
}

export function desktopEnv(baseEnv, options) {
  return withRequestEnv(baseEnv, DESKTOP_REQUEST_ENV, desktopRequest(options));
}

export function notRead(records) {
  return records.filter((record) => !['done', 'partial', 'no_text'].includes(record?.state));
}
