#!/usr/bin/env node
// Renders one version's entry from CHANGELOG.md as Markdown release notes.
// The workflow uses it for tags; a missing or empty entry stops the release.

import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import process from 'node:process';
import { parseChangelog } from './changelog.mjs';
import { isValidSemver } from './check-version.mjs';

export class ReleaseNotesError extends Error {
  constructor(message) {
    super(message);
    this.name = 'ReleaseNotesError';
  }
}

function escapeHtml(text) {
  return text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;');
}

function renderTokens(tokens) {
  return tokens
    .map((token) => {
      if (token.type === 'bold') return `**${escapeHtml(token.text)}**`;
      if (token.type === 'code') return `\`${token.text}\``;
      if (token.type === 'link') {
        return `[${escapeHtml(token.text)}](${token.href})`;
      }
      return escapeHtml(token.text);
    })
    .join('');
}

function paragraphs(tokens) {
  const out = [[]];
  for (const token of tokens) {
    if (token.type === 'text' && token.text === '\n\n') out.push([]);
    else out[out.length - 1].push(token);
  }
  return out.filter((part) =>
    part.some((token) => token.type !== 'text' || token.text.trim().length > 0),
  );
}

function sectionHasContent(section) {
  return (
    section.items.length > 0 ||
    section.groups.some((group) => group.items.length > 0)
  );
}

function entryIsEmpty(entry) {
  return (
    paragraphs(entry.intro).length === 0 &&
    !entry.sections.some(sectionHasContent)
  );
}

function renderEntry(entry) {
  const blocks = [`## Version ${entry.version} (${entry.date})`];
  for (const part of paragraphs(entry.intro)) {
    blocks.push(renderTokens(part));
  }
  for (const section of entry.sections) {
    if (!sectionHasContent(section)) continue;
    blocks.push(`### ${escapeHtml(section.title)}`);
    if (section.items.length > 0) {
      blocks.push(section.items.map((item) => `- ${renderTokens(item)}`).join('\n'));
    }
    for (const group of section.groups) {
      if (group.items.length === 0) continue;
      blocks.push(`**${escapeHtml(group.title)}**\n\n${group.items
        .map((item) => `- ${renderTokens(item)}`)
        .join('\n')}`);
    }
  }
  for (const part of paragraphs(entry.outro ?? [])) {
    blocks.push(renderTokens(part));
  }
  return `${blocks.join('\n\n')}\n`;
}

export function releaseNotesForVersion(changelogText, version) {
  if (!isValidSemver(version)) {
    throw new ReleaseNotesError(`"${version}" is not a version`);
  }
  const changelog = parseChangelog(changelogText);
  const entry = changelog.versions.find((item) => item.version === version);
  if (!entry) {
    throw new ReleaseNotesError(`CHANGELOG.md has no entry for version ${version}`);
  }
  if (entryIsEmpty(entry)) {
    throw new ReleaseNotesError(`CHANGELOG.md entry for version ${version} is empty`);
  }
  const notes = renderEntry(entry);
  if (/nothing to download/i.test(notes)) {
    throw new ReleaseNotesError(
      `CHANGELOG.md entry for version ${version} still says there is nothing to download; rewrite its intro`,
    );
  }
  return notes;
}

function parseArgs(argv) {
  const options = {
    root: resolve(dirname(fileURLToPath(import.meta.url)), '..'),
    tag: null,
    out: null,
  };
  const errors = [];
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    const next = () => {
      index += 1;
      if (index >= argv.length) {
        errors.push(`${arg} requires a value`);
        return null;
      }
      return argv[index];
    };
    if (arg === '--root') {
      const value = next();
      if (value !== null) options.root = resolve(value);
    } else if (arg === '--tag') {
      const value = next();
      if (value !== null) options.tag = value;
    } else if (arg === '--out') {
      const value = next();
      if (value !== null) options.out = resolve(value);
    } else {
      errors.push(`unknown argument: ${arg}`);
    }
  }
  if (options.tag === null) errors.push('--tag vX.Y.Z is required');
  return { options, errors };
}

function main() {
  const { options, errors } = parseArgs(process.argv.slice(2));
  if (errors.length > 0) {
    for (const error of errors) console.error(`release-notes: ${error}`);
    console.error('usage: node scripts/release-notes.mjs --tag vX.Y.Z [--out file]');
    process.exit(2);
  }
  if (!options.tag.startsWith('v') || !isValidSemver(options.tag.slice(1))) {
    console.error(`release-notes: tag ${options.tag} must look like vX.Y.Z`);
    process.exit(2);
  }
  try {
    const text = readFileSync(join(options.root, 'CHANGELOG.md'), 'utf8');
    const notes = releaseNotesForVersion(text, options.tag.slice(1));
    if (options.out !== null) {
      writeFileSync(options.out, notes);
    } else {
      process.stdout.write(notes);
    }
  } catch (error) {
    console.error(`release-notes: ${error.message}`);
    process.exit(1);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
