// About's own corner for updates: the switch, a look on request, and what came of it.
import { version } from '../../../package.json';
import { formatDate } from '../desk/format';
import type { UpdateSource } from './state';
import { useUpdate } from './UpdateSlip';
import '../reminders/reminders.css';
import './update.css';

const two = (n: number) => String(n).padStart(2, '0');

export function lookedWords(at: string | null, now = new Date()) {
  if (!at) return 'Never looked';
  const then = new Date(at);
  const time = `${two(then.getHours())}:${two(then.getMinutes())}`;
  if (then.toDateString() === now.toDateString()) return `Last looked today at ${time}`;
  return `Last looked ${formatDate(`${then.getFullYear()}-${two(then.getMonth() + 1)}-${two(then.getDate())}`)}`;
}

export function AboutUpdates({ source }: { source: UpdateSource }) {
  const { checking, lastChecked, look, phase } = useUpdate(source);
  const newer = 'version' in phase && phase.kind !== 'done' ? phase.version : null;
  const result = look === 'looking'
    ? 'Looking…'
    : look === 'noInternet'
      ? 'Ligpit couldn’t reach GitHub. Try again later.'
      : newer
        ? `Ligpit ${newer} is ready. It is on your desk.`
        : look === 'newest'
          ? `You have the newest version, ${version}`
          : '';
  return (
    <section className="upd-about" aria-label="New versions">
      <button type="button" role="switch" aria-checked={checking} className="switch" aria-describedby="upd-about-how" onClick={() => source.send({ type: 'setChecking', on: !checking })}>
        Check for new versions
        <i aria-hidden="true" />
      </button>
      <p className="fine" id="upd-about-how">
        {checking
          ? 'Once a day, or when you press Check now, Ligpit asks GitHub if there is a newer one. It sends nothing about your papers.'
          : 'Off. Ligpit asks GitHub only when you turn this on or press Check now.'}
      </p>
      <div className="upd-about-foot">
        <div>
          <p className="upd-result" role="status">{result}</p>
          <span className="fine">{lookedWords(lastChecked)}</span>
        </div>
        <button type="button" className="secondary" aria-disabled={look === 'looking'} onClick={() => look !== 'looking' && source.send({ type: 'checkNow' })}>
          Check now
        </button>
      </div>
    </section>
  );
}
