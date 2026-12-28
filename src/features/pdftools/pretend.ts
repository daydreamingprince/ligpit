// Invented papers and drawn pages. Nothing here reads or writes a file.
import type { Loss, NewFile, PdfCore, PdfPage, PdfPaper, RefusalCode } from './core';

export const PRETEND_PASSWORD = 'plum';

interface Pretend extends PdfPaper {
  count: number;
  title: string;
  tint: string;
  bad?: number[];
  sizes?: [number, number][];
  losses?: Loss[];
  refuses?: RefusalCode;
}

const paper = (id: string, name: string, folder: string, count: number, title: string, tint: string, more: Partial<Pretend> = {}): Pretend =>
  ({ id, name, folder, count, pages: count, locked: false, title, tint, ...more });

const PAPERS: Pretend[] = [
  paper('lease', '2026-10-01_Larkspur-Walk_tenancy-letter.pdf', 'Important/2026', 7, 'Tenancy letter', '#8A3A45'),
  paper('power', '2026-11-28_Northlight_power-bill.pdf', 'Bills/2026', 5, 'Northlight power', '#2F5D73'),
  paper('kettle', '2026-11-02_Juniper-Home_kettle-warranty.pdf', 'Warranties/2026', 1, 'Kettle warranty', '#A4472F'),
  paper('form', '2026-12-04_Port-Ellery_allotment-form.pdf', 'Important/2026', 3, 'Allotment form', '#3B6B54', { losses: ['filledFields', 'formFields', 'notes', 'bookmarks'] }),
  paper('deed', '2026-06-18_Cobble-Cycles_hire-agreement.pdf', 'Important/2026', 6, 'Hire agreement', '#855814', { losses: ['signature', 'filledFields', 'formFields', 'attachments', 'notes', 'bookmarks', 'jumpLinks', 'tags'] }),
  paper('manual', '2026-09-15_Cobble-Cycles_owner-manual.pdf', 'Important/2026', 200, 'Owner manual', '#855814', { losses: ['bookmarks', 'jumpLinks'] }),
  paper('atlas', '2026-03-09_Saltmarsh-Ferry_timetables.pdf', 'Important/2026', 2000, 'Timetables', '#2F5D73'),
  paper('mixed', '2026-07-30_Saltmarsh-Ferry_season-pass.pdf', 'Receipts/2026', 8, 'Season pass', '#2F5D73', { sizes: [[240, 340], [340, 240], [120, 340], [240, 240]] }),
  paper('bank', '2026-12-01_Harbour-Credit_statement.pdf', 'Bills/2026', 4, 'Statement', '#3B6B54', { pages: null, locked: true, losses: ['password'] }),
  paper('scan', '2026-08-20_Port-Ellery_clinic-scan.pdf', 'Medical/2026', 6, 'Clinic visit', '#6B4A6E', { bad: [2] }),
  paper('broken', '2026-05-11_Juniper-Home_boiler-manual.pdf', 'Warranties/2026', 2, 'Boiler manual', '#A4472F', { refuses: 'pdfUnreadable' }),
  paper('huge', '2026-01-02_Northlight_meter-log.pdf', 'Bills/2026', 9000, 'Meter log', '#2F5D73', { refuses: 'pdfTooManyPages' }),
];

const find = (id: string) => PAPERS.find((p) => p.id === id)!;
const no = (code: RefusalCode) => Promise.reject({ code });

async function draw({ paper, index }: PdfPage, maxPx: number) {
  const { title, tint, sizes } = find(paper);
  const [w, h] = sizes?.[index % sizes.length] ?? [240, 340];
  const canvas = document.createElement('canvas');
  const scale = maxPx / 340;
  canvas.width = Math.round(w * scale);
  canvas.height = Math.round(h * scale);
  const c = canvas.getContext('2d')!;
  c.scale(scale, scale);
  const box = (colour: string, x: number, y: number, w: number, h: number) => {
    c.fillStyle = colour;
    c.fillRect(x, y, w, h);
  };
  box('#fffdf8', 0, 0, w, h);
  box(tint, 24, 24, w - 48, 6);
  c.fillStyle = '#231f1a';
  c.font = '600 19px "IBM Plex Sans", sans-serif';
  c.fillText(title, 24, 56, w - 48);
  for (let i = 0; 82 + i * 12 < h - 60 && i < 17; i += 1) box('#c9c0ae', 24, 82 + i * 12, Math.min(w - 48, 70 + ((i * 47 + index * 31) % 120)), 4);
  c.fillStyle = '#5c554a';
  c.font = '26px "IBM Plex Mono", monospace';
  c.textAlign = 'right';
  c.fillText(String(index + 1), w - 24, h - 22);
  const blob = await new Promise<Blob>((done) => canvas.toBlob((b) => done(b!), 'image/png'));
  return blob.arrayBuffer();
}

export interface PretendOptions {
  /** Every save is refused with this code. */
  refuse?: RefusalCode;
  /** A save waits at the letter shapes warning. */
  fontWarning?: boolean;
  /** A save takes this long, reporting pages as it goes, and can be stopped. */
  slowMs?: number;
}

export function pretendCore({ refuse, slowMs = 0, fontWarning }: PretendOptions = {}): PdfCore & { saved: NewFile[] } {
  const saved: NewFile[] = [];
  const taken = new Set(PAPERS.map((p) => `${p.folder}/${p.name}`));
  let held: (() => string[]) | null = null;
  return {
    saved,
    async listPdfs() {
      return PAPERS.map(({ id, name, folder, pages, locked }) => ({ id, name, folder, pages, locked }));
    },
    async openPdf(id, password) {
      const paper = find(id);
      if (paper.refuses) return no(paper.refuses);
      if (paper.locked && password !== PRETEND_PASSWORD) return no('wrongPassword');
      const pages = Array.from({ length: paper.count }, (_, index) => ({ paper: id, index, damaged: !!paper.bad?.includes(index) }));
      return { pages, losses: paper.losses ?? [] };
    },
    pageImage: draw,
    async closePdfs() {},
    async savePdfs(files, job) {
      const total = files.reduce((n, f) => n + f.pages.length, 0);
      for (let step = 1; slowMs && step <= 20; step += 1) {
        await new Promise<void>((done, stop) => {
          const timer = setTimeout(done, slowMs / 20);
          job?.signal.addEventListener('abort', () => { clearTimeout(timer); stop({ code: 'cancelled' }); }, { once: true });
        });
        job?.progress(Math.floor((total * step) / 20), total);
      }
      if (refuse) return no(refuse);
      const names = () => files.map((file) => {
        const stem = file.name.replace(/\.pdf$/i, '');
        let name = `${stem}.pdf`;
        for (let n = 2; taken.has(`${file.folder}/${name}`); n += 1) name = `${stem}-${n}.pdf`;
        taken.add(`${file.folder}/${name}`);
        saved.push({ ...file, name });
        return name;
      });
      if (!fontWarning) return names();
      held = names;
      return no('needsFontWarning');
    },
    async placePdfSave() {
      return held!();
    },
    async cancelPdfSave() {},
    async undoPdfSave() {
      return saved.splice(0).map((file) => file.name);
    },
  };
}
