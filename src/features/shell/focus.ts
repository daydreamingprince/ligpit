/** Whether the keyboard has nowhere real to stay: the page itself, a removed or disabled control. */
export function focusIsLost(page?: Element | null): boolean {
  const active = document.activeElement;
  if (!(active instanceof HTMLElement)) return true;
  if (active === document.body || active === document.documentElement) return true;
  if (page && active === page) return true;
  if (active.matches('.win')) return true;
  if (!active.isConnected) return true;
  if (active.matches(':disabled')) return true;
  if (active.closest('[inert]')) return true;
  return false;
}
