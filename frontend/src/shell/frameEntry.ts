/** The one module the first screen fetches the frame's code through: the frame itself and the reads an address starts.
 * A module imported dynamically from a shared chunk gets a small file of its own that only re-exports it, and the start
 * counted two of them (the frame's and the reads') among its scripts (frame-review). Both are imported through this
 * one, so the start has one such file. `preloadFrameParts` starts the frame's own parts once its code has arrived. */
export { Shell, preloadFrameParts } from './Shell';
export { startAddressedPageReads } from './pageFirstReads';
