const ENTITIES: Record<string, string> = { '&lt;': '<', '&gt;': '>', '&quot;': '"', '&#39;': "'", '&#x27;': "'", '&amp;': '&' };
const plain = (text: string) => text.replace(/&(lt|gt|quot|#39|#x27|amp);/g, (entity) => ENTITIES[entity]!);

/** The engine's snippet as pieces of plain text. Nothing in it is ever read as markup. */
export function snippetParts(snippet: string): { text: string; marked: boolean }[] {
  let marked = false;
  const parts: { text: string; marked: boolean }[] = [];
  for (const piece of snippet.split(/(<mark>|<\/mark>)/)) {
    if (piece === '<mark>') marked = true;
    else if (piece === '</mark>') marked = false;
    else if (piece) parts.push({ text: plain(piece), marked });
  }
  return parts;
}
