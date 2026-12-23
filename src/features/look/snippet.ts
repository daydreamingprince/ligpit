const ENTITIES: Record<string, string> = { '&lt;': '<', '&gt;': '>', '&quot;': '"', '&#39;': "'", '&#x27;': "'", '&amp;': '&' };
const plain = (text: string) => text.replace(/&(lt|gt|quot|#39|#x27|amp);/g, (entity) => ENTITIES[entity]!);

/** The engine's snippet as pieces of plain text. Nothing in it is ever read as markup. */
export function snippetParts(snippet: string): { text: string; marked: boolean }[] {
  let marked = false;
  const parts: { text: string; marked: boolean }[] = [];
  // Marked words with only a space between them are one mark, so they get one underline.
  for (const piece of snippet.replace(/<\/mark>( *)<mark>/g, '$1').split(/(<mark>|<\/mark>)/)) {
    if (piece === '<mark>') marked = true;
    else if (piece === '</mark>') marked = false;
    else if (piece) parts.push({ text: plain(piece), marked });
  }
  return parts;
}

/** Letters without their accents or case, as the engine compares them. */
const fold = (text: string) => text.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();

/** A title, or a page's text, as pieces, marking the words that start with something searched for. */
export function titleParts(title: string, query: string): { text: string; marked: boolean }[] {
  const terms = fold(query).match(/[\p{L}\p{N}]+/gu) ?? [];
  // The capture keeps the words at the odd places, with what lies between them at the even ones.
  return title
    .split(/([\p{L}\p{N}\p{M}]+)/u)
    .map((text, i) => ({ text, marked: i % 2 === 1 && terms.some((term) => fold(text).startsWith(term)) }))
    .filter((part) => part.text);
}
