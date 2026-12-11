/** What an answer says when it is copied: a link to a file of the workspace is the file's path, not the product's address of it.
 * `[titlecase.js](/environments/<id>/files/walk4-demo/titlecase.js)` is copied as `walk4-demo/titlecase.js`, which is what it names
 * in the workspace and what the person, the agent and a terminal all read. Every other link stays as written. */
import { referenceOfAddress } from '@/features/people/references';

const LINK = /(?<!!)\[([^\]\n]*)\]\(([^)\s]+)(?:\s+"[^"]*")?\)/gu;

export function workspacePathsIn(markdown: string): string {
  return markdown.replace(LINK, (whole, _label: string, href: string) => {
    const reference = referenceOfAddress(href);
    if (reference?.kind !== 'environment_file') return whole;
    return `\`${reference.path}${reference.line === undefined ? '' : `:${reference.line}`}\``;
  });
}
