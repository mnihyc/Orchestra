/** Which paths are the product's own: Orch keeps its files in the workspace under `.orch` at its top (the plan the agent proposes,
 * the files a person attached, its memory). They are not the thread's changes, whoever wrote them: no count, list or end card names them. */
const ORCH_OWN = /^(?:\.\/)?\.orch(?:\/|$)/u;

export function isOrchOwn(path: string): boolean {
  return ORCH_OWN.test(path);
}
