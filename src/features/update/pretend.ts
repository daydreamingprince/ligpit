// Development and tests only: a source that answers with made-up news.
import { next, START, type UpdateAction, type UpdateNews, type UpdateSource, type UpdateState } from './state';

export type Pretend = UpdateSource & { tell: (news: UpdateNews) => void };

const MB = 1_000_000;

export function pretendSource(initial: Partial<UpdateState> = {}, live = false): Pretend {
  let state: UpdateState = { ...START, ...initial };
  const listeners = new Set<() => void>();
  let timer: ReturnType<typeof setInterval> | undefined;
  const tell = (event: UpdateAction | UpdateNews) => {
    state = next(state, event);
    listeners.forEach((listener) => listener());
  };
  return {
    getState: () => state,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    tell,
    send: (action) => {
      tell(action);
      if (!live) return;
      if (action.type === 'stop') clearInterval(timer);
      if (action.type === 'checkNow') setTimeout(() => tell({ type: 'newest', at: new Date().toISOString() }), 900);
      if (action.type !== 'download') return;
      clearInterval(timer);
      let received = 0;
      timer = setInterval(() => {
        received += MB;
        tell({ type: 'progress', received, total: 11 * MB });
        if (received < 11 * MB) return;
        clearInterval(timer);
        tell({ type: 'downloaded' });
      }, 400);
    },
  };
}
