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
