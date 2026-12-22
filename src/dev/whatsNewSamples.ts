// Made-up release notes for the What's new scenes. None of this is a real release.
import { parseChangelog } from '../../scripts/changelog.mjs';

const version = (number: string, date: string, body: string) => `## [${number}] - ${date}\n\n${body}\n`;
const read = (...versions: string[]) => parseChangelog(`# Samples\n\n${versions.join('\n')}`).versions;

export const threeVersions = () =>
  read(
    version('0.3.0', '2027-04-18', '### Added\n\n- Sample: a seventh drawer for **letters**.\n- Sample: filed papers can be renamed from the large preview.\n\n### Fixed\n\n- Sample: dates written as `03/04/27` are marked for checking.\n\n### Known problems\n\n- Sample: very wide scans can look small in the pile.\n\n### For developers\n\n- Sample: see [the notes](https://example.com/notes) for details.'),
    version('0.2.0', '2027-02-02', 'Sample: this version was about amounts.\n\n### Added\n\n- Sample: amounts on receipts.\n\n### Known problems\n\n- Sample: two currencies on one paper need checking by hand.'),
    version('0.1.0', '2027-01-09', '### Added\n\n- Sample: the first version.'),
  );

export const longVersion = () => {
  const list = (word: string, n: number) =>
    Array.from({ length: n }, (_, i) => `- Sample ${word} ${i + 1}: a sentence long enough to wrap onto a second line, so that spacing and line length can be judged on a full page.`).join('\n');
  return read(
    version('1.10.12', '2027-09-30', `### Added\n\n**Filing**\n\n${list('filing change', 9)}\n\n**Finding**\n\n${list('search change', 8)}\n\n### Changed\n\n${list('change', 7)}\n\n### Known problems\n\n${list('problem', 4)}\n- Sample: a name with no spaces, \`2027-09-30_A-very-long-shop-name-that-goes-on-and-on-and-on-without-stopping_receipt.png\`, and an address https://example.com/${'a'.repeat(90)}\n\n### For developers\n\n${list('developer note', 3)}`),
  );
};
