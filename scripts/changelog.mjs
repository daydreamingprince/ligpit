#!/usr/bin/env node
// Parses CHANGELOG.md into plain typed data without dependencies. The app
// bundles the text at build time and the site can import this from Node.

const SEMVER_PATTERN =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*)(?:\.(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*))*))?(?:\+([0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*))?$/;

export class ChangelogError extends Error {
  constructor(message, line) {
    super(`line ${line}: ${message}`);
    this.name = 'ChangelogError';
    this.line = line;
  }
}

function parseSemver(version, line) {
  const match = SEMVER_PATTERN.exec(version);
  if (!match) {
    throw new ChangelogError(`invalid semantic version "${version}"`, line);
  }
  return {
    major: Number(match[1]),
    minor: Number(match[2]),
    patch: Number(match[3]),
    prerelease: match[4] ? match[4].split('.') : [],
  };
}

/** Compare two semantic versions by SemVer 2.0.0 precedence. Build metadata is ignored. */
export function compareSemver(a, b) {
  const left = parseSemver(a, 0);
  const right = parseSemver(b, 0);
  for (const key of ['major', 'minor', 'patch']) {
    if (left[key] !== right[key]) return left[key] > right[key] ? 1 : -1;
  }
  if (left.prerelease.length === 0 && right.prerelease.length === 0) return 0;
  if (left.prerelease.length === 0) return 1;
  if (right.prerelease.length === 0) return -1;
  const count = Math.max(left.prerelease.length, right.prerelease.length);
  for (let i = 0; i < count; i += 1) {
    const l = left.prerelease[i];
    const r = right.prerelease[i];
    if (l === undefined) return -1;
    if (r === undefined) return 1;
    if (l === r) continue;
    const lNumeric = /^\d+$/.test(l);
    const rNumeric = /^\d+$/.test(r);
    if (lNumeric && rNumeric) return Number(l) > Number(r) ? 1 : -1;
    if (lNumeric !== rNumeric) return lNumeric ? -1 : 1;
    return l > r ? 1 : -1;
  }
  return 0;
}

function daysInMonth(year, month) {
  const leap = year % 4 === 0 && (year % 100 !== 0 || year % 400 === 0);
  return [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month - 1];
}

function validateDate(value, line) {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
  if (!match) {
    throw new ChangelogError(`bad date "${value}", expected YYYY-MM-DD`, line);
  }
  const year = Number(match[1]);
  const month = Number(match[2]);
  const day = Number(match[3]);
  if (
    year < 1 ||
    month < 1 ||
    month > 12 ||
    day < 1 ||
    day > daysInMonth(year, month)
  ) {
    throw new ChangelogError(`bad date "${value}"`, line);
  }
  return value;
}

function validateHttpsLink(href, line) {
  if (!/^https:\/\//i.test(href) || /\s/.test(href)) {
    throw new ChangelogError(`link "${href}" must be an https URL`, line);
  }
  let url;
  try {
    url = new URL(href);
  } catch {
    throw new ChangelogError(`link "${href}" is not a valid https URL`, line);
  }
  if (url.protocol !== 'https:' || !url.hostname) {
    throw new ChangelogError(`link "${href}" must be an https URL`, line);
  }
  return href;
}

function parseInline(text, line) {
  const tokens = [];
  let buffer = '';

  const flush = () => {
    if (buffer.length > 0) {
      tokens.push({ type: 'text', text: buffer });
      buffer = '';
    }
  };

  let index = 0;
  while (index < text.length) {
    if (text.startsWith('**', index)) {
      flush();
      const end = text.indexOf('**', index + 2);
      if (end === -1) {
        throw new ChangelogError('unterminated bold "**"', line);
      }
      const bold = text.slice(index + 2, end);
      if (bold.length === 0) {
        throw new ChangelogError('empty bold text "****"', line);
      }
      tokens.push({ type: 'bold', text: bold });
      index = end + 2;
    } else if (text[index] === '`') {
      flush();
      const end = text.indexOf('`', index + 1);
      if (end === -1) {
        throw new ChangelogError('unterminated code span', line);
      }
      const code = text.slice(index + 1, end);
      if (code.length === 0) {
        throw new ChangelogError('empty code span', line);
      }
      tokens.push({ type: 'code', text: code });
      index = end + 1;
    } else if (text[index] === '[') {
      const close = text.indexOf(']', index + 1);
      if (close !== -1 && text[close + 1] === '(') {
        flush();
        const end = text.indexOf(')', close + 2);
        if (end === -1) {
          throw new ChangelogError('link is missing its closing ")"', line);
        }
        const label = text.slice(index + 1, close);
        const href = validateHttpsLink(text.slice(close + 2, end).trim(), line);
        if (label.trim().length === 0) {
          throw new ChangelogError('link has no text', line);
        }
        tokens.push({ type: 'link', text: label, href });
        index = end + 1;
      } else {
        buffer += text[index];
        index += 1;
      }
    } else {
      buffer += text[index];
      index += 1;
    }
  }
  flush();
  return tokens;
}

function parseVersionHeading(line, lineNo) {
  const match = /^##\s+\[([^\]]+)\](?:\s+-\s+(.+))?$/.exec(line);
  if (!match) {
    throw new ChangelogError(`unrecognized version heading "${line}"`, lineNo);
  }
  const version = match[1].trim();
  const dateText = match[2] === undefined ? null : match[2].trim();
  if (version === 'Unreleased') {
    if (dateText !== null) {
      throw new ChangelogError('Unreleased must not have a date', lineNo);
    }
    return { version, date: null };
  }
  if (!SEMVER_PATTERN.test(version)) {
    throw new ChangelogError(`invalid version "${version}"`, lineNo);
  }
  if (dateText === null) {
    throw new ChangelogError(`release "${version}" needs a date in YYYY-MM-DD`, lineNo);
  }
  return { version, date: validateDate(dateText, lineNo) };
}

/**
 * Parse CHANGELOG.md text into typed data. Every non-blank line is understood
 * and kept, or rejected with a ChangelogError carrying its line number.
 *
 * @param {string} text
 * @returns {{
 *   title: string,
 *   intro: Array<object>,
 *   versions: Array<{
 *     version: string,
 *     date: string | null,
 *     intro: Array<object>,
 *     sections: Array<{
 *       title: string,
 *       forDevelopers: boolean,
 *       groups: Array<{ title: string, items: Array<Array<object>> }>,
 *       items: Array<Array<object>>
 *     }>
 *   }>,
 *   references: Array<{ label: string, href: string }>
 * }}
 */
export function parseChangelog(text) {
  if (typeof text !== 'string') {
    throw new TypeError('parseChangelog expects a string');
  }
  const lines = text.replace(/^\uFEFF/, '').split(/\r\n|\r|\n/);

  let title = null;
  let rootIntro = [];
  const versions = [];
  const references = [];
  const firstSeen = new Map();
  const seenReferences = new Map();
  let currentVersion = null;
  let currentSection = null;
  let currentGroup = null;
  let paragraphLines = [];
  // A paragraph after the last list closes the entry.
  let closing = false;
  let afterBlank = false;

  const paragraphTokens = () => {
    const tokens = [];
    paragraphLines.forEach((entry, index) => {
      if (index > 0) tokens.push({ type: 'text', text: '\n' });
      tokens.push(...parseInline(entry.text, entry.line));
    });
    return tokens;
  };

  const flushParagraph = () => {
    if (paragraphLines.length === 0) return;
    const tokens = paragraphTokens();
    paragraphLines = [];
    if (closing) {
      const outro = (currentVersion.outro ??= []);
      if (outro.length > 0) outro.push({ type: 'text', text: '\n\n' });
      outro.push(...tokens);
    } else if (currentVersion === null) {
      if (rootIntro.length > 0) rootIntro.push({ type: 'text', text: '\n\n' });
      rootIntro.push(...tokens);
    } else {
      if (currentVersion.intro.length > 0) {
        currentVersion.intro.push({ type: 'text', text: '\n\n' });
      }
      currentVersion.intro.push(...tokens);
    }
  };

  const startVersion = (entry, lineNo) => {
    if (title === null) {
      throw new ChangelogError('version heading appears before the "# " title', lineNo);
    }
    flushParagraph();
    if (firstSeen.has(entry.version)) {
      throw new ChangelogError(
        `duplicate version "${entry.version}" (first seen on line ${firstSeen.get(entry.version)})`,
        lineNo,
      );
    }
    if (currentVersion !== null) {
      if (currentVersion.version !== 'Unreleased') {
        if (entry.version === 'Unreleased') {
          throw new ChangelogError(
            `versions out of order: Unreleased must be above ${currentVersion.version}`,
            lineNo,
          );
        }
        const order = compareSemver(currentVersion.version, entry.version);
        if (order === 0) {
          throw new ChangelogError(
            `duplicate version "${entry.version}" by semantic version order`,
            lineNo,
          );
        }
        if (order < 0) {
          throw new ChangelogError(
            `versions out of order: ${entry.version} is newer than ${currentVersion.version} above`,
            lineNo,
          );
        }
      }
    }
    firstSeen.set(entry.version, lineNo);
    currentVersion = {
      version: entry.version,
      date: entry.date,
      intro: [],
      sections: [],
    };
    currentSection = null;
    currentGroup = null;
    closing = false;
    versions.push(currentVersion);
  };

  const startSection = (sectionTitle, lineNo) => {
    if (currentVersion === null) {
      throw new ChangelogError(`section "${sectionTitle}" appears before a version`, lineNo);
    }
    flushParagraph();
    if (closing) {
      throw new ChangelogError(`section "${sectionTitle}" comes after the closing words`, lineNo);
    }
    currentSection = {
      title: sectionTitle,
      forDevelopers: sectionTitle.toLowerCase() === 'for developers',
      groups: [],
      items: [],
    };
    currentGroup = null;
    currentVersion.sections.push(currentSection);
  };

  for (let index = 0; index < lines.length; index += 1) {
    const rawLine = lines[index];
    const lineNo = index + 1;
    const line = rawLine.trim();
    if (line.length === 0) {
      flushParagraph();
      afterBlank = true;
      continue;
    }
    const followsBlank = afterBlank;
    afterBlank = false;

    const referenceMatch = /^\[([^\]]+)\]:\s*(.*)$/.exec(line);
    if (referenceMatch) {
      flushParagraph();
      const label = referenceMatch[1].trim();
      const href = validateHttpsLink(referenceMatch[2].trim(), lineNo);
      if (label.length === 0) {
        throw new ChangelogError('link reference has no label', lineNo);
      }
      if (seenReferences.has(label)) {
        throw new ChangelogError(
          `duplicate link reference "${label}" (first seen on line ${seenReferences.get(label)})`,
          lineNo,
        );
      }
      seenReferences.set(label, lineNo);
      references.push({ label, href });
      continue;
    }

    if (/^###(?:\s|$)/.test(line)) {
      const sectionTitle = line.slice(3).trim();
      if (sectionTitle.length === 0) {
        throw new ChangelogError('section heading has no title', lineNo);
      }
      startSection(sectionTitle, lineNo);
      continue;
    }

    if (/^##(?:\s|$)/.test(line)) {
      const entry = parseVersionHeading(line, lineNo);
      startVersion(entry, lineNo);
      continue;
    }

    if (/^#(?:\s|$)/.test(line)) {
      if (currentVersion !== null) {
        throw new ChangelogError(`unexpected heading "${line}"`, lineNo);
      }
      if (title !== null) {
        throw new ChangelogError(`duplicate title heading "${line}"`, lineNo);
      }
      const heading = line.slice(1).trim();
      if (heading.length === 0) {
        throw new ChangelogError('title heading has no text', lineNo);
      }
      title = heading;
      continue;
    }

    if (line.startsWith('#')) {
      throw new ChangelogError(`unsupported heading "${line}"`, lineNo);
    }

    if (line.startsWith('- ') || line === '-') {
      if (currentSection === null || closing) {
        throw new ChangelogError('list item appears outside a section', lineNo);
      }
      const content = line === '-' ? '' : line.slice(2).trim();
      if (content.length === 0) {
        throw new ChangelogError('list item is empty', lineNo);
      }
      const tokens = parseInline(content, lineNo);
      if (currentGroup !== null) {
        currentGroup.items.push(tokens);
      } else {
        currentSection.items.push(tokens);
      }
      continue;
    }

    const listed = currentSection !== null
      && (currentGroup ?? currentSection).items.length > 0;
    if (!closing && followsBlank && listed && !/^(?:[>*+|_~<]|\d+[.)]\s)/.test(line)) {
      closing = true;
    }

    if (currentSection !== null && !closing) {
      const groupMatch = /^\*\*([^*]+)\*\*$/.exec(line);
      if (groupMatch) {
        const groupTitle = groupMatch[1].trim();
        if (groupTitle.length === 0) {
          throw new ChangelogError('group heading has no title', lineNo);
        }
        currentGroup = { title: groupTitle, items: [] };
        currentSection.groups.push(currentGroup);
        continue;
      }
      throw new ChangelogError(`unrecognized line "${line}"`, lineNo);
    }

    if (title === null) {
      throw new ChangelogError(`expected a "# " title before "${line}"`, lineNo);
    }
    paragraphLines.push({ line: lineNo, text: line });
  }

  flushParagraph();
  if (title === null) {
    throw new ChangelogError('missing a "# " title', 1);
  }
  if (versions.length === 0) {
    throw new ChangelogError('no version headings found', 1);
  }
  return { title, intro: rootIntro, versions, references };
}
